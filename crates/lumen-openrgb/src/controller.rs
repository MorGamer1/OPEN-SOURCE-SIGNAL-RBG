//! Device description ("controller data") as sent by `REQUEST_CONTROLLER_DATA`.
//!
//! Field order and the per-version differences follow `GetDeviceDescriptionData`,
//! `GetModeDescriptionData`, `GetZoneDescriptionData`, `GetSegmentDescriptionData`,
//! `GetLEDDescriptionData` and `GetMatrixMapDescriptionData` in OpenRGB's
//! `RGBController.cpp`. Versions 0..=5 are handled.

use lumen_core::Rgb;

use crate::error::{protocol_err, Result};
use crate::proto::{Reader, MAX_PROTOCOL};

/// `MODE_COLORS_PER_LED` in OpenRGB: the mode takes one colour per LED.
pub const COLOR_MODE_PER_LED: u32 = 1;
/// `MODE_FLAG_HAS_PER_LED_COLOR` (1 << 5).
pub const MODE_FLAG_HAS_PER_LED_COLOR: u32 = 1 << 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceType(pub u32);

impl DeviceType {
    pub fn name(self) -> &'static str {
        const NAMES: [&str; 22] = [
            "motherboard",
            "dram",
            "gpu",
            "cooler",
            "ledstrip",
            "keyboard",
            "mouse",
            "mousemat",
            "headset",
            "headset_stand",
            "gamepad",
            "light",
            "speaker",
            "virtual",
            "storage",
            "case",
            "microphone",
            "accessory",
            "keypad",
            "laptop",
            "monitor",
            "unknown",
        ];
        NAMES.get(self.0 as usize).copied().unwrap_or("unknown")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneType {
    Single,
    Linear,
    Matrix,
    LinearLoop,
    MatrixLoopX,
    MatrixLoopY,
    Segmented,
    Other(u32),
}

impl From<u32> for ZoneType {
    fn from(v: u32) -> Self {
        match v {
            0 => Self::Single,
            1 => Self::Linear,
            2 => Self::Matrix,
            3 => Self::LinearLoop,
            4 => Self::MatrixLoopX,
            5 => Self::MatrixLoopY,
            6 => Self::Segmented,
            n => Self::Other(n),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatrixMap {
    pub height: u32,
    pub width: u32,
    /// Row-major; each cell is a LED index within its zone, or `u32::MAX` for an empty cell.
    pub map: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub name: String,
    pub zone_type: ZoneType,
    /// Start index within the zone.
    pub start_idx: u32,
    pub leds_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zone {
    pub name: String,
    pub zone_type: ZoneType,
    pub leds_min: u32,
    pub leds_max: u32,
    pub leds_count: u32,
    /// Index of this zone's first LED within the controller. Not sent by the server:
    /// OpenRGB's own client derives it by summing the previous zones' `leds_count`
    /// (`RGBController::SetupColors`), and so do we.
    pub start_idx: u32,
    pub matrix: Option<MatrixMap>,
    pub segments: Vec<Segment>,
    pub flags: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Led {
    pub name: String,
    pub value: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mode {
    pub name: String,
    pub value: i32,
    pub flags: u32,
    pub speed_min: u32,
    pub speed_max: u32,
    pub brightness_min: u32,
    pub brightness_max: u32,
    pub colors_min: u32,
    pub colors_max: u32,
    pub speed: u32,
    pub brightness: u32,
    pub direction: u32,
    pub color_mode: u32,
    pub colors: Vec<Rgb>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Controller {
    /// Device index on the server, used as the device id in packets.
    pub index: u32,
    pub device_type: DeviceType,
    pub name: String,
    pub vendor: String,
    pub description: String,
    pub version: String,
    pub serial: String,
    pub location: String,
    pub active_mode: i32,
    pub modes: Vec<Mode>,
    pub zones: Vec<Zone>,
    pub leds: Vec<Led>,
    pub colors: Vec<Rgb>,
    pub led_display_names: Vec<String>,
    pub flags: u32,
}

impl Controller {
    /// True when the active mode does not take per-LED colours, i.e. we must ask the
    /// server to switch to its Direct/Custom/Static mode before streaming frames.
    pub fn needs_custom_mode(&self) -> bool {
        usize::try_from(self.active_mode).ok().and_then(|i| self.modes.get(i)).map(|m| m.color_mode != COLOR_MODE_PER_LED).unwrap_or(true)
    }
}

fn parse_matrix(r: &mut Reader<'_>) -> Result<Option<MatrixMap>> {
    let size = r.u16()? as usize;
    if size == 0 {
        return Ok(None);
    }
    let height = r.u32()?;
    let width = r.u32()?;
    let cells = (height as u64) * (width as u64);
    if 8 + 4 * cells != size as u64 {
        return protocol_err(format!("matrix map {height}x{width} does not match its declared size of {size} bytes"));
    }
    let map = (0..cells).map(|_| r.u32()).collect::<Result<Vec<_>>>()?;
    Ok(Some(MatrixMap { height, width, map }))
}

fn parse_mode(r: &mut Reader<'_>, protocol: u32) -> Result<Mode> {
    let name = r.string()?;
    let value = r.i32()?; // only present below protocol 6
    let flags = r.u32()?;
    let speed_min = r.u32()?;
    let speed_max = r.u32()?;
    let (brightness_min, brightness_max) = if protocol >= 3 { (r.u32()?, r.u32()?) } else { (0, 0) };
    let colors_min = r.u32()?;
    let colors_max = r.u32()?;
    let speed = r.u32()?;
    let brightness = if protocol >= 3 { r.u32()? } else { 0 };
    let direction = r.u32()?;
    let color_mode = r.u32()?;
    let n = r.u16()?;
    let colors = (0..n).map(|_| r.color()).collect::<Result<Vec<_>>>()?;
    Ok(Mode {
        name,
        value,
        flags,
        speed_min,
        speed_max,
        brightness_min,
        brightness_max,
        colors_min,
        colors_max,
        speed,
        brightness,
        direction,
        color_mode,
        colors,
    })
}

/// Writes a mode the way `parse_mode` reads it, for a server speaking `protocol`. The mirror
/// image is what `UPDATEMODE` carries; a round trip through both gives the mode back.
pub fn encode_mode(out: &mut Vec<u8>, mode: &Mode, protocol: u32) {
    let put_u32 = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    // `u16` length counting the trailing NUL, then the bytes and the NUL.
    let name = mode.name.as_bytes();
    let name = &name[..name.len().min(usize::from(u16::MAX) - 1)];
    out.extend_from_slice(&((name.len() + 1) as u16).to_le_bytes());
    out.extend_from_slice(name);
    out.push(0);
    out.extend_from_slice(&mode.value.to_le_bytes());
    put_u32(out, mode.flags);
    put_u32(out, mode.speed_min);
    put_u32(out, mode.speed_max);
    if protocol >= 3 {
        put_u32(out, mode.brightness_min);
        put_u32(out, mode.brightness_max);
    }
    put_u32(out, mode.colors_min);
    put_u32(out, mode.colors_max);
    put_u32(out, mode.speed);
    if protocol >= 3 {
        put_u32(out, mode.brightness);
    }
    put_u32(out, mode.direction);
    put_u32(out, mode.color_mode);
    let colors = &mode.colors[..mode.colors.len().min(usize::from(u16::MAX))];
    out.extend_from_slice(&(colors.len() as u16).to_le_bytes());
    for c in colors {
        out.extend_from_slice(&[c.r, c.g, c.b, 0]);
    }
}

fn parse_zone(r: &mut Reader<'_>, protocol: u32) -> Result<Zone> {
    let name = r.string()?;
    let zone_type = ZoneType::from(r.u32()?);
    let leds_min = r.u32()?;
    let leds_max = r.u32()?;
    let leds_count = r.u32()?;
    let matrix = parse_matrix(r)?;
    let mut segments = Vec::new();
    if protocol >= 4 {
        let n = r.u16()?;
        for _ in 0..n {
            let name = r.string()?;
            let zone_type = ZoneType::from(r.u32()?);
            let start_idx = r.u32()?;
            let leds_count = r.u32()?;
            segments.push(Segment { name, zone_type, start_idx, leds_count });
        }
    }
    let flags = if protocol >= 5 { r.u32()? } else { 0 };
    Ok(Zone { name, zone_type, leds_min, leds_max, leds_count, start_idx: 0, matrix, segments, flags })
}

/// Parses the payload of a `REQUEST_CONTROLLER_DATA` reply (including its leading
/// `u32` size field) that was produced for `protocol`.
pub fn parse_controller(index: u32, payload: &[u8], protocol: u32) -> Result<Controller> {
    if protocol > MAX_PROTOCOL {
        return protocol_err(format!("protocol version {protocol} is not supported (max {MAX_PROTOCOL})"));
    }
    let mut r = Reader::new(payload);
    let declared = r.u32()? as usize;
    if declared > payload.len() {
        return protocol_err(format!("controller data declares {declared} bytes but only {} arrived", payload.len()));
    }
    let device_type = DeviceType(r.u32()?);
    let name = r.string()?;
    let vendor = if protocol >= 1 { r.string()? } else { String::new() };
    let description = r.string()?;
    let version = r.string()?;
    let serial = r.string()?;
    let location = r.string()?;

    let num_modes = r.u16()?;
    let active_mode = r.i32()?;
    let modes = (0..num_modes).map(|_| parse_mode(&mut r, protocol)).collect::<Result<Vec<_>>>()?;

    let num_zones = r.u16()?;
    let mut zones = (0..num_zones).map(|_| parse_zone(&mut r, protocol)).collect::<Result<Vec<_>>>()?;
    let mut start = 0u32;
    for z in &mut zones {
        z.start_idx = start;
        start = start.saturating_add(z.leds_count);
    }

    let num_leds = r.u16()?;
    let leds = (0..num_leds)
        .map(|_| {
            let name = r.string()?;
            let value = r.u32()?; // only present below protocol 6
            Ok(Led { name, value })
        })
        .collect::<Result<Vec<_>>>()?;

    let num_colors = r.u16()?;
    let colors = (0..num_colors).map(|_| r.color()).collect::<Result<Vec<_>>>()?;

    let (led_display_names, flags) = if protocol >= 5 {
        let n = r.u16()?;
        let names = (0..n).map(|_| r.string()).collect::<Result<Vec<_>>>()?;
        (names, r.u32()?)
    } else {
        (Vec::new(), 0)
    };

    Ok(Controller {
        index,
        device_type,
        name,
        vendor,
        description,
        version,
        serial,
        location,
        active_mode,
        modes,
        zones,
        leds,
        colors,
        led_display_names,
        flags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Mode {
        Mode {
            name: "Rainbow Wave".into(),
            value: 7,
            flags: 0x31,
            speed_min: 1,
            speed_max: 10,
            brightness_min: 0,
            brightness_max: 100,
            colors_min: 0,
            colors_max: 2,
            speed: 6,
            brightness: 80,
            direction: 2,
            color_mode: 3,
            colors: vec![Rgb::new(255, 0, 0), Rgb::new(1, 2, 3)],
        }
    }

    /// What `parse_mode` should give back for `protocol`: fields that version does not carry read as 0.
    fn as_seen_by(protocol: u32, mut m: Mode) -> Mode {
        if protocol < 3 {
            m.brightness_min = 0;
            m.brightness_max = 0;
            m.brightness = 0;
        }
        m
    }

    #[test]
    fn a_mode_survives_a_round_trip_at_every_protocol_version() {
        for protocol in 0..=MAX_PROTOCOL {
            let mut bytes = Vec::new();
            encode_mode(&mut bytes, &sample(), protocol);
            let mut r = Reader::new(&bytes);
            let back = parse_mode(&mut r, protocol).unwrap();
            assert_eq!(back, as_seen_by(protocol, sample()), "protocol {protocol}");
            assert_eq!(r.remaining(), 0, "protocol {protocol}: nothing may be left over");
        }
    }

    #[test]
    fn a_mode_without_colours_round_trips() {
        let mode = Mode { colors: vec![], name: String::new(), ..sample() };
        let mut bytes = Vec::new();
        encode_mode(&mut bytes, &mode, 5);
        assert_eq!(parse_mode(&mut Reader::new(&bytes), 5).unwrap(), mode);
    }
}
