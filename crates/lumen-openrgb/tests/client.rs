mod common;

use std::time::Duration;

use common::*;
use lumen_core::Rgb;
use lumen_openrgb::{parse_controller, Client, ConnectOptions, Error, Event, ZoneType};

fn fast() -> ConnectOptions {
    ConnectOptions { version_timeout: Duration::from_millis(300), request_timeout: Duration::from_millis(500), ..ConnectOptions::default() }
}

async fn connect(srv: &MockServer) -> Client {
    Client::connect_with(srv.addr, "openlumen-test", fast()).await.expect("connect")
}

#[tokio::test]
async fn newer_server_is_downgraded_to_protocol_5_and_fully_parsed() {
    let srv = MockServer::start(MockConfig::new(6, vec![TestController::keyboard()])).await;
    let client = connect(&srv).await;
    assert_eq!(client.protocol_version(), 5);
    assert_eq!(client.server_protocol_version(), 6, "the server's own answer is kept, uncapped");
    assert_eq!(client.controller_count().await.unwrap(), 1);

    let raw = client.controller_raw(0).await.unwrap();
    assert_eq!(parse_controller(0, &raw, 5).unwrap(), client.controller(0).await.unwrap(), "raw bytes parse to the same device");

    let c = client.controller(0).await.unwrap();
    assert_eq!(c.index, 0);
    assert_eq!(c.name, "Test Keyboard");
    assert_eq!(c.vendor, "ACME");
    assert_eq!(c.device_type.name(), "keyboard");
    assert_eq!(c.serial, "SERIAL");
    assert_eq!(c.leds.len(), 10);
    assert_eq!(c.colors.len(), 10);
    assert_eq!(c.colors[0], Rgb::new(1, 2, 3));
    assert_eq!(c.colors[1], Rgb::new(2, 4, 6));
    assert_eq!(c.led_display_names, vec!["Key 0", "Key 1"]);
    assert_eq!(c.flags, 0x1234);

    assert_eq!(c.modes.len(), 2);
    assert_eq!(c.active_mode, 1);
    assert!(c.needs_custom_mode(), "active mode 'Static' is not per-LED");
    assert_eq!(c.modes[0].brightness_max, 100);
    assert_eq!(c.modes[0].brightness, 50);
    assert_eq!(c.modes[1].colors, vec![Rgb::new(0, 0, 255)]);

    assert_eq!(c.zones.len(), 3);
    let keys = &c.zones[0];
    assert_eq!((keys.zone_type, keys.start_idx, keys.leds_count), (ZoneType::Matrix, 0, 5));
    let m = keys.matrix.as_ref().unwrap();
    assert_eq!((m.height, m.width), (2, 3));
    assert_eq!(m.map, vec![0, 1, 2, 3, u32::MAX, 4]);
    assert_eq!((c.zones[1].zone_type, c.zones[1].start_idx), (ZoneType::Single, 5));
    let edge = &c.zones[2];
    assert_eq!((edge.zone_type, edge.start_idx, edge.flags), (ZoneType::Linear, 6, 0x2));
    assert_eq!(edge.segments.len(), 2);
    assert_eq!((edge.segments[1].name.as_str(), edge.segments[1].start_idx), ("Right", 2));
}

#[tokio::test]
async fn older_server_wins_the_negotiation() {
    let srv = MockServer::start(MockConfig::new(3, vec![TestController::keyboard()])).await;
    let client = connect(&srv).await;
    assert_eq!(client.protocol_version(), 3);
    let c = client.controller(0).await.unwrap();
    assert_eq!(c.vendor, "ACME");
    assert_eq!(c.modes[0].brightness, 50, "protocol 3 carries brightness");
    assert!(c.zones.iter().all(|z| z.segments.is_empty()), "segments arrived in protocol 4");
    assert!(c.led_display_names.is_empty());
    assert_eq!(c.flags, 0);
    assert_eq!(c.zones[2].start_idx, 6);
}

#[tokio::test]
async fn protocol_2_has_vendor_but_no_brightness() {
    let srv = MockServer::start(MockConfig::new(2, vec![TestController::keyboard()])).await;
    let client = connect(&srv).await;
    assert_eq!(client.protocol_version(), 2);
    let c = client.controller(0).await.unwrap();
    assert_eq!(c.vendor, "ACME");
    assert_eq!((c.modes[0].brightness_min, c.modes[0].brightness_max, c.modes[0].brightness), (0, 0, 0));
    assert_eq!(c.modes[0].speed_max, 10);
    assert_eq!(c.leds.len(), 10);
}

#[tokio::test]
async fn server_that_never_answers_the_version_request_is_protocol_0() {
    let mut cfg = MockConfig::new(5, vec![TestController::keyboard()]);
    cfg.answer_version = false;
    let srv = MockServer::start(cfg).await;
    let client = connect(&srv).await;
    assert_eq!(client.protocol_version(), 0);
    assert_eq!(client.server_protocol_version(), 0, "a silent server counts as protocol 0");
    let c = client.controller(0).await.unwrap();
    assert_eq!(c.name, "Test Keyboard");
    assert_eq!(c.vendor, "", "protocol 0 has no vendor field");
    assert_eq!(c.leds.len(), 10);
}

#[tokio::test]
async fn controller_data_request_carries_our_protocol_version() {
    let mut srv = MockServer::start(MockConfig::new(6, vec![TestController::keyboard()])).await;
    let client = connect(&srv).await;
    client.controller(0).await.unwrap();
    // `next_packet` skips packets that arrived earlier, so read them in arrival order.
    let hello = srv.next_packet(40).await;
    assert_eq!(hello.payload, 5u32.to_le_bytes());
    let p = srv.next_packet(1).await;
    assert_eq!(p.payload, 5u32.to_le_bytes());
}

#[tokio::test]
async fn client_name_is_nul_terminated() {
    let mut srv = MockServer::start(MockConfig::new(5, vec![])).await;
    let _client = connect(&srv).await;
    assert_eq!(srv.next_packet(50).await.payload, b"openlumen-test\0");
}

#[tokio::test]
async fn update_leds_wire_format() {
    let mut srv = MockServer::start(MockConfig::new(5, vec![TestController::strip()])).await;
    let client = connect(&srv).await;
    client.update_leds(0, &[Rgb::new(255, 0, 0), Rgb::new(0, 255, 0), Rgb::new(0, 0, 255)]).await.unwrap();
    let p = srv.next_packet(1050).await;
    assert_eq!(p.dev, 0);
    assert_eq!(p.size, 18);
    let mut expected = Vec::new();
    expected.extend_from_slice(&18u32.to_le_bytes()); // total payload size, must equal the header size
    expected.extend_from_slice(&3u16.to_le_bytes());
    expected.extend_from_slice(&[255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0]);
    assert_eq!(p.payload, expected);
}

#[tokio::test]
async fn zone_and_single_led_packets() {
    let mut srv = MockServer::start(MockConfig::new(5, vec![TestController::strip()])).await;
    let client = connect(&srv).await;
    client.update_zone_leds(0, 2, &[Rgb::new(9, 8, 7)]).await.unwrap();
    let z = srv.next_packet(1051).await;
    assert_eq!(z.size as usize, z.payload.len());
    assert_eq!(&z.payload[0..4], &(z.payload.len() as u32).to_le_bytes());
    assert_eq!(&z.payload[4..8], &2u32.to_le_bytes());
    assert_eq!(&z.payload[8..10], &1u16.to_le_bytes());
    assert_eq!(&z.payload[10..], &[9, 8, 7, 0]);

    client.update_single_led(0, 1, Rgb::new(1, 2, 3)).await.unwrap();
    let s = srv.next_packet(1052).await;
    assert_eq!(s.size, 8, "the server rejects anything but exactly 8 bytes");
    assert_eq!(s.payload, vec![1, 0, 0, 0, 1, 2, 3, 0]);
}

#[tokio::test]
async fn set_custom_mode_has_no_payload() {
    let mut srv = MockServer::start(MockConfig::new(5, vec![TestController::keyboard()])).await;
    let client = connect(&srv).await;
    client.set_custom_mode(0).await.unwrap();
    let p = srv.next_packet(1100).await;
    assert_eq!((p.dev, p.size), (0, 0));
}

#[tokio::test]
async fn device_list_update_is_reported_as_an_event() {
    let srv = MockServer::start(MockConfig::new(5, vec![])).await;
    let client = connect(&srv).await;
    let mut events = client.subscribe();
    srv.notify_device_list_updated();
    let ev = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
    assert_eq!(ev, Event::DeviceListUpdated);
}

#[tokio::test]
async fn hang_up_is_reported_and_later_writes_fail() {
    let srv = MockServer::start(MockConfig::new(5, vec![TestController::strip()])).await;
    let client = connect(&srv).await;
    let mut events = client.subscribe();
    srv.disconnect_all();
    let ev = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
    assert_eq!(ev, Event::Disconnected);
    assert!(client.is_closed());
    assert!(matches!(client.update_leds(0, &[Rgb::BLACK]).await, Err(Error::Disconnected)));
}

#[tokio::test]
async fn concurrent_requests_get_their_own_replies() {
    let srv = MockServer::start(MockConfig::new(5, vec![TestController::keyboard(), TestController::strip()])).await;
    let client = connect(&srv).await;
    let (a, b) = tokio::join!(client.controller(0), client.controller(1));
    assert_eq!(a.unwrap().name, "Test Keyboard");
    assert_eq!(b.unwrap().name, "Test Strip");
    let all = client.controllers().await.unwrap();
    assert_eq!(all.iter().map(|c| c.index).collect::<Vec<_>>(), vec![0, 1]);
}

#[tokio::test]
async fn unsolicited_packets_do_not_disturb_requests() {
    let srv = MockServer::start(MockConfig::new(5, vec![TestController::strip()])).await;
    let client = connect(&srv).await;
    srv.send_raw(lumen_openrgb::proto::encode_packet(0, 51, b"server\0"));
    srv.send_raw(lumen_openrgb::proto::encode_packet(0, 9999, &[1, 2, 3]));
    assert_eq!(client.controller_count().await.unwrap(), 1);
}

#[tokio::test]
async fn silent_server_times_out_instead_of_hanging() {
    let mut cfg = MockConfig::new(5, vec![TestController::strip()]);
    cfg.ignore_requests = true;
    let srv = MockServer::start(cfg).await;
    let client = connect(&srv).await;
    assert!(matches!(client.controller_count().await, Err(Error::Timeout)));
    // The connection is still usable for writes afterwards.
    assert!(client.update_leds(0, &[Rgb::BLACK]).await.is_ok());
}

#[tokio::test]
async fn connect_failure_is_an_error_not_a_hang() {
    // Port 1 on loopback is closed.
    let res = Client::connect_with(("127.0.0.1", 1), "x", fast()).await;
    assert!(res.is_err());
}

#[test]
fn every_truncation_of_valid_data_is_an_error_never_a_panic() {
    for version in 0..=5u32 {
        let data = TestController::keyboard().serialize(version);
        assert!(parse_controller(0, &data, version).is_ok(), "full data must parse at protocol {version}");
        for cut in 0..data.len() {
            let mut part = data[..cut].to_vec();
            if cut >= 4 {
                // Keep the declared size consistent so the field readers are what get exercised.
                part[0..4].copy_from_slice(&(cut as u32).to_le_bytes());
            }
            assert!(parse_controller(0, &part, version).is_err(), "cut at {cut} of {} (protocol {version})", data.len());
        }
    }
}

#[test]
fn protocol_6_is_refused_explicitly() {
    let data = TestController::keyboard().serialize(5);
    assert!(parse_controller(0, &data, 6).is_err());
}

#[tokio::test]
async fn dropping_the_last_client_closes_the_connection() {
    let srv = MockServer::start(MockConfig::new(5, vec![TestController::strip()])).await;
    let client = connect(&srv).await;
    let clone = client.clone();
    let mut events = client.subscribe();
    drop(client);
    assert!(!clone.is_closed(), "a clone keeps the connection open");
    drop(clone);
    // The reader task held the last reference to the shared state; once it is gone the
    // event channel closes, which proves the socket was released.
    let ev = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.expect("connection was not torn down");
    assert!(matches!(ev, Err(tokio::sync::broadcast::error::RecvError::Closed)), "{ev:?}");
}

#[tokio::test]
async fn batch_update_sends_one_packet_per_device_and_sync_waits_for_the_server() {
    let mut srv = MockServer::start(MockConfig::new(5, vec![TestController::strip(), TestController::strip()])).await;
    let client = connect(&srv).await;
    let red = [Rgb::new(255, 0, 0); 3];
    let blue = [Rgb::new(0, 0, 255); 3];
    client.update_leds_batch(&[(0, &red[..]), (1, &blue[..])]).await.unwrap();
    client.sync().await.unwrap();

    let a = srv.next_packet(1050).await;
    let b = srv.next_packet(1050).await;
    assert_eq!((a.dev, b.dev), (0, 1));
    let expect = |index, colors: &[Rgb]| lumen_openrgb::proto::encode_update_leds(index, colors).unwrap()[16..].to_vec();
    assert_eq!(a.payload, expect(0, &red));
    assert_eq!(b.payload, expect(1, &blue));
    assert_eq!(a.size as usize, a.payload.len());

    // An empty batch is a no-op rather than an empty write.
    client.update_leds_batch(&[]).await.unwrap();
}

#[tokio::test]
async fn sync_fails_cleanly_when_the_server_goes_away() {
    let srv = MockServer::start(MockConfig::new(5, vec![TestController::strip()])).await;
    let client = connect(&srv).await;
    srv.disconnect_all();
    let res = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if client.sync().await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(res.is_ok(), "sync kept succeeding on a dead connection");
}

#[tokio::test]
async fn controllers_can_change_between_requests() {
    let srv = MockServer::start(MockConfig::new(5, vec![TestController::strip()])).await;
    let client = connect(&srv).await;
    assert_eq!(client.controller_count().await.unwrap(), 1);
    srv.set_controllers(vec![TestController::strip(), TestController::keyboard()]);
    srv.notify_device_list_updated();
    assert_eq!(client.controller_count().await.unwrap(), 2);
    assert_eq!(client.controller(1).await.unwrap().name, "Test Keyboard");
}
