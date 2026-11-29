//! Virtual devices: a small desk's worth of fake hardware to try the app without any.

use std::sync::Arc;

use lumen_core::LedPoint;
use tokio::sync::Notify;

use super::layout::{grid, line, ring};
use super::{State, StatusHandle};
use crate::hub::{DeviceInfo, Hub};

fn info(backend: &str, slug: &str, name: &str, kind: &str, leds: Vec<LedPoint>) -> DeviceInfo {
    DeviceInfo {
        id: format!("{backend}:{slug}"),
        name: name.into(),
        vendor: "OpenLumen".into(),
        kind: kind.into(),
        backend: backend.into(),
        leds,
        controller: None,
    }
}

pub fn devices(backend: &str) -> Vec<DeviceInfo> {
    vec![
        info(backend, "virtual-keyboard", "Virtual Keyboard", "keyboard", grid(18, 6)),
        info(backend, "virtual-strip", "Virtual LED Strip", "ledstrip", line(60)),
        info(backend, "virtual-fan-1", "Virtual Fan 1", "cooler", ring(16).0),
        info(backend, "virtual-fan-2", "Virtual Fan 2", "cooler", ring(16).0),
        info(backend, "virtual-mouse", "Virtual Mouse", "mouse", line(2)),
    ]
}

/// Registers the virtual devices and parks. Their colours are visible in the UI preview;
/// there is nothing to send them to.
pub async fn run(id: String, hub: Arc<Hub>, status: StatusHandle) {
    let wake = Arc::new(Notify::new());
    let list = devices(&id);
    let count = list.len();
    for device in list {
        drop(hub.add(device, wake.clone()));
    }
    status.set(State::Connected, "virtual devices", count);
    std::future::pending::<()>().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_prefixed_with_the_backend() {
        let list = devices("sim");
        let mut ids: Vec<_> = list.iter().map(|d| d.id.clone()).collect();
        assert!(ids.iter().all(|i| i.starts_with("sim:")));
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), list.len());
        assert!(list.iter().all(|d| !d.leds.is_empty() && d.backend == "sim"));
    }
}
