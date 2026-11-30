//! Wire-level helpers: packet framing, ids, and a bounds-checked reader.
//!
//! Every packet is a 16-byte header followed by `size` payload bytes, all
//! integers little-endian:
//!
//! ```text
//! "ORGB" | device id u32 | packet id u32 | payload size u32 | payload...
//! ```

use lumen_core::Rgb;

use crate::controller::{encode_mode, Mode};
use crate::error::{protocol_err, Result};

pub const MAGIC: [u8; 4] = *b"ORGB";
pub const HEADER_LEN: usize = 16;
pub const DEFAULT_PORT: u16 = 6742;
/// Highest protocol version this client speaks.
pub const MAX_PROTOCOL: u32 = 5;
/// The server's own limit for one packet.
pub const MAX_PACKET_SIZE: usize = 8 * 1024 * 1024;

pub mod packet_id {
    pub const REQUEST_CONTROLLER_COUNT: u32 = 0;
    pub const REQUEST_CONTROLLER_DATA: u32 = 1;
    pub const REQUEST_PROTOCOL_VERSION: u32 = 40;
    pub const SET_CLIENT_NAME: u32 = 50;
    pub const DEVICE_LIST_UPDATED: u32 = 100;
    pub const RGBCONTROLLER_UPDATELEDS: u32 = 1050;
    pub const RGBCONTROLLER_UPDATEZONELEDS: u32 = 1051;
    pub const RGBCONTROLLER_UPDATESINGLELED: u32 = 1052;
    pub const RGBCONTROLLER_SETCUSTOMMODE: u32 = 1100;
    pub const RGBCONTROLLER_UPDATEMODE: u32 = 1101;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub dev_id: u32,
    pub pkt_id: u32,
    pub size: u32,
}

pub fn encode_header(dev_id: u32, pkt_id: u32, size: u32) -> [u8; HEADER_LEN] {
    let mut h = [0u8; HEADER_LEN];
    h[0..4].copy_from_slice(&MAGIC);
    h[4..8].copy_from_slice(&dev_id.to_le_bytes());
    h[8..12].copy_from_slice(&pkt_id.to_le_bytes());
    h[12..16].copy_from_slice(&size.to_le_bytes());
    h
}

pub fn decode_header(h: &[u8; HEADER_LEN]) -> Result<Header> {
    if h[0..4] != MAGIC {
        return protocol_err(format!("bad packet magic {:02x?}", &h[0..4]));
    }
    let word = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
    let header = Header { dev_id: word(4), pkt_id: word(8), size: word(12) };
    if header.size as usize > MAX_PACKET_SIZE {
        return protocol_err(format!("packet of {} bytes exceeds the {} byte limit", header.size, MAX_PACKET_SIZE));
    }
    Ok(header)
}

pub fn encode_packet(dev_id: u32, pkt_id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&encode_header(dev_id, pkt_id, payload.len() as u32));
    out.extend_from_slice(payload);
    out
}

/// A colour is 4 bytes on the wire: r, g, b, 0 (the C++ side stores `0x00BBGGRR`).
fn push_color(out: &mut Vec<u8>, c: Rgb) {
    out.extend_from_slice(&[c.r, c.g, c.b, 0]);
}

fn check_color_count(n: usize) -> Result<u16> {
    match u16::try_from(n) {
        Ok(n) => Ok(n),
        Err(_) => protocol_err(format!("{n} colours do not fit in one packet (max 65535)")),
    }
}

/// `UPDATELEDS`: payload is `u32 total payload size | u16 count | count * colour`.
/// The server rejects the packet unless the first field equals the header's size.
pub fn encode_update_leds(dev_id: u32, colors: &[Rgb]) -> Result<Vec<u8>> {
    let n = check_color_count(colors.len())?;
    let payload_len = 4 + 2 + 4 * colors.len();
    let mut out = Vec::with_capacity(HEADER_LEN + payload_len);
    out.extend_from_slice(&encode_header(dev_id, packet_id::RGBCONTROLLER_UPDATELEDS, payload_len as u32));
    out.extend_from_slice(&(payload_len as u32).to_le_bytes());
    out.extend_from_slice(&n.to_le_bytes());
    for &c in colors {
        push_color(&mut out, c);
    }
    Ok(out)
}

/// `UPDATEZONELEDS`: `u32 total payload size | u32 zone index | u16 count | count * colour`.
pub fn encode_update_zone_leds(dev_id: u32, zone: u32, colors: &[Rgb]) -> Result<Vec<u8>> {
    let n = check_color_count(colors.len())?;
    let payload_len = 4 + 4 + 2 + 4 * colors.len();
    let mut out = Vec::with_capacity(HEADER_LEN + payload_len);
    out.extend_from_slice(&encode_header(dev_id, packet_id::RGBCONTROLLER_UPDATEZONELEDS, payload_len as u32));
    out.extend_from_slice(&(payload_len as u32).to_le_bytes());
    out.extend_from_slice(&zone.to_le_bytes());
    out.extend_from_slice(&n.to_le_bytes());
    for &c in colors {
        push_color(&mut out, c);
    }
    Ok(out)
}

/// `UPDATESINGLELED`: `i32 led index | colour` (exactly 8 bytes).
pub fn encode_update_single_led(dev_id: u32, led: i32, color: Rgb) -> Vec<u8> {
    let mut payload = Vec::with_capacity(8);
    payload.extend_from_slice(&led.to_le_bytes());
    push_color(&mut payload, color);
    encode_packet(dev_id, packet_id::RGBCONTROLLER_UPDATESINGLELED, &payload)
}

/// `UPDATEMODE`: `u32 total payload size | i32 mode index | the mode as a device description lists it`.
/// The server makes that mode the device's active one, with the speed, brightness, direction and
/// colours given here.
pub fn encode_update_mode(dev_id: u32, mode_index: i32, mode: &Mode, protocol: u32) -> Vec<u8> {
    let mut body = Vec::new();
    encode_mode(&mut body, mode, protocol);
    let payload_len = 4 + 4 + body.len();
    let mut out = Vec::with_capacity(HEADER_LEN + payload_len);
    out.extend_from_slice(&encode_header(dev_id, packet_id::RGBCONTROLLER_UPDATEMODE, payload_len as u32));
    out.extend_from_slice(&(payload_len as u32).to_le_bytes());
    out.extend_from_slice(&mode_index.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// Bounds-checked little-endian reader over a byte slice.
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.remaining() < n {
            return protocol_err(format!("truncated data: need {n} bytes at offset {}, only {} left", self.pos, self.remaining()));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    pub fn u16(&mut self) -> Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    pub fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }

    /// Colour: r, g, b, padding.
    pub fn color(&mut self) -> Result<Rgb> {
        let b = self.take(4)?;
        Ok(Rgb::new(b[0], b[1], b[2]))
    }

    /// `u16 length (including the trailing NUL) | bytes`. Reads up to the first NUL.
    pub fn string(&mut self) -> Result<String> {
        let len = self.u16()? as usize;
        let raw = self.take(len)?;
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        Ok(String::from_utf8_lossy(&raw[..end]).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trip() {
        let h = encode_header(7, 1050, 18);
        assert_eq!(&h[0..4], b"ORGB");
        assert_eq!(decode_header(&h).unwrap(), Header { dev_id: 7, pkt_id: 1050, size: 18 });
    }

    #[test]
    fn rejects_bad_magic_and_oversize() {
        let mut h = encode_header(0, 0, 0);
        h[0] = b'X';
        assert!(decode_header(&h).is_err());
        let big = encode_header(0, 0, (MAX_PACKET_SIZE + 1) as u32);
        assert!(decode_header(&big).is_err());
    }

    #[test]
    fn update_leds_layout() {
        let p = encode_update_leds(2, &[Rgb::new(1, 2, 3), Rgb::new(4, 5, 6)]).unwrap();
        let payload_len = 4 + 2 + 8;
        assert_eq!(p.len(), HEADER_LEN + payload_len);
        assert_eq!(u32::from_le_bytes(p[12..16].try_into().unwrap()) as usize, payload_len);
        assert_eq!(u32::from_le_bytes(p[16..20].try_into().unwrap()) as usize, payload_len);
        assert_eq!(&p[20..22], &[2, 0]);
        assert_eq!(&p[22..], &[1, 2, 3, 0, 4, 5, 6, 0]);
    }

    #[test]
    fn update_mode_layout() {
        let mode = Mode {
            name: "Static".into(),
            value: 1,
            flags: 0x40,
            speed_min: 0,
            speed_max: 0,
            brightness_min: 0,
            brightness_max: 100,
            colors_min: 1,
            colors_max: 1,
            speed: 0,
            brightness: 100,
            direction: 0,
            color_mode: 2,
            colors: vec![Rgb::new(9, 8, 7)],
        };
        let p = encode_update_mode(3, 4, &mode, 5);
        let h: [u8; HEADER_LEN] = p[..HEADER_LEN].try_into().unwrap();
        let header = decode_header(&h).unwrap();
        assert_eq!((header.dev_id, header.pkt_id), (3, packet_id::RGBCONTROLLER_UPDATEMODE));
        assert_eq!(header.size as usize, p.len() - HEADER_LEN);
        assert_eq!(u32::from_le_bytes(p[16..20].try_into().unwrap()), header.size, "the first field repeats the payload size");
        assert_eq!(i32::from_le_bytes(p[20..24].try_into().unwrap()), 4, "then comes the mode index");
        assert_eq!(&p[24..26], &[7, 0], "then the name, length including the NUL");
        assert_eq!(&p[26..33], b"Static\0");
        assert_eq!(&p[p.len() - 4..], &[9, 8, 7, 0], "the colours come last");
    }

    #[test]
    fn too_many_colors_is_an_error() {
        let many = vec![Rgb::BLACK; 70_000];
        assert!(encode_update_leds(0, &many).is_err());
    }

    #[test]
    fn reader_is_bounds_checked() {
        let mut r = Reader::new(&[1, 0, 5, 0, b'h', b'i', 0, b'x', b'y']);
        assert_eq!(r.u16().unwrap(), 1);
        assert_eq!(r.string().unwrap(), "hi\0".trim_end_matches('\0'));
        assert!(r.u32().is_err());
        let mut r = Reader::new(&[3, 0, b'a']);
        assert!(r.string().is_err());
    }
}
