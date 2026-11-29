//! Registry of live devices and the latest frame for each.
//!
//! Backends register devices and receive a `watch` receiver; the engine pushes
//! frames. Each backend therefore always sends the *newest* frame at its own pace,
//! and a slow device can never hold up the render loop or another backend.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use lumen_core::{LedPoint, Rgb};
use serde::Serialize;
use tokio::sync::{broadcast, watch, Notify};

/// One zone of a device (a lighting header, a keyboard matrix, a logo): a run of its LEDs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZoneRef {
    pub name: String,
    /// The first LED of the zone, counted from 0 in the device's own order.
    pub first: usize,
    pub count: usize,
}

/// The physical device a hub device belongs to. A device is either a whole controller or one
/// part of a controller that was split (see `config::PartConfig`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ControllerRef {
    pub id: String,
    pub name: String,
    /// How many LEDs the whole controller has.
    pub leds: usize,
    /// Its zones that have LEDs, so a person can see which LEDs belong to which header.
    pub zones: Vec<ZoneRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub kind: String,
    pub backend: String,
    pub leds: Vec<LedPoint>,
    /// Set for devices that can be split into parts; `None` for virtual devices.
    pub controller: Option<ControllerRef>,
}

struct Entry {
    info: Arc<DeviceInfo>,
    tx: watch::Sender<Arc<Vec<Rgb>>>,
    /// Woken (with a stored permit) whenever a new frame lands for this device.
    wake: Arc<Notify>,
}

pub struct Hub {
    devices: RwLock<BTreeMap<String, Entry>>,
    changed: broadcast::Sender<()>,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    pub fn new() -> Self {
        let (changed, _) = broadcast::channel(32);
        Self { devices: RwLock::new(BTreeMap::new()), changed }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<String, Entry>> {
        self.devices.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, BTreeMap<String, Entry>> {
        self.devices.write().unwrap_or_else(|e| e.into_inner())
    }

    /// Fires whenever devices are added, replaced or removed.
    pub fn subscribe(&self) -> broadcast::Receiver<()> {
        self.changed.subscribe()
    }

    /// Registers a device (replacing one with the same id) and returns the receiver its
    /// backend should drain. `wake` is notified after every frame that changes the
    /// device's colours, so one backend task can serve all of its devices.
    ///
    /// The receiver starts "caught up": it reports a change once the engine pushes a
    /// frame that differs from the (empty) initial one.
    pub fn add(&self, info: DeviceInfo, wake: Arc<Notify>) -> watch::Receiver<Arc<Vec<Rgb>>> {
        let (tx, rx) = watch::channel(Arc::new(Vec::new()));
        let id = info.id.clone();
        self.write().insert(id, Entry { info: Arc::new(info), tx, wake });
        let _ = self.changed.send(());
        rx
    }

    pub fn remove_device(&self, id: &str) {
        let removed = self.write().remove(id).is_some();
        if removed {
            let _ = self.changed.send(());
        }
    }

    pub fn remove_backend(&self, backend: &str) {
        let removed = {
            let mut devices = self.write();
            let before = devices.len();
            devices.retain(|_, e| e.info.backend != backend);
            before != devices.len()
        };
        if removed {
            let _ = self.changed.send(());
        }
    }

    pub fn list(&self) -> Vec<Arc<DeviceInfo>> {
        self.read().values().map(|e| e.info.clone()).collect()
    }

    pub fn get(&self, id: &str) -> Option<Arc<DeviceInfo>> {
        self.read().get(id).map(|e| e.info.clone())
    }

    /// Publishes a frame. Identical frames are dropped (a static effect costs nothing on
    /// the wire) and so are frames whose length does not match the device's LED count.
    pub fn push(&self, id: &str, colors: &[Rgb]) {
        let devices = self.read();
        let Some(entry) = devices.get(id) else { return };
        if colors.len() != entry.info.leds.len() {
            return;
        }
        let modified = entry.tx.send_if_modified(|current| {
            if current.as_slice() == colors {
                false
            } else {
                *current = Arc::new(colors.to_vec());
                true
            }
        });
        if modified {
            entry.wake.notify_one();
        }
    }

    /// The most recent frame for a device (empty until the first push).
    pub fn latest(&self, id: &str) -> Option<Arc<Vec<Rgb>>> {
        self.read().get(id).map(|e| e.tx.borrow().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn info(id: &str, backend: &str, n: usize) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: id.into(),
            vendor: String::new(),
            kind: "test".into(),
            backend: backend.into(),
            leds: (0..n).map(|i| LedPoint { x: i as f32, y: 0.0 }).collect(),
            controller: None,
        }
    }

    fn add(hub: &Hub, id: &str, backend: &str, n: usize) -> watch::Receiver<Arc<Vec<Rgb>>> {
        hub.add(info(id, backend, n), Arc::new(Notify::new()))
    }

    #[tokio::test]
    async fn frames_reach_the_device_receiver_and_duplicates_are_dropped() {
        let hub = Hub::new();
        let mut rx = add(&hub, "a", "b1", 2);
        hub.push("a", &[Rgb::new(1, 1, 1), Rgb::new(2, 2, 2)]);
        rx.changed().await.unwrap();
        assert_eq!(rx.borrow_and_update().len(), 2);
        hub.push("a", &[Rgb::new(1, 1, 1), Rgb::new(2, 2, 2)]);
        assert!(!rx.has_changed().unwrap(), "identical frame must not wake the device task");
        hub.push("a", &[Rgb::new(9, 9, 9), Rgb::new(2, 2, 2)]);
        assert!(rx.has_changed().unwrap());
    }

    #[tokio::test]
    async fn changed_frames_wake_the_backend_but_identical_ones_do_not() {
        let hub = Hub::new();
        let wake = Arc::new(Notify::new());
        let _rx = hub.add(info("a", "b1", 1), wake.clone());
        let quiet = tokio::time::timeout(Duration::from_millis(30), wake.notified()).await;
        assert!(quiet.is_err(), "nothing pushed yet");

        hub.push("a", &[Rgb::WHITE]);
        tokio::time::timeout(Duration::from_millis(200), wake.notified()).await.expect("a new frame must wake the backend");

        hub.push("a", &[Rgb::WHITE]);
        let quiet = tokio::time::timeout(Duration::from_millis(30), wake.notified()).await;
        assert!(quiet.is_err(), "an identical frame must not wake the backend");
    }

    #[tokio::test]
    async fn wakes_are_not_lost_when_the_backend_is_busy() {
        let hub = Hub::new();
        let wake = Arc::new(Notify::new());
        let _rx = hub.add(info("a", "b1", 1), wake.clone());
        hub.push("a", &[Rgb::WHITE]); // the backend is not waiting yet...
        tokio::time::timeout(Duration::from_millis(200), wake.notified()).await.expect("the permit must be stored");
    }

    #[test]
    fn wrong_length_frames_are_ignored() {
        let hub = Hub::new();
        let _rx = add(&hub, "a", "b1", 3);
        hub.push("a", &[Rgb::WHITE]);
        assert!(hub.latest("a").unwrap().is_empty());
        hub.push("nope", &[Rgb::WHITE]);
    }

    #[test]
    fn removal_notifies_only_on_real_changes() {
        let hub = Hub::new();
        let mut changes = hub.subscribe();
        let _a = add(&hub, "a", "b1", 1);
        let _b = add(&hub, "b", "b2", 1);
        let _c = add(&hub, "c", "b2", 1);
        while changes.try_recv().is_ok() {}

        hub.remove_backend("b1");
        assert_eq!(hub.list().iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["b", "c"]);
        assert!(changes.try_recv().is_ok());
        hub.remove_backend("b1");
        assert!(changes.try_recv().is_err(), "no change, no notification");

        hub.remove_device("b");
        assert!(hub.get("b").is_none() && hub.get("c").is_some());
        assert!(changes.try_recv().is_ok());
        hub.remove_device("b");
        assert!(changes.try_recv().is_err());
    }

    #[tokio::test]
    async fn replacing_a_device_ends_the_old_receiver() {
        let hub = Hub::new();
        let mut old = add(&hub, "a", "b1", 1);
        let _new = add(&hub, "a", "b1", 1);
        assert!(old.changed().await.is_err());
    }
}
