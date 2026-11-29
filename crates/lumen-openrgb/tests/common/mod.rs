//! A scriptable fake OpenRGB SDK server for tests.
//!
//! Its serializer mirrors the layout in OpenRGB's `GetDeviceDescriptionData` and
//! friends (see `docs/openrgb-protocol-notes.md`). Because we wrote both sides,
//! `tests/crosscheck.rs` also feeds the same bytes to an independent client library.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lumen_openrgb::proto::encode_packet;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub dev: u32,
    pub id: u32,
    /// Size field from the header.
    pub size: u32,
    pub payload: Vec<u8>,
}

#[derive(Clone)]
pub struct TestMode {
    pub name: &'static str,
    pub value: i32,
    pub flags: u32,
    pub color_mode: u32,
    pub colors: Vec<u32>,
}

#[derive(Clone)]
pub struct TestZone {
    pub name: &'static str,
    pub zone_type: u32,
    pub leds_count: u32,
    /// (height, width, cells)
    pub matrix: Option<(u32, u32, Vec<u32>)>,
    /// (name, type, start_idx, leds_count)
    pub segments: Vec<(&'static str, u32, u32, u32)>,
    pub flags: u32,
}

#[derive(Clone)]
pub struct TestController {
    pub device_type: u32,
    pub name: &'static str,
    pub vendor: &'static str,
    pub modes: Vec<TestMode>,
    pub active_mode: i32,
    pub zones: Vec<TestZone>,
    pub leds: Vec<String>,
    pub colors: Vec<u32>,
    pub display_names: Vec<&'static str>,
    pub flags: u32,
}

fn put_str(b: &mut Vec<u8>, s: &str) {
    b.extend_from_slice(&((s.len() + 1) as u16).to_le_bytes());
    b.extend_from_slice(s.as_bytes());
    b.push(0);
}
fn w16(b: &mut Vec<u8>, v: u16) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn w32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}

impl TestController {
    /// 10 LEDs: a 2x3 matrix zone with one hole (5 LEDs), a single-LED zone and a 4-LED
    /// linear zone with two segments. Active mode is "Static", so it needs custom mode.
    pub fn keyboard() -> Self {
        let leds: Vec<String> = ["K0", "K1", "K2", "K3", "K4", "Logo", "E0", "E1", "E2", "E3"].iter().map(|s| s.to_string()).collect();
        Self {
            device_type: 5,
            name: "Test Keyboard",
            vendor: "ACME",
            modes: vec![
                // flags: HAS_SPEED | HAS_BRIGHTNESS | HAS_PER_LED_COLOR
                TestMode { name: "Direct", value: 0, flags: 1 | (1 << 4) | (1 << 5), color_mode: 1, colors: vec![] },
                TestMode { name: "Static", value: 1, flags: 1 << 6, color_mode: 2, colors: vec![0x00ff0000] },
            ],
            active_mode: 1,
            zones: vec![
                TestZone {
                    name: "Keys",
                    zone_type: 2,
                    leds_count: 5,
                    matrix: Some((2, 3, vec![0, 1, 2, 3, u32::MAX, 4])),
                    segments: vec![],
                    flags: 0,
                },
                TestZone { name: "Logo", zone_type: 0, leds_count: 1, matrix: None, segments: vec![], flags: 0 },
                TestZone {
                    name: "Edge",
                    zone_type: 1,
                    leds_count: 4,
                    matrix: None,
                    segments: vec![("Left", 1, 0, 2), ("Right", 1, 2, 2)],
                    flags: 0x2,
                },
            ],
            colors: (0..leds.len() as u32).map(|i| 0x00030201 * (i + 1)).collect(),
            leds,
            display_names: vec!["Key 0", "Key 1"],
            flags: 0x1234,
        }
    }

    pub fn strip() -> Self {
        Self {
            device_type: 4,
            name: "Test Strip",
            vendor: "ACME",
            modes: vec![TestMode { name: "Direct", value: 0, flags: 1 << 5, color_mode: 1, colors: vec![] }],
            active_mode: 0,
            zones: vec![TestZone { name: "Strip", zone_type: 1, leds_count: 3, matrix: None, segments: vec![], flags: 0 }],
            leds: vec!["S0".into(), "S1".into(), "S2".into()],
            colors: vec![0, 0, 0],
            display_names: vec![],
            flags: 0,
        }
    }

    pub fn serialize(&self, v: u32) -> Vec<u8> {
        let mut b = Vec::new();
        w32(&mut b, 0); // total size, patched below
        w32(&mut b, self.device_type);
        put_str(&mut b, self.name);
        if v >= 1 {
            put_str(&mut b, self.vendor);
        }
        put_str(&mut b, "description");
        put_str(&mut b, "1.0");
        put_str(&mut b, "SERIAL");
        put_str(&mut b, "HID: /dev/test");

        w16(&mut b, self.modes.len() as u16);
        b.extend_from_slice(&self.active_mode.to_le_bytes());
        for m in &self.modes {
            put_str(&mut b, m.name);
            b.extend_from_slice(&m.value.to_le_bytes());
            w32(&mut b, m.flags);
            w32(&mut b, 1); // speed_min
            w32(&mut b, 10); // speed_max
            if v >= 3 {
                w32(&mut b, 0); // brightness_min
                w32(&mut b, 100); // brightness_max
            }
            w32(&mut b, 0); // colors_min
            w32(&mut b, 1); // colors_max
            w32(&mut b, 5); // speed
            if v >= 3 {
                w32(&mut b, 50); // brightness
            }
            w32(&mut b, 0); // direction
            w32(&mut b, m.color_mode);
            w16(&mut b, m.colors.len() as u16);
            for &c in &m.colors {
                w32(&mut b, c);
            }
        }

        w16(&mut b, self.zones.len() as u16);
        for z in &self.zones {
            put_str(&mut b, z.name);
            w32(&mut b, z.zone_type);
            w32(&mut b, z.leds_count); // leds_min
            w32(&mut b, z.leds_count); // leds_max
            w32(&mut b, z.leds_count);
            match &z.matrix {
                Some((h, w, cells)) => {
                    w16(&mut b, (8 + 4 * cells.len()) as u16);
                    w32(&mut b, *h);
                    w32(&mut b, *w);
                    for &c in cells {
                        w32(&mut b, c);
                    }
                }
                None => w16(&mut b, 0),
            }
            if v >= 4 {
                w16(&mut b, z.segments.len() as u16);
                for (name, ty, start, count) in &z.segments {
                    put_str(&mut b, name);
                    w32(&mut b, *ty);
                    w32(&mut b, *start);
                    w32(&mut b, *count);
                }
            }
            if v >= 5 {
                w32(&mut b, z.flags);
            }
        }

        w16(&mut b, self.leds.len() as u16);
        for (i, name) in self.leds.iter().enumerate() {
            put_str(&mut b, name);
            w32(&mut b, i as u32); // led value
        }
        w16(&mut b, self.colors.len() as u16);
        for &c in &self.colors {
            w32(&mut b, c);
        }
        if v >= 5 {
            w16(&mut b, self.display_names.len() as u16);
            for n in &self.display_names {
                put_str(&mut b, n);
            }
            w32(&mut b, self.flags);
        }
        let len = b.len() as u32;
        b[0..4].copy_from_slice(&len.to_le_bytes());
        b
    }
}

pub struct MockConfig {
    /// The server's own maximum protocol version, sent in the version reply.
    pub server_protocol: u32,
    /// `false` imitates a server that predates versioning and ignores the request.
    pub answer_version: bool,
    /// Ignore controller count/data requests (to exercise client timeouts).
    pub ignore_requests: bool,
    pub controllers: Vec<TestController>,
}

impl MockConfig {
    pub fn new(server_protocol: u32, controllers: Vec<TestController>) -> Self {
        Self { server_protocol, answer_version: true, ignore_requests: false, controllers }
    }
}

/// What the running server answers from; `MockServer::set_controllers` swaps the list
/// to imitate a device being plugged in or removed.
struct Live {
    server_protocol: u32,
    answer_version: bool,
    ignore_requests: bool,
    controllers: Mutex<Vec<TestController>>,
}

type Outgoing = mpsc::UnboundedSender<Option<Vec<u8>>>;

pub struct MockServer {
    pub addr: SocketAddr,
    packets: mpsc::UnboundedReceiver<Packet>,
    conns: Arc<Mutex<Vec<Outgoing>>>,
    live: Arc<Live>,
}

async fn writer(mut wr: OwnedWriteHalf, mut rx: mpsc::UnboundedReceiver<Option<Vec<u8>>>) {
    // `None` means "hang up now"; dropping the write half sends FIN to the client.
    while let Some(Some(buf)) = rx.recv().await {
        if wr.write_all(&buf).await.is_err() {
            break;
        }
    }
}

async fn reader(mut rd: OwnedReadHalf, out: Outgoing, cfg: Arc<Live>, seen: mpsc::UnboundedSender<Packet>) {
    loop {
        let mut h = [0u8; 16];
        if rd.read_exact(&mut h).await.is_err() || &h[0..4] != b"ORGB" {
            break;
        }
        let word = |i: usize| u32::from_le_bytes(h[i..i + 4].try_into().unwrap());
        let (dev, id, size) = (word(4), word(8), word(12));
        let mut payload = vec![0u8; size as usize];
        if rd.read_exact(&mut payload).await.is_err() {
            break;
        }
        let _ = seen.send(Packet { dev, id, size, payload: payload.clone() });
        let reply = |dev: u32, id: u32, body: &[u8]| {
            let _ = out.send(Some(encode_packet(dev, id, body)));
        };
        match id {
            40 if cfg.answer_version => reply(0, 40, &cfg.server_protocol.to_le_bytes()),
            0 if !cfg.ignore_requests => {
                let n = cfg.controllers.lock().unwrap().len() as u32;
                reply(0, 0, &n.to_le_bytes())
            }
            1 if !cfg.ignore_requests => {
                // Like the real server (protocol < 6): the version comes from the request payload.
                let version = if size == 4 { u32::from_le_bytes(payload[..4].try_into().unwrap()) } else { 0 };
                let bytes = cfg.controllers.lock().unwrap().get(dev as usize).map(|c| c.serialize(version));
                if let Some(bytes) = bytes {
                    reply(dev, 1, &bytes);
                }
            }
            _ => {}
        }
    }
}

impl MockServer {
    pub async fn start(cfg: MockConfig) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().unwrap();
        let (seen_tx, seen_rx) = mpsc::unbounded_channel();
        let conns: Arc<Mutex<Vec<Outgoing>>> = Arc::new(Mutex::new(Vec::new()));
        let cfg = Arc::new(Live {
            server_protocol: cfg.server_protocol,
            answer_version: cfg.answer_version,
            ignore_requests: cfg.ignore_requests,
            controllers: Mutex::new(cfg.controllers),
        });
        let live = cfg.clone();
        let conns_for_task = conns.clone();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let (rd, wr) = sock.into_split();
                let (otx, orx) = mpsc::unbounded_channel();
                conns_for_task.lock().unwrap().push(otx.clone());
                tokio::spawn(writer(wr, orx));
                tokio::spawn(reader(rd, otx, cfg.clone(), seen_tx.clone()));
            }
        });
        Self { addr, packets: seen_rx, conns, live }
    }

    /// Waits for the next received packet with this id (earlier packets are skipped).
    pub async fn next_packet(&mut self, id: u32) -> Packet {
        let fut = async {
            loop {
                let p = self.packets.recv().await.expect("server task ended");
                if p.id == id {
                    return p;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(3), fut).await.unwrap_or_else(|_| panic!("no packet with id {id}"))
    }

    /// Replaces the device list (the next count/data request sees the new one).
    /// Follow with `notify_device_list_updated` to tell connected clients.
    pub fn set_controllers(&self, controllers: Vec<TestController>) {
        *self.live.controllers.lock().unwrap() = controllers;
    }

    /// Like `next_packet`, but gives up quietly: `None` if nothing arrived in `wait`.
    pub async fn try_next_packet(&mut self, id: u32, wait: Duration) -> Option<Packet> {
        let fut = async {
            loop {
                let p = self.packets.recv().await?;
                if p.id == id {
                    return Some(p);
                }
            }
        };
        tokio::time::timeout(wait, fut).await.ok().flatten()
    }

    /// Drops every packet received so far.
    pub fn drain_packets(&mut self) {
        while self.packets.try_recv().is_ok() {}
    }

    pub fn send_raw(&self, bytes: Vec<u8>) {
        for c in self.conns.lock().unwrap().iter() {
            let _ = c.send(Some(bytes.clone()));
        }
    }

    pub fn notify_device_list_updated(&self) {
        self.send_raw(encode_packet(0, 100, &[]));
    }

    pub fn disconnect_all(&self) {
        for c in self.conns.lock().unwrap().iter() {
            let _ = c.send(None);
        }
    }
}
