//! Backend for an OpenRGB SDK server.
//!
//! One task per server. It keeps the connection alive (reconnecting with backoff),
//! mirrors the server's device list into the [`Hub`], and streams frames:
//!
//! * the engine publishes the newest colours of each device to the hub; devices that
//!   changed wake this task through a shared `Notify`,
//! * a controller can be split into parts (see `config::PartConfig`): each part is its own hub
//!   device, and this task stitches their colours back into one frame for the controller,
//! * the task collects every changed device and sends them in **one write**, then waits
//!   for the server to confirm it processed them (`Client::sync`) before starting the next
//!   round. A slow device therefore slows its own server's round rate instead of queueing
//!   stale frames, and several servers never wait for each other.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumen_core::{LedPoint, Rgb};
use lumen_openrgb::{Client, ConnectOptions, Controller, Event};
use tokio::sync::{broadcast, watch, Notify};

use super::layout::{assign_ids, derive_layout, part_layout, slug};
use super::{Splits, State, StatusHandle};
use crate::config::{validate_parts, PartConfig};
use crate::hub::{ControllerRef, DeviceInfo, Hub, ZoneRef};

const MIN_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(10);
/// A session that lasted this long was healthy: the next failure retries quickly again.
const HEALTHY_SESSION: Duration = Duration::from_secs(10);

/// A hub device to register, and the LEDs of its controller it covers.
#[derive(Clone, PartialEq)]
struct Planned {
    info: DeviceInfo,
    first: usize,
    count: usize,
}

/// A registered hub device: where its colours go in the controller's frame.
struct Part {
    planned: Planned,
    rx: watch::Receiver<Arc<Vec<Rgb>>>,
}

/// What the task remembers about one controller on the server.
struct Slot {
    /// The device's position in the server's list, used as the device id in packets.
    index: u32,
    parts: Vec<Part>,
    /// The colours last assembled for the whole controller: one per LED, black where no part reaches.
    frame: Vec<Rgb>,
}

impl Slot {
    fn matches(&self, index: u32, plan: &[Planned]) -> bool {
        self.index == index && self.parts.len() == plan.len() && self.parts.iter().zip(plan).all(|(part, wanted)| part.planned == *wanted)
    }
}

pub async fn run(
    id: String,
    host: String,
    port: u16,
    hub: Arc<Hub>,
    status: StatusHandle,
    fps: watch::Receiver<u32>,
    mut splits: watch::Receiver<Splits>,
) {
    let mut backoff = MIN_BACKOFF;
    let mut last_reason = String::new();
    loop {
        status.set(State::Connecting, format!("connecting to {host}:{port}"), 0);
        let began = Instant::now();
        let outcome = serve(&id, &host, port, &hub, &status, &fps, &mut splits).await;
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

async fn serve(
    id: &str,
    host: &str,
    port: u16,
    hub: &Hub,
    status: &StatusHandle,
    fps: &watch::Receiver<u32>,
    splits: &mut watch::Receiver<Splits>,
) -> lumen_openrgb::Result<()> {
    let client = Client::connect_with((host, port), "OpenLumen", ConnectOptions::default()).await?;
    let mut events = client.subscribe();
    let wake = Arc::new(Notify::new());
    let mut slots: Vec<Slot> = Vec::new();
    let mut current = splits.borrow_and_update().clone();

    sync_devices(&client, id, hub, &wake, &mut slots, &current).await?;
    let connected = |slots: &[Slot]| {
        let devices = slots.iter().map(|s| s.parts.len()).sum();
        status.set(State::Connected, format!("OpenRGB protocol {}", client.protocol_version()), devices)
    };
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
                    sync_devices(&client, id, hub, &wake, &mut slots, &current).await?;
                    connected(&slots);
                }
                Ok(Event::Disconnected) | Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
            Ok(()) = splits.changed() => {
                current = splits.borrow_and_update().clone();
                sync_devices(&client, id, hub, &wake, &mut slots, &current).await?;
                connected(&slots);
            }
        }
    }
}

/// Decides which hub devices a controller becomes: one per saved part, or the controller as a
/// whole when it has no parts (or its saved parts no longer fit the device).
fn plan(backend: &str, id: &str, c: &Controller, splits: &BTreeMap<String, Vec<PartConfig>>) -> Vec<Planned> {
    let n = c.leds.len();
    let zones = c
        .zones
        .iter()
        .filter(|z| z.leds_count > 0)
        .map(|z| ZoneRef { name: z.name.clone(), first: z.start_idx as usize, count: z.leds_count as usize })
        .collect();
    let controller = ControllerRef { id: id.to_string(), name: c.name.clone(), leds: n, zones };
    let device = |id: String, name: String, leds: Vec<LedPoint>| DeviceInfo {
        id,
        name,
        vendor: c.vendor.clone(),
        kind: c.device_type.name().to_string(),
        backend: backend.to_string(),
        leds,
        controller: Some(controller.clone()),
    };
    if let Some(wanted) = splits.get(id).filter(|parts| !parts.is_empty()) {
        match validate_parts(wanted, n) {
            Ok(parts) => {
                return parts
                    .iter()
                    .map(|p| Planned {
                        info: device(
                            format!("{id}~{}", slug(&p.name)),
                            format!("{} / {}", c.name, p.name),
                            part_layout(p.shape, p.count as usize),
                        ),
                        first: p.first as usize,
                        count: p.count as usize,
                    })
                    .collect();
            }
            Err(e) => tracing::warn!(device = %id, "ignoring its saved parts: {e}"),
        }
    }
    vec![Planned { info: device(id.to_string(), c.name.clone(), derive_layout(c)), first: 0, count: n }]
}

/// Reads the server's device list and brings the hub in line with it. A controller whose
/// plan did not change keeps its slot (and its pending frames).
async fn sync_devices(
    client: &Client,
    backend: &str,
    hub: &Hub,
    wake: &Arc<Notify>,
    slots: &mut Vec<Slot>,
    splits: &BTreeMap<String, Vec<PartConfig>>,
) -> lumen_openrgb::Result<()> {
    let controllers = client.controllers().await?;
    let ids = assign_ids(backend, &controllers);
    let mut next: Vec<Slot> = Vec::with_capacity(controllers.len());

    for (c, id) in controllers.iter().zip(ids) {
        if c.leds.is_empty() {
            continue; // nothing to light
        }
        let planned = plan(backend, &id, c, splits);
        if let Some(pos) = slots.iter().position(|s| s.matches(c.index, &planned)) {
            next.push(slots.swap_remove(pos));
            continue;
        }
        if c.needs_custom_mode() {
            client.set_custom_mode(c.index).await?;
        }
        let parts = planned
            .into_iter()
            .map(|planned| {
                let rx = hub.add(planned.info.clone(), wake.clone());
                Part { planned, rx }
            })
            .collect();
        next.push(Slot { index: c.index, parts, frame: vec![Rgb::default(); c.leds.len()] });
    }

    // Whatever is left in `slots` is gone, or was planned differently above (a split changed).
    let keep: HashSet<&str> = next.iter().flat_map(|s| s.parts.iter().map(|p| p.planned.info.id.as_str())).collect();
    for gone in slots.drain(..) {
        for part in &gone.parts {
            if !keep.contains(part.planned.info.id.as_str()) {
                hub.remove_device(&part.planned.info.id);
            }
        }
    }
    *slots = next;
    Ok(())
}

/// Sends every controller that has a new colour for any of its parts, in one write, and waits
/// until the server has processed them. Each controller gets its whole frame: the newest colours
/// of all its parts, and black where no part reaches.
async fn flush(client: &Client, slots: &mut [Slot]) -> lumen_openrgb::Result<()> {
    let mut frames: Vec<(u32, Vec<Rgb>)> = Vec::new();
    for slot in slots.iter_mut() {
        let mut dirty = false;
        for part in &mut slot.parts {
            // An error means the hub dropped the device (replaced or removed): nothing to send.
            if part.rx.has_changed().unwrap_or(false) {
                let frame = part.rx.borrow_and_update().clone();
                if frame.len() == part.planned.count {
                    slot.frame[part.planned.first..part.planned.first + part.planned.count].copy_from_slice(&frame);
                    dirty = true;
                }
            }
        }
        if dirty {
            frames.push((slot.index, slot.frame.clone()));
        }
    }
    if frames.is_empty() {
        return Ok(());
    }
    let refs: Vec<(u32, &[Rgb])> = frames.iter().map(|(index, frame)| (*index, frame.as_slice())).collect();
    client.update_leds_batch(&refs).await?;
    client.sync().await
}
