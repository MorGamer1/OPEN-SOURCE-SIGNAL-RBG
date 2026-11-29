//! Backend for an OpenRGB SDK server.
//!
//! One task per server. It keeps the connection alive (reconnecting with backoff),
//! mirrors the server's device list into the [`Hub`], and streams frames:
//!
//! * the engine publishes the newest colours of each device to the hub; devices that
//!   changed wake this task through a shared `Notify`,
//! * the task collects every changed device and sends them in **one write**, then waits
//!   for the server to confirm it processed them (`Client::sync`) before starting the next
//!   round. A slow device therefore slows its own server's round rate instead of queueing
//!   stale frames, and several servers never wait for each other.

use std::sync::Arc;
use std::time::{Duration, Instant};

use lumen_core::Rgb;
use lumen_openrgb::{Client, ConnectOptions, Event};
use tokio::sync::{broadcast, watch, Notify};

use super::layout::{assign_ids, derive_layout};
use super::{State, StatusHandle};
use crate::hub::{DeviceInfo, Hub};

const MIN_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(10);
/// A session that lasted this long was healthy: the next failure retries quickly again.
const HEALTHY_SESSION: Duration = Duration::from_secs(10);

/// What the task remembers about one registered device.
struct Slot {
    info: DeviceInfo,
    /// The device's position in the server's list, used as the device id in packets.
    index: u32,
    rx: watch::Receiver<Arc<Vec<Rgb>>>,
}

pub async fn run(id: String, host: String, port: u16, hub: Arc<Hub>, status: StatusHandle, fps: watch::Receiver<u32>) {
    let mut backoff = MIN_BACKOFF;
    let mut last_reason = String::new();
    loop {
        status.set(State::Connecting, format!("connecting to {host}:{port}"), 0);
        let began = Instant::now();
        let outcome = serve(&id, &host, port, &hub, &status, &fps).await;
        hub.remove_backend(&id);
        let reason = match outcome {
            Ok(()) => "the connection was closed".to_string(),
            Err(e) => e.to_string(),
        };
        if began.elapsed() >= HEALTHY_SESSION {
            backoff = MIN_BACKOFF;
            last_reason.clear();
        }
        // Say it once; an OpenRGB that is simply not running should not fill the log.
        if reason != last_reason {
            tracing::warn!(backend = %id, "OpenRGB at {host}:{port}: {reason}; will keep retrying");
            last_reason = reason.clone();
        } else {
            tracing::debug!(backend = %id, "OpenRGB at {host}:{port}: {reason}; retrying in {backoff:?}");
        }
        status.set(State::Error, format!("{reason}; retrying in {:.0}s", backoff.as_secs_f32().ceil()), 0);
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

async fn serve(id: &str, host: &str, port: u16, hub: &Hub, status: &StatusHandle, fps: &watch::Receiver<u32>) -> lumen_openrgb::Result<()> {
    let client = Client::connect_with((host, port), "OpenLumen", ConnectOptions::default()).await?;
    let mut events = client.subscribe();
    let wake = Arc::new(Notify::new());
    let mut slots: Vec<Slot> = Vec::new();

    sync_devices(&client, id, hub, &wake, &mut slots).await?;
    let connected = |slots: &[Slot]| status.set(State::Connected, format!("OpenRGB protocol {}", client.protocol_version()), slots.len());
    connected(&slots);

    loop {
        tokio::select! {
            _ = wake.notified() => {
                let began = Instant::now();
                flush(&client, &mut slots).await?;
                let period = Duration::from_secs_f64(1.0 / f64::from((*fps.borrow()).clamp(1, 120)));
                if let Some(rest) = period.checked_sub(began.elapsed()) {
                    tokio::time::sleep(rest).await;
                }
            }
            event = events.recv() => match event {
                Ok(Event::DeviceListUpdated) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    sync_devices(&client, id, hub, &wake, &mut slots).await?;
                    connected(&slots);
                }
                Ok(Event::Disconnected) | Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
        }
    }
}

/// Reads the server's device list and brings the hub in line with it. Devices whose
/// description did not change keep their slot (and their pending frame).
async fn sync_devices(client: &Client, backend: &str, hub: &Hub, wake: &Arc<Notify>, slots: &mut Vec<Slot>) -> lumen_openrgb::Result<()> {
    let controllers = client.controllers().await?;
    let ids = assign_ids(backend, &controllers);
    let mut next: Vec<Slot> = Vec::with_capacity(controllers.len());

    for (c, id) in controllers.iter().zip(ids) {
        if c.leds.is_empty() {
            continue; // nothing to light
        }
        let info = DeviceInfo {
            id,
            name: c.name.clone(),
            vendor: c.vendor.clone(),
            kind: c.device_type.name().to_string(),
            backend: backend.to_string(),
            leds: derive_layout(c),
        };
        if let Some(pos) = slots.iter().position(|s| s.index == c.index && s.info == info) {
            next.push(slots.swap_remove(pos));
            continue;
        }
        if c.needs_custom_mode() {
            client.set_custom_mode(c.index).await?;
        }
        let rx = hub.add(info.clone(), wake.clone());
        next.push(Slot { info, index: c.index, rx });
    }

    // Whatever is left in `slots` is gone (or was replaced above under the same id).
    for gone in slots.drain(..) {
        if !next.iter().any(|s| s.info.id == gone.info.id) {
            hub.remove_device(&gone.info.id);
        }
    }
    *slots = next;
    Ok(())
}

/// Sends every device whose frame changed since the last round, in one write, and waits
/// until the server has processed them.
async fn flush(client: &Client, slots: &mut [Slot]) -> lumen_openrgb::Result<()> {
    let mut frames: Vec<(u32, Arc<Vec<Rgb>>)> = Vec::new();
    for slot in slots.iter_mut() {
        // An error means the hub dropped the device (replaced or removed): nothing to send.
        if slot.rx.has_changed().unwrap_or(false) {
            let frame = slot.rx.borrow_and_update().clone();
            if frame.len() == slot.info.leds.len() {
                frames.push((slot.index, frame));
            }
        }
    }
    if frames.is_empty() {
        return Ok(());
    }
    let refs: Vec<(u32, &[Rgb])> = frames.iter().map(|(index, frame)| (*index, frame.as_slice())).collect();
    client.update_leds_batch(&refs).await?;
    client.sync().await
}
