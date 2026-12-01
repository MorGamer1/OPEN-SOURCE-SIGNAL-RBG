//! Backend for Govee lights on the local network ("LAN API"). The facts it relies on, and where they
//! come from, are in `docs/govee-notes.md`.
//!
//! One task serves every Govee light on the network:
//!
//! * it listens on a UDP port (4002) and sends from it, so replies find their way back whichever
//!   port the light answers to,
//! * it sends Govee's scan to the multicast group now, shortly after, and then every 30 seconds.
//!   Each light that answers becomes a device with one LED. A light that has not answered for a
//!   while leaves the device list again. Lights whose address is known can also be named in the
//!   connection (`addresses`) and are then asked for their state directly, which works where
//!   multicast does not,
//! * the engine publishes the newest colour of each device to the hub. This task sends a changed
//!   colour at most ten times a second per light (Govee gives no figure; this is a polite guess),
//!   and the same colour again every five seconds, because UDP can lose a message and a light gives
//!   no confirmation,
//! * before the first change it asks the light for its state, and at shutdown
//!   (`Control::Restore`) it puts that state back. After that it sends nothing.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumen_core::{LedPoint, Rgb};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch, Notify};

use super::layout::slug;
use super::{Control, State, StatusHandle};
use crate::config::GoveePorts;
use crate::hub::{DeviceInfo, Hub};

/// The multicast group lights join to hear the scan.
pub const SCAN_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
/// At most this many lights are kept, whatever answers the scan.
const MAX_LIGHTS: usize = 64;

/// The messages of Govee's LAN API.
pub mod proto {
    use std::net::Ipv4Addr;

    use lumen_core::Rgb;
    use serde_json::{json, Value};

    fn message(cmd: &str, data: Value) -> Vec<u8> {
        json!({ "msg": { "cmd": cmd, "data": data } }).to_string().into_bytes()
    }

    /// Asks every light on the network to announce itself.
    pub fn scan_request() -> Vec<u8> {
        message("scan", json!({ "account_topic": "reserve" }))
    }

    pub fn turn(on: bool) -> Vec<u8> {
        message("turn", json!({ "value": u8::from(on) }))
    }

    /// A whole number from 1 to 100.
    pub fn brightness(percent: u8) -> Vec<u8> {
        message("brightness", json!({ "value": percent.clamp(1, 100) }))
    }

    pub fn status_request() -> Vec<u8> {
        message("devStatus", json!({}))
    }

    /// A colour: the light uses `r`, `g`, `b` because the temperature is 0.
    pub fn color(c: Rgb) -> Vec<u8> {
        colorwc(c, 0)
    }

    /// A colour or a colour temperature. A temperature other than 0 (2000 to 9000 kelvin) wins over
    /// the colour.
    pub fn colorwc(c: Rgb, kelvin: u32) -> Vec<u8> {
        let kelvin = if kelvin == 0 { 0 } else { kelvin.clamp(2000, 9000) };
        message("colorwc", json!({ "color": { "r": c.r, "g": c.g, "b": c.b }, "colorTemInKelvin": kelvin }))
    }

    /// What a light says about itself when it answers the scan.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Found {
        pub ip: Ipv4Addr,
        /// The light's unique identity (a colon-separated hexadecimal string).
        pub device: String,
        /// Its model, such as `H6199`; may be empty.
        pub sku: String,
    }

    /// What a light says about its state when it answers `devStatus`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Status {
        pub on: bool,
        /// 1 to 100.
        pub brightness: u8,
        pub color: Rgb,
        /// 0, or a colour temperature of 2000 to 9000 kelvin that the light is showing instead of `color`.
        pub kelvin: u32,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Message {
        Found(Found),
        Status(Status),
    }

    /// Only plain letters, digits and `:`, `-`, `_`, at most `max` of them.
    fn tidy(text: &str, max: usize) -> String {
        text.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_')).take(max).collect()
    }

    fn whole(v: &Value, low: i64, high: i64) -> Option<i64> {
        v.as_i64().filter(|n| (low..=high).contains(n))
    }

    /// Reads one datagram. Anything that is not a scan answer or a status answer in the shape
    /// Govee documents gives `None`: messages from other programs and garbage are ignored.
    pub fn parse(bytes: &[u8]) -> Option<Message> {
        if bytes.len() > 2048 {
            return None;
        }
        let value: Value = serde_json::from_slice(bytes).ok()?;
        let msg = value.get("msg")?;
        let data = msg.get("data")?;
        match msg.get("cmd")?.as_str()? {
            "scan" => {
                let ip = data.get("ip")?.as_str()?.parse().ok()?;
                let device = tidy(data.get("device")?.as_str()?, 40);
                if device.is_empty() {
                    return None;
                }
                let sku = tidy(data.get("sku").and_then(Value::as_str).unwrap_or(""), 16);
                Some(Message::Found(Found { ip, device, sku }))
            }
            "devStatus" => {
                let on = whole(data.get("onOff")?, 0, 1)? == 1;
                let brightness = whole(data.get("brightness")?, 0, 100)?.clamp(1, 100) as u8;
                let color = data.get("color")?;
                let channel = |name: &str| whole(color.get(name)?, 0, 255).map(|n| n as u8);
                let color = Rgb::new(channel("r")?, channel("g")?, channel("b")?);
                let kelvin = data.get("colorTemInKelvin").and_then(|v| whole(v, 0, 20000)).unwrap_or(0) as u32;
                Some(Message::Status(Status { on, brightness, color, kelvin }))
            }
            _ => None,
        }
    }
}

use proto::Status;

/// How long things take. The values of [`Timing::default`] are the real ones; tests shorten them.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// Time between scans.
    pub scan_every: Duration,
    /// The second scan comes this long after the first.
    pub warmup: Duration,
    /// A light that has not answered for this long is dropped from the device list.
    pub forget_after: Duration,
    /// The least time between two colour messages to one light.
    pub min_interval: Duration,
    /// The same colour is sent again after this long.
    pub refresh_every: Duration,
    /// Time before listening is tried again after the port was taken.
    pub bind_retry: Duration,
    /// Time between the messages of the shutdown restore.
    pub restore_gap: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            scan_every: Duration::from_secs(30),
            warmup: Duration::from_secs(2),
            forget_after: Duration::from_secs(75),
            min_interval: Duration::from_millis(100),
            refresh_every: Duration::from_secs(5),
            bind_retry: Duration::from_secs(10),
            restore_gap: Duration::from_millis(40),
        }
    }
}

/// What the rest of the program tells this task while it runs.
pub struct Inputs {
    /// Cap on updates per second to one light (the engine's `device_fps`; never faster than `Timing::min_interval`).
    pub fps: watch::Receiver<u32>,
    /// Requests to put lights back. Locating LEDs does not apply to a light with one LED.
    pub commands: mpsc::UnboundedReceiver<Control>,
}

/// What is remembered about a light for as long as the connection lives, even while it is away.
#[derive(Default)]
struct Memory {
    /// The light's state before OpenLumen first changed it.
    original: Option<Status>,
    /// OpenLumen has sent it a change, so there is something to put back.
    touched: bool,
}

struct Light {
    id: String,
    ip: Ipv4Addr,
    rx: watch::Receiver<Arc<Vec<Rgb>>>,
    /// Named in the connection, so never dropped for being quiet.
    manual: bool,
    last_seen: Instant,
    /// A new colour has arrived and not been sent yet.
    dirty: bool,
    last_send: Option<Instant>,
    /// What the light was last told: on or off.
    on: Option<bool>,
    /// The colour it was last told.
    sent: Option<Rgb>,
    /// Its brightness has been set to 100 (so that the colour is the whole story).
    brightness_set: bool,
}

impl Light {
    /// The messages that bring the light to `colour`. `force` repeats the colour even if it is
    /// already the one it was told.
    fn commands(&mut self, colour: Rgb, force: bool) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        if colour == Rgb::BLACK {
            if force || self.on != Some(false) {
                out.push(proto::turn(false));
            }
            self.on = Some(false);
            self.sent = None;
        } else {
            let was_off = self.on != Some(true);
            if was_off {
                out.push(proto::turn(true));
            }
            if !self.brightness_set {
                out.push(proto::brightness(100));
                self.brightness_set = true;
            }
            if was_off || force || self.sent != Some(colour) {
                out.push(proto::color(colour));
            }
            self.on = Some(true);
            self.sent = Some(colour);
        }
        out
    }
}

/// Listens for Govee lights and keeps them in step with the engine. Runs until the task is stopped.
pub async fn run(id: String, addresses: Vec<Ipv4Addr>, ports: GoveePorts, hub: Arc<Hub>, status: StatusHandle, inputs: Inputs) {
    run_with(id, addresses, ports, Timing::default(), hub, status, inputs).await;
}

pub async fn run_with(
    id: String,
    addresses: Vec<Ipv4Addr>,
    ports: GoveePorts,
    timing: Timing,
    hub: Arc<Hub>,
    status: StatusHandle,
    mut inputs: Inputs,
) {
    let mut memory: BTreeMap<String, Memory> = BTreeMap::new();
    let mut last_reason = String::new();
    loop {
        status.set(State::Connecting, format!("starting to listen on UDP port {}", ports.listen), 0);
        let reason = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, ports.listen)).await {
            Ok(socket) => {
                let mut govee = Govee::new(&id, &addresses, &ports, timing, &hub, &status, socket, &mut memory);
                let outcome = govee.serve(&mut inputs).await;
                drop(govee);
                hub.remove_backend(&id);
                match outcome {
                    Ok(()) => return,
                    Err(e) => format!("listening for Govee lights failed: {e}"),
                }
            }
            Err(e) => format!(
                "cannot listen on UDP port {}: {e}. Another program (the Govee Desktop app, Home Assistant) may be using it",
                ports.listen
            ),
        };
        if reason != last_reason {
            tracing::warn!(backend = %id, "{reason}; will keep retrying");
            last_reason = reason.clone();
        }
        status.set(State::Error, format!("{reason}; retrying in {:.0}s", timing.bind_retry.as_secs_f32().ceil()), 0);
        tokio::time::sleep(timing.bind_retry).await;
    }
}

struct Govee<'a> {
    id: &'a str,
    manual: &'a [Ipv4Addr],
    ports: &'a GoveePorts,
    timing: Timing,
    hub: &'a Hub,
    status: &'a StatusHandle,
    socket: UdpSocket,
    wake: Arc<Notify>,
    lights: BTreeMap<String, Light>,
    memory: &'a mut BTreeMap<String, Memory>,
    scans_sent: u32,
    next_scan: Instant,
    /// After the lights were put back, nothing more is sent.
    frozen: bool,
}

impl<'a> Govee<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        id: &'a str,
        manual: &'a [Ipv4Addr],
        ports: &'a GoveePorts,
        timing: Timing,
        hub: &'a Hub,
        status: &'a StatusHandle,
        socket: UdpSocket,
        memory: &'a mut BTreeMap<String, Memory>,
    ) -> Self {
        Self {
            id,
            manual,
            ports,
            timing,
            hub,
            status,
            socket,
            wake: Arc::new(Notify::new()),
            lights: BTreeMap::new(),
            memory,
            scans_sent: 0,
            next_scan: Instant::now(),
            frozen: false,
        }
    }

    async fn serve(&mut self, inputs: &mut Inputs) -> std::io::Result<()> {
        // The lights are told to answer a client that has joined their group. Sending does not need
        // it, so a failure here only costs a line in the debug log.
        if let Err(e) = self.socket.join_multicast_v4(SCAN_GROUP, Ipv4Addr::UNSPECIFIED) {
            tracing::debug!(backend = %self.id, "could not join the Govee multicast group: {e}");
        }
        let _ = self.socket.set_multicast_loop_v4(false);
        self.refresh_status();
        let mut buffer = [0u8; 2560];
        loop {
            let deadline = self.deadline();
            tokio::select! {
                received = self.socket.recv_from(&mut buffer) => match received {
                    Ok((len, from)) => self.on_datagram(&buffer[..len], from),
                    // Windows reports an earlier unanswered send (an ICMP "port unreachable") as an error
                    // of the next receive. It says nothing about listening.
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
                    Err(e) => return Err(e),
                },
                _ = self.wake.notified() => self.mark_dirty(),
                Some(command) = inputs.commands.recv() => match command {
                    Control::Restore(done) => {
                        let restored = self.restore().await;
                        let _ = done.send(restored);
                    }
                    Control::Locate { .. } => {}
                },
                Ok(()) = inputs.fps.changed() => {}
                _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {}
            }
            let now = Instant::now();
            if !self.frozen && now >= self.next_scan {
                self.scan();
            }
            self.forget_quiet_lights(now);
            let period = Duration::from_secs_f64(1.0 / f64::from((*inputs.fps.borrow()).clamp(1, 120)));
            self.flush(now, period.max(self.timing.min_interval));
        }
    }

    /// The earliest time something needs doing even if nothing arrives.
    fn deadline(&self) -> Instant {
        let mut next = if self.frozen { Instant::now() + Duration::from_secs(3600) } else { self.next_scan };
        if self.frozen {
            return next;
        }
        for light in self.lights.values() {
            if let Some(sent) = light.last_send {
                let at = if light.dirty { sent + self.timing.min_interval } else { sent + self.timing.refresh_every };
                next = next.min(at);
            }
            if !light.manual {
                next = next.min(light.last_seen + self.timing.forget_after);
            }
        }
        next
    }

    fn send(&self, ip: Ipv4Addr, bytes: &[u8]) {
        let to = SocketAddr::from((ip, self.ports.control));
        if let Err(e) = self.socket.try_send_to(bytes, to) {
            tracing::debug!(backend = %self.id, "sending to {to}: {e}");
        }
    }

    /// Sends the scan to the multicast group and asks the lights named in the connection for their state.
    fn scan(&mut self) {
        let to = SocketAddr::from((self.ports.scan_to.unwrap_or(SCAN_GROUP), self.ports.scan));
        if let Err(e) = self.socket.try_send_to(&proto::scan_request(), to) {
            tracing::debug!(backend = %self.id, "sending the scan to {to}: {e}");
        }
        for ip in self.manual {
            self.send(*ip, &proto::status_request());
        }
        self.scans_sent += 1;
        let wait = if self.scans_sent == 1 { self.timing.warmup } else { self.timing.scan_every };
        self.next_scan = Instant::now() + wait;
    }

    fn on_datagram(&mut self, bytes: &[u8], from: SocketAddr) {
        let SocketAddr::V4(from) = from else { return };
        let now = Instant::now();
        match proto::parse(bytes) {
            Some(proto::Message::Found(found)) => {
                // Believe a light only about itself: this program sends colour commands to the address.
                if found.ip != *from.ip() {
                    tracing::debug!(backend = %self.id, "ignoring a scan answer from {from} that names {}", found.ip);
                    return;
                }
                self.found(found, now);
            }
            Some(proto::Message::Status(status)) => {
                let ip = *from.ip();
                let known = self.lights.values_mut().find(|l| l.ip == ip);
                match known {
                    Some(light) => {
                        light.last_seen = now;
                        let memory = self.memory.entry(light.id.clone()).or_default();
                        if memory.original.is_none() && !memory.touched {
                            memory.original = Some(status);
                        }
                    }
                    None if self.manual.contains(&ip) => {
                        let id = slug(&format!("ip {ip}"));
                        self.add_light(id.clone(), ip, format!("Govee {ip}"), true, now);
                        let memory = self.memory.entry(id).or_default();
                        if memory.original.is_none() && !memory.touched {
                            memory.original = Some(status);
                        }
                    }
                    None => {}
                }
            }
            None => {}
        }
    }

    fn found(&mut self, found: proto::Found, now: Instant) {
        let id = slug(&found.device);
        if let Some(light) = self.lights.get_mut(&id) {
            light.last_seen = now;
            light.manual = false;
            light.ip = found.ip;
            return;
        }
        // A light that was only known by its address is now known by its identity.
        let same_address: Vec<String> = self.lights.values().filter(|l| l.ip == found.ip).map(|l| l.id.clone()).collect();
        for old in same_address {
            self.lights.remove(&old);
            self.hub.remove_device(&format!("{}:{old}", self.id));
            if let Some(carried) = self.memory.remove(&old) {
                self.memory.entry(id.clone()).or_insert(carried);
            }
        }
        let tail: String = id.chars().filter(char::is_ascii_alphanumeric).rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
        let name = match (found.sku.is_empty(), tail.is_empty()) {
            (false, false) => format!("Govee {} {}", found.sku, tail.to_uppercase()),
            (false, true) => format!("Govee {}", found.sku),
            (true, false) => format!("Govee light {}", tail.to_uppercase()),
            (true, true) => "Govee light".to_string(),
        };
        self.add_light(id, found.ip, name, false, now);
    }

    fn add_light(&mut self, id: String, ip: Ipv4Addr, name: String, manual: bool, now: Instant) {
        if self.lights.len() >= MAX_LIGHTS || id.is_empty() {
            return;
        }
        let info = DeviceInfo {
            id: format!("{}:{id}", self.id),
            name,
            vendor: "Govee".into(),
            kind: "light".into(),
            backend: self.id.to_string(),
            leds: vec![LedPoint { x: 0.0, y: 0.0 }],
            controller: None,
        };
        let rx = self.hub.add(info, self.wake.clone());
        // Ask for its state before anything is changed: this is what gets put back at shutdown.
        // A light that was here before keeps the state it was first found in.
        let remembered = self.memory.get(&id).is_some_and(|m| m.original.is_some() || m.touched);
        self.lights.insert(
            id.clone(),
            Light { id, ip, rx, manual, last_seen: now, dirty: false, last_send: None, on: None, sent: None, brightness_set: false },
        );
        if !self.frozen && !remembered {
            self.send(ip, &proto::status_request());
        }
        self.refresh_status();
    }

    fn forget_quiet_lights(&mut self, now: Instant) {
        let gone: Vec<String> = self
            .lights
            .values()
            .filter(|l| !l.manual && now.duration_since(l.last_seen) >= self.timing.forget_after)
            .map(|l| l.id.clone())
            .collect();
        if gone.is_empty() {
            return;
        }
        for id in gone {
            self.lights.remove(&id);
            self.hub.remove_device(&format!("{}:{id}", self.id));
        }
        self.refresh_status();
    }

    fn mark_dirty(&mut self) {
        for light in self.lights.values_mut() {
            if light.rx.has_changed().unwrap_or(false) {
                light.dirty = true;
            }
        }
    }

    /// Sends what is due: a changed colour (not faster than `min`), or the colour again after a while.
    fn flush(&mut self, now: Instant, min: Duration) {
        if self.frozen {
            return;
        }
        let mut sends: Vec<(Ipv4Addr, Vec<Vec<u8>>, String)> = Vec::new();
        for light in self.lights.values_mut() {
            let since = light.last_send.map(|t| now.duration_since(t));
            let changed = light.dirty && since.map_or(true, |d| d >= min);
            let refresh = since.is_some_and(|d| d >= self.timing.refresh_every);
            if !(changed || refresh) {
                continue;
            }
            let colour = light.rx.borrow_and_update().first().copied();
            light.dirty = false;
            let Some(colour) = colour else { continue };
            let messages = light.commands(colour, refresh && !changed);
            if !messages.is_empty() {
                light.last_send = Some(now);
                sends.push((light.ip, messages, light.id.clone()));
            }
        }
        for (ip, messages, id) in sends {
            self.memory.entry(id).or_default().touched = true;
            for bytes in messages {
                self.send(ip, &bytes);
            }
        }
    }

    /// Puts every light that was changed back as it was, if it said how it was. Nothing is sent after this.
    async fn restore(&mut self) -> usize {
        self.frozen = true;
        let plan: Vec<(Ipv4Addr, Status)> = self
            .lights
            .values()
            .filter_map(|l| self.memory.get(&l.id).filter(|m| m.touched).and_then(|m| m.original).map(|original| (l.ip, original)))
            .collect();
        // Brightness first, then the colour, then on or off, so a light that was off ends up off.
        for round in 0..3 {
            for (ip, original) in &plan {
                let bytes = match round {
                    0 => proto::brightness(original.brightness),
                    1 => proto::colorwc(original.color, original.kelvin),
                    _ => proto::turn(original.on),
                };
                self.send(*ip, &bytes);
            }
            if round < 2 && !plan.is_empty() {
                tokio::time::sleep(self.timing.restore_gap).await;
            }
        }
        plan.len()
    }

    fn refresh_status(&self) {
        let n = self.lights.len();
        let message = match n {
            0 if self.manual.is_empty() => {
                "no Govee lights found yet. In the Govee Home app, turn on the LAN switch in the light's Device Settings".to_string()
            }
            0 => "none of the named lights has answered yet".to_string(),
            1 => "1 Govee light".to_string(),
            n => format!("{n} Govee lights"),
        };
        self.status.set(State::Connected, message, n);
    }
}

#[cfg(test)]
mod tests;
