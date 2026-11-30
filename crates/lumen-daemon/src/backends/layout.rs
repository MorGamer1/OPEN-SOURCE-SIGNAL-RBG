//! Turns OpenRGB zone descriptions into 2D LED positions, and names devices.
//!
//! OpenRGB describes a device as zones (a matrix, a line, a ring, a single LED) over one
//! flat LED list. The canvas needs positions, so every zone gets a spot in the device's own
//! grid: zones are stacked top to bottom with one empty row between them, matrix zones keep
//! their map, linear zones become a row, loop zones a circle.
//!
//! `derive_layout` is total: it always returns exactly one point per LED, whatever the
//! server sent, so a malformed description can never make sampling go out of range.

use std::f32::consts::TAU;

use lumen_core::LedPoint;
use lumen_openrgb::{Controller, ZoneType};

/// Lower-case ASCII slug: runs of anything else collapse into one dash.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(ch.to_ascii_lowercase());
        } else {
            pending_dash = true;
        }
    }
    if out.is_empty() {
        "device".into()
    } else {
        out
    }
}

/// Stable device ids: `<backend>:<slug of the name>`. OpenRGB (protocol < 6) offers no
/// stable identifier, so the name is the best key: it survives restarts and re-scans.
/// Devices that share a name are told apart by serial, then location, then index.
pub fn assign_ids(backend: &str, controllers: &[Controller]) -> Vec<String> {
    let base: Vec<String> = controllers.iter().map(|c| slug(&c.name)).collect();
    let mut ids: Vec<String> = Vec::with_capacity(base.len());
    for (i, c) in controllers.iter().enumerate() {
        let twins = base.iter().filter(|b| **b == base[i]).count();
        let mut id = if twins == 1 {
            format!("{backend}:{}", base[i])
        } else {
            let tail = if !c.serial.trim().is_empty() {
                slug(&c.serial)
            } else if !c.location.trim().is_empty() {
                slug(&c.location)
            } else {
                c.index.to_string()
            };
            format!("{backend}:{}-{tail}", base[i])
        };
        while ids.contains(&id) {
            id.push_str(&format!("-{i}"));
        }
        ids.push(id);
    }
    ids
}

/// `n` LEDs in a row.
pub fn line(n: usize) -> Vec<LedPoint> {
    (0..n).map(|i| LedPoint { x: i as f32, y: 0.0 }).collect()
}

/// The LEDs of a part: a row, or a circle for a fan or a pump ring (a circle needs 3 or more).
///
/// `top` and `reverse` say how a ring hangs: which LED of the chain is at the top, and whether
/// the chain runs counter-clockwise. They do nothing to a strip.
pub fn part_layout(shape: crate::config::PartShape, count: usize, top: usize, reverse: bool) -> Vec<LedPoint> {
    match shape {
        crate::config::PartShape::Ring if count >= 3 => ring_oriented(count, top, reverse),
        _ => line(count),
    }
}

/// A ring whose LED number `top` (from 0, along the chain) is at 12 o'clock and whose chain runs
/// clockwise, or counter-clockwise with `reverse`. `ring(n)` is the case `top = 0`, clockwise.
pub fn ring_oriented(n: usize, top: usize, reverse: bool) -> Vec<LedPoint> {
    let base = ring(n).0;
    let top = top % n.max(1);
    (0..n)
        .map(|i| {
            // The position round the circle (0 = top, counting clockwise) that chain LED `i` sits at.
            let place = if reverse { (top + n - i) % n } else { (i + n - top) % n };
            base[place]
        })
        .collect()
}

/// `w` x `h` LEDs, row by row.
pub fn grid(w: usize, h: usize) -> Vec<LedPoint> {
    (0..w * h).map(|i| LedPoint { x: (i % w) as f32, y: (i / w) as f32 }).collect()
}

/// `n` LEDs on a circle that starts at the top and runs clockwise, spaced about one cell
/// apart. Returns the points (top-left of the bounding box at the origin) and the height.
pub fn ring(n: usize) -> (Vec<LedPoint>, f32) {
    let r = (n as f32 / TAU).max(1.0);
    let points = (0..n)
        .map(|i| {
            let a = TAU * i as f32 / n as f32 - TAU / 4.0;
            LedPoint { x: r + r * a.cos(), y: r + r * a.sin() }
        })
        .collect();
    (points, (2.0 * r).ceil() + 1.0)
}

pub fn derive_layout(c: &Controller) -> Vec<LedPoint> {
    derive_layout_counted(c).0
}

/// Like [`derive_layout`], and also returns two counts:
///
/// * `spare`: LEDs that no zone (or matrix map) accounted for. They sit on a spare row, so their
///   positions are made up rather than reported by the device.
/// * `unused`: unnamed LED slots that a matrix map leaves out. A keyboard can have more LED slots
///   than keys (a real ISO keyboard reports 132 slots for 105 keys). The device still wants a
///   colour for every slot, so they stay in the list, but each one is stacked on a real LED of
///   its zone instead of getting a row of its own.
pub fn derive_layout_counted(c: &Controller) -> (Vec<LedPoint>, usize, usize) {
    let n = c.leds.len();
    let mut points: Vec<Option<LedPoint>> = vec![None; n];
    let mut y = 0.0f32;
    let mut unused = 0;

    for zone in &c.zones {
        let start = zone.start_idx as usize;
        if start >= n {
            continue;
        }
        let count = (zone.leds_count as usize).min(n - start);
        if count == 0 {
            continue;
        }
        // `local` is the LED's index within the zone; out-of-range or repeated claims lose.
        let mut put = |local: usize, x: f32, py: f32| {
            if local < count && points[start + local].is_none() {
                points[start + local] = Some(LedPoint { x, y: py });
            }
        };

        let height = match &zone.matrix {
            Some(m) if m.width > 0 && m.height > 0 => {
                let width = m.width as usize;
                for (cell_pos, &cell) in m.map.iter().enumerate() {
                    if cell != u32::MAX {
                        put(cell as usize, (cell_pos % width) as f32, y + (cell_pos / width) as f32);
                    }
                }
                m.height as f32
            }
            _ => match zone.zone_type {
                ZoneType::LinearLoop if count >= 3 => {
                    let (ring_points, height) = ring(count);
                    for (i, p) in ring_points.iter().enumerate() {
                        put(i, p.x, y + p.y);
                    }
                    height
                }
                ZoneType::Single => {
                    put(0, 0.0, y);
                    1.0
                }
                _ => {
                    for i in 0..count {
                        put(i, i as f32, y);
                    }
                    1.0
                }
            },
        };
        // Slots the map leaves out and that have no name are not keys. Stack them on a real LED.
        if zone.matrix.as_ref().is_some_and(|m| m.width > 0 && m.height > 0) {
            if let Some(anchor) = (0..count).find_map(|local| points[start + local]) {
                for (slot, led) in points[start..start + count].iter_mut().zip(&c.leds[start..start + count]) {
                    if slot.is_none() && led.name.trim().is_empty() {
                        *slot = Some(anchor);
                        unused += 1;
                    }
                }
            }
        }
        y += height + 1.0;
    }

    // LEDs that no zone accounts for go on a row of their own, so none is ever lost.
    let mut next_x = 0.0;
    let mut spare_count = 0;
    let points = points
        .into_iter()
        .map(|p| {
            p.unwrap_or_else(|| {
                let spare = LedPoint { x: next_x, y };
                next_x += 1.0;
                spare_count += 1;
                spare
            })
        })
        .collect();
    (points, spare_count, unused)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_openrgb::{DeviceType, Led, MatrixMap, Zone};

    fn zone(name: &str, ty: ZoneType, count: u32, start: u32, matrix: Option<MatrixMap>) -> Zone {
        Zone {
            name: name.into(),
            zone_type: ty,
            leds_min: count,
            leds_max: count,
            leds_count: count,
            start_idx: start,
            matrix,
            segments: vec![],
            flags: 0,
        }
    }

    fn ctrl(name: &str, zones: Vec<Zone>, leds: usize) -> Controller {
        Controller {
            index: 0,
            device_type: DeviceType(0),
            name: name.into(),
            vendor: String::new(),
            description: String::new(),
            version: String::new(),
            serial: String::new(),
            location: String::new(),
            active_mode: 0,
            modes: vec![],
            zones,
            leds: (0..leds).map(|i| Led { name: format!("L{i}"), value: 0 }).collect(),
            colors: vec![],
            led_display_names: vec![],
            flags: 0,
        }
    }

    fn pt(x: f32, y: f32) -> LedPoint {
        LedPoint { x, y }
    }

    #[test]
    fn zones_are_stacked_and_matrix_holes_are_kept() {
        // Same shape as the keyboard in lumen-openrgb's mock server.
        let keys = MatrixMap { height: 2, width: 3, map: vec![0, 1, 2, 3, u32::MAX, 4] };
        let c = ctrl(
            "Keyboard",
            vec![
                zone("Keys", ZoneType::Matrix, 5, 0, Some(keys)),
                zone("Logo", ZoneType::Single, 1, 5, None),
                zone("Edge", ZoneType::Linear, 4, 6, None),
            ],
            10,
        );
        let got = derive_layout(&c);
        assert_eq!(
            got,
            vec![
                pt(0.0, 0.0),
                pt(1.0, 0.0),
                pt(2.0, 0.0),
                pt(0.0, 1.0),
                pt(2.0, 1.0), // the hole at (1, 1) stays empty
                pt(0.0, 3.0), // logo: below the 2-row matrix plus a gap
                pt(0.0, 5.0),
                pt(1.0, 5.0),
                pt(2.0, 5.0),
                pt(3.0, 5.0),
            ]
        );
    }

    #[test]
    fn loops_become_circles_of_roughly_one_cell_spacing() {
        let c = ctrl("Fan", vec![zone("Ring", ZoneType::LinearLoop, 16, 0, None)], 16);
        let pts = derive_layout(&c);
        assert_eq!(pts.len(), 16);
        let r = 16.0 / TAU;
        // First LED sits at the top centre, the one opposite at the bottom centre.
        assert!((pts[0].x - r).abs() < 1e-3 && pts[0].y.abs() < 1e-3, "{:?}", pts[0]);
        assert!((pts[8].x - r).abs() < 1e-3 && (pts[8].y - 2.0 * r).abs() < 1e-3, "{:?}", pts[8]);
        // Neighbours are about one cell apart, and clockwise (the second LED is to the right).
        assert!(pts[1].x > pts[0].x);
        let spacing = ((pts[1].x - pts[0].x).powi(2) + (pts[1].y - pts[0].y).powi(2)).sqrt();
        assert!((0.9..1.1).contains(&spacing), "{spacing}");
        assert!(pts.iter().all(|p| p.x >= -1e-3 && p.y >= -1e-3));
    }

    #[test]
    fn a_two_led_loop_is_just_a_row() {
        let c = ctrl("Tiny", vec![zone("Ring", ZoneType::LinearLoop, 2, 0, None)], 2);
        assert_eq!(derive_layout(&c), vec![pt(0.0, 0.0), pt(1.0, 0.0)]);
    }

    #[test]
    fn leds_without_a_zone_are_not_lost() {
        let c = ctrl("Odd", vec![zone("A", ZoneType::Linear, 3, 0, None)], 5);
        let pts = derive_layout(&c);
        assert_eq!(pts.len(), 5);
        assert_eq!(&pts[..3], &[pt(0.0, 0.0), pt(1.0, 0.0), pt(2.0, 0.0)]);
        assert_eq!(&pts[3..], &[pt(0.0, 2.0), pt(1.0, 2.0)]);
        // No zones at all: everything lands on one row.
        let none = derive_layout(&ctrl("Bare", vec![], 3));
        assert_eq!(none, vec![pt(0.0, 0.0), pt(1.0, 0.0), pt(2.0, 0.0)]);
        assert!(derive_layout(&ctrl("Empty", vec![], 0)).is_empty());
    }

    #[test]
    fn nonsense_from_the_server_cannot_break_the_invariant() {
        let bad_matrix = MatrixMap { height: 2, width: 2, map: vec![0, 0, 99, 1] }; // duplicate and out-of-range cells
        let c = ctrl(
            "Chaos",
            vec![
                zone("Huge", ZoneType::Linear, 1_000_000, 0, None), // claims more LEDs than exist
                zone("Past the end", ZoneType::Linear, 3, 50, None),
                zone("Matrix", ZoneType::Matrix, 2, 2, Some(bad_matrix)),
                zone("Zero", ZoneType::Matrix, 4, 0, Some(MatrixMap { height: 0, width: 0, map: vec![] })),
            ],
            6,
        );
        let pts = derive_layout(&c);
        assert_eq!(pts.len(), 6);
        assert!(pts.iter().all(|p| p.x.is_finite() && p.y.is_finite() && p.x >= 0.0 && p.y >= 0.0));
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("ASUS ROG Strix  X670E-E"), "asus-rog-strix-x670e-e");
        assert_eq!(slug("  --Corsair/K70 (RGB)-- "), "corsair-k70-rgb");
        assert_eq!(slug("日本語"), "device");
        assert_eq!(slug(""), "device");
    }

    #[test]
    fn ids_are_stable_for_unique_names_and_disambiguated_for_twins() {
        let mut a = ctrl("Corsair Vengeance RGB", vec![], 1);
        let mut b = ctrl("Corsair Vengeance RGB", vec![], 1);
        let mut kb = ctrl("My Keyboard", vec![], 1);
        a.index = 0;
        b.index = 1;
        kb.index = 2;
        a.location = "I2C: SMBus, address 0x58".into();
        b.location = "I2C: SMBus, address 0x59".into();
        let ids = assign_ids("pc", &[a.clone(), b.clone(), kb.clone()]);
        assert_eq!(
            ids,
            vec!["pc:corsair-vengeance-rgb-i2c-smbus-address-0x58", "pc:corsair-vengeance-rgb-i2c-smbus-address-0x59", "pc:my-keyboard"]
        );

        // The unique device keeps its id when twins appear or disappear elsewhere in the list.
        assert_eq!(assign_ids("pc", &[kb.clone()]), vec!["pc:my-keyboard"]);
        assert_eq!(assign_ids("pc", &[b, kb.clone(), a])[1], "pc:my-keyboard");

        // Twins with a serial use it; twins with nothing fall back to the index.
        let mut s1 = ctrl("Mouse", vec![], 1);
        let mut s2 = ctrl("Mouse", vec![], 1);
        s1.serial = "AB12".into();
        s2.index = 7;
        assert_eq!(assign_ids("x", &[s1, s2]), vec!["x:mouse-ab12", "x:mouse-7"]);
    }

    #[test]
    fn ids_are_always_unique_and_url_safe() {
        let twins: Vec<Controller> = (0..4).map(|_| ctrl("Same", vec![], 1)).collect(); // identical in every field
        let ids = assign_ids("b", &twins);
        let mut sorted = ids.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 4, "{ids:?}");
        assert!(ids.iter().all(|id| id.chars().all(|c| c.is_ascii_alphanumeric() || c == ':' || c == '-')), "{ids:?}");
    }

    #[test]
    fn a_ring_can_start_anywhere_and_run_either_way() {
        let base = ring(8).0;
        assert_eq!(ring_oriented(8, 0, false), base, "the default is the plain ring");
        // LED 3 at the top: LED 3 sits where position 0 is, LED 4 where position 1 is, and so on round.
        let from3 = ring_oriented(8, 3, false);
        assert_eq!(from3[3], base[0]);
        assert_eq!(from3[4], base[1]);
        assert_eq!(from3[2], base[7], "the LED before the top is just left of it");
        // Counter-clockwise from the top: the next LED is just left of the top instead.
        let backwards = ring_oriented(8, 3, true);
        assert_eq!(backwards[3], base[0]);
        assert_eq!(backwards[4], base[7]);
        assert_eq!(backwards[2], base[1]);
        for points in [&from3, &backwards] {
            let mut sorted: Vec<(i32, i32)> = points.iter().map(|p| ((p.x * 100.0) as i32, (p.y * 100.0) as i32)).collect();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len(), 8, "every LED keeps a place of its own");
        }
        assert_eq!(ring_oriented(8, 11, false), ring_oriented(8, 3, false), "a top past the end wraps round");
    }

    #[test]
    fn orientation_does_not_touch_strips_or_tiny_rings() {
        use crate::config::PartShape;
        assert_eq!(part_layout(PartShape::Strip, 5, 3, true), line(5));
        assert_eq!(part_layout(PartShape::Ring, 2, 1, true), line(2), "under 3 LEDs a ring is a line");
        assert_eq!(part_layout(PartShape::Ring, 12, 0, false), ring(12).0);
    }

    #[test]
    fn helpers_produce_the_expected_shapes() {
        assert_eq!(line(3), vec![pt(0.0, 0.0), pt(1.0, 0.0), pt(2.0, 0.0)]);
        assert_eq!(grid(2, 2), vec![pt(0.0, 0.0), pt(1.0, 0.0), pt(0.0, 1.0), pt(1.0, 1.0)]);
        assert_eq!(ring(12).0.len(), 12);
    }

    #[test]
    fn an_iso_keyboard_with_more_led_slots_than_keys_keeps_its_footprint() {
        // Shaped like a real Razer ISO keyboard report: 132 LED slots in a 22 x 6 matrix, 105 of
        // them real keys with names. The other 27 are unnamed slots that the map does not use.
        let mut map = vec![u32::MAX; 22 * 6];
        for (cell, key) in map.iter_mut().zip(0..105u32) {
            *cell = key;
        }
        let matrix = MatrixMap { height: 6, width: 22, map };
        let mut c = ctrl("ISO Keyboard", vec![zone("Keyboard", ZoneType::Matrix, 132, 0, Some(matrix))], 132);
        for led in c.leds.iter_mut().skip(105) {
            led.name = String::new();
        }
        let (points, spare, unused) = derive_layout_counted(&c);
        assert_eq!((spare, unused), (0, 27));
        assert_eq!(lumen_core::layout::grid_size(&points), (22.0, 5.0), "the footprint is the keys, not the empty slots");
        assert_eq!(points.len(), 132, "every slot keeps a position, so a colour is still sent for it");
        assert!(points[105..].iter().all(|p| *p == points[0]), "unused slots sit on a real LED");
    }

    #[test]
    fn named_leds_that_a_map_leaves_out_still_go_to_the_spare_row() {
        let map = MatrixMap { height: 1, width: 2, map: vec![0, 1] };
        let c = ctrl("Short Map", vec![zone("Z", ZoneType::Matrix, 4, 0, Some(map))], 4); // named L0..L3
        let (points, spare, unused) = derive_layout_counted(&c);
        assert_eq!((spare, unused), (2, 0), "real LEDs that lose their place are not hidden");
        assert_eq!(points.len(), 4);
    }

    #[test]
    fn unnamed_leds_in_a_zone_without_a_map_are_not_treated_as_unused() {
        // No map means no claim that a slot is empty: it stays where the zone puts it.
        let mut c = ctrl("Strip", vec![zone("Z", ZoneType::Linear, 3, 0, None)], 3);
        for led in c.leds.iter_mut() {
            led.name = String::new();
        }
        let (points, spare, unused) = derive_layout_counted(&c);
        assert_eq!((spare, unused), (0, 0));
        assert_eq!(points, vec![pt(0.0, 0.0), pt(1.0, 0.0), pt(2.0, 0.0)]);
    }
}
