use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};
use tokio::task::JoinHandle;

use super::*;
use crate::backends::{lock, BackendStatus, StatusMap};

// ---- the messages ---------------------------------------------------------------------------

fn v(bytes: Vec<u8>) -> Value {
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn the_messages_are_the_ones_govee_documents() {
    assert_eq!(v(proto::scan_request()), json!({ "msg": { "cmd": "scan", "data": { "account_topic": "reserve" } } }));
    assert_eq!(v(proto::turn(false)), json!({ "msg": { "cmd": "turn", "data": { "value": 0 } } }));
    assert_eq!(v(proto::turn(true)), json!({ "msg": { "cmd": "turn", "data": { "value": 1 } } }));
    assert_eq!(v(proto::brightness(20)), json!({ "msg": { "cmd": "brightness", "data": { "value": 20 } } }));
    assert_eq!(v(proto::status_request()), json!({ "msg": { "cmd": "devStatus", "data": {} } }));
    assert_eq!(
        v(proto::color(Rgb::new(0, 12, 8))),
        json!({ "msg": { "cmd": "colorwc", "data": { "color": { "r": 0, "g": 12, "b": 8 }, "colorTemInKelvin": 0 } } })
    );
}

#[test]
fn brightness_and_temperature_are_kept_inside_the_documented_ranges() {
    assert_eq!(v(proto::brightness(0))["msg"]["data"]["value"], 1);
    assert_eq!(v(proto::brightness(250))["msg"]["data"]["value"], 100);
    let white = Rgb::new(9, 9, 9);
    assert_eq!(v(proto::colorwc(white, 100))["msg"]["data"]["colorTemInKelvin"], 2000);
    assert_eq!(v(proto::colorwc(white, 7200))["msg"]["data"]["colorTemInKelvin"], 7200);
    assert_eq!(v(proto::colorwc(white, 50_000))["msg"]["data"]["colorTemInKelvin"], 9000);
    assert_eq!(v(proto::colorwc(white, 0))["msg"]["data"]["colorTemInKelvin"], 0, "0 means: use the colour");
}

#[test]
fn the_answers_in_govees_guide_are_understood() {
    let scan = br#"{ "msg":{ "cmd":"scan", "data":{ "ip":"192.168.1.23", "device":"1F:80:C5:32:32:36:72:4E", "sku":"Hxxxx",
        "bleVersionHard":"3.01.01", "bleVersionSoft":"1.03.01", "wifiVersionHard":"1.00.10", "wifiVersionSoft":"1.02.03" } } }"#;
    assert_eq!(
        proto::parse(scan),
        Some(proto::Message::Found(proto::Found {
            ip: Ipv4Addr::new(192, 168, 1, 23),
            device: "1F:80:C5:32:32:36:72:4E".into(),
            sku: "Hxxxx".into()
        }))
    );
    let status = br#"{ "msg":{ "cmd":"devStatus", "data":{ "onOff":1, "brightness":100, "color":{ "r":255, "g":0, "b":0 }, "colorTemInKelvin":7200 } } }"#;
    assert_eq!(
        proto::parse(status),
        Some(proto::Message::Status(Status { on: true, brightness: 100, color: Rgb::new(255, 0, 0), kelvin: 7200 }))
    );
}

#[test]
fn things_that_are_not_answers_are_ignored() {
    let cases: [&[u8]; 14] = [
        b"",
        b"hello",
        b"\xff\xfe\x00",
        b"[]",
        b"{}",
        br#"{"msg":{"cmd":"scan","data":{"account_topic":"reserve"}}}"#, // another client's scan, not an answer
        br#"{"msg":{"cmd":"scan","data":{"ip":"not an ip","device":"AA","sku":"H1"}}}"#,
        br#"{"msg":{"cmd":"scan","data":{"ip":"1.2.3.4","device":"","sku":"H1"}}}"#,
        br#"{"msg":{"cmd":"scan","data":{"ip":"1.2.3.4","device":"!!!!","sku":"H1"}}}"#,
        br#"{"msg":{"cmd":"scan","data":{"ip":5,"device":"AA"}}}"#,
        br#"{"msg":{"cmd":"devStatus","data":{"onOff":2,"brightness":50,"color":{"r":1,"g":2,"b":3}}}}"#,
        br#"{"msg":{"cmd":"devStatus","data":{"onOff":1,"brightness":50,"color":{"r":1,"g":2,"b":300}}}}"#,
        br#"{"msg":{"cmd":"devStatus","data":{"onOff":1,"brightness":50}}}"#,
        br#"{"msg":{"cmd":"turn","data":{"value":1}}}"#,
    ];
    for case in cases {
        assert_eq!(proto::parse(case), None, "{}", String::from_utf8_lossy(case));
    }
    assert_eq!(proto::parse(&vec![b' '; 5000]), None, "an oversized datagram");
}

#[test]
fn what_an_answer_calls_itself_is_cleaned() {
    let scan = br#"{"msg":{"cmd":"scan","data":{"ip":"1.2.3.4","device":"AA:BB <script>","sku":"H61 99\n"}}}"#;
    let Some(proto::Message::Found(found)) = proto::parse(scan) else { panic!("not understood") };
    assert_eq!((found.device.as_str(), found.sku.as_str()), ("AA:BBscript", "H6199"));
}

#[test]
fn a_status_with_a_zero_brightness_or_a_missing_temperature_is_still_usable() {
    let low = br#"{"msg":{"cmd":"devStatus","data":{"onOff":0,"brightness":0,"color":{"r":1,"g":2,"b":3}}}}"#;
    assert_eq!(proto::parse(low), Some(proto::Message::Status(Status { on: false, brightness: 1, color: Rgb::new(1, 2, 3), kelvin: 0 })));
}

// ---- a pretend light ------------------------------------------------------------------------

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

/// A Govee light that speaks the documented messages over UDP on this machine.
struct Fake {
    ip: Ipv4Addr,
    device: String,
    log: Arc<Mutex<Vec<Value>>>,
    answer_scan: Arc<AtomicBool>,
    /// What it says to `devStatus`; `None` leaves the question unanswered.
    status: Arc<Mutex<Option<Value>>>,
    tasks: Vec<JoinHandle<()>>,
}

impl Fake {
    fn new(ip: Ipv4Addr, device: &str, sku: &str, control: UdpSocket, scan: Option<UdpSocket>) -> Self {
        let log: Arc<Mutex<Vec<Value>>> = Arc::default();
        let answer_scan = Arc::new(AtomicBool::new(true));
        let status: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(Some(json!({
            "onOff": 1, "brightness": 100, "color": { "r": 255, "g": 0, "b": 0 }, "colorTemInKelvin": 7200
        }))));
        let mut tasks = Vec::new();
        let (device_name, sku) = (device.to_string(), sku.to_string());
        let announcement = json!({ "msg": { "cmd": "scan", "data": {
            "ip": ip.to_string(), "device": device_name, "sku": sku,
            "bleVersionHard": "3.01.01", "bleVersionSoft": "1.03.01", "wifiVersionHard": "1.00.10", "wifiVersionSoft": "1.02.03"
        } } });
        if let Some(scan) = scan {
            let (answer_scan, announcement) = (answer_scan.clone(), announcement.clone());
            tasks.push(tokio::spawn(async move {
                let mut buffer = [0u8; 2048];
                while let Ok((n, from)) = scan.recv_from(&mut buffer).await {
                    let is_scan = serde_json::from_slice::<Value>(&buffer[..n]).is_ok_and(|m| m["msg"]["cmd"] == "scan");
                    if is_scan && answer_scan.load(Ordering::SeqCst) {
                        let _ = scan.send_to(announcement.to_string().as_bytes(), from).await;
                    }
                }
            }));
        }
        let (log2, status2) = (log.clone(), status.clone());
        tasks.push(tokio::spawn(async move {
            let mut buffer = [0u8; 2048];
            while let Ok((n, from)) = control.recv_from(&mut buffer).await {
                let Ok(message) = serde_json::from_slice::<Value>(&buffer[..n]) else { continue };
                let asks_status = message["msg"]["cmd"] == "devStatus";
                log2.lock().unwrap().push(message);
                if asks_status {
                    let data = status2.lock().unwrap().clone();
                    if let Some(data) = data {
                        let reply = json!({ "msg": { "cmd": "devStatus", "data": data } });
                        let _ = control.send_to(reply.to_string().as_bytes(), from).await;
                    }
                }
            }
        }));
        Fake { ip, device: device.to_string(), log, answer_scan, status, tasks }
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().iter().map(summary).collect()
    }

    fn clear(&self) {
        self.log.lock().unwrap().clear();
    }

    fn count(&self, prefix: &str) -> usize {
        self.log().iter().filter(|m| m.starts_with(prefix)).count()
    }

    fn hub_id(&self) -> String {
        format!("govee:{}", slug(&self.device))
    }

    /// Announces itself to the program without being asked, from its own address.
    async fn announce(&self, listen: u16, sku: &str) {
        let socket = UdpSocket::bind((self.ip, 0)).await.unwrap();
        let message = json!({ "msg": { "cmd": "scan", "data": { "ip": self.ip.to_string(), "device": self.device, "sku": sku } } });
        socket.send_to(message.to_string().as_bytes(), (Ipv4Addr::LOCALHOST, listen)).await.unwrap();
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.tasks.iter().for_each(JoinHandle::abort);
    }
}

fn free_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn fast() -> Timing {
    Timing {
        scan_every: Duration::from_millis(100),
        warmup: Duration::from_millis(20),
        forget_after: Duration::from_secs(60),
        min_interval: Duration::from_millis(20),
        refresh_every: Duration::from_secs(60),
        bind_retry: Duration::from_millis(100),
        restore_gap: Duration::from_millis(5),
    }
}

async fn eventually(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..500 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

async fn quiet() {
    tokio::time::sleep(Duration::from_millis(250)).await;
}

const LIGHT: &str = "1F:80:C5:32:32:36:72:4E";

/// The program under test, one pretend light at 127.0.0.1, and what is needed to drive both.
struct Rig {
    hub: Arc<Hub>,
    ports: GoveePorts,
    status: StatusMap,
    commands: mpsc::UnboundedSender<Control>,
    fps: watch::Sender<u32>,
    task: JoinHandle<()>,
    fake: Fake,
}

impl Rig {
    async fn start(timing: Timing, addresses: Vec<Ipv4Addr>) -> Rig {
        let scan = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let control = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let ports = GoveePorts {
            scan: scan.local_addr().unwrap().port(),
            listen: free_port(),
            control: control.local_addr().unwrap().port(),
            scan_to: Some(Ipv4Addr::LOCALHOST),
        };
        let fake = Fake::new(Ipv4Addr::LOCALHOST, LIGHT, "H6199", control, Some(scan));
        Self::around(fake, ports, timing, addresses)
    }

    fn around(fake: Fake, ports: GoveePorts, timing: Timing, addresses: Vec<Ipv4Addr>) -> Rig {
        let hub = Arc::new(Hub::new());
        let status: StatusMap = Arc::default();
        lock(&status).insert(
            "govee".into(),
            BackendStatus {
                id: "govee".into(),
                kind: "govee",
                state: State::Connecting,
                message: String::new(),
                devices: 0,
                address: None,
            },
        );
        let (changes, _keep) = tokio::sync::broadcast::channel(16);
        let handle = StatusHandle { id: "govee".into(), map: status.clone(), changes };
        let (commands, command_rx) = mpsc::unbounded_channel();
        let (fps, fps_rx) = watch::channel(30);
        let inputs = Inputs { fps: fps_rx, commands: command_rx };
        let task = tokio::spawn(run_with("govee".into(), addresses, ports.clone(), timing, hub.clone(), handle, inputs));
        Rig { hub, ports, status, commands, fps, task, fake }
    }

    fn state(&self) -> BackendStatus {
        lock(&self.status).get("govee").unwrap().clone()
    }

    fn device(&self) -> String {
        self.fake.hub_id()
    }

    /// Waits until the light is in the device list and has been asked about its state.
    async fn ready(&self) {
        eventually("the light to be found", || self.hub.get(&self.device()).is_some()).await;
        eventually("the light to be asked for its state", || self.fake.count("devStatus") >= 1).await;
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    fn push(&self, c: Rgb) {
        self.hub.push(&self.device(), &[c]);
    }

    async fn restore(&self) -> usize {
        let (done, answer) = tokio::sync::oneshot::channel();
        self.commands.send(Control::Restore(done)).unwrap();
        tokio::time::timeout(Duration::from_secs(3), answer).await.expect("the restore finished").unwrap()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// ---- finding lights -------------------------------------------------------------------------

#[tokio::test]
async fn a_light_that_answers_the_scan_becomes_a_device_with_one_led() {
    let rig = Rig::start(fast(), vec![]).await;
    rig.ready().await;
    let info = rig.hub.get(&rig.device()).unwrap();
    assert_eq!(rig.device(), "govee:1f-80-c5-32-32-36-72-4e");
    assert_eq!((info.name.as_str(), info.vendor.as_str(), info.kind.as_str()), ("Govee H6199 724E", "Govee", "light"));
    assert_eq!(info.leds.len(), 1);
    assert!(info.controller.is_none(), "a light has nothing to split");
    let st = rig.state();
    assert_eq!((st.state, st.devices, st.message.as_str()), (State::Connected, 1, "1 Govee light"));
}

#[tokio::test]
async fn with_no_lights_the_status_says_how_to_turn_lan_control_on() {
    let rig = Rig::start(fast(), vec![]).await;
    rig.fake.answer_scan.store(false, Ordering::SeqCst);
    eventually("the connection to listen", || rig.state().state == State::Connected).await;
    let st = rig.state();
    assert_eq!(st.devices, 0);
    assert!(st.message.contains("LAN switch"), "{}", st.message);
}

#[tokio::test]
async fn a_light_that_answers_again_is_not_added_twice() {
    let rig = Rig::start(fast(), vec![]).await;
    rig.ready().await;
    tokio::time::sleep(Duration::from_millis(350)).await; // several more scans
    assert_eq!(rig.hub.list().len(), 1);
    assert_eq!(rig.fake.count("devStatus"), 1, "it is asked for its state once, when it is found");
}

#[tokio::test]
async fn an_answer_that_names_another_address_is_not_believed() {
    let rig = Rig::start(fast(), vec![]).await;
    rig.fake.answer_scan.store(false, Ordering::SeqCst);
    eventually("the connection to listen", || rig.state().state == State::Connected).await;
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let lie = json!({ "msg": { "cmd": "scan", "data": { "ip": "10.1.2.3", "device": "AA:BB:CC:DD:EE:FF:00:11", "sku": "H1" } } });
    socket.send_to(lie.to_string().as_bytes(), (Ipv4Addr::LOCALHOST, rig.ports.listen)).await.unwrap();
    quiet().await;
    assert!(rig.hub.list().is_empty());
}

#[tokio::test]
async fn garbage_from_the_network_changes_nothing_and_does_not_stop_it() {
    let rig = Rig::start(fast(), vec![]).await;
    rig.fake.answer_scan.store(false, Ordering::SeqCst);
    eventually("the connection to listen", || rig.state().state == State::Connected).await;
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    for junk in [&b"hello"[..], &[0xff, 0xfe, 0x00], &[b'{'; 3000][..], br#"{"msg":{"cmd":"scan","data":{}}}"#] {
        socket.send_to(junk, (Ipv4Addr::LOCALHOST, rig.ports.listen)).await.unwrap();
    }
    quiet().await;
    assert!(rig.hub.list().is_empty());
    rig.fake.answer_scan.store(true, Ordering::SeqCst);
    eventually("a real answer to still work", || rig.hub.get(&rig.device()).is_some()).await;
}

#[tokio::test]
async fn at_most_sixty_four_lights_are_kept() {
    let rig = Rig::start(fast(), vec![]).await;
    rig.fake.answer_scan.store(false, Ordering::SeqCst);
    eventually("the connection to listen", || rig.state().state == State::Connected).await;
    for n in 0..70u8 {
        let ip = Ipv4Addr::new(127, 0, 1, n + 1);
        let socket = UdpSocket::bind((ip, 0)).await.unwrap();
        let message = json!({ "msg": { "cmd": "scan", "data": { "ip": ip.to_string(), "device": format!("AA:BB:CC:DD:EE:FF:00:{n:02X}"), "sku": "H1" } } });
        socket.send_to(message.to_string().as_bytes(), (Ipv4Addr::LOCALHOST, rig.ports.listen)).await.unwrap();
    }
    eventually("the lights to be kept", || rig.hub.list().len() >= MAX_LIGHTS).await;
    quiet().await;
    assert_eq!(rig.hub.list().len(), MAX_LIGHTS);
}

#[tokio::test]
async fn a_light_that_goes_quiet_leaves_the_list_and_comes_back() {
    let timing = Timing { forget_after: Duration::from_millis(400), ..fast() };
    let rig = Rig::start(timing, vec![]).await;
    rig.ready().await;
    rig.fake.answer_scan.store(false, Ordering::SeqCst);
    eventually("the light to be dropped", || rig.hub.list().is_empty()).await;
    assert_eq!(rig.state().devices, 0);
    rig.fake.answer_scan.store(true, Ordering::SeqCst);
    eventually("the light to come back", || rig.hub.get(&rig.device()).is_some()).await;
    assert_eq!(rig.state().devices, 1);
}

#[tokio::test]
async fn a_light_named_by_address_is_found_without_the_scan_and_then_by_its_identity() {
    let scan = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let control = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let ports = GoveePorts {
        scan: scan.local_addr().unwrap().port(),
        listen: free_port(),
        control: control.local_addr().unwrap().port(),
        scan_to: Some(Ipv4Addr::LOCALHOST),
    };
    let fake = Fake::new(Ipv4Addr::LOCALHOST, LIGHT, "H6199", control, Some(scan));
    fake.answer_scan.store(false, Ordering::SeqCst);
    let rig = Rig::around(fake, ports, fast(), vec![Ipv4Addr::LOCALHOST]);
    eventually("the named light", || rig.hub.get("govee:ip-127-0-0-1").is_some()).await;
    let info = rig.hub.get("govee:ip-127-0-0-1").unwrap();
    assert_eq!((info.name.as_str(), info.leds.len()), ("Govee 127.0.0.1", 1));
    // It now answers the scan too: the same light is known by its identity, once.
    rig.fake.answer_scan.store(true, Ordering::SeqCst);
    eventually("the light to be known by its identity", || rig.hub.get(&rig.device()).is_some()).await;
    assert_eq!(rig.hub.list().len(), 1);
    assert!(rig.hub.get("govee:ip-127-0-0-1").is_none());
}

#[tokio::test]
async fn when_the_listening_port_is_taken_it_says_so_and_recovers() {
    let blocker = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let scan = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let control = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let ports = GoveePorts {
        scan: scan.local_addr().unwrap().port(),
        listen: blocker.local_addr().unwrap().port(),
        control: control.local_addr().unwrap().port(),
        scan_to: Some(Ipv4Addr::LOCALHOST),
    };
    let fake = Fake::new(Ipv4Addr::LOCALHOST, LIGHT, "H6199", control, Some(scan));
    let rig = Rig::around(fake, ports, fast(), vec![]);
    eventually("the error", || rig.state().state == State::Error).await;
    let message = rig.state().message;
    assert!(message.contains("cannot listen on UDP port") && message.contains("retrying"), "{message}");
    drop(blocker);
    eventually("it to recover", || rig.state().state == State::Connected).await;
    eventually("the light", || rig.hub.get(&rig.device()).is_some()).await;
}

// ---- sending colours ------------------------------------------------------------------------

#[tokio::test]
async fn the_first_colour_turns_the_light_on_sets_its_brightness_and_sends_the_colour() {
    let rig = Rig::start(fast(), vec![]).await;
    rig.ready().await;
    assert_eq!(rig.fake.log(), ["devStatus"], "it asks before it changes anything");
    rig.push(Rgb::new(255, 0, 0));
    eventually("the colour", || rig.fake.count("colorwc") == 1).await;
    assert_eq!(rig.fake.log(), ["devStatus", "turn 1", "brightness 100", "colorwc 255,0,0,0"]);
}

#[tokio::test]
async fn after_that_only_a_changed_colour_is_sent_and_black_turns_the_light_off() {
    let rig = Rig::start(fast(), vec![]).await;
    rig.ready().await;
    rig.push(Rgb::new(255, 0, 0));
    eventually("red", || rig.fake.count("colorwc") == 1).await;
    rig.fake.clear();

    rig.push(Rgb::new(0, 255, 0));
    eventually("green", || rig.fake.count("colorwc") == 1).await;
    assert_eq!(rig.fake.log(), ["colorwc 0,255,0,0"], "no turn, no brightness again");
    rig.fake.clear();

    rig.push(Rgb::BLACK);
    eventually("off", || rig.fake.count("turn") == 1).await;
    quiet().await;
    assert_eq!(rig.fake.log(), ["turn 0"], "black does not send a colour");
    rig.fake.clear();

    rig.push(Rgb::new(0, 0, 255));
    eventually("blue", || rig.fake.count("colorwc") == 1).await;
    assert_eq!(rig.fake.log(), ["turn 1", "colorwc 0,0,255,0"], "on again, with the colour");
}

#[tokio::test]
async fn a_light_is_not_flooded_and_the_newest_colour_wins() {
    let timing = Timing { min_interval: Duration::from_millis(200), ..fast() };
    let rig = Rig::start(timing, vec![]).await;
    rig.ready().await;
    for n in 1..=30u8 {
        rig.push(Rgb::new(n, 0, 0));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let colours: Vec<String> = rig.fake.log().into_iter().filter(|m| m.starts_with("colorwc")).collect();
    assert!(colours.len() <= 4, "30 changes in 150 ms became {} messages: {colours:?}", colours.len());
    assert_eq!(colours.last().unwrap(), "colorwc 30,0,0,0", "the last colour must arrive");
}

#[tokio::test]
async fn the_engines_device_rate_can_make_it_slower_still() {
    let rig = Rig::start(fast(), vec![]).await;
    rig.fps.send_replace(2); // two updates a second
    rig.ready().await;
    for n in 1..=10u8 {
        rig.push(Rgb::new(n, 0, 0));
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(rig.fake.count("colorwc") <= 2, "{:?}", rig.fake.log());
}

#[tokio::test]
async fn the_same_colour_is_sent_again_now_and_then_so_a_lost_message_mends() {
    let timing = Timing { refresh_every: Duration::from_millis(150), ..fast() };
    let rig = Rig::start(timing, vec![]).await;
    rig.ready().await;
    rig.push(Rgb::new(10, 20, 30));
    tokio::time::sleep(Duration::from_millis(700)).await;
    let colours = rig.fake.log().into_iter().filter(|m| m == "colorwc 10,20,30,0").count();
    assert!(colours >= 3, "only {colours} times: {:?}", rig.fake.log());
    assert_eq!(rig.fake.count("turn"), 1, "turned on once, not again with every repeat");
    assert_eq!(rig.fake.count("brightness"), 1);
}

#[tokio::test]
async fn a_light_that_is_off_is_told_so_again_now_and_then_too() {
    let timing = Timing { refresh_every: Duration::from_millis(150), ..fast() };
    let rig = Rig::start(timing, vec![]).await;
    rig.ready().await;
    rig.push(Rgb::new(5, 5, 5));
    eventually("on", || rig.fake.count("colorwc") == 1).await;
    rig.push(Rgb::BLACK);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(rig.fake.count("turn 0") >= 3, "{:?}", rig.fake.log());
}

// ---- putting it back ------------------------------------------------------------------------

#[tokio::test]
async fn at_shutdown_a_changed_light_gets_its_old_state_back() {
    let rig = Rig::start(fast(), vec![]).await;
    *rig.fake.status.lock().unwrap() =
        Some(json!({ "onOff": 0, "brightness": 40, "color": { "r": 1, "g": 2, "b": 3 }, "colorTemInKelvin": 0 }));
    rig.ready().await;
    rig.push(Rgb::new(255, 0, 0));
    eventually("the colour", || rig.fake.count("colorwc") == 1).await;
    rig.fake.clear();

    assert_eq!(rig.restore().await, 1);
    eventually("the three restore messages", || rig.fake.log().len() >= 3).await;
    assert_eq!(rig.fake.log(), ["brightness 40", "colorwc 1,2,3,0", "turn 0"], "brightness, colour, then on or off");

    // Nothing more is sent: a colour now would take the light over again.
    rig.fake.clear();
    rig.push(Rgb::new(0, 255, 0));
    quiet().await;
    assert!(rig.fake.log().is_empty(), "{:?}", rig.fake.log());
}

#[tokio::test]
async fn a_light_that_was_showing_a_colour_temperature_gets_that_back() {
    let rig = Rig::start(fast(), vec![]).await;
    *rig.fake.status.lock().unwrap() =
        Some(json!({ "onOff": 1, "brightness": 80, "color": { "r": 255, "g": 147, "b": 41 }, "colorTemInKelvin": 3000 }));
    rig.ready().await;
    rig.push(Rgb::new(0, 0, 255));
    eventually("the colour", || rig.fake.count("colorwc") == 1).await;
    rig.fake.clear();
    assert_eq!(rig.restore().await, 1);
    eventually("the three restore messages", || rig.fake.log().len() >= 3).await;
    assert_eq!(rig.fake.log(), ["brightness 80", "colorwc 255,147,41,3000", "turn 1"]);
}

#[tokio::test]
async fn a_light_that_was_never_changed_is_left_alone() {
    let rig = Rig::start(fast(), vec![]).await;
    rig.ready().await;
    rig.fake.clear();
    assert_eq!(rig.restore().await, 0);
    quiet().await;
    assert!(rig.fake.log().is_empty());
}

#[tokio::test]
async fn a_light_that_never_said_how_it_was_cannot_be_put_back() {
    let rig = Rig::start(fast(), vec![]).await;
    *rig.fake.status.lock().unwrap() = None;
    rig.ready().await;
    rig.push(Rgb::new(255, 0, 0));
    eventually("the colour", || rig.fake.count("colorwc") == 1).await;
    rig.fake.clear();
    assert_eq!(rig.restore().await, 0, "nothing to put back, and nothing made up");
    assert!(rig.fake.log().is_empty());
}

#[tokio::test]
async fn a_light_that_went_away_and_came_back_keeps_the_state_it_first_had() {
    let timing = Timing { forget_after: Duration::from_millis(400), ..fast() };
    let rig = Rig::start(timing, vec![]).await;
    *rig.fake.status.lock().unwrap() =
        Some(json!({ "onOff": 0, "brightness": 40, "color": { "r": 1, "g": 2, "b": 3 }, "colorTemInKelvin": 0 }));
    rig.ready().await;
    rig.push(Rgb::new(255, 0, 0));
    eventually("the colour", || rig.fake.count("colorwc") == 1).await;

    rig.fake.answer_scan.store(false, Ordering::SeqCst);
    eventually("the light to be dropped", || rig.hub.list().is_empty()).await;
    // It says it is red now (that is our doing), but that must not be taken for how it was.
    *rig.fake.status.lock().unwrap() =
        Some(json!({ "onOff": 1, "brightness": 100, "color": { "r": 255, "g": 0, "b": 0 }, "colorTemInKelvin": 0 }));
    rig.fake.answer_scan.store(true, Ordering::SeqCst);
    eventually("the light to come back", || rig.hub.get(&rig.device()).is_some()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    rig.fake.clear();

    assert_eq!(rig.restore().await, 1);
    eventually("the three restore messages", || rig.fake.log().len() >= 3).await;
    assert_eq!(rig.fake.log(), ["brightness 40", "colorwc 1,2,3,0", "turn 0"]);
}

#[tokio::test]
async fn locating_leds_does_not_apply_to_a_light_and_is_ignored() {
    let rig = Rig::start(fast(), vec![]).await;
    rig.ready().await;
    rig.commands.send(Control::Locate { controller: "x".into(), spec: None }).unwrap();
    quiet().await;
    assert_eq!(rig.fake.log(), ["devStatus"]);
    assert_eq!(rig.state().state, State::Connected);
}

// ---- several lights ------------------------------------------------------------------------

#[tokio::test]
async fn several_lights_each_get_their_own_colour() {
    let rig = Rig::start(fast(), vec![]).await;
    let second = Fake::new(
        Ipv4Addr::new(127, 0, 0, 2),
        "AA:BB:CC:DD:EE:FF:00:22",
        "H6008",
        UdpSocket::bind((Ipv4Addr::new(127, 0, 0, 2), rig.ports.control)).await.unwrap(),
        None,
    );
    rig.ready().await;
    second.announce(rig.ports.listen, "H6008").await;
    eventually("the second light", || rig.hub.get(&second.hub_id()).is_some()).await;
    assert_eq!(rig.hub.get(&second.hub_id()).unwrap().name, "Govee H6008 0022");

    rig.push(Rgb::new(255, 0, 0));
    rig.hub.push(&second.hub_id(), &[Rgb::new(0, 0, 255)]);
    eventually("both colours", || rig.fake.count("colorwc") == 1 && second.count("colorwc") == 1).await;
    assert!(rig.fake.log().contains(&"colorwc 255,0,0,0".to_string()));
    assert!(second.log().contains(&"colorwc 0,0,255,0".to_string()));
    assert_eq!(rig.state().devices, 2);
    assert_eq!(rig.state().message, "2 Govee lights");
}
