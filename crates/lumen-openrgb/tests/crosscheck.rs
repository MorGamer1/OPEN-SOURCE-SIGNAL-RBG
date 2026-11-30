//! Cross-checks against `openrgb` (crates.io, nicoulaj/openrgb-rs 0.1.2), an independent
//! implementation of the same wire protocol. It speaks protocol 3, so this covers the
//! layout up to and including protocol 3 plus the LED/mode update packets. The protocol 4
//! and 5 additions are covered only by the notes taken from OpenRGB's source.
//!
//! One deliberate difference: that library's LED-update packets put "payload size minus
//! the 4-byte size field" in the first payload field. OpenRGB's own client
//! (`RGBController_Network::CreateUpdateLEDsPacket`) and its current server
//! (`ProcessRequest_RGBController_UpdateLEDs`) use the full payload size, and the server
//! rejects anything else unless its legacy workaround is enabled for protocol <= 4.
//! We follow OpenRGB's own client, so the first field is asserted separately below.

mod common;

use common::*;
use lumen_core::Rgb;
use lumen_openrgb::proto;

/// Splits a recorded update packet into (declared size field, the rest of the payload).
fn split_size_field(p: &Packet) -> (u32, Vec<u8>) {
    (u32::from_le_bytes(p.payload[0..4].try_into().unwrap()), p.payload[4..].to_vec())
}

#[tokio::test]
async fn independent_client_parses_what_our_serializer_produces() {
    let srv = MockServer::start(MockConfig::new(5, vec![TestController::keyboard()])).await;
    let theirs = openrgb::OpenRGB::connect_to(("127.0.0.1", srv.addr.port())).await.expect("connect");
    assert_eq!(theirs.get_protocol_version(), 3);
    assert_eq!(theirs.get_controller_count().await.unwrap(), 1);

    let c = theirs.get_controller(0).await.expect("their parser accepts our bytes");
    let ours = TestController::keyboard();
    assert_eq!(c.name, ours.name);
    assert_eq!(c.vendor, ours.vendor);
    assert_eq!(c.active_mode, ours.active_mode);
    assert_eq!(c.modes.len(), ours.modes.len());
    let direct = &c.modes[0];
    assert_eq!(direct.name, "Direct");
    assert_eq!(direct.speed_min, Some(1));
    assert_eq!(direct.speed_max, Some(10));
    assert_eq!(direct.brightness_min, Some(0));
    assert_eq!(direct.brightness_max, Some(100));
    assert_eq!(direct.brightness, Some(50));
    assert_eq!(c.zones.len(), 3);
    assert_eq!(c.zones[0].leds_count, 5);
    let matrix = c.zones[0].matrix.as_ref().expect("matrix zone");
    assert_eq!((matrix.num_rows(), matrix.num_columns()), (2, 3));
    assert_eq!(c.leds.len(), ours.leds.len());
    assert_eq!(c.leds[5].name, "Logo");
    assert_eq!(c.colors.len(), ours.colors.len());
    assert_eq!((c.colors[0].r, c.colors[0].g, c.colors[0].b), (1, 2, 3));
}

#[tokio::test]
async fn our_update_packets_match_the_independent_client_apart_from_the_size_field() {
    let mut srv = MockServer::start(MockConfig::new(5, vec![TestController::strip()])).await;
    let theirs = openrgb::OpenRGB::connect_to(("127.0.0.1", srv.addr.port())).await.expect("connect");

    theirs
        .update_leds(
            0,
            vec![
                openrgb::data::Color { r: 255, g: 0, b: 0 },
                openrgb::data::Color { r: 10, g: 20, b: 30 },
                openrgb::data::Color { r: 0, g: 0, b: 255 },
            ],
        )
        .await
        .unwrap();
    let their_leds = srv.next_packet(1050).await;
    let ours = proto::encode_update_leds(0, &[Rgb::new(255, 0, 0), Rgb::new(10, 20, 30), Rgb::new(0, 0, 255)]).unwrap();
    let our_payload = &ours[proto::HEADER_LEN..];
    assert_eq!(their_leds.size as usize, our_payload.len(), "same header size");
    let (their_field, their_rest) = split_size_field(&their_leds);
    assert_eq!(their_rest, &our_payload[4..], "same count and colour bytes");
    assert_eq!(our_payload[0..4], (our_payload.len() as u32).to_le_bytes(), "ours: full payload size, as OpenRGB's client");
    assert_eq!(their_field as usize, our_payload.len() - 4, "theirs: size minus the size field (legacy)");

    theirs.update_zone_leds(0, 1, vec![openrgb::data::Color { r: 9, g: 8, b: 7 }]).await.unwrap();
    let their_zone = srv.next_packet(1051).await;
    let ours = proto::encode_update_zone_leds(0, 1, &[Rgb::new(9, 8, 7)]).unwrap();
    let our_payload = &ours[proto::HEADER_LEN..];
    assert_eq!(their_zone.size as usize, our_payload.len());
    assert_eq!(&their_zone.payload[4..], &our_payload[4..], "same zone index, count and colours");

    theirs.set_custom_mode(0).await.unwrap();
    let their_mode = srv.next_packet(1100).await;
    assert_eq!(
        proto::encode_packet(their_mode.dev, their_mode.id, &their_mode.payload),
        proto::encode_packet(0, proto::packet_id::RGBCONTROLLER_SETCUSTOMMODE, &[])
    );

    theirs.update_led(0, 2, openrgb::data::Color { r: 1, g: 2, b: 3 }).await.unwrap();
    let their_single = srv.next_packet(1052).await;
    assert_eq!(
        proto::encode_packet(their_single.dev, their_single.id, &their_single.payload),
        proto::encode_update_single_led(0, 2, Rgb::new(1, 2, 3)),
        "single LED packets are identical"
    );
}

#[tokio::test]
async fn our_update_mode_packet_matches_the_independent_client_apart_from_the_size_field() {
    let mut srv = MockServer::start(MockConfig::new(5, vec![TestController::keyboard()])).await;
    let theirs = openrgb::OpenRGB::connect_to(("127.0.0.1", srv.addr.port())).await.expect("connect");
    let mut their_controller = theirs.get_controller(0).await.unwrap();
    // The same device as we read it at protocol 3, the version that library speaks.
    let mut ours = lumen_openrgb::parse_controller(0, &TestController::keyboard().serialize(3), 3).unwrap();

    // Mode 0 ("Direct") carries speed, brightness and the per-LED flag, so their library keeps those.
    // It writes the colour limits as 0 when a mode has no colour flag, where the device said 1;
    // the same bytes with that one number changed are what we compare.
    ours.modes[0].colors_max = 0;
    theirs.update_mode(0, 0, their_controller.modes.swap_remove(0)).await.unwrap();
    let their = srv.next_packet(1101).await;
    let mine = proto::encode_update_mode(0, 0, &ours.modes[0], 3);
    let payload = &mine[proto::HEADER_LEN..];

    assert_eq!(their.size as usize, payload.len(), "same header size");
    let (their_field, their_rest) = split_size_field(&their);
    assert_eq!(their_rest, &payload[4..], "same mode index, name, numbers and colours");
    assert_eq!(payload[0..4], (payload.len() as u32).to_le_bytes(), "ours: full payload size, as OpenRGB's client");
    assert_eq!(their_field as usize, payload.len() - 4, "theirs: size minus the size field (legacy)");
}
