//! Device backends and the manager that runs them.
//!
//! A backend is an async task that registers devices with the [`Hub`] and delivers the
//! frames the engine publishes there. Any number can run at once (several OpenRGB servers,
//! virtual devices); each reconnects on its own and none can stall another.

pub mod govee;
pub mod layout;
pub mod locate;
pub mod openrgb;
pub mod sim;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::config::{BackendConfig, PartConfig};
use crate::hub::{ControllerRef, Hub};
pub use locate::LocateSpec;

/// Devices split into parts, by the id of the device that is split. Shared with the backends,
/// which pick up changes while they run.
pub type Splits = Arc<BTreeMap<String, Vec<PartConfig>>>;

/// What the rest of the program can ask a running backend to do besides streaming frames.
pub enum Control {
    /// Light a run of one controller's LEDs and nothing else (`Some`), or stop doing that (`None`).
    Locate { controller: String, spec: Option<LocateSpec> },
    /// Put every device back in the mode it was in before OpenLumen took it over, then stop
    /// sending colours. Answers with how many devices were put back.
    Restore(oneshot::Sender<usize>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum LocateError {
    /// No live device has this id.
    Unknown,
    /// The request does not fit the device.
    Invalid(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Connecting,
    Connected,
    Error,
}

#[derive(Clone, Debug, Serialize)]
pub struct BackendStatus {
    pub id: String,
    pub kind: &'static str,
    pub state: State,
    pub message: String,
    pub devices: usize,
    pub address: Option<String>,
}

type StatusMap = Arc<Mutex<BTreeMap<String, BackendStatus>>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// How a backend task reports its state.
#[derive(Clone)]
pub struct StatusHandle {
    id: String,
    map: StatusMap,
    changes: broadcast::Sender<()>,
}

impl StatusHandle {
    pub fn set(&self, state: State, message: impl Into<String>, devices: usize) {
        let message = message.into();
        {
            let mut map = lock(&self.map);
            // A stopped backend has no entry; never resurrect it.
            let Some(entry) = map.get_mut(&self.id) else { return };
            if entry.state == state && entry.message == message && entry.devices == devices {
                return;
            }
            entry.state = state;
            entry.message = message;
            entry.devices = devices;
        }
        let _ = self.changes.send(());
    }
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum BackendError {
    #[error("a backend named '{0}' already exists")]
    Duplicate(String),
    #[error("'{0}' is not a valid backend id (1-32 characters: lowercase letters, digits, '-' and '_')")]
    BadId(String),
    #[error("{0}")]
    Invalid(String),
}

pub fn valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    first_ok && id.len() <= 32 && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn validate(cfg: &BackendConfig) -> Result<(), BackendError> {
    if !valid_id(cfg.id()) {
        return Err(BackendError::BadId(cfg.id().to_string()));
    }
    if let BackendConfig::Govee { addresses, .. } = cfg {
        if addresses.len() > 32 {
            return Err(BackendError::Invalid("at most 32 Govee addresses can be named".into()));
        }
        if let Some(bad) = addresses.iter().find(|a| a.parse::<std::net::Ipv4Addr>().is_err()) {
            return Err(BackendError::Invalid(format!("'{bad}' is not an IPv4 address like 192.168.1.23")));
        }
    }
    if let BackendConfig::Openrgb { host, port, .. } = cfg {
        if host.is_empty() || host.len() > 253 || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(BackendError::Invalid(format!("'{host}' is not a valid host name or address")));
        }
        if *port == 0 {
            return Err(BackendError::Invalid("the port must be between 1 and 65535".into()));
        }
    }
    Ok(())
}

struct Running {
    cfg: BackendConfig,
    task: JoinHandle<()>,
    /// How to talk to the task; only backends that drive real devices have one.
    control: Option<mpsc::UnboundedSender<Control>>,
    /// False for backends that only live for this run (`--sim`): they never reach the settings file.
    saved: bool,
}

pub struct Manager {
    hub: Arc<Hub>,
    changes: broadcast::Sender<()>,
    device_fps: watch::Sender<u32>,
    splits: watch::Sender<Splits>,
    status: StatusMap,
    running: Mutex<BTreeMap<String, Running>>,
}

impl Manager {
    pub fn new(hub: Arc<Hub>, changes: broadcast::Sender<()>, device_fps: u32, splits: BTreeMap<String, Vec<PartConfig>>) -> Self {
        let (device_fps, _) = watch::channel(device_fps);
        let (splits, _) = watch::channel(Arc::new(splits));
        Self { hub, changes, device_fps, splits, status: Arc::default(), running: Mutex::default() }
    }

    /// Starts a backend task. Must be called inside a tokio runtime.
    pub fn start(&self, cfg: BackendConfig) -> Result<(), BackendError> {
        self.launch(cfg, true)
    }

    /// Like [`Manager::start`], but the backend is left out of [`Manager::configs`], so it is
    /// not written to the settings file and is gone after a restart.
    pub fn start_unsaved(&self, cfg: BackendConfig) -> Result<(), BackendError> {
        self.launch(cfg, false)
    }

    fn launch(&self, cfg: BackendConfig, saved: bool) -> Result<(), BackendError> {
        validate(&cfg)?;
        let mut running = lock(&self.running);
        let id = cfg.id().to_string();
        if running.contains_key(&id) {
            return Err(BackendError::Duplicate(id));
        }

        let address = match &cfg {
            BackendConfig::Openrgb { host, port, .. } => Some(format!("{host}:{port}")),
            BackendConfig::Govee { .. } | BackendConfig::Sim { .. } => None,
        };
        lock(&self.status).insert(
            id.clone(),
            BackendStatus { id: id.clone(), kind: cfg.kind(), state: State::Connecting, message: "starting".into(), devices: 0, address },
        );
        let handle = StatusHandle { id: id.clone(), map: self.status.clone(), changes: self.changes.clone() };
        let hub = self.hub.clone();
        let (task, control) = match cfg.clone() {
            BackendConfig::Openrgb { id, host, port } => {
                let (control, commands) = mpsc::unbounded_channel();
                let inputs = openrgb::Inputs { fps: self.device_fps.subscribe(), splits: self.splits.subscribe(), commands };
                let task = tokio::spawn(openrgb::run(id, host, port, hub, handle, inputs));
                (task, Some(control))
            }
            BackendConfig::Govee { id, addresses, ports } => {
                let (control, commands) = mpsc::unbounded_channel();
                let inputs = govee::Inputs { fps: self.device_fps.subscribe(), commands };
                let addresses = addresses.iter().filter_map(|a| a.parse().ok()).collect();
                let task = tokio::spawn(govee::run(id, addresses, ports.unwrap_or_default(), hub, handle, inputs));
                (task, Some(control))
            }
            BackendConfig::Sim { id } => (tokio::spawn(sim::run(id, hub, handle)), None),
        };
        running.insert(id, Running { cfg, task, control, saved });
        let _ = self.changes.send(());
        Ok(())
    }

    /// Stops a backend and removes its devices. Returns false if there was no such backend.
    pub fn stop(&self, id: &str) -> bool {
        let Some(running) = lock(&self.running).remove(id) else { return false };
        running.task.abort();
        lock(&self.status).remove(id);
        self.hub.remove_backend(id);
        let _ = self.changes.send(());
        true
    }

    pub fn stop_all(&self) {
        let ids: Vec<String> = lock(&self.running).keys().cloned().collect();
        for id in ids {
            self.stop(&id);
        }
    }

    /// The backends that belong in the settings file (not those started with `start_unsaved`).
    pub fn configs(&self) -> Vec<BackendConfig> {
        lock(&self.running).values().filter(|r| r.saved).map(|r| r.cfg.clone()).collect()
    }

    pub fn statuses(&self) -> Vec<BackendStatus> {
        lock(&self.status).values().cloned().collect()
    }

    /// Per-connection cap on update rounds per second.
    pub fn set_device_fps(&self, fps: u32) {
        self.device_fps.send_replace(fps);
    }

    /// The device a hub device belongs to, if some live device claims that id. Only devices that
    /// can be split have one.
    pub fn controller(&self, id: &str) -> Option<ControllerRef> {
        self.hub.list().iter().find_map(|d| d.controller.as_ref().filter(|c| c.id == id).cloned())
    }

    /// Lights a run of a device's LEDs and turns the rest of that device off, for a few seconds
    /// (`Some`), or hands it back to the effect at once (`None`). The numbers are LEDs of the whole
    /// device, counted from 0, whatever its parts are.
    pub fn locate(&self, controller: &str, spec: Option<LocateSpec>) -> Result<(), LocateError> {
        let (backend, device) = self
            .hub
            .list()
            .iter()
            .find_map(|d| d.controller.as_ref().filter(|c| c.id == controller).map(|c| (d.backend.clone(), c.clone())))
            .ok_or(LocateError::Unknown)?;
        if let Some(spec) = &spec {
            spec.check(device.leds).map_err(LocateError::Invalid)?;
        }
        let running = lock(&self.running);
        let control = running.get(&backend).and_then(|r| r.control.as_ref()).ok_or(LocateError::Unknown)?;
        control.send(Control::Locate { controller: controller.to_string(), spec }).map_err(|_| LocateError::Unknown)
    }

    /// Asks every connected OpenRGB backend to put its devices back the way they were before
    /// OpenLumen took them over, and waits up to `wait` for them to finish. Returns how many devices
    /// were put back. Backends that are not connected have nothing to put back.
    pub async fn restore_all(&self, wait: std::time::Duration) -> usize {
        let mut waiting = Vec::new();
        {
            let running = lock(&self.running);
            let status = lock(&self.status);
            for (id, r) in running.iter() {
                let connected = status.get(id).is_some_and(|s| s.state == State::Connected);
                let Some(control) = r.control.as_ref().filter(|_| connected) else { continue };
                let (done, answer) = oneshot::channel();
                if control.send(Control::Restore(done)).is_ok() {
                    waiting.push(answer);
                }
            }
        }
        let all = async {
            let mut restored = 0;
            for answer in waiting {
                restored += answer.await.unwrap_or(0);
            }
            restored
        };
        tokio::time::timeout(wait, all).await.unwrap_or(0)
    }

    /// Splits a device into parts (an empty list shows it as a whole again). The backends apply
    /// it at once.
    pub fn set_splits(&self, device: &str, parts: Vec<PartConfig>) {
        self.splits.send_modify(|current| {
            let mut all = (**current).clone();
            if parts.is_empty() {
                all.remove(device);
            } else {
                all.insert(device.to_string(), parts);
            }
            *current = Arc::new(all);
        });
    }

    /// Replaces every split at once (applying a saved layout).
    pub fn replace_splits(&self, all: BTreeMap<String, Vec<PartConfig>>) {
        self.splits.send_replace(Arc::new(all));
    }

    /// An unused id for a new backend of this kind: `openrgb`, `openrgb-2`, ...
    pub fn free_id(&self, base: &str) -> String {
        let running = lock(&self.running);
        if !running.contains_key(base) {
            return base.to_string();
        }
        (2..).map(|n| format!("{base}-{n}")).find(|id| !running.contains_key(id)).expect("endless iterator")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_rules() {
        for ok in ["openrgb", "pc-2", "a", "0day", "my_rig"] {
            assert!(valid_id(ok), "{ok}");
        }
        for bad in ["", "-x", "_x", "Upper", "a b", "a/b", "a:b", &"x".repeat(33), "é"] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn validation_rejects_bad_hosts_and_ports() {
        let ok = BackendConfig::Openrgb { id: "a".into(), host: "192.168.1.5".into(), port: 6742 };
        assert!(validate(&ok).is_ok());
        let bad_host = BackendConfig::Openrgb { id: "a".into(), host: "bad host".into(), port: 6742 };
        assert!(matches!(validate(&bad_host), Err(BackendError::Invalid(_))));
        let no_host = BackendConfig::Openrgb { id: "a".into(), host: String::new(), port: 6742 };
        assert!(validate(&no_host).is_err());
        let no_port = BackendConfig::Openrgb { id: "a".into(), host: "h".into(), port: 0 };
        assert!(validate(&no_port).is_err());
        let bad_id = BackendConfig::Sim { id: "Bad Id".into() };
        assert!(matches!(validate(&bad_id), Err(BackendError::BadId(_))));
    }

    #[tokio::test]
    async fn sim_backend_registers_devices_and_stop_removes_them() {
        let hub = Arc::new(Hub::new());
        let (changes, _keep) = broadcast::channel(16);
        let mgr = Manager::new(hub.clone(), changes, 30, BTreeMap::new());
        mgr.start(BackendConfig::Sim { id: "sim".into() }).unwrap();
        assert_eq!(mgr.start(BackendConfig::Sim { id: "sim".into() }), Err(BackendError::Duplicate("sim".into())));
        for _ in 0..100 {
            if hub.list().len() == sim::devices("sim").len() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(hub.list().len(), 5);
        let st = mgr.statuses();
        assert_eq!((st.len(), st[0].state, st[0].devices), (1, State::Connected, 5));
        assert_eq!(mgr.free_id("sim"), "sim-2");
        assert_eq!(mgr.free_id("openrgb"), "openrgb");

        assert!(mgr.stop("sim"));
        assert!(!mgr.stop("sim"));
        assert!(hub.list().is_empty());
        assert!(mgr.statuses().is_empty() && mgr.configs().is_empty());
        // The id can be reused after a stop.
        mgr.start(BackendConfig::Sim { id: "sim".into() }).unwrap();
        mgr.stop_all();
        assert!(mgr.configs().is_empty());
    }
}
