//! The lighting canvas: a plain RGB pixel buffer every effect paints into.
//! Devices are placed on it and read colours back by position.

use crate::color::Rgb;

/// Default canvas size. SignalRGB's documented effect canvas is 320x200 as well,
/// which keeps effects written for that size usable later.
pub const CANVAS_WIDTH: usize = 320;
pub const CANVAS_HEIGHT: usize = 200;

#[derive(Clone)]
pub struct Canvas {
    width: usize,
    height: usize,
    px: Vec<Rgb>,
}

impl Canvas {
    pub fn new(width: usize, height: usize) -> Self {
        assert!(width > 0 && height > 0, "canvas must be non-empty");
        Self { width, height, px: vec![Rgb::BLACK; width * height] }
    }

    pub fn standard() -> Self {
        Self::new(CANVAS_WIDTH, CANVAS_HEIGHT)
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn pixels(&self) -> &[Rgb] {
        &self.px
    }

    pub fn fill(&mut self, c: Rgb) {
        self.px.fill(c);
    }

    /// Reads a pixel; coordinates outside the canvas are clamped to the nearest edge.
    pub fn get(&self, x: i32, y: i32) -> Rgb {
        let x = x.clamp(0, self.width as i32 - 1) as usize;
        let y = y.clamp(0, self.height as i32 - 1) as usize;
        self.px[y * self.width + x]
    }

    pub fn set(&mut self, x: usize, y: usize, c: Rgb) {
        if x < self.width && y < self.height {
            self.px[y * self.width + x] = c;
        }
    }

    /// Mutable rows as `(y, pixels)`.
    pub fn rows_mut(&mut self) -> impl Iterator<Item = (usize, &mut [Rgb])> {
        self.px.chunks_mut(self.width).enumerate()
    }

    /// Nearest-neighbour downsample to tightly packed RGB bytes (for previews).
    /// Returns `(width, height, bytes)`.
    pub fn downsample_rgb(&self, factor: usize) -> (usize, usize, Vec<u8>) {
        let f = factor.max(1);
        let (w, h) = (self.width / f, self.height / f);
        let mut out = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            let row = &self.px[(y * f) * self.width..];
            for x in 0..w {
                let c = row[x * f];
                out.extend_from_slice(&[c.r, c.g, c.b]);
            }
        }
        (w, h, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_clamps_to_edges() {
        let mut c = Canvas::new(4, 3);
        c.set(0, 0, Rgb::new(1, 2, 3));
        c.set(3, 2, Rgb::new(9, 8, 7));
        assert_eq!(c.get(-5, -5), Rgb::new(1, 2, 3));
        assert_eq!(c.get(100, 100), Rgb::new(9, 8, 7));
    }

    #[test]
    fn downsample_dimensions() {
        let c = Canvas::standard();
        let (w, h, bytes) = c.downsample_rgb(2);
        assert_eq!((w, h), (160, 100));
        assert_eq!(bytes.len(), 160 * 100 * 3);
    }
}
