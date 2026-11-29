//! Binary preview frame streamed to WebSocket clients while somebody is watching.
//!
//! Layout (all integers little-endian):
//!
//! ```text
//! u8   magic = 0x4C ('L')
//! u8   version = 1
//! u16  engine frames per second x10
//! u32  average time the engine spent on a frame, microseconds
//! u16  canvas preview width
//! u16  canvas preview height
//! [w*h*3] RGB bytes, row-major
//! u16  device count
//! per device: u16 id length, id (UTF-8), u16 LED count, [LED count*3] RGB bytes
//! ```
//!
//! LED colours are the final output (after brightness and gamma) in the same order as
//! the device's LED list; devices that are disabled are not included.

use lumen_core::Rgb;

pub const MAGIC: u8 = 0x4C;
pub const VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub fps_x10: u16,
    pub frame_us: u32,
}

pub struct Frame<'a> {
    pub stats: Stats,
    pub canvas: (usize, usize, &'a [u8]),
    pub devices: &'a [(String, Vec<Rgb>)],
}

pub fn encode(frame: &Frame<'_>) -> Vec<u8> {
    let (w, h, px) = frame.canvas;
    debug_assert_eq!(px.len(), w * h * 3);
    let leds: usize = frame.devices.iter().map(|(id, c)| 4 + id.len() + c.len() * 3).sum();
    let mut out = Vec::with_capacity(14 + px.len() + leds);
    out.extend_from_slice(&[MAGIC, VERSION]);
    out.extend_from_slice(&frame.stats.fps_x10.to_le_bytes());
    out.extend_from_slice(&frame.stats.frame_us.to_le_bytes());
    out.extend_from_slice(&(w as u16).to_le_bytes());
    out.extend_from_slice(&(h as u16).to_le_bytes());
    out.extend_from_slice(px);
    let devices: Vec<_> =
        frame.devices.iter().filter(|(id, colors)| id.len() <= u16::MAX as usize && colors.len() <= u16::MAX as usize).collect();
    out.extend_from_slice(&(devices.len() as u16).to_le_bytes());
    for (id, colors) in devices {
        out.extend_from_slice(&(id.len() as u16).to_le_bytes());
        out.extend_from_slice(id.as_bytes());
        out.extend_from_slice(&(colors.len() as u16).to_le_bytes());
        for c in colors {
            out.extend_from_slice(&[c.r, c.g, c.b]);
        }
    }
    out
}

#[derive(Debug, PartialEq)]
pub struct Decoded {
    pub stats: Stats,
    pub canvas_w: usize,
    pub canvas_h: usize,
    pub canvas: Vec<u8>,
    pub devices: Vec<(String, Vec<Rgb>)>,
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Some(head)
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}

/// Reference decoder (the web UI has its own in TypeScript); used by tests and tools.
pub fn decode(bytes: &[u8]) -> Option<Decoded> {
    let mut c = Cursor(bytes);
    if c.take(2)? != [MAGIC, VERSION] {
        return None;
    }
    let stats = Stats { fps_x10: c.u16()?, frame_us: c.u32()? };
    let (w, h) = (c.u16()? as usize, c.u16()? as usize);
    let canvas = c.take(w * h * 3)?.to_vec();
    let count = c.u16()?;
    let mut devices = Vec::new();
    for _ in 0..count {
        let id_len = c.u16()? as usize;
        let id = String::from_utf8(c.take(id_len)?.to_vec()).ok()?;
        let n = c.u16()? as usize;
        let raw = c.take(n * 3)?;
        devices.push((id, raw.chunks_exact(3).map(|p| Rgb::new(p[0], p[1], p[2])).collect()));
    }
    if !c.0.is_empty() {
        return None;
    }
    Some(Decoded { stats, canvas_w: w, canvas_h: h, canvas, devices })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let canvas: Vec<u8> = (0..4 * 2 * 3).map(|i| i as u8).collect();
        let devices = vec![("pc:keyboard".to_string(), vec![Rgb::new(1, 2, 3), Rgb::new(4, 5, 6)]), ("pc:ünïcode".to_string(), vec![])];
        let bytes = encode(&Frame { stats: Stats { fps_x10: 599, frame_us: 123_456 }, canvas: (4, 2, &canvas), devices: &devices });
        let back = decode(&bytes).expect("decodes");
        assert_eq!(back.stats, Stats { fps_x10: 599, frame_us: 123_456 });
        assert_eq!((back.canvas_w, back.canvas_h), (4, 2));
        assert_eq!(back.canvas, canvas);
        assert_eq!(back.devices, devices);
    }

    #[test]
    fn header_layout_is_stable() {
        let bytes = encode(&Frame { stats: Stats { fps_x10: 0x0102, frame_us: 0x0A0B0C0D }, canvas: (0, 0, &[]), devices: &[] });
        assert_eq!(bytes, vec![0x4C, 1, 0x02, 0x01, 0x0D, 0x0C, 0x0B, 0x0A, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn rejects_garbage_truncation_and_trailing_bytes() {
        let devices = vec![("a".to_string(), vec![Rgb::WHITE])];
        let good = encode(&Frame { stats: Stats::default(), canvas: (1, 1, &[1, 2, 3]), devices: &devices });
        assert!(decode(&good).is_some());
        for cut in 0..good.len() {
            assert!(decode(&good[..cut]).is_none(), "accepted a frame truncated to {cut} bytes");
        }
        let mut long = good.clone();
        long.push(0);
        assert!(decode(&long).is_none());
        let mut bad_magic = good;
        bad_magic[0] = 0;
        assert!(decode(&bad_magic).is_none());
    }
}
