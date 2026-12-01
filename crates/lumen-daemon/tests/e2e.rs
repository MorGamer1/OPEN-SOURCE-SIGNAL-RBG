//! End-to-end tests: the whole daemon (render thread, backends, HTTP API, WebSocket)
//! against a scripted fake OpenRGB server. No hardware involved.

#[path = "../../lumen-openrgb/tests/common/mod.rs"]
mod mock;

use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use futures_util::StreamExt;
use lumen_daemon::app::{Daemon, StartOptions};
use lumen_daemon::config::{BackendConfig, Config};
use lumen_daemon::guard::Guard;
use lumen_daemon::persist::Persist;
use lumen_daemon::{api, preview};
use mock::{MockConfig, MockServer, Packet, TestController};
use serde_json::{json, Value};
use tokio::time::sleep;
use tower::ServiceExt;

const UPDATELEDS: u32 = 1050;
const SETCUSTOMMODE: u32 = 1100;

struct Rig {
    daemon: Daemon,
    mock: MockServer,
    router: Router,
}

async fn rig_with(controllers: Vec<TestController>, tweak: impl FnOnce(&mut Config)) -> Rig {
    let mock = MockServer::start(MockConfig::new(5, controllers)).await;
    let mut cfg = Config {
        listen: "127.0.0.1:0".into(),
        fps: 60,
        device_fps: 60,
        backends: vec![BackendConfig::Openrgb { id: "rig".into(), host: "127.0.0.1".into(), port: mock.addr.port() }],
        ..Config::default()
    };
    tweak(&mut cfg);
    let persist = Persist::new(None, cfg);
    let daemon = Daemon::start(persist, StartOptions::default()).await.expect("daemon starts");
    let router = api::router(daemon.app.clone(), Guard::new(&daemon.addr, &[]), None);
    Rig { daemon, mock, router }
}

async fn rig(controllers: Vec<TestController>) -> Rig {
    rig_with(controllers, |_| {}).await
}

impl Rig {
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
            assert!(Instant::now() < deadline, "timed out waiting for: {what}\nlast state: {}", short(&s));
            sleep(Duration::from_millis(10)).await;
        }
    }

    async fn solid(&self, hex: &str) {
        let (status, body) = self.call(Method::PUT, "/api/effect", Some(json!({"id": "solid", "params": {"color": hex}}))).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }
}

fn short(s: &Value) -> String {
    let devices: Vec<_> = s["devices"].as_array().map(|d| d.iter().map(|d| d["id"].clone()).collect()).unwrap_or_default();
    format!("effect={} devices={devices:?} backends={}", s["effect"]["id"], s["backends"])
}

fn device<'a>(state: &'a Value, id: &str) -> Option<&'a Value> {
    state["devices"].as_array()?.iter().find(|d| d["id"] == id)
}

fn colors_of(p: &Packet) -> Vec<[u8; 3]> {
    let count = u16::from_le_bytes([p.payload[4], p.payload[5]]) as usize;
    p.payload[6..].chunks_exact(4).take(count).map(|c| [c[0], c[1], c[2]]).collect()
}

fn connected(devices: usize) -> impl Fn(&Value) -> bool {
    move |s| s["backends"][0]["state"] == "connected" && s["devices"].as_array().is_some_and(|d| d.len() == devices)
}

/// Reads UPDATELEDS packets for `dev` until one has exactly these colours.
async fn expect_frame(mock: &mut MockServer, dev: u32, want: [u8; 3], leds: usize) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Some(p) = mock.try_next_packet(UPDATELEDS, left).await else {
            panic!("no UPDATELEDS for device {dev} with colour {want:?}");
        };
        if p.dev == dev && colors_of(&p) == vec![want; leds] {
            return;
        }
    }
}

#[tokio::test]
async fn openrgb_devices_appear_with_a_layout_and_receive_frames() {
    let mut r = rig(vec![TestController::keyboard(), TestController::strip()]).await;
    let state = r.wait_state("both devices connected", connected(2)).await;

    // Ids come from the names; LED counts and the derived layout match the controller.
    let kb = device(&state, "rig:test-keyboard").expect("keyboard");
    let strip = device(&state, "rig:test-strip").expect("strip");
    assert_eq!((kb["leds"].as_array().unwrap().len(), strip["leds"].as_array().unwrap().len()), (10, 3));
    assert_eq!((kb["kind"].as_str(), kb["vendor"].as_str(), kb["backend"].as_str()), (Some("keyboard"), Some("ACME"), Some("rig")));
    // Matrix zone: LED 3 sits at column 0 of the second row; the Logo zone is below it.
    assert_eq!(kb["leds"][3], json!({"x": 0.0, "y": 1.0}));
    assert_eq!(kb["leds"][5], json!({"x": 0.0, "y": 3.0}));
    assert_eq!(state["backends"][0]["address"], format!("127.0.0.1:{}", r.mock.addr.port()));

    // The keyboard starts in "Static", so it was switched to its per-LED mode; the strip was already there.
    let custom = r.mock.next_packet(SETCUSTOMMODE).await;
    assert_eq!(custom.dev, 0);
    assert!(r.mock.try_next_packet(SETCUSTOMMODE, Duration::from_millis(200)).await.is_none(), "the strip must not be switched");

    // A solid colour arrives at both devices, bit-exact.
    r.solid("#102030").await;
    expect_frame(&mut r.mock, 0, [0x10, 0x20, 0x30], 10).await;
    expect_frame(&mut r.mock, 1, [0x10, 0x20, 0x30], 3).await;

    // And a static effect then costs nothing on the wire.
    r.mock.drain_packets();
    sleep(Duration::from_millis(100)).await;
    r.mock.drain_packets();
    assert!(r.mock.try_next_packet(UPDATELEDS, Duration::from_millis(400)).await.is_none(), "identical frames must not be re-sent");

    r.daemon.shutdown().await;
}

#[tokio::test]
async fn brightness_gamma_and_per_device_settings_shape_the_output() {
    let mut r = rig(vec![TestController::keyboard(), TestController::strip()]).await;
    r.wait_state("connected", connected(2)).await;
    r.solid("#c8c8c8").await;
    expect_frame(&mut r.mock, 0, [200, 200, 200], 10).await;

    let (s, b) = r.call(Method::PATCH, "/api/settings", Some(json!({"brightness": 0.5}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    expect_frame(&mut r.mock, 0, [100, 100, 100], 10).await;

    // Per-device gain multiplies with the global one.
    let (s, b) = r.call(Method::PATCH, "/api/devices/rig%3Atest-strip", Some(json!({"brightness": 0.5}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    expect_frame(&mut r.mock, 1, [50, 50, 50], 3).await;

    // Switching a device off turns its lights off (one black frame), and after that it is
    // left alone: no more frames, while the other device keeps working.
    let (s, _) = r.call(Method::PATCH, "/api/devices/rig%3Atest-strip", Some(json!({"enabled": false}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    expect_frame(&mut r.mock, 1, [0, 0, 0], 3).await;
    r.mock.drain_packets();
    r.solid("#0a0a0a").await;
    expect_frame(&mut r.mock, 0, [5, 5, 5], 10).await;
    r.mock.drain_packets();
    r.solid("#141414").await;
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_kb = false;
    while Instant::now() < deadline && !saw_kb {
        if let Some(p) = r.mock.try_next_packet(UPDATELEDS, Duration::from_millis(100)).await {
            assert_ne!(p.dev, 1, "a disabled device received a frame");
            saw_kb = p.dev == 0 && colors_of(&p) == vec![[10, 10, 10]; 10];
        }
    }
    assert!(saw_kb);

    r.daemon.shutdown().await;
}

#[tokio::test]
async fn device_updates_are_rate_limited_and_stay_current() {
    let mut r = rig_with(vec![TestController::strip()], |c| c.device_fps = 10).await;
    r.wait_state("connected", connected(1)).await;
    // An animated effect changes the colours on every one of the 60 engine frames per second.
    let (s, _) = r.call(Method::PUT, "/api/effect", Some(json!({"id": "color_cycle", "params": {"speed": 10}}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    sleep(Duration::from_millis(300)).await;
    r.mock.drain_packets();
    sleep(Duration::from_millis(1000)).await;
    let mut n = 0;
    while r.mock.try_next_packet(UPDATELEDS, Duration::from_millis(5)).await.is_some() {
        n += 1;
    }
    assert!((5..=13).contains(&n), "expected about 10 updates in a second, saw {n}");

    // Raising the cap takes effect without a restart.
    let (s, b) = r.call(Method::PATCH, "/api/settings", Some(json!({"device_fps": 40}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    sleep(Duration::from_millis(200)).await;
    r.mock.drain_packets();
    sleep(Duration::from_millis(1000)).await;
    let mut n = 0;
    while r.mock.try_next_packet(UPDATELEDS, Duration::from_millis(5)).await.is_some() {
        n += 1;
    }
    assert!((25..=50).contains(&n), "expected about 40 updates in a second, saw {n}");

    r.daemon.shutdown().await;
}

#[tokio::test]
async fn hot_plugged_devices_are_added_and_removed_and_keep_their_placement() {
    let r = rig(vec![TestController::keyboard()]).await;
    r.wait_state("keyboard connected", connected(1)).await;
    let (s, _) = r.call(Method::PATCH, "/api/devices/rig%3Atest-keyboard", Some(json!({"x": 77.0, "y": 33.0, "scale": 4.0}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    r.mock.set_controllers(vec![TestController::keyboard(), TestController::strip()]);
    r.mock.notify_device_list_updated();
    let state = r.wait_state("strip appears", connected(2)).await;
    assert!(device(&state, "rig:test-strip").is_some());
    let kb = device(&state, "rig:test-keyboard").unwrap();
    assert_eq!((kb["placement"]["x"].as_f64(), kb["placement"]["scale"].as_f64()), (Some(77.0), Some(4.0)), "placement survived a re-scan");

    // Unplug the keyboard: it disappears, and comes back where it was.
    r.mock.set_controllers(vec![TestController::strip()]);
    r.mock.notify_device_list_updated();
    let state = r.wait_state("keyboard gone", |s| connected(1)(s) && device(s, "rig:test-strip").is_some()).await;
    assert!(device(&state, "rig:test-keyboard").is_none());
    r.mock.set_controllers(vec![TestController::strip(), TestController::keyboard()]);
    r.mock.notify_device_list_updated();
    let state = r.wait_state("keyboard back", connected(2)).await;
    let kb = device(&state, "rig:test-keyboard").unwrap();
    assert_eq!((kb["placement"]["x"].as_f64(), kb["placement"]["y"].as_f64()), (Some(77.0), Some(33.0)));

    r.daemon.shutdown().await;
}

#[tokio::test]
async fn the_connection_is_re_established_after_the_server_drops_it() {
    let mut r = rig(vec![TestController::keyboard()]).await;
    r.wait_state("connected", connected(1)).await;
    r.solid("#112233").await;
    expect_frame(&mut r.mock, 0, [0x11, 0x22, 0x33], 10).await;
    let before = device(&r.state(), "rig:test-keyboard").unwrap()["placement"].clone();

    r.mock.disconnect_all();
    // The backend drops its devices first and flags the error right after; the render thread
    // adopts the removal on its next frame, so the snapshot may lag by one frame (~16 ms).
    let state = r
        .wait_state("backend reports the loss and its devices disappear", |s| {
            s["backends"][0]["state"] == "error" && s["devices"].as_array().is_some_and(|d| d.is_empty())
        })
        .await;
    assert!(state["backends"][0]["message"].as_str().unwrap().contains("retrying"));

    // ...and it comes back by itself, with the same placement, and frames flow again.
    r.mock.drain_packets();
    let state = r.wait_state("reconnected", connected(1)).await;
    assert_eq!(device(&state, "rig:test-keyboard").unwrap()["placement"], before);
    expect_frame(&mut r.mock, 0, [0x11, 0x22, 0x33], 10).await;

    r.daemon.shutdown().await;
}

#[tokio::test]
async fn an_unreachable_server_is_reported_not_fatal() {
    let r = rig_with(vec![], |c| {
        // Port 1 on loopback: nothing listens there.
        c.backends =
            vec![BackendConfig::Openrgb { id: "dead".into(), host: "127.0.0.1".into(), port: 1 }, BackendConfig::Sim { id: "sim".into() }];
    })
    .await;
    // The render thread adopts new devices on its next frame, so wait for them explicitly.
    let state = r
        .wait_state("dead backend flagged, sim running with its 5 devices", |s| {
            let b = s["backends"].as_array().unwrap();
            b.iter().any(|b| b["id"] == "dead" && b["state"] == "error")
                && b.iter().any(|b| b["id"] == "sim" && b["state"] == "connected")
                && s["devices"].as_array().is_some_and(|d| d.len() == 5)
        })
        .await;
    assert!(state["devices"].as_array().unwrap().iter().all(|d| d["backend"] == "sim"), "the dead backend adds no devices");

    // Removing it is clean, and idempotent in the sense that the second delete says "not found".
    let (s, _) = r.call(Method::DELETE, "/api/backends/dead", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = r.call(Method::DELETE, "/api/backends/dead", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn backends_that_only_live_for_this_run_never_reach_the_settings() {
    let r = rig(vec![TestController::keyboard()]).await;
    // What `openlumen --sim` does: run the virtual devices without saving them.
    r.daemon.app.manager.start_unsaved(BackendConfig::Sim { id: "demo".into() }).unwrap();
    r.wait_state("demo devices appear", |s| s["backends"].as_array().unwrap().iter().any(|b| b["id"] == "demo")).await;

    let saved_ids = |r: &Rig| -> Vec<String> { r.daemon.app.persist.read(|c| c.backends.iter().map(|b| b.id().to_string()).collect()) };
    // Changing the connections through the API rewrites the saved list; "demo" must stay out of it.
    let (s, b) = r.call(Method::POST, "/api/backends", Some(json!({"kind": "sim", "id": "kept"}))).await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    assert_eq!(saved_ids(&r), vec!["kept", "rig"]); // sorted by id
    let (s, _) = r.call(Method::DELETE, "/api/backends/kept", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(saved_ids(&r), vec!["rig"]);
    // It is still running, and can be removed by hand like any other connection.
    assert!(r.state()["backends"].as_array().unwrap().iter().any(|b| b["id"] == "demo"));
    let (s, _) = r.call(Method::DELETE, "/api/backends/demo", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(saved_ids(&r), vec!["rig"]);
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn two_servers_run_side_by_side_and_one_failing_does_not_disturb_the_other() {
    let mut second = MockServer::start(MockConfig::new(5, vec![TestController::strip()])).await;
    let port2 = second.addr.port();
    let mut r = rig(vec![TestController::keyboard()]).await;
    let (s, b) = r.call(Method::POST, "/api/backends", Some(json!({"kind": "openrgb", "id": "second", "port": port2}))).await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    let state = r
        .wait_state("both servers connected", |s| {
            s["backends"].as_array().unwrap().iter().filter(|b| b["state"] == "connected").count() == 2
                && s["devices"].as_array().unwrap().len() == 2
        })
        .await;
    assert!(device(&state, "rig:test-keyboard").is_some() && device(&state, "second:test-strip").is_some());

    r.solid("#0f1e2d").await;
    expect_frame(&mut r.mock, 0, [0x0f, 0x1e, 0x2d], 10).await;
    expect_frame(&mut second, 0, [0x0f, 0x1e, 0x2d], 3).await;

    // The saved settings list both backends, so they come back after a restart.
    let saved: Vec<String> = r.daemon.app.persist.read(|c| c.backends.iter().map(|b| b.id().to_string()).collect());
    assert_eq!(saved, vec!["rig", "second"]);

    // The first server dies; the second keeps receiving frames.
    r.mock.disconnect_all();
    r.wait_state("first reports loss", |s| s["backends"].as_array().unwrap().iter().any(|b| b["id"] == "rig" && b["state"] != "connected"))
        .await;
    second.drain_packets();
    r.solid("#a0b0c0").await;
    expect_frame(&mut second, 0, [0xa0, 0xb0, 0xc0], 3).await;

    r.daemon.shutdown().await;
}

#[tokio::test]
async fn api_validation_and_persistence() {
    let r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;

    let cases: Vec<(Method, &str, Option<Value>, StatusCode)> = vec![
        (Method::PUT, "/api/effect", Some(json!({"id": "nope"})), StatusCode::NOT_FOUND),
        (Method::PUT, "/api/effect", Some(json!({"id": "solid", "params": {"colour": "#fff"}})), StatusCode::BAD_REQUEST),
        (Method::PUT, "/api/effect", Some(json!({"id": "solid", "extra": 1})), StatusCode::BAD_REQUEST),
        (Method::PATCH, "/api/effect/params", Some(json!({"speed": "fast"})), StatusCode::BAD_REQUEST),
        (Method::PATCH, "/api/settings", Some(json!({"fps": 1})), StatusCode::BAD_REQUEST),
        (Method::PATCH, "/api/settings", Some(json!({"device_fps": 0})), StatusCode::BAD_REQUEST),
        (Method::PATCH, "/api/settings", Some(json!({"nope": 1})), StatusCode::BAD_REQUEST),
        (Method::PATCH, "/api/devices/ghost", Some(json!({"x": 1})), StatusCode::NOT_FOUND),
        (Method::PATCH, "/api/devices/rig%3Atest-strip", Some(json!({"x": "left"})), StatusCode::BAD_REQUEST),
        (Method::POST, "/api/backends", Some(json!({"kind": "carrier-pigeon"})), StatusCode::BAD_REQUEST),
        (Method::POST, "/api/backends", Some(json!({"kind": "sim", "id": "rig"})), StatusCode::CONFLICT),
        (Method::POST, "/api/backends", Some(json!({"kind": "sim", "id": "Bad Id"})), StatusCode::BAD_REQUEST),
        (Method::GET, "/api/nothing", None, StatusCode::NOT_FOUND),
    ];
    for (method, path, body, want) in cases {
        let (got, text) = r.call(method.clone(), path, body.clone()).await;
        assert_eq!(got, want, "{method} {path} {body:?} -> {text}");
        assert!(text.contains("\"error\""), "{method} {path}: errors are JSON with an 'error' field, got {text}");
    }
    assert_eq!(r.state()["effect"]["id"], "color_cycle", "rejected requests must not change anything");

    // Accepted changes land in the settings that would be written to disk.
    let (s, _) = r.call(Method::PUT, "/api/effect", Some(json!({"id": "gradient", "params": {"speed": 7, "color_a": "#112233"}}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = r.call(Method::PATCH, "/api/effect/params", Some(json!({"angle": 90}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = r.call(Method::PATCH, "/api/settings", Some(json!({"brightness": 0.6, "gamma": 2.0, "fps": 45, "device_fps": 25}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = r.call(Method::PATCH, "/api/devices/rig%3Atest-strip", Some(json!({"x": 12.0, "enabled": false}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let saved = r.daemon.app.persist.get();
    assert_eq!(saved.effect.id, "gradient");
    assert_eq!(saved.effect.params["angle"], lumen_core::ParamValue::Number(90.0));
    assert_eq!(saved.effect.params["color_a"], lumen_core::ParamValue::Text("#112233".into()));
    assert_eq!((saved.fps, saved.device_fps, saved.gamma), (45, 25, 2.0));
    assert!((saved.brightness - 0.6).abs() < 1e-6);
    assert_eq!((saved.devices["rig:test-strip"].x, saved.devices["rig:test-strip"].enabled), (12.0, false));

    // Backends can be added and removed over the API; the saved list follows.
    let (s, body) = r.call(Method::POST, "/api/backends", Some(json!({"kind": "sim"}))).await;
    assert_eq!(s, StatusCode::CREATED, "{body}");
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["id"], "sim");
    assert_eq!(r.daemon.app.persist.get().backends.len(), 2);
    let (s, _) = r.call(Method::DELETE, "/api/backends/sim", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(r.daemon.app.persist.get().backends.len(), 1);

    let (s, body) = r.call(Method::GET, "/api/effects", None).await;
    assert_eq!(s, StatusCode::OK);
    let effects: Value = serde_json::from_str(&body).unwrap();
    assert!(effects.as_array().unwrap().iter().any(|e| e["id"] == "plasma" && e["specs"].as_array().is_some_and(|s| !s.is_empty())));

    r.daemon.shutdown().await;
}

#[tokio::test]
async fn the_guard_blocks_foreign_hosts_and_origins_on_the_real_socket() {
    let r = rig(vec![TestController::strip()]).await;
    let guard_router = api::router(r.daemon.app.clone(), Guard::new(&r.daemon.addr, &["http://localhost:5173".into()]), None);
    let send = |host: &str, origin: Option<&str>, method: Method| {
        let mut req = Request::builder().method(method).uri("/api/state").header("host", host.to_string());
        if let Some(o) = origin {
            req = req.header("origin", o.to_string());
        }
        guard_router.clone().oneshot(req.body(Body::empty()).unwrap())
    };
    let own = r.daemon.addr.to_string();
    assert_eq!(send(&own, None, Method::GET).await.unwrap().status(), StatusCode::OK);
    assert_eq!(send(&own, Some(&format!("http://{own}")), Method::GET).await.unwrap().status(), StatusCode::OK);
    assert_eq!(send(&own, Some("http://localhost:5173"), Method::GET).await.unwrap().status(), StatusCode::OK);
    assert_eq!(send("evil.example", None, Method::GET).await.unwrap().status(), StatusCode::FORBIDDEN);
    assert_eq!(send(&own, Some("https://evil.example"), Method::GET).await.unwrap().status(), StatusCode::FORBIDDEN);
    assert_eq!(send(&own, Some("null"), Method::GET).await.unwrap().status(), StatusCode::FORBIDDEN);
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn websocket_streams_state_changes_and_binary_previews() {
    let r = rig(vec![TestController::keyboard(), TestController::strip()]).await;
    r.wait_state("connected", connected(2)).await;
    let url = format!("ws://{}/ws", r.daemon.addr);
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.expect("websocket connects");

    // First message: the full state as JSON.
    let first = tokio::time::timeout(Duration::from_secs(3), ws.next()).await.expect("first message").unwrap().unwrap();
    let text = first.into_text().expect("state is text");
    let state: Value = serde_json::from_str(text.as_str()).unwrap();
    assert_eq!(state["devices"].as_array().unwrap().len(), 2);
    assert!(state["effect"]["specs"].is_array());

    // Then binary preview frames, with the final LED colours of the enabled devices.
    r.solid("#102030").await;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_state_change = false;
    let mut saw_preview = false;
    while Instant::now() < deadline && !(saw_state_change && saw_preview) {
        let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_millis(500), ws.next()).await else { continue };
        if msg.is_text() {
            let s: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            saw_state_change |= s["effect"]["id"] == "solid";
        } else if msg.is_binary() {
            let frame = preview::decode(&msg.into_data()).expect("a valid preview frame");
            assert_eq!((frame.canvas_w, frame.canvas_h), (80, 50));
            let kb = frame.devices.iter().find(|(id, _)| id == "rig:test-keyboard").expect("keyboard in the frame");
            if kb.1.len() == 10 && kb.1.iter().all(|c| (c.r, c.g, c.b) == (0x10, 0x20, 0x30)) {
                assert_eq!((frame.canvas[0], frame.canvas[1], frame.canvas[2]), (0x10, 0x20, 0x30));
                saw_preview = true;
            }
        }
    }
    assert!(saw_state_change, "no state message after the change");
    assert!(saw_preview, "no matching preview frame");

    // A foreign page cannot open the socket.
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut evil = url.as_str().into_client_request().unwrap();
    evil.headers_mut().insert("origin", "https://evil.example".parse().unwrap());
    assert!(tokio_tungstenite::connect_async(evil).await.is_err(), "a cross-origin WebSocket must be refused");

    // Shutdown does not hang on an open WebSocket.
    let started = Instant::now();
    r.daemon.shutdown().await;
    assert!(started.elapsed() < Duration::from_secs(5), "shutdown took {:?}", started.elapsed());
}

#[tokio::test]
async fn no_preview_work_happens_without_watchers() {
    let r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    assert_eq!(r.daemon.app.preview.receiver_count(), 0);
    // Frames are still produced for the hardware.
    let frame = r.daemon.app.persist.get().fps;
    assert_eq!(frame, 60);
    r.daemon.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// `openlumen --probe`
// ---------------------------------------------------------------------------------------------

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex")).collect()
}

#[tokio::test]
async fn the_probe_reads_a_server_and_never_touches_a_device() {
    let mut mock = MockServer::start(MockConfig::new(5, vec![TestController::keyboard(), TestController::strip()])).await;
    let report = lumen_daemon::probe::collect(&mock.addr.to_string(), false).await;

    assert!(report.connected && report.error.is_none());
    assert_eq!((report.server_protocol, report.protocol_used), (Some(5), Some(5)));
    assert_eq!(report.devices.len(), 2);
    let kb = &report.devices[0];
    assert_eq!((kb.name.as_str(), kb.leds, kb.zones.len()), ("Test Keyboard", 10, 3));
    assert_eq!(kb.serial, "hidden (6 characters)");
    assert!(kb.needs_custom_mode && kb.usable && kb.raw_hex.is_none());
    assert_eq!(report.devices[1].name, "Test Strip");
    assert!(report.findings.iter().any(|f| f.message.contains("Its active mode \"Static\"")), "{:?}", report.findings);
    assert!(report.findings.iter().any(|f| f.message.contains("2 zone segments")));
    assert!(report.devices.iter().all(|d| d.bus == "hid"), "the mock's locations start with HID");
    assert!(report.findings.iter().any(|f| f.device.is_none() && f.message.contains("none is on I2C/SMBus")));
    assert!(!serde_json::to_string(&report).unwrap().contains("SERIAL"), "the serial number must stay out of the report");

    // Read-only: nothing that changes a device was ever sent.
    for id in [SETCUSTOMMODE, UPDATELEDS] {
        assert!(mock.try_next_packet(id, Duration::from_millis(300)).await.is_none(), "packet {id} was sent by the probe");
    }
}

#[tokio::test]
async fn the_probe_can_keep_raw_bytes_that_replay_through_the_parser() {
    let mock = MockServer::start(MockConfig::new(5, vec![TestController::keyboard()])).await;
    let report = lumen_daemon::probe::collect(&mock.addr.to_string(), true).await;
    let raw = report.devices[0].raw_hex.as_deref().expect("raw bytes were asked for");
    let again = lumen_openrgb::parse_controller(0, &unhex(raw), 5).expect("the saved bytes parse again");
    assert_eq!((again.name.as_str(), again.leds.len(), again.zones.len()), ("Test Keyboard", 10, 3));
}

#[tokio::test]
async fn the_probe_notes_a_newer_server_and_still_reads_it() {
    let mock = MockServer::start(MockConfig::new(6, vec![TestController::strip()])).await;
    let report = lumen_daemon::probe::collect(&mock.addr.to_string(), false).await;
    assert_eq!((report.server_protocol, report.protocol_used), (Some(6), Some(5)));
    assert_eq!(report.devices.len(), 1);
    assert!(report.findings.iter().any(|f| f.message.contains("speaks protocol 6")));
}

#[tokio::test]
async fn the_probe_keeps_going_past_a_device_it_cannot_parse() {
    let mut broken = TestController::keyboard();
    // The map says 2 x 3 but carries three cells.
    broken.zones[0].matrix = Some((2, 3, vec![0, 1, 2]));
    let mock = MockServer::start(MockConfig::new(5, vec![broken, TestController::strip()])).await;
    let report = lumen_daemon::probe::collect(&mock.addr.to_string(), false).await;

    assert_eq!(report.unreadable.len(), 1);
    assert_eq!(report.unreadable[0].index, 0);
    assert!(report.unreadable[0].raw_hex.is_some(), "the bytes of an unreadable device are kept so it can be reproduced");
    assert_eq!(report.devices.len(), 1);
    assert_eq!(report.devices[0].name, "Test Strip");
    let problem = report.findings.first().expect("a finding");
    assert_eq!(problem.level, lumen_daemon::probe::Level::Problem, "problems sort first");
    assert!(problem.message.contains("could not be read"));
}

#[tokio::test]
async fn the_probe_explains_an_unreachable_server() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener); // nothing listens here any more
    let report = lumen_daemon::probe::collect(&addr.to_string(), false).await;
    assert!(!report.connected);
    assert!(report.hint.as_deref().unwrap_or("").contains("isn't answering"), "{:?}", report.hint);
    let text = lumen_daemon::probe::render_text(&report);
    assert!(text.contains("Could not connect") && text.contains("Start OpenRGB"));
}

#[tokio::test]
async fn the_probe_command_prints_a_report_saves_a_file_and_sets_the_exit_code() {
    let mock = MockServer::start(MockConfig::new(5, vec![TestController::keyboard(), TestController::strip()])).await;
    let out = std::env::temp_dir().join(format!("openlumen-probe-test-{}.json", std::process::id()));
    let (addr, file) = (mock.addr.to_string(), out.clone());
    let run = tokio::task::spawn_blocking(move || {
        std::process::Command::new(env!("CARGO_BIN_EXE_openlumen")).args(["--probe", &addr, "--probe-out"]).arg(&file).output()
    })
    .await
    .unwrap()
    .expect("the program runs");
    let stdout = String::from_utf8_lossy(&run.stdout);
    println!("{stdout}");
    assert!(run.status.success(), "exit {:?}: {}", run.status.code(), String::from_utf8_lossy(&run.stderr));
    assert!(stdout.contains("[0] Test Keyboard (keyboard, ACME)") && stdout.contains("[1] Test Strip"));
    assert!(stdout.contains("Full report written to"));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&out).expect("the report file exists")).expect("it is JSON");
    assert_eq!(saved["devices"].as_array().unwrap().len(), 2);
    assert_eq!(saved["protocol_used"], 5);
    let _ = std::fs::remove_file(&out);

    // A server that is not there: advice, a report file all the same, and exit code 1.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (dead, file) = (listener.local_addr().unwrap().to_string(), out.clone());
    drop(listener);
    let run = tokio::task::spawn_blocking(move || {
        std::process::Command::new(env!("CARGO_BIN_EXE_openlumen")).args(["--probe", &dead, "--probe-out"]).arg(&file).output()
    })
    .await
    .unwrap()
    .expect("the program runs");
    assert_eq!(run.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&run.stdout).contains("Start OpenRGB"));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(saved["connected"], false);
    let _ = std::fs::remove_file(&out);
}

// ---------------------------------------------------------------------------------------------
// Splitting a device into parts
// ---------------------------------------------------------------------------------------------

/// Reads UPDATELEDS packets for `dev` until one has exactly these colours.
async fn expect_colours(mock: &mut MockServer, dev: u32, want: Vec<[u8; 3]>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Some(p) = mock.try_next_packet(UPDATELEDS, left).await else {
            panic!("no UPDATELEDS for device {dev} with colours {want:?}");
        };
        if p.dev == dev && colors_of(&p) == want {
            return;
        }
    }
}

fn parts_body() -> Value {
    json!({"parts": [
        {"name": "Keys", "first": 0, "count": 5, "shape": "strip"},
        {"name": "Rest", "first": 5, "count": 5, "shape": "ring"},
    ]})
}

#[tokio::test]
async fn a_device_can_be_split_into_parts_that_feed_one_frame() {
    let mut r = rig(vec![TestController::keyboard(), TestController::strip()]).await;
    r.wait_state("connected", connected(2)).await;
    r.solid("#102030").await;
    expect_frame(&mut r.mock, 0, [0x10, 0x20, 0x30], 10).await;

    // Split the 10-LED keyboard into two parts of 5.
    let (status, body) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(parts_body())).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let state = r
        .wait_state("the keyboard became two parts", |s| {
            device(s, "rig:test-keyboard~keys").is_some() && device(s, "rig:test-keyboard").is_none()
        })
        .await;
    assert_eq!(state["devices"].as_array().unwrap().len(), 3, "two parts and the strip");
    let keys = device(&state, "rig:test-keyboard~keys").unwrap();
    let rest = device(&state, "rig:test-keyboard~rest").unwrap();
    assert_eq!((keys["leds"].as_array().unwrap().len(), rest["leds"].as_array().unwrap().len()), (5, 5));
    assert_eq!(keys["name"], "Test Keyboard / Keys");
    assert_eq!(
        keys["controller"],
        json!({
            "id": "rig:test-keyboard", "name": "Test Keyboard", "leds": 10,
            "zones": [
                {"name": "Keys", "first": 0, "count": 5},
                {"name": "Logo", "first": 5, "count": 1},
                {"name": "Edge", "first": 6, "count": 4},
            ],
        })
    );
    assert_eq!(keys["leds"][4], json!({"x": 4.0, "y": 0.0}), "a strip part is a row");
    assert_ne!(rest["leds"][1]["y"], json!(0.0), "a ring part is a circle");
    assert_eq!(state["splits"]["rig:test-keyboard"].as_array().unwrap().len(), 2, "the state tells the UI what is split");
    assert_eq!(r.daemon.app.persist.read(|c| c.splits.len()), 1, "and it is saved");

    // The controller still gets one whole frame, made of both parts.
    expect_frame(&mut r.mock, 0, [0x10, 0x20, 0x30], 10).await;

    // Switching one part off darkens only its LEDs: that is how you find which part is which.
    let (status, body) = r.call(Method::PATCH, "/api/devices/rig:test-keyboard~rest", Some(json!({"enabled": false}))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let mut want = vec![[0x10, 0x20, 0x30]; 5];
    want.extend(vec![[0, 0, 0]; 5]);
    expect_colours(&mut r.mock, 0, want).await;

    // An empty list puts the device back together.
    let (status, body) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(json!({"parts": []}))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let state = r
        .wait_state("the keyboard is whole again", |s| {
            device(s, "rig:test-keyboard").is_some() && device(s, "rig:test-keyboard~keys").is_none()
        })
        .await;
    assert_eq!(state["devices"].as_array().unwrap().len(), 2);
    assert!(state["splits"].as_object().unwrap().is_empty());
    assert_eq!(r.daemon.app.persist.read(|c| c.splits.len()), 0);

    r.daemon.shutdown().await;
}

#[tokio::test]
async fn bad_splits_are_refused_with_a_reason_and_change_nothing() {
    let r = rig(vec![TestController::keyboard()]).await;
    r.wait_state("connected", connected(1)).await;

    let overlap = json!({"parts": [{"name": "A", "first": 0, "count": 6}, {"name": "B", "first": 5, "count": 3}]});
    let (status, body) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(overlap)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("share LEDs"), "{body}");

    let too_far = json!({"parts": [{"name": "A", "first": 8, "count": 5}]});
    let (status, body) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(too_far)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("the device has only 10"), "{body}");

    let (status, body) = r.call(Method::PUT, "/api/splits/rig:nothing", Some(parts_body())).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, _) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(json!({"parts": [], "extra": 1}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "unknown fields are rejected");

    // Nothing changed.
    let state = r.state();
    assert!(device(&state, "rig:test-keyboard").is_some());
    assert_eq!(r.daemon.app.persist.read(|c| c.splits.len()), 0);
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn saved_parts_are_applied_when_the_device_appears_and_bad_ones_are_ignored() {
    use lumen_daemon::config::{PartConfig, PartShape};
    let part = |name: &str, first: u32, count: u32| PartConfig {
        name: name.into(),
        first,
        count,
        shape: PartShape::Strip,
        top: 0,
        reverse: false,
    };

    let r = rig_with(vec![TestController::strip()], |cfg| {
        cfg.splits.insert("rig:test-strip".into(), vec![part("A", 0, 1), part("B", 1, 2)]);
    })
    .await;
    let state = r.wait_state("two parts", connected(2)).await;
    assert!(device(&state, "rig:test-strip~a").is_some() && device(&state, "rig:test-strip~b").is_some());
    r.daemon.shutdown().await;

    // Saved parts that no longer fit the device (here: 9 LEDs on a 3-LED strip) are ignored, not fatal.
    let r = rig_with(vec![TestController::strip()], |cfg| {
        cfg.splits.insert("rig:test-strip".into(), vec![part("Too big", 0, 9)]);
    })
    .await;
    let state = r.wait_state("the whole strip", connected(1)).await;
    assert!(device(&state, "rig:test-strip").is_some());
    r.daemon.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// Presets and layouts
// ---------------------------------------------------------------------------------------------

fn close(a: &Value, b: f64) -> bool {
    a.as_f64().is_some_and(|v| (v - b).abs() < 1e-4)
}

#[tokio::test]
async fn a_look_can_be_saved_as_a_preset_and_applied_again() {
    let r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;

    let (s, b) = r.call(Method::PUT, "/api/effect", Some(json!({"id": "plasma", "params": {"speed": 7}}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let (s, b) = r.call(Method::PATCH, "/api/settings", Some(json!({"brightness": 0.4, "gamma": 1.5}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");

    // Names with spaces work, and the list in the state says what each preset is.
    let (s, b) = r.call(Method::PUT, "/api/presets/Night%20mode", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let state = r.state();
    let preset = &state["presets"][0];
    assert_eq!((preset["name"].as_str(), preset["effect"].as_str()), (Some("Night mode"), Some("plasma")));
    assert!(close(&preset["brightness"], 0.4) && close(&preset["gamma"], 1.5));
    assert_eq!(r.daemon.app.persist.read(|c| c.presets.len()), 1, "and it is saved");

    // Change everything, then apply it.
    r.solid("#ff0000").await;
    let (s, _) = r.call(Method::PATCH, "/api/settings", Some(json!({"brightness": 1.0, "gamma": 1.0}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, b) = r.call(Method::POST, "/api/presets/Night%20mode/apply", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let state = r.state();
    assert_eq!(state["effect"]["id"], "plasma");
    assert!(close(&state["effect"]["values"]["speed"], 7.0));
    assert!(close(&state["brightness"], 0.4) && close(&state["gamma"], 1.5));

    // Saving under the same name replaces it; a bad name, a full list and a missing one are refused.
    let (s, _) = r.call(Method::PUT, "/api/presets/Night%20mode", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(r.state()["presets"].as_array().unwrap().len(), 1);
    let (s, b) = r.call(Method::PUT, "/api/presets/%20%20", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    assert!(b.contains("1 to 40 characters"), "{b}");
    let (s, _) = r.call(Method::POST, "/api/presets/Nope/apply", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (s, _) = r.call(Method::DELETE, "/api/presets/Night%20mode", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(r.state()["presets"].as_array().unwrap().is_empty());
    let (s, _) = r.call(Method::DELETE, "/api/presets/Night%20mode", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_preset_whose_effect_is_gone_changes_nothing() {
    use lumen_daemon::config::{EffectConfig, PresetConfig};
    let r = rig_with(vec![TestController::strip()], |cfg| {
        cfg.presets.insert(
            "Old".into(),
            PresetConfig {
                effect: EffectConfig { id: "no_such_effect".into(), params: Default::default() },
                layers: Vec::new(),
                brightness: 0.2,
                gamma: 2.0,
            },
        );
    })
    .await;
    r.wait_state("connected", connected(1)).await;
    let before = r.state();
    let (s, _) = r.call(Method::POST, "/api/presets/Old/apply", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "an unknown effect is refused");
    let after = r.state();
    assert_eq!(
        (after["effect"]["id"].clone(), after["brightness"].clone()),
        (before["effect"]["id"].clone(), before["brightness"].clone())
    );
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_layout_remembers_where_devices_sit_and_how_they_are_split() {
    let r = rig(vec![TestController::keyboard(), TestController::strip()]).await;
    r.wait_state("connected", connected(2)).await;

    // Arrange: put the strip somewhere, split the keyboard, put one part somewhere.
    let (s, b) = r.call(Method::PATCH, "/api/devices/rig:test-strip", Some(json!({"x": 100, "y": 60}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let (s, b) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(parts_body())).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    r.wait_state("split", |s| device(s, "rig:test-keyboard~keys").is_some()).await;
    let (s, b) = r.call(Method::PATCH, "/api/devices/rig:test-keyboard~keys", Some(json!({"x": 200, "y": 10, "enabled": false}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");

    let (s, b) = r.call(Method::PUT, "/api/layouts/Desk", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let layout = r.state()["layouts"][0].clone();
    assert_eq!(layout["name"], "Desk");
    assert_eq!(layout["parts"], 2, "two parts");

    // Take it apart: unsplit, move the strip, light the keys again.
    let (s, _) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(json!({"parts": []}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    r.wait_state("whole again", |s| device(s, "rig:test-keyboard").is_some() && device(s, "rig:test-keyboard~keys").is_none()).await;
    let (s, _) = r.call(Method::PATCH, "/api/devices/rig:test-strip", Some(json!({"x": 5, "y": 5}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    // Apply it: the split comes back, and everything is where it was.
    let (s, b) = r.call(Method::POST, "/api/layouts/Desk/apply", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let state = r
        .wait_state("the saved arrangement is back", |s| {
            device(s, "rig:test-keyboard~keys").is_some_and(|d| close(&d["placement"]["x"], 200.0) && d["enabled"] == false)
        })
        .await;
    assert!(device(&state, "rig:test-keyboard").is_none(), "the whole keyboard is gone again");
    let strip = device(&state, "rig:test-strip").unwrap();
    assert!(close(&strip["placement"]["x"], 100.0) && close(&strip["placement"]["y"], 60.0));
    assert_eq!(state["splits"]["rig:test-keyboard"].as_array().unwrap().len(), 2);
    assert_eq!(r.daemon.app.persist.read(|c| c.splits.len()), 1, "the splits are saved again too");

    let (s, _) = r.call(Method::POST, "/api/layouts/Nope/apply", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = r.call(Method::DELETE, "/api/layouts/Desk", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(r.state()["layouts"].as_array().unwrap().is_empty());
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn applying_a_layout_packs_devices_it_does_not_know_into_free_spots() {
    let r = rig(vec![TestController::keyboard(), TestController::strip()]).await;
    r.wait_state("connected", connected(2)).await;
    // A layout that only knows the keyboard, parked in the middle.
    r.daemon.app.persist.update(|c| {
        c.layouts.insert(
            "Only keyboard".into(),
            lumen_daemon::config::LayoutConfig {
                devices: [(
                    "rig:test-keyboard".to_string(),
                    lumen_daemon::config::DeviceConfig { x: 4.0, y: 4.0, scale: 8.0, enabled: true, brightness: 1.0 },
                )]
                .into(),
                splits: Default::default(),
            },
        );
    });
    let (s, b) = r.call(Method::POST, "/api/layouts/Only%20keyboard/apply", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let state = r.state();
    let kb = device(&state, "rig:test-keyboard").unwrap();
    let strip = device(&state, "rig:test-strip").unwrap();
    assert!(close(&kb["placement"]["scale"], 8.0));
    // The strip was not in the layout, so it got a spot of its own and does not sit on the keyboard.
    let kb_right = 4.0 + kb["grid"]["w"].as_f64().unwrap() * 8.0;
    let kb_bottom = 4.0 + kb["grid"]["h"].as_f64().unwrap() * 8.0;
    let (sx, sy) = (strip["placement"]["x"].as_f64().unwrap(), strip["placement"]["y"].as_f64().unwrap());
    assert!(sx >= kb_right || sy >= kb_bottom, "the strip at ({sx}, {sy}) overlaps the keyboard");
    assert!(r.daemon.app.persist.read(|c| c.devices.contains_key("rig:test-strip")), "and its place is remembered");
    r.daemon.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// Setup tools: finding LEDs, ring orientation, putting devices back
// ---------------------------------------------------------------------------------------------

const UPDATEMODE: u32 = 1101;

/// 10 LEDs: 2, 3 and 4 lit, everything else off, the way a locate of those three looks.
fn lit_2_to_4() -> Vec<[u8; 3]> {
    (0..10).map(|i| if (2..5).contains(&i) { [200, 200, 200] } else { [0, 0, 0] }).collect()
}

#[tokio::test]
async fn a_run_of_leds_can_be_lit_on_its_own_and_handed_back() {
    let mut r = rig(vec![TestController::keyboard(), TestController::strip()]).await;
    r.wait_state("connected", connected(2)).await;
    r.solid("#102030").await;
    expect_frame(&mut r.mock, 0, [0x10, 0x20, 0x30], 10).await;

    // Light three LEDs: that controller shows only them, the other controller carries on.
    let (s, b) = r.call(Method::POST, "/api/locate/rig:test-keyboard", Some(json!({"first": 2, "count": 3}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    expect_colours(&mut r.mock, 0, lit_2_to_4()).await;

    // While it is lit, the effect changing does not disturb it: nothing is sent to that controller.
    r.mock.drain_packets();
    r.solid("#ff0000").await;
    expect_frame(&mut r.mock, 1, [255, 0, 0], 3).await;
    r.mock.drain_packets();
    sleep(Duration::from_millis(300)).await;
    while let Some(p) = r.mock.try_next_packet(UPDATELEDS, Duration::from_millis(5)).await {
        assert_ne!(p.dev, 0, "the lit run must not be overwritten by the effect");
    }

    // Moving it sends a new run.
    let (s, b) = r.call(Method::POST, "/api/locate/rig:test-keyboard", Some(json!({"first": 7, "count": 1, "mode": "direction"}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let mut want = vec![[0, 0, 0]; 10];
    want[7] = [255, 0, 0];
    expect_colours(&mut r.mock, 0, want).await;

    // Cancelling gives the device back to the effect straight away.
    let (s, b) = r.call(Method::DELETE, "/api/locate/rig:test-keyboard", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    expect_frame(&mut r.mock, 0, [255, 0, 0], 10).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_lit_run_ends_by_itself() {
    let mut r = rig(vec![TestController::keyboard()]).await;
    r.wait_state("connected", connected(1)).await;
    r.solid("#102030").await;
    let (s, b) = r.call(Method::POST, "/api/locate/rig:test-keyboard", Some(json!({"first": 0, "count": 2, "seconds": 1}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let mut want = vec![[0, 0, 0]; 10];
    want[0] = [200, 200, 200];
    want[1] = [200, 200, 200];
    expect_colours(&mut r.mock, 0, want).await;
    // About a second later the effect is back, without anybody asking.
    expect_frame(&mut r.mock, 0, [0x10, 0x20, 0x30], 10).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn locating_counts_leds_of_the_whole_device_even_when_it_is_split() {
    let mut r = rig(vec![TestController::keyboard()]).await;
    r.wait_state("connected", connected(1)).await;
    let (s, b) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(parts_body())).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    r.wait_state("two parts", |s| device(s, "rig:test-keyboard~keys").is_some()).await;
    r.solid("#102030").await;
    expect_frame(&mut r.mock, 0, [0x10, 0x20, 0x30], 10).await;

    // LEDs 2 to 4 are all in the first part and LED 4 is its last; 3 to 6 reach into the second.
    let (s, b) = r.call(Method::POST, "/api/locate/rig:test-keyboard", Some(json!({"first": 3, "count": 4}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let want: Vec<[u8; 3]> = (0..10).map(|i| if (3..7).contains(&i) { [200, 200, 200] } else { [0, 0, 0] }).collect();
    expect_colours(&mut r.mock, 0, want).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn locating_refuses_what_does_not_fit_in_plain_words() {
    let r = rig(vec![TestController::keyboard()]).await;
    r.wait_state("connected", connected(1)).await;
    let post = |id: &'static str, body: Value| {
        let r = &r;
        async move { r.call(Method::POST, &format!("/api/locate/{id}"), Some(body)).await }
    };
    let (s, b) = post("rig:test-keyboard", json!({"first": 8, "count": 5})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    assert!(b.contains("do not exist") && b.contains("10"), "{b}");
    let (s, b) = post("rig:test-keyboard", json!({"first": 0, "count": 0})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    let (s, b) = post("rig:test-keyboard", json!({"first": 0, "count": 1, "seconds": 9999})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    let (s, b) = post("rig:test-keyboard", json!({"first": 0, "count": 1, "colour": "red"})).await;
    assert!(s.is_client_error(), "unknown fields are refused: {s} {b}");
    let (s, b) = post("rig:nothing-here", json!({"first": 0, "count": 1})).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{b}");
    assert!(b.contains("is OpenRGB connected"), "{b}");
    let (s, _) = r.call(Method::DELETE, "/api/locate/rig:nothing-here", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_ring_can_be_turned_and_flipped() {
    let r = rig(vec![TestController::keyboard()]).await;
    r.wait_state("connected", connected(1)).await;
    let ring = |top: u32, reverse: bool| json!({"parts": [{"name": "Fan", "first": 0, "count": 8, "shape": "ring", "top": top, "reverse": reverse}]});
    let positions =
        |s: &Value| s["devices"].as_array().unwrap().iter().find(|d| d["id"] == "rig:test-keyboard~fan").unwrap()["leds"].clone();

    let (s, b) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(ring(0, false))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let plain = positions(&r.wait_state("the ring", |s| device(s, "rig:test-keyboard~fan").is_some()).await);

    // LED 3 at the top: it takes the place LED 0 had, and the rest follow round.
    let (s, b) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(ring(3, false))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let turned = positions(&r.wait_state("the turned ring", |s| positions(s) != plain).await);
    assert_eq!(turned[3], plain[0]);
    assert_eq!(turned[4], plain[1]);
    assert_eq!(r.state()["splits"]["rig:test-keyboard"][0]["top"], 3, "the state tells the UI what was chosen");

    // Counter-clockwise: the LED after the top is just left of it instead of just right.
    let (s, b) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(ring(3, true))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let flipped = positions(&r.wait_state("the flipped ring", |s| positions(s) != turned).await);
    assert_eq!(flipped[3], plain[0]);
    assert_eq!(flipped[4], plain[7]);

    // Orientation is saved with the parts, and a top that is not one of the LEDs is refused.
    assert!(r.daemon.app.persist.read(|c| c.splits["rig:test-keyboard"][0].reverse));
    let (s, b) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(ring(8, false))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    assert!(b.contains("top LED must be one of them"), "{b}");
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn devices_are_put_back_in_their_previous_mode_when_the_daemon_stops() {
    let mut r = rig(vec![TestController::keyboard(), TestController::strip()]).await;
    r.wait_state("connected", connected(2)).await;
    // The keyboard was in "Static", so OpenLumen switched it; the strip was already per-LED.
    let custom = r.mock.next_packet(SETCUSTOMMODE).await;
    assert_eq!(custom.dev, 0);
    r.solid("#102030").await;
    expect_frame(&mut r.mock, 0, [0x10, 0x20, 0x30], 10).await;
    r.mock.drain_packets();

    r.daemon.shutdown().await;

    let back = r.mock.next_packet(UPDATEMODE).await;
    assert_eq!(back.dev, 0, "the keyboard goes back");
    assert_eq!(back.size as usize, back.payload.len());
    assert_eq!(u32::from_le_bytes(back.payload[0..4].try_into().unwrap()), back.size, "the first field is the payload size");
    assert_eq!(i32::from_le_bytes(back.payload[4..8].try_into().unwrap()), 1, "mode number 1");
    assert_eq!(&back.payload[8..10], &[7, 0]);
    assert_eq!(&back.payload[10..17], b"Static\0", "and it is the Static mode that is described");
    assert!(
        r.mock.try_next_packet(UPDATEMODE, Duration::from_millis(300)).await.is_none(),
        "the strip was never switched, so nothing is put back"
    );
}

#[tokio::test]
async fn nothing_is_put_back_when_told_to_leave_the_lights() {
    let mut r = rig_with(vec![TestController::keyboard()], |cfg| cfg.restore_on_exit = false).await;
    r.wait_state("connected", connected(1)).await;
    r.mock.next_packet(SETCUSTOMMODE).await;
    r.daemon.shutdown().await;
    assert!(r.mock.try_next_packet(UPDATEMODE, Duration::from_millis(300)).await.is_none(), "the setting switches it off");

    // The --keep-lights flag does the same without touching the settings.
    let mock = MockServer::start(MockConfig::new(5, vec![TestController::keyboard()])).await;
    let mut mock = mock;
    let cfg = Config {
        listen: "127.0.0.1:0".into(),
        backends: vec![BackendConfig::Openrgb { id: "rig".into(), host: "127.0.0.1".into(), port: mock.addr.port() }],
        ..Config::default()
    };
    let daemon = Daemon::start(Persist::new(None, cfg), StartOptions { keep_lights: true, ..StartOptions::default() }).await.unwrap();
    mock.next_packet(SETCUSTOMMODE).await;
    daemon.shutdown().await;
    assert!(mock.try_next_packet(UPDATEMODE, Duration::from_millis(300)).await.is_none());
}

#[tokio::test]
async fn shutting_down_with_no_connection_is_quick_and_puts_nothing_back() {
    // Nothing listens here, so the backend never connects and there is nothing to put back.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = listener.local_addr().unwrap().port();
    drop(listener);
    let cfg = Config {
        listen: "127.0.0.1:0".into(),
        backends: vec![BackendConfig::Openrgb { id: "rig".into(), host: "127.0.0.1".into(), port: dead }],
        ..Config::default()
    };
    let daemon = Daemon::start(Persist::new(None, cfg), StartOptions::default()).await.unwrap();
    let began = Instant::now();
    daemon.shutdown().await;
    assert!(began.elapsed() < Duration::from_millis(1500), "took {:?}", began.elapsed());
}

#[tokio::test]
async fn a_lit_run_keeps_going_while_the_parts_are_changed() {
    // Stepping a ring's top LED saves the parts again each time; the run being shown must survive it.
    let mut r = rig(vec![TestController::keyboard()]).await;
    r.wait_state("connected", connected(1)).await;
    r.solid("#102030").await;
    expect_frame(&mut r.mock, 0, [0x10, 0x20, 0x30], 10).await;
    let (s, b) = r.call(Method::POST, "/api/locate/rig:test-keyboard", Some(json!({"first": 2, "count": 3}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    expect_colours(&mut r.mock, 0, lit_2_to_4()).await;

    let ring = |top: u32| json!({"parts": [{"name": "Fan", "first": 0, "count": 8, "shape": "ring", "top": top}]});
    for top in [1, 2] {
        r.mock.drain_packets();
        let (s, b) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(ring(top))).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
        r.wait_state("the ring", |st| device(st, "rig:test-keyboard~fan").is_some()).await;
        // The controller is shown the lit run again, and never the effect's colour, in between.
        loop {
            let p = r.mock.try_next_packet(UPDATELEDS, Duration::from_secs(3)).await.expect("the lit run is sent again");
            assert_ne!(colors_of(&p), vec![[0x10, 0x20, 0x30]; 10], "the effect must not take over");
            if colors_of(&p) == lit_2_to_4() {
                break;
            }
        }
    }
    r.daemon.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------------------------------

impl Rig {
    /// Like `call`, with raw bytes as the body.
    async fn call_bytes(&self, method: Method, path: &str, body: Vec<u8>) -> (StatusCode, String) {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header("host", self.daemon.addr.to_string())
            .header("content-type", "application/octet-stream")
            .body(Body::from(body))
            .unwrap();
        let resp = self.router.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn show_picture(&self, name: &str) {
        let (s, b) = self.call(Method::PUT, "/api/effect", Some(json!({"id": "image", "params": {"image": name}}))).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    }
}

#[tokio::test]
async fn an_uploaded_picture_can_be_shown_replaced_and_deleted() {
    let mut r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;

    // A 1 x 1 picture covers the whole canvas, so every LED gets its colour.
    let (s, b) = r.call_bytes(Method::PUT, "/api/images/Sky?width=1&height=1", vec![0x10, 0x20, 0x30]).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let state = r.state();
    assert_eq!(state["images"], json!([{"name": "Sky", "width": 1, "height": 1, "frames": 1, "bytes": 3}]));

    r.show_picture("Sky").await;
    assert_eq!(r.state()["effect"]["id"], "image");
    expect_frame(&mut r.mock, 0, [0x10, 0x20, 0x30], 3).await;

    // The same name with other pixels replaces it, and the lights follow without any other change.
    let (s, b) = r.call_bytes(Method::PUT, "/api/images/Sky?width=1&height=1", vec![200, 100, 50]).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    expect_frame(&mut r.mock, 0, [200, 100, 50], 3).await;
    assert_eq!(r.state()["images"].as_array().unwrap().len(), 1);

    // Deleting it leaves the effect with nothing to show: dark.
    let (s, b) = r.call(Method::DELETE, "/api/images/Sky", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert!(r.state()["images"].as_array().unwrap().is_empty());
    expect_frame(&mut r.mock, 0, [0, 0, 0], 3).await;
    let (s, b) = r.call(Method::DELETE, "/api/images/Sky", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{b}");
    assert!(b.contains("no picture 'Sky'"), "{b}");

    // Choosing a picture that does not exist (yet) is accepted: it can be uploaded afterwards.
    r.show_picture("Later").await;
    let (s, _) = r.call_bytes(Method::PUT, "/api/images/Later?width=1&height=1", vec![1, 2, 3]).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    expect_frame(&mut r.mock, 0, [1, 2, 3], 3).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn an_animated_picture_cycles_through_its_frames() {
    let mut r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    // Red for 100 ms, then blue for 100 ms, as one upload.
    let (s, b) = r.call_bytes(Method::PUT, "/api/images/Blink?width=1&height=1&delays=100,100", vec![255, 0, 0, 0, 0, 255]).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(r.state()["images"][0]["frames"], 2);
    r.show_picture("Blink").await;
    expect_frame(&mut r.mock, 0, [255, 0, 0], 3).await;
    expect_frame(&mut r.mock, 0, [0, 0, 255], 3).await;
    expect_frame(&mut r.mock, 0, [255, 0, 0], 3).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn bad_uploads_are_refused_in_plain_words_and_keep_nothing() {
    let r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    let put = |path: &'static str, body: Vec<u8>| {
        let r = &r;
        async move { r.call_bytes(Method::PUT, path, body).await }
    };

    let (s, b) = put("/api/images/A?width=2&height=2", vec![0; 5]).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    assert!(b.contains("12 expected"), "{b}");
    let (s, b) = put("/api/images/A?width=0&height=1", vec![]).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    let (s, b) = put("/api/images/%20%20?width=1&height=1", vec![0; 3]).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    assert!(b.contains("1 to 40 characters"), "{b}");
    let (s, b) = put("/api/images/A?width=1&height=1&delays=fast", vec![0; 3]).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    assert!(b.contains("separated by commas"), "{b}");
    let (s, b) = put("/api/images/A?width=1&height=1&delays=10,10", vec![0; 3]).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "two delays need two frames: {b}");
    let (s, _) = put("/api/images/A?width=1", vec![0; 3]).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "a missing height");
    let (s, _) = put("/api/images/A?width=1&height=1&colour=red", vec![0; 3]).await;
    assert!(s.is_client_error(), "unknown query field: {s}");
    assert!(r.state()["images"].as_array().unwrap().is_empty(), "nothing was kept");

    // A picture over the size limit is refused as too large, whatever its claimed size.
    let (s, b) = put("/api/images/Huge?width=2000&height=2000&delays=1,1,1", vec![]).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE, "{b}");
    assert!(b.contains("smaller picture"), "{b}");
    let (s, _) = put("/api/images/Huge?width=1&height=1", vec![0; 25 * 1024 * 1024]).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE, "a body past the limit is not even read");

    // The 25th picture is refused; replacing one of the 24 is fine.
    for i in 0..24 {
        let (s, b) = put_name(&r, &format!("p{i}")).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    }
    let (s, b) = put_name(&r, "one too many").await;
    assert_eq!(s, StatusCode::CONFLICT, "{b}");
    assert!(b.contains("at most 24"), "{b}");
    let (s, _) = put_name(&r, "p3").await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    r.daemon.shutdown().await;
}

async fn put_name(r: &Rig, name: &str) -> (StatusCode, String) {
    let encoded = name.replace(' ', "%20");
    r.call_bytes(Method::PUT, &format!("/api/images/{encoded}?width=1&height=1"), vec![1, 2, 3]).await
}

#[tokio::test]
async fn pictures_survive_a_restart_when_settings_are_saved() {
    let dir = std::env::temp_dir().join(format!("openlumen-e2e-pictures-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let config = dir.join("config.json");
    let start = |mock_port: u16| {
        let cfg = Config {
            listen: "127.0.0.1:0".into(),
            fps: 60,
            device_fps: 60,
            backends: vec![BackendConfig::Openrgb { id: "rig".into(), host: "127.0.0.1".into(), port: mock_port }],
            ..Config::default()
        };
        let persist = Persist::new(Some(config.clone()), cfg);
        async move { Daemon::start(persist, StartOptions::default()).await.expect("daemon starts") }
    };
    let mut mock = MockServer::start(MockConfig::new(5, vec![TestController::strip()])).await;

    let daemon = start(mock.addr.port()).await;
    let router = api::router(daemon.app.clone(), Guard::new(&daemon.addr, &[]), None);
    let req = Request::builder()
        .method(Method::PUT)
        .uri("/api/images/Keep%20me?width=1&height=1")
        .header("host", daemon.addr.to_string())
        .body(Body::from(vec![7u8, 8, 9]))
        .unwrap();
    assert_eq!(router.clone().oneshot(req).await.unwrap().status(), StatusCode::NO_CONTENT);
    assert!(std::fs::read_dir(dir.join("images")).unwrap().flatten().any(|f| f.path().extension().is_some_and(|e| e == "olpic")));
    daemon.shutdown().await;

    // A new daemon on the same settings has the picture, and a saved picture effect shows it.
    let daemon = start(mock.addr.port()).await;
    let state: Value = serde_json::from_str(&api::state_json(&daemon.app)).unwrap();
    assert_eq!(state["images"][0]["name"], "Keep me");
    assert_eq!(daemon.app.pictures.library().list().len(), 1);
    daemon.shutdown().await;
    mock.drain_packets();

    // Deleting removes the file too.
    let daemon = start(mock.addr.port()).await;
    let router = api::router(daemon.app.clone(), Guard::new(&daemon.addr, &[]), None);
    let req = Request::builder()
        .method(Method::DELETE)
        .uri("/api/images/Keep%20me")
        .header("host", daemon.addr.to_string())
        .body(Body::empty())
        .unwrap();
    assert_eq!(router.oneshot(req).await.unwrap().status(), StatusCode::NO_CONTENT);
    assert_eq!(std::fs::read_dir(dir.join("images")).unwrap().flatten().count(), 0);
    daemon.shutdown().await;
    std::fs::remove_dir_all(&dir).unwrap();
}

// ---------------------------------------------------------------------------------------------
// Layers
// ---------------------------------------------------------------------------------------------

fn layer_ids(state: &Value) -> Vec<u64> {
    state["layers"].as_array().unwrap().iter().map(|l| l["id"].as_u64().unwrap()).collect()
}

impl Rig {
    async fn add_layer(&self, effect: &str) -> u64 {
        let (s, b) = self.call(Method::POST, "/api/layers", Some(json!({"effect": effect}))).await;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        serde_json::from_str::<Value>(&b).unwrap()["id"].as_u64().expect("the new layer's id")
    }

    async fn solid_layer(&self, layer: u64, hex: &str) {
        let (s, b) =
            self.call(Method::PUT, &format!("/api/effect?layer={layer}"), Some(json!({"id": "solid", "params": {"color": hex}}))).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    }

    async fn patch_layer(&self, layer: u64, body: Value) {
        let (s, b) = self.call(Method::PATCH, &format!("/api/layers/{layer}"), Some(body)).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    }
}

#[tokio::test]
async fn the_effect_is_the_bottom_layer_and_every_old_request_still_means_that() {
    let mut r = rig(vec![TestController::strip()]).await;
    let state = r.wait_state("connected", connected(1)).await;
    assert_eq!(state["layers"].as_array().unwrap().len(), 1, "one layer, as before");
    assert_eq!(state["layers"][0]["effect"]["id"], state["effect"]["id"]);
    assert_eq!(state["layers"][0]["blend"], "normal");
    assert_eq!(state["layers"][0]["opacity"], 1.0);
    assert_eq!(state["layers"][0]["enabled"], true);
    assert_eq!(state["layers"][0]["targets"], json!([]));

    r.solid("#102030").await;
    expect_frame(&mut r.mock, 0, [0x10, 0x20, 0x30], 3).await;
    let (s, b) = r.call(Method::PATCH, "/api/effect/params", Some(json!({"color": "#405060"}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    expect_frame(&mut r.mock, 0, [0x40, 0x50, 0x60], 3).await;
    assert_eq!(r.state()["layers"][0]["effect"]["values"]["color"], "#405060", "it was the bottom layer that changed");
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_layer_can_be_aimed_at_one_device() {
    let mut r = rig(vec![TestController::keyboard(), TestController::strip()]).await;
    r.wait_state("connected", connected(2)).await;
    r.solid("#0000ff").await;
    expect_frame(&mut r.mock, 0, [0, 0, 255], 10).await;
    expect_frame(&mut r.mock, 1, [0, 0, 255], 3).await;

    let top = r.add_layer("solid").await;
    r.solid_layer(top, "#ff0000").await;
    r.patch_layer(top, json!({"targets": ["rig:test-strip"]})).await;
    expect_frame(&mut r.mock, 1, [255, 0, 0], 3).await;
    r.mock.drain_packets();
    sleep(Duration::from_millis(250)).await;
    while let Some(p) = r.mock.try_next_packet(UPDATELEDS, Duration::from_millis(5)).await {
        if p.dev == 0 {
            assert_eq!(colors_of(&p), vec![[0, 0, 255]; 10], "the keyboard keeps the base layer only");
        }
    }
    let state = r.state();
    assert_eq!(state["layers"][1]["targets"], json!(["rig:test-strip"]));
    assert_eq!(state["effect"]["id"], state["layers"][0]["effect"]["id"], "the top-level effect is still the bottom layer");
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn blend_and_opacity_decide_how_layers_mix() {
    let mut r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    r.solid("#0000ff").await;
    let top = r.add_layer("solid").await;
    r.solid_layer(top, "#ff0000").await;
    expect_frame(&mut r.mock, 0, [255, 0, 0], 3).await;

    r.patch_layer(top, json!({"opacity": 0.5})).await;
    expect_frame(&mut r.mock, 0, [128, 0, 128], 3).await;
    r.patch_layer(top, json!({"blend": "add", "opacity": 1.0})).await;
    expect_frame(&mut r.mock, 0, [255, 0, 255], 3).await;
    r.patch_layer(top, json!({"blend": "multiply"})).await;
    expect_frame(&mut r.mock, 0, [0, 0, 0], 3).await;
    r.patch_layer(top, json!({"blend": "screen"})).await;
    expect_frame(&mut r.mock, 0, [255, 0, 255], 3).await;
    // Switching the layer off leaves only the base.
    r.patch_layer(top, json!({"enabled": false})).await;
    expect_frame(&mut r.mock, 0, [0, 0, 255], 3).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn layers_can_be_added_renamed_moved_and_removed() {
    let r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    let base = layer_ids(&r.state())[0];
    let b = r.add_layer("plasma").await;
    let c = r.add_layer("solid").await;
    assert_eq!(layer_ids(&r.state()), vec![base, b, c], "new layers go on top");
    assert_eq!(r.state()["layers"][1]["effect"]["id"], "plasma");
    assert_eq!((r.state()["layers"][1]["name"].as_str(), r.state()["layers"][2]["name"].as_str()), (Some("Layer 2"), Some("Layer 3")));

    r.patch_layer(c, json!({"name": "  Glow  "})).await;
    assert_eq!(r.state()["layers"][2]["name"], "Glow");

    let (s, body) = r.call(Method::POST, &format!("/api/layers/{c}/move"), Some(json!({"to": 0}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(layer_ids(&r.state()), vec![c, base, b]);
    assert_eq!(r.state()["effect"]["id"], "solid", "the bottom layer is whatever is at the bottom now");

    let (s, body) = r.call(Method::DELETE, &format!("/api/layers/{b}"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(layer_ids(&r.state()), vec![c, base]);
    assert!(r.daemon.app.persist.read(|cfg| cfg.layers.len()) == 2, "and the stack is saved");

    // Effect requests can name a layer, and a layer that is not there is a 404.
    let (s, body) = r.call(Method::PATCH, &format!("/api/effect/params?layer={base}"), Some(json!({"speed": 9}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{body}");
    let (s, body) = r.call(Method::PATCH, "/api/effect/params?layer=9999", Some(json!({"speed": 9}))).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{body}");
    assert!(body.contains("no layer 9999"), "{body}");
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn bad_layer_requests_are_refused_in_plain_words_and_change_nothing() {
    let r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    let base = layer_ids(&r.state())[0];
    let before = r.state()["layers"].clone();

    let (s, b) = r.call(Method::DELETE, &format!("/api/layers/{base}"), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    assert!(b.contains("at least one layer"), "{b}");
    let (s, b) = r.call(Method::DELETE, "/api/layers/9999", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{b}");
    let (s, b) = r.call(Method::POST, "/api/layers/9999/move", Some(json!({"to": 0}))).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{b}");
    let (s, b) = r.call(Method::POST, "/api/layers", Some(json!({"effect": "no_such_effect"}))).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{b}");
    assert!(b.contains("unknown effect"), "{b}");
    for bad in [
        json!({"blend": "dodge"}),
        json!({"name": "   "}),
        json!({"name": "x".repeat(41)}),
        json!({"opacity": "half"}),
        json!({"targets": (0..65).map(|i| format!("d{i}")).collect::<Vec<_>>()}),
        json!({"colour": "red"}),
    ] {
        let (s, b) = r.call(Method::PATCH, &format!("/api/layers/{base}"), Some(bad.clone())).await;
        assert!(s.is_client_error(), "{bad}: {s} {b}");
    }
    assert_eq!(r.state()["layers"], before, "nothing changed");

    // At most 16 layers.
    for _ in 1..16 {
        r.add_layer("solid").await;
    }
    let (s, b) = r.call(Method::POST, "/api/layers", Some(json!({"effect": "solid"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    assert!(b.contains("at most 16"), "{b}");
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_layer_aimed_at_a_device_reaches_all_its_parts() {
    let mut r = rig(vec![TestController::keyboard()]).await;
    r.wait_state("connected", connected(1)).await;
    r.solid("#0000ff").await;
    let (s, b) = r.call(Method::PUT, "/api/splits/rig:test-keyboard", Some(parts_body())).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    r.wait_state("two parts", |s| device(s, "rig:test-keyboard~keys").is_some()).await;

    let top = r.add_layer("solid").await;
    r.solid_layer(top, "#ff0000").await;
    // Aimed at the whole keyboard: both parts. Aimed at one part: only its LEDs; the other part
    // still has the base layer, which is aimed at every device.
    r.patch_layer(top, json!({"targets": ["rig:test-keyboard"]})).await;
    expect_frame(&mut r.mock, 0, [255, 0, 0], 10).await;
    r.patch_layer(top, json!({"targets": ["rig:test-keyboard~keys"]})).await;
    let mut want = vec![[255, 0, 0]; 5];
    want.extend(vec![[0, 0, 255]; 5]);
    expect_colours(&mut r.mock, 0, want).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_look_saves_the_whole_stack_and_an_old_look_is_one_layer() {
    let mut r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    r.solid("#0000ff").await;
    let top = r.add_layer("solid").await;
    r.solid_layer(top, "#ff0000").await;
    r.patch_layer(top, json!({"blend": "add", "opacity": 0.5, "name": "Glow", "targets": ["rig:test-strip"]})).await;
    expect_frame(&mut r.mock, 0, [128, 0, 255], 3).await;
    let (s, b) = r.call(Method::PUT, "/api/presets/Two%20layers", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(r.state()["presets"][0]["layers"], 2, "the list says how many layers a look has");

    // Take everything apart, then apply it: the stack comes back as it was.
    let (s, _) = r.call(Method::DELETE, &format!("/api/layers/{top}"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    r.solid("#00ff00").await;
    expect_frame(&mut r.mock, 0, [0, 255, 0], 3).await;
    let (s, b) = r.call(Method::POST, "/api/presets/Two%20layers/apply", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    expect_frame(&mut r.mock, 0, [128, 0, 255], 3).await;
    let state = r.state();
    assert_eq!(state["layers"].as_array().unwrap().len(), 2);
    assert_eq!((state["layers"][1]["name"].as_str(), state["layers"][1]["blend"].as_str()), (Some("Glow"), Some("add")));
    assert_eq!(state["layers"][1]["targets"], json!(["rig:test-strip"]));

    // A look saved before layers existed has no stack: it applies as one layer, and drops the others.
    r.daemon.app.persist.update(|c| {
        c.presets.insert(
            "Old".into(),
            lumen_daemon::config::PresetConfig {
                effect: lumen_daemon::config::EffectConfig {
                    id: "solid".into(),
                    params: [("color".to_string(), lumen_core::ParamValue::Text("#ffff00".into()))].into(),
                },
                ..Default::default()
            },
        );
    });
    let (s, b) = r.call(Method::POST, "/api/presets/Old/apply", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    expect_frame(&mut r.mock, 0, [255, 255, 0], 3).await;
    assert_eq!(r.state()["layers"].as_array().unwrap().len(), 1);
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn layers_survive_a_restart_and_an_old_settings_file_has_one() {
    let dir = std::env::temp_dir().join(format!("openlumen-e2e-layers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config.json");
    let mock = MockServer::start(MockConfig::new(5, vec![TestController::strip()])).await;
    let start = || {
        let mut cfg = Config::load(&config).unwrap();
        cfg.listen = "127.0.0.1:0".into();
        cfg.backends = vec![BackendConfig::Openrgb { id: "rig".into(), host: "127.0.0.1".into(), port: mock.addr.port() }];
        let persist = Persist::new(Some(config.clone()), cfg);
        async move { Daemon::start(persist, StartOptions::default()).await.expect("daemon starts") }
    };
    let state_of = |d: &Daemon| -> Value { serde_json::from_str(&api::state_json(&d.app)).unwrap() };

    // A settings file from before layers: just an effect. It becomes one layer.
    std::fs::write(&config, r##"{"effect": {"id": "solid", "params": {"color": "#123456"}}}"##).unwrap();
    let daemon = start().await;
    let state = state_of(&daemon);
    assert_eq!(state["layers"].as_array().unwrap().len(), 1);
    assert_eq!(state["layers"][0]["effect"]["values"]["color"], "#123456");

    // Add a layer and shut down; the next start has both.
    let router = api::router(daemon.app.clone(), Guard::new(&daemon.addr, &[]), None);
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/layers")
        .header("host", daemon.addr.to_string())
        .header("content-type", "application/json")
        .body(Body::from(r#"{"effect": "plasma"}"#))
        .unwrap();
    assert_eq!(router.oneshot(req).await.unwrap().status(), StatusCode::CREATED);
    daemon.shutdown().await;
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(saved["layers"].as_array().unwrap().len(), 2, "the stack is in the file");
    assert_eq!(saved["effect"]["id"], "solid", "and `effect` still says what the bottom layer is");

    let daemon = start().await;
    let state = state_of(&daemon);
    assert_eq!(state["layers"].as_array().unwrap().len(), 2);
    assert_eq!(state["layers"][1]["effect"]["id"], "plasma");
    daemon.shutdown().await;

    // A layer whose effect no longer exists is left out; the others stay.
    let mut cfg = Config::load(&config).unwrap();
    cfg.layers[1].effect.id = "effect_from_the_future".into();
    cfg.save(&config).unwrap();
    let daemon = start().await;
    let state = state_of(&daemon);
    assert_eq!(state["layers"].as_array().unwrap().len(), 1);
    assert_eq!(state["layers"][0]["effect"]["values"]["color"], "#123456");
    daemon.shutdown().await;
    std::fs::remove_dir_all(&dir).unwrap();
}

// ---------------------------------------------------------------------------------------------
// Sound
// ---------------------------------------------------------------------------------------------

impl Rig {
    async fn use_demo_sound(&self) {
        let (s, b) = self.call(Method::PUT, "/api/audio", Some(json!({"source": "demo"}))).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    }

    async fn show_effect(&self, id: &str, params: Value) {
        let (s, b) = self.call(Method::PUT, "/api/effect", Some(json!({"id": id, "params": params}))).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    }
}

/// The colours of the next few UPDATELEDS for device `dev` (first LED of each), up to `want` of them.
async fn first_leds(mock: &mut MockServer, dev: u32, want: usize, within: Duration) -> Vec<[u8; 3]> {
    let deadline = Instant::now() + within;
    let mut seen = Vec::new();
    while seen.len() < want {
        let left = deadline.saturating_duration_since(Instant::now());
        let Some(p) = mock.try_next_packet(UPDATELEDS, left).await else { break };
        if p.dev == dev {
            seen.push(colors_of(&p)[0]);
        }
    }
    seen
}

#[tokio::test]
async fn the_sound_effects_move_with_the_demo_sound_and_listening_stops_when_they_are_not_shown() {
    let mut r = rig(vec![TestController::strip()]).await;
    let state = r.wait_state("connected", connected(1)).await;
    assert_eq!(state["audio"]["active"], false, "nothing listens while no effect needs sound");
    assert_eq!(state["audio"]["source"], "system", "the default is the real sound");

    r.use_demo_sound().await;
    assert_eq!(r.state()["audio"]["source"], "demo");
    r.show_effect("audio_pulse", json!({"color": "#ffffff", "source": "volume", "smoothing": 0, "floor": 0})).await;
    let state = r.wait_state("listening", |s| s["audio"]["active"] == true).await;
    assert_eq!(state["audio"]["device"], "Demo sound");
    assert_eq!(state["audio"]["available"], true);

    // The whole canvas pulses with the music: over a second or two the strip's colour takes several values.
    r.mock.drain_packets();
    let seen = first_leds(&mut r.mock, 0, 60, Duration::from_secs(3)).await;
    assert!(seen.len() >= 10, "frames kept coming: {}", seen.len());
    let distinct: std::collections::BTreeSet<[u8; 3]> = seen.iter().copied().collect();
    assert!(distinct.len() >= 4, "the light moves with the sound, but saw only {distinct:?}");
    assert!(seen.iter().any(|c| c[0] > 40), "and gets bright: {seen:?}");

    // Switch to an effect that does not follow sound: listening stops, and the lights go back to ordinary.
    r.solid("#102030").await;
    r.wait_state("not listening", |s| s["audio"]["active"] == false).await;
    expect_frame(&mut r.mock, 0, [0x10, 0x20, 0x30], 3).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_layer_that_follows_sound_makes_it_listen_only_while_it_is_shown() {
    let r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    r.use_demo_sound().await;
    let top = r.add_layer("spectrum").await;
    r.wait_state("listening for the layer", |s| s["audio"]["active"] == true).await;
    assert_eq!(r.state()["layers"][1]["effect"]["audio"], true, "the state says which effects follow sound");
    assert_eq!(r.state()["layers"][0]["effect"]["audio"], false);

    r.patch_layer(top, json!({"enabled": false})).await;
    r.wait_state("not listening", |s| s["audio"]["active"] == false).await;
    r.patch_layer(top, json!({"enabled": true})).await;
    r.wait_state("listening again", |s| s["audio"]["active"] == true).await;
    let (s, b) = r.call(Method::DELETE, &format!("/api/layers/{top}"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    r.wait_state("not listening after the layer is gone", |s| s["audio"]["active"] == false).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn the_effect_list_says_which_effects_follow_sound() {
    let r = rig(vec![TestController::strip()]).await;
    let (s, b) = r.call(Method::GET, "/api/effects", None).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let effects: Vec<Value> = serde_json::from_str(&b).unwrap();
    let follows: Vec<(&str, bool)> = effects.iter().map(|e| (e["id"].as_str().unwrap(), e["audio"].as_bool().unwrap())).collect();
    assert!(follows.contains(&("spectrum", true)) && follows.contains(&("audio_pulse", true)), "{follows:?}");
    assert!(follows.contains(&("solid", false)) && follows.contains(&("image", false)));
    r.daemon.shutdown().await;
}

#[cfg(not(windows))]
#[tokio::test]
async fn the_real_sound_says_plainly_that_it_is_not_built_into_this_version() {
    let mut r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    r.show_effect("audio_pulse", json!({"smoothing": 0, "floor": 20})).await;
    let state = r.wait_state("a message", |s| s["audio"]["message"].is_string()).await;
    assert_eq!(state["audio"]["available"], false);
    assert_eq!(state["audio"]["active"], false);
    let message = state["audio"]["message"].as_str().unwrap();
    assert!(message.contains("Windows") && message.contains("Demo sound"), "{message}");
    // The effect is simply dark, whatever its minimum brightness.
    expect_frame(&mut r.mock, 0, [0, 0, 0], 3).await;

    // Choosing the demo sound makes the same effect work, and the message goes.
    r.use_demo_sound().await;
    let state = r.wait_state("listening to the demo", |s| s["audio"]["active"] == true).await;
    assert!(state["audio"]["message"].is_null(), "{state}");
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn the_sound_source_is_checked_and_remembered() {
    let r = rig(vec![TestController::strip()]).await;
    let (s, b) = r.call(Method::PUT, "/api/audio", Some(json!({"source": "microphone"}))).await;
    assert!(s.is_client_error(), "{s} {b}");
    let (s, _) = r.call(Method::PUT, "/api/audio", Some(json!({}))).await;
    assert!(s.is_client_error(), "a source is needed");
    let (s, _) = r.call(Method::PUT, "/api/audio", Some(json!({"source": "demo", "volume": 11}))).await;
    assert!(s.is_client_error(), "unknown fields are refused");
    assert_eq!(r.state()["audio"]["source"], "system", "nothing changed");
    r.use_demo_sound().await;
    assert_eq!(r.daemon.app.persist.read(|c| c.audio.source), lumen_daemon::audio::AudioSource::Demo, "and the choice is saved");
    r.daemon.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// Scripts
// ---------------------------------------------------------------------------------------------

impl Rig {
    async fn save_script(&self, name: &str, source: &str) -> Value {
        let path = format!("/api/scripts/{}", name.replace(' ', "%20"));
        let (s, b) = self.call(Method::PUT, &path, Some(json!({ "source": source }))).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        serde_json::from_str(&b).unwrap()
    }

    async fn run_script(&self, name: &str) {
        self.show_effect("script", json!({ "script": name })).await;
    }
}

fn script_problem(state: &Value, name: &str) -> Option<String> {
    state["scripts"].as_array()?.iter().find(|s| s["name"] == name)?["problem"].as_str().map(str::to_string)
}

const FILL: &str = "fn draw(g, f) { g.clear(rgb(10, 20, 30)); }";

#[tokio::test]
async fn a_script_runs_as_an_effect_and_an_edit_changes_the_lights_at_once() {
    let mut r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    let report = r.save_script("Fill", FILL).await;
    assert_eq!((report["ok"].clone(), report["mode"].clone()), (json!(true), json!("draw")));
    assert_eq!(r.state()["scripts"], json!([{"name": "Fill", "problem": null, "mode": "draw", "sound": false}]));

    r.run_script("Fill").await;
    assert_eq!(r.state()["effect"]["id"], "script");
    expect_frame(&mut r.mock, 0, [10, 20, 30], 3).await;

    // Saving a changed script is all it takes: no other request, the lights follow.
    r.save_script("Fill", "fn draw(g, f) { g.clear(rgb(40, 50, 60)); }").await;
    expect_frame(&mut r.mock, 0, [40, 50, 60], 3).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn the_settings_a_script_declares_become_the_layers_settings() {
    let mut r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    r.save_script("Dim", "// @param level \"Level\" number 0 10 5\nfn pixel(x, y, f) { rgb(f.param(\"level\") * 10.0, 0, 0) }").await;
    r.run_script("Dim").await;
    let state = r.state();
    let names: Vec<&str> =
        state["layers"][0]["effect"]["specs"].as_array().unwrap().iter().map(|s| s["property"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["script", "level"], "the settings are there as soon as the script is chosen");
    assert_eq!(state["layers"][0]["effect"]["specs"][0]["type"], "script");
    assert_eq!(state["effect"]["values"]["script"], "Dim");
    expect_frame(&mut r.mock, 0, [50, 0, 0], 3).await;

    let (s, b) = r.call(Method::PATCH, "/api/effect/params", Some(json!({"level": 8}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    expect_frame(&mut r.mock, 0, [80, 0, 0], 3).await;

    // Edit the script so it declares another setting: the settings in the state change without any request,
    // and the value that is still declared is kept.
    r.save_script("Dim", "// @param level \"Level\" number 0 10 5\n// @param tint \"Tint\" color #00ff00\nfn pixel(x, y, f) { rgb(f.param(\"level\") * 10.0, f.param(\"tint\").g, 0) }").await;
    let state = r
        .wait_state("the new setting", |s| {
            s["layers"][0]["effect"]["specs"].as_array().is_some_and(|specs| specs.iter().any(|p| p["property"] == "tint"))
        })
        .await;
    assert_eq!(state["layers"][0]["effect"]["values"]["level"], 8.0, "the old value was kept");
    assert_eq!(state["layers"][0]["effect"]["values"]["tint"], "#00ff00");
    expect_frame(&mut r.mock, 0, [80, 255, 0], 3).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_script_that_fails_shows_in_the_state_and_clears_when_fixed() {
    let mut r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    r.save_script("Oops", "fn draw(g, f) { g.clear(rgb(255, 0, 0)); nonsense(); }").await;
    r.run_script("Oops").await;
    let state = r.wait_state("the problem", |s| script_problem(s, "Oops").is_some()).await;
    let why = script_problem(&state, "Oops").unwrap();
    assert!(why.starts_with("line 1") && why.contains("nonsense"), "{why}");
    r.save_script("Oops", FILL).await;
    r.wait_state("fixed", |s| script_problem(s, "Oops").is_none()).await;
    expect_frame(&mut r.mock, 0, [10, 20, 30], 3).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_typo_while_editing_keeps_the_lights_going_and_says_where() {
    let mut r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    r.save_script("Live", "fn draw(g, f) { g.clear(rgb(255, 0, 0)); }").await;
    r.run_script("Live").await;
    expect_frame(&mut r.mock, 0, [255, 0, 0], 3).await;

    let report = r.save_script("Live", "fn draw(g, f) {\n  g.clear(rgb(0, 255, 0)\n}").await;
    assert_eq!(report["ok"], false);
    assert!(report["error"]["line"].as_u64().is_some() && report["error"]["column"].as_u64().is_some(), "{report}");
    let state = r.wait_state("the typo is reported", |s| script_problem(s, "Live").is_some_and(|p| p.starts_with("line "))).await;
    assert_eq!(state["scripts"][0]["mode"], Value::Null);
    r.mock.drain_packets();
    sleep(Duration::from_millis(250)).await;
    while let Some(p) = r.mock.try_next_packet(UPDATELEDS, Duration::from_millis(5)).await {
        assert_eq!(colors_of(&p), vec![[255, 0, 0]; 3], "still the last good version");
    }
    r.save_script("Live", "fn draw(g, f) { g.clear(rgb(0, 0, 255)); }").await;
    expect_frame(&mut r.mock, 0, [0, 0, 255], 3).await;
    r.wait_state("no problem", |s| script_problem(s, "Live").is_none()).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_script_can_be_checked_without_saving_and_the_examples_all_work() {
    let r = rig(vec![TestController::strip()]).await;
    let (s, b) = r.call(Method::POST, "/api/script-check", Some(json!({"source": "fn draw(g, f) {\n  let x = ;\n}"}))).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let report: Value = serde_json::from_str(&b).unwrap();
    assert_eq!((report["ok"].clone(), report["error"]["line"].clone()), (json!(false), json!(2)));
    assert!(r.state()["scripts"].as_array().unwrap().is_empty(), "checking keeps nothing");
    let (s, _) = r.call(Method::POST, "/api/script-check", Some(json!({"source": "x".repeat(70_000)}))).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);

    let (s, b) = r.call(Method::GET, "/api/script-examples", None).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let examples: Vec<Value> = serde_json::from_str(&b).unwrap();
    assert!(examples.len() >= 5);
    for e in &examples {
        let (s, b) = r.call(Method::POST, "/api/script-check", Some(json!({"source": e["source"]}))).await;
        assert_eq!(s, StatusCode::OK);
        let report: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(report["ok"], true, "{}: {report}", e["name"]);
        assert!(e["description"].as_str().is_some_and(|d| !d.is_empty()));
    }
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn the_script_api_refuses_what_does_not_fit_in_plain_words() {
    let r = rig(vec![TestController::strip()]).await;
    let (s, b) = r.call(Method::GET, "/api/scripts/Nothing", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{b}");
    assert!(b.contains("no script 'Nothing'"), "{b}");
    let (s, _) = r.call(Method::DELETE, "/api/scripts/Nothing", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, b) = r.call(Method::PUT, "/api/scripts/%20%20", Some(json!({"source": FILL}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{b}");
    assert!(b.contains("1 to 40 characters"), "{b}");
    let (s, _) = r.call(Method::PUT, "/api/scripts/Big", Some(json!({"source": "x".repeat(70_000)}))).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    let (s, _) = r.call(Method::PUT, "/api/scripts/Odd", Some(json!({"source": FILL, "run": true}))).await;
    assert!(s.is_client_error(), "unknown fields are refused");
    let (s, _) = r.call(Method::PUT, "/api/scripts/Odd", Some(json!({}))).await;
    assert!(s.is_client_error(), "a source is needed");
    assert!(r.state()["scripts"].as_array().unwrap().is_empty(), "nothing was kept");

    for i in 0..50 {
        r.save_script(&format!("s{i}"), FILL).await;
    }
    let (s, b) = r.call(Method::PUT, "/api/scripts/one%20too%20many", Some(json!({"source": FILL}))).await;
    assert_eq!(s, StatusCode::CONFLICT, "{b}");
    assert!(b.contains("at most 50"), "{b}");
    let (s, b) = r.call(Method::GET, "/api/scripts/s7", None).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(serde_json::from_str::<Value>(&b).unwrap()["source"], FILL);
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn only_a_script_that_reads_the_sound_makes_the_program_listen() {
    let mut r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    r.use_demo_sound().await;
    r.save_script("Quiet", FILL).await;
    r.run_script("Quiet").await;
    sleep(Duration::from_millis(200)).await;
    assert_eq!(r.state()["audio"]["active"], false, "a script that ignores the sound does not make anything listen");
    assert_eq!(r.state()["layers"][0]["effect"]["audio"], false);

    r.save_script("Quiet", "fn pixel(x, y, f) { rgb(f.level * 255.0, 0, 0) }").await;
    let state = r.wait_state("listening", |s| s["audio"]["active"] == true).await;
    assert_eq!(state["layers"][0]["effect"]["audio"], true, "and the state says this layer follows sound");
    assert_eq!(state["scripts"][0]["sound"], true);
    r.mock.drain_packets();
    let seen = first_leds(&mut r.mock, 0, 60, Duration::from_secs(3)).await;
    let distinct: std::collections::BTreeSet<[u8; 3]> = seen.iter().copied().collect();
    assert!(distinct.len() >= 4, "the lights move with the demo sound: {distinct:?}");

    r.save_script("Quiet", FILL).await;
    r.wait_state("not listening again", |s| s["audio"]["active"] == false).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn a_look_with_a_script_layer_brings_the_script_and_its_settings_back() {
    let mut r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    r.save_script("Dim", "// @param level \"Level\" number 0 10 5\nfn pixel(x, y, f) { rgb(f.param(\"level\") * 10.0, 0, 0) }").await;
    r.run_script("Dim").await;
    let (s, _) = r.call(Method::PATCH, "/api/effect/params", Some(json!({"level": 9}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    expect_frame(&mut r.mock, 0, [90, 0, 0], 3).await;
    let (s, b) = r.call(Method::PUT, "/api/presets/Script%20look", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");

    r.solid("#102030").await;
    expect_frame(&mut r.mock, 0, [0x10, 0x20, 0x30], 3).await;
    let (s, b) = r.call(Method::POST, "/api/presets/Script%20look/apply", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let state = r.state();
    assert_eq!((state["effect"]["id"].as_str(), state["effect"]["values"]["script"].as_str()), (Some("script"), Some("Dim")));
    assert_eq!(state["effect"]["values"]["level"], 9.0, "the setting came back with it");
    expect_frame(&mut r.mock, 0, [90, 0, 0], 3).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn deleting_a_script_that_is_in_use_darkens_the_layer_and_adding_it_back_restores_it() {
    let mut r = rig(vec![TestController::strip()]).await;
    r.wait_state("connected", connected(1)).await;
    r.save_script("Fill", FILL).await;
    r.run_script("Fill").await;
    expect_frame(&mut r.mock, 0, [10, 20, 30], 3).await;
    let (s, b) = r.call(Method::DELETE, "/api/scripts/Fill", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert!(r.state()["scripts"].as_array().unwrap().is_empty());
    expect_frame(&mut r.mock, 0, [0, 0, 0], 3).await;
    assert_eq!(r.state()["effect"]["values"]["script"], "Fill", "the layer still points at it");
    r.save_script("Fill", FILL).await;
    expect_frame(&mut r.mock, 0, [10, 20, 30], 3).await;
    r.daemon.shutdown().await;
}

#[tokio::test]
async fn scripts_and_the_layers_that_use_them_survive_a_restart() {
    let dir = std::env::temp_dir().join(format!("openlumen-e2e-scripts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config.json");
    let mut mock = MockServer::start(MockConfig::new(5, vec![TestController::strip()])).await;
    let port = mock.addr.port();
    let start = || {
        let mut cfg = Config::load(&config).unwrap();
        cfg.listen = "127.0.0.1:0".into();
        cfg.backends = vec![BackendConfig::Openrgb { id: "rig".into(), host: "127.0.0.1".into(), port }];
        let persist = Persist::new(Some(config.clone()), cfg);
        async move { Daemon::start(persist, StartOptions::default()).await.expect("daemon starts") }
    };
    let send = |daemon: &Daemon, method: Method, path: &str, body: Value| {
        let router = api::router(daemon.app.clone(), Guard::new(&daemon.addr, &[]), None);
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header("host", daemon.addr.to_string())
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        async move { router.oneshot(req).await.unwrap().status() }
    };

    std::fs::write(&config, "{}").unwrap();
    let daemon = start().await;
    let source = "// @param level \"Level\" number 0 10 5\nfn pixel(x, y, f) { rgb(f.param(\"level\") * 10.0, 0, 0) }";
    assert_eq!(send(&daemon, Method::PUT, "/api/scripts/My%20glow", json!({"source": source})).await, StatusCode::OK);
    assert_eq!(
        send(&daemon, Method::PUT, "/api/effect", json!({"id": "script", "params": {"script": "My glow"}})).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(send(&daemon, Method::PATCH, "/api/effect/params", json!({"level": 7})).await, StatusCode::NO_CONTENT);
    daemon.shutdown().await;
    assert!(std::fs::read_dir(dir.join("scripts")).unwrap().flatten().any(|f| f.path().extension().is_some_and(|e| e == "rhai")));

    // A new daemon: the script, the layer and the layer's setting are all back, and the lights show it.
    mock.drain_packets();
    let daemon = start().await;
    let state: Value = serde_json::from_str(&api::state_json(&daemon.app)).unwrap();
    assert_eq!(state["scripts"][0]["name"], "My glow");
    assert_eq!(state["effect"]["id"], "script");
    assert_eq!(state["effect"]["values"]["script"], "My glow");
    assert_eq!(state["effect"]["values"]["level"], 7.0, "the setting declared by the script was restored too");
    expect_frame(&mut mock, 0, [70, 0, 0], 3).await;
    daemon.shutdown().await;
    std::fs::remove_dir_all(&dir).unwrap();
}
