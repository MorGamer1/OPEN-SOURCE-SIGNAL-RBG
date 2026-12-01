//! End-to-end tests for Govee lights: the whole daemon (render thread, Govee backend, HTTP API)
//! against a pretend light that speaks Govee's LAN messages over UDP on this machine.
//! Nothing here touches Govee's real ports or the real network.

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use lumen_daemon::api;
use lumen_daemon::app::{Daemon, StartOptions};
use lumen_daemon::config::{BackendConfig, Config, GoveePorts};
use lumen_daemon::guard::Guard;
use lumen_daemon::persist::Persist;
use serde_json::{json, Value};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;
use tokio::time::sleep;
use tower::ServiceExt;

const LIGHT: &str = "1F:80:C5:32:32:36:72:4E";
const LIGHT_ID: &str = "lan:1f-80-c5-32-32-36-72-4e";

/// A pretend Govee light: answers the scan and `devStatus`, and keeps what it was told.
struct Fake {
    ports: GoveePorts,
    log: Arc<Mutex<Vec<String>>>,
    tasks: Vec<JoinHandle<()>>,
}

fn summary(message: &Value) -> String {
    let msg = &message["msg"];
    let data = &msg["data"];
    match msg["cmd"].as_str().unwrap_or("?") {
        "turn" => format!("turn {}", data["value"]),
        "brightness" => format!("brightness {}", data["value"]),
        "colorwc" => format!("colorwc {},{},{},{}", data["color"]["r"], data["color"]["g"], data["color"]["b"], data["colorTemInKelvin"]),
        other => other.to_string(),
    }
}

impl Fake {
    async fn start(status: Value) -> Fake {
        let scan = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let control = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let free = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let ports = GoveePorts {
            scan: scan.local_addr().unwrap().port(),
            listen: free,
            control: control.local_addr().unwrap().port(),
            scan_to: Some(Ipv4Addr::LOCALHOST),
        };
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let announcement = json!({ "msg": { "cmd": "scan", "data": { "ip": "127.0.0.1", "device": LIGHT, "sku": "H6199" } } });
        let scanner = tokio::spawn(async move {
            let mut buffer = [0u8; 2048];
            while let Ok((n, from)) = scan.recv_from(&mut buffer).await {
                if serde_json::from_slice::<Value>(&buffer[..n]).is_ok_and(|m| m["msg"]["cmd"] == "scan") {
                    let _ = scan.send_to(announcement.to_string().as_bytes(), from).await;
                }
            }
        });
        let log2 = log.clone();
        let controller = tokio::spawn(async move {
            let mut buffer = [0u8; 2048];
            while let Ok((n, from)) = control.recv_from(&mut buffer).await {
                let Ok(message) = serde_json::from_slice::<Value>(&buffer[..n]) else { continue };
                log2.lock().unwrap().push(summary(&message));
                if message["msg"]["cmd"] == "devStatus" {
                    let reply = json!({ "msg": { "cmd": "devStatus", "data": status } });
                    let _ = control.send_to(reply.to_string().as_bytes(), from).await;
                }
            }
        });
        Fake { ports, log, tasks: vec![scanner, controller] }
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    async fn wait_for(&self, what: &str, ready: impl Fn(&[String]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let log = self.log();
            if ready(&log) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}; the light was told {log:?}");
            sleep(Duration::from_millis(10)).await;
        }
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.tasks.iter().for_each(JoinHandle::abort);
    }
}

struct Rig {
    daemon: Daemon,
    router: Router,
}

impl Rig {
    async fn start(backends: Vec<BackendConfig>) -> Rig {
        let cfg = Config { listen: "127.0.0.1:0".into(), fps: 60, device_fps: 60, backends, ..Config::default() };
        let daemon = Daemon::start(Persist::new(None, cfg), StartOptions::default()).await.expect("daemon starts");
        let router = api::router(daemon.app.clone(), Guard::new(&daemon.addr, &[]), None);
        Rig { daemon, router }
    }

    fn state(&self) -> Value {
        serde_json::from_str(&api::state_json(&self.daemon.app)).expect("state is JSON")
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> (StatusCode, String) {
        let mut req = Request::builder().method(method).uri(path).header("host", self.daemon.addr.to_string());
        let body = match body {
            Some(v) => {
                req = req.header("content-type", "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let resp = self.router.clone().oneshot(req.body(body).unwrap()).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn wait_state(&self, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let s = self.state();
            if pred(&s) {
                return s;
            }
            assert!(Instant::now() < deadline, "timed out waiting for: {what}\nbackends: {}", s["backends"]);
            sleep(Duration::from_millis(10)).await;
        }
    }
}

fn lan(ports: &GoveePorts) -> BackendConfig {
    BackendConfig::Govee { id: "lan".into(), addresses: Vec::new(), ports: Some(ports.clone()) }
}

#[tokio::test]
async fn a_govee_light_is_found_follows_the_effect_and_is_put_back_at_shutdown() {
    let fake = Fake::start(json!({ "onOff": 0, "brightness": 40, "color": { "r": 1, "g": 2, "b": 3 }, "colorTemInKelvin": 0 })).await;
    let r = Rig::start(vec![lan(&fake.ports)]).await;

    let state = r.wait_state("the light", |s| s["devices"].as_array().is_some_and(|d| d.iter().any(|d| d["id"] == LIGHT_ID))).await;
    let device = state["devices"].as_array().unwrap().iter().find(|d| d["id"] == LIGHT_ID).unwrap();
    assert_eq!(device["name"], "Govee H6199 724E");
    assert_eq!((device["vendor"].as_str(), device["kind"].as_str()), (Some("Govee"), Some("light")));
    assert_eq!(device["leds"].as_array().unwrap().len(), 1);
    assert!(device["controller"].is_null(), "a light cannot be split");
    let backend = &state["backends"][0];
    assert_eq!(
        (backend["kind"].as_str(), backend["state"].as_str(), backend["devices"].as_u64()),
        (Some("govee"), Some("connected"), Some(1))
    );
    assert!(backend["address"].is_null());

    // The effect's colour is what the light is told.
    let (s, body) = r.call(Method::PUT, "/api/effect", Some(json!({ "id": "solid", "params": { "color": "#102030" } }))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{body}");
    fake.wait_for("the colour", |log| log.contains(&"colorwc 16,32,48,0".to_string())).await;
    let log = fake.log();
    assert_eq!(log[0], "devStatus", "it asks how the light is before changing it: {log:?}");
    assert!(log.contains(&"turn 1".to_string()) && log.contains(&"brightness 100".to_string()), "{log:?}");

    // Switching the light off in the app turns it off (black means off).
    let (s, _) = r.call(Method::PATCH, &format!("/api/devices/{}", LIGHT_ID.replace(':', "%3A")), Some(json!({ "enabled": false }))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    fake.wait_for("off", |log| log.last().is_some_and(|m| m == "turn 0")).await;

    // Stopping puts it back as it was: brightness, colour, then off.
    let before = fake.log().len();
    r.daemon.shutdown().await;
    fake.wait_for("the restore", |log| log.len() >= before + 3).await;
    let log = fake.log();
    assert_eq!(&log[before..before + 3], ["brightness 40", "colorwc 1,2,3,0", "turn 0"], "{log:?}");
}

#[tokio::test]
async fn nothing_is_put_back_when_the_lights_are_to_be_left() {
    let fake = Fake::start(json!({ "onOff": 1, "brightness": 100, "color": { "r": 255, "g": 0, "b": 0 }, "colorTemInKelvin": 0 })).await;
    let cfg = Config { listen: "127.0.0.1:0".into(), backends: vec![lan(&fake.ports)], restore_on_exit: false, ..Config::default() };
    let daemon = Daemon::start(Persist::new(None, cfg), StartOptions::default()).await.unwrap();
    let router = api::router(daemon.app.clone(), Guard::new(&daemon.addr, &[]), None);
    let r = Rig { daemon, router };
    r.wait_state("the light", |s| s["devices"].as_array().is_some_and(|d| !d.is_empty())).await;
    r.call(Method::PUT, "/api/effect", Some(json!({ "id": "solid", "params": { "color": "#0000ff" } }))).await;
    fake.wait_for("the colour", |log| log.contains(&"colorwc 0,0,255,0".to_string())).await;
    let before = fake.log().len();
    r.daemon.shutdown().await;
    sleep(Duration::from_millis(300)).await;
    assert_eq!(fake.log().len(), before, "{:?}", fake.log());
}

#[tokio::test]
async fn a_govee_connection_is_checked_before_it_starts() {
    // None of these may start anything: the real Govee ports are never touched by a test.
    let r = Rig::start(vec![]).await;
    let cases: Vec<(Value, &str)> = vec![
        (json!({ "kind": "govee", "addresses": ["not an address"] }), "not an IPv4 address"),
        (json!({ "kind": "govee", "addresses": ["192.168.1.999"] }), "not an IPv4 address"),
        (json!({ "kind": "govee", "addresses": ["fe80::1"] }), "not an IPv4 address"),
        (json!({ "kind": "govee", "addresses": (1..=33).map(|n| format!("10.0.0.{n}")).collect::<Vec<_>>() }), "at most 32"),
        (json!({ "kind": "govee", "id": "Bad Id" }), "not a valid backend id"),
        (json!({ "kind": "govee", "ports": { "listen": 1 } }), "ports"),
        (json!({ "kind": "govee", "addresess": [] }), "addresess"),
    ];
    for (body, expect) in cases {
        let (status, text) = r.call(Method::POST, "/api/backends", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} -> {text}");
        assert!(text.contains(expect), "{body} -> {text}");
    }
    assert!(r.state()["backends"].as_array().unwrap().is_empty(), "nothing was started");
    assert!(r.daemon.app.persist.get().backends.is_empty());
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_govee_connection_is_saved_without_its_test_settings() {
    let fake = Fake::start(json!({ "onOff": 1, "brightness": 100, "color": { "r": 255, "g": 0, "b": 0 }, "colorTemInKelvin": 0 })).await;
    let r =
        Rig::start(vec![BackendConfig::Govee { id: "lan".into(), addresses: vec!["127.0.0.1".into()], ports: Some(fake.ports.clone()) }])
            .await;
    r.wait_state("the light", |s| s["devices"].as_array().is_some_and(|d| !d.is_empty())).await;
    let saved = serde_json::to_value(r.daemon.app.persist.get().backends).unwrap();
    assert_eq!(saved[0]["kind"], "govee");
    assert_eq!(saved[0]["addresses"], json!(["127.0.0.1"]));
    // A connection with no named lights is written as short as it can be.
    let plain = serde_json::to_value(BackendConfig::Govee { id: "govee".into(), addresses: vec![], ports: None }).unwrap();
    assert_eq!(plain, json!({ "kind": "govee", "id": "govee" }));
    let loaded: BackendConfig = serde_json::from_value(json!({ "kind": "govee", "id": "govee" })).unwrap();
    assert!(matches!(loaded, BackendConfig::Govee { ref addresses, ports: None, .. } if addresses.is_empty()));

    // Removing the connection removes its lights and forgets it.
    let (s, _) = r.call(Method::DELETE, "/api/backends/lan", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    r.wait_state("the light to go", |s| s["devices"].as_array().is_some_and(Vec::is_empty)).await;
    assert!(r.daemon.app.persist.get().backends.is_empty());
    r.daemon.shutdown().await;
}
