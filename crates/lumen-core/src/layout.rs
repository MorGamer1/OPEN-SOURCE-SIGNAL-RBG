//! Device placement on the canvas and LED sampling.
//!
//! A device describes its LEDs in its own grid units (`LedPoint`). A `Placement`
//! puts that grid on the canvas: top-left corner in canvas pixels plus a scale
//! (canvas pixels per grid cell). Each LED reads the canvas pixel under the
//! centre of its cell.

use serde::{Deserialize, Serialize};

use crate::canvas::Canvas;
use crate::color::Rgb;

pub const MIN_SCALE: f32 = 0.25;
pub const MAX_SCALE: f32 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LedPoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
}

impl Placement {
    pub fn clamped(self) -> Self {
        let fin = |v: f32, d: f32| if v.is_finite() { v } else { d };
        Self {
            x: fin(self.x, 0.0).clamp(-1000.0, 1000.0),
            y: fin(self.y, 0.0).clamp(-1000.0, 1000.0),
            scale: fin(self.scale, 1.0).clamp(MIN_SCALE, MAX_SCALE),
        }
    }
}

/// Size of a device grid in cells (bounding box of its LEDs, at least 1x1).
pub fn grid_size(leds: &[LedPoint]) -> (f32, f32) {
    let mut w = 1.0f32;
    let mut h = 1.0f32;
    for p in leds {
        w = w.max(p.x.floor() + 1.0);
        h = h.max(p.y.floor() + 1.0);
    }
    (w, h)
}

/// Canvas pixel under the centre of an LED's cell, clamped to a `width` x `height` canvas.
pub fn pixel_of(led: &LedPoint, p: &Placement, width: usize, height: usize) -> (u32, u32) {
    let cx = p.x + (led.x + 0.5) * p.scale;
    let cy = p.y + (led.y + 0.5) * p.scale;
    // `as i64` saturates and maps NaN to 0, so bad input cannot index out of range.
    let clamp = |v: f32, len: usize| (v.floor() as i64).clamp(0, len as i64 - 1) as u32;
    (clamp(cx, width), clamp(cy, height))
}

/// Reads one colour per LED from a painted canvas.
pub fn sample(canvas: &Canvas, leds: &[LedPoint], p: &Placement, out: &mut Vec<Rgb>) {
    out.clear();
    out.reserve(leds.len());
    for led in leds {
        let (x, y) = pixel_of(led, p, canvas.width(), canvas.height());
        out.push(canvas.get(x as i32, y as i32));
    }
}

/// Picks a default placement for a new device: scale so it is roughly 90 canvas
/// pixels wide at most (long strips may use the canvas width, never more than it),
/// then the first free spot scanning left-to-right, top-to-bottom.
/// `existing` holds the canvas rectangles `(x, y, w, h)` already in use.
pub fn auto_place(existing: &[(f32, f32, f32, f32)], grid: (f32, f32), canvas: (usize, usize)) -> Placement {
    let (gw, gh) = grid;
    let margin = 4.0;
    let (cw, ch) = (canvas.0 as f32, canvas.1 as f32);
    let fit = ((cw - 2.0 * margin) / gw).min((ch - 2.0 * margin) / gh);
    let scale = (90.0 / gw).min(90.0 / gh).clamp(1.0, 20.0).min(fit).max(MIN_SCALE);
    let (w, h) = (gw * scale, gh * scale);
    let overlaps = |x: f32, y: f32| {
        existing.iter().any(|&(ex, ey, ew, eh)| x < ex + ew + margin && x + w + margin > ex && y < ey + eh + margin && y + h + margin > ey)
    };
    let mut y = margin;
    while y + h <= ch {
        let mut x = margin;
        while x + w <= cw {
            if !overlaps(x, y) {
                return Placement { x, y, scale };
            }
            x += 8.0;
        }
        y += 8.0;
    }
    Placement { x: margin, y: margin, scale }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_cell_centres() {
        let mut c = Canvas::new(10, 10);
        c.set(2, 3, Rgb::new(10, 20, 30));
        // scale 2, origin (0,0): cell (1,1) centre is (2.5*... = 3.0, 3.0) -> pixel (3,3)
        let leds = [LedPoint { x: 1.0, y: 1.0 }];
        let mut out = Vec::new();
        sample(&c, &leds, &Placement { x: 0.0, y: 0.0, scale: 2.0 }, &mut out);
        assert_eq!(out, vec![c.get(3, 3)]);
        // scale 2 at origin x=1, y=2: cell (0,0) centre is (2.0, 3.0) -> pixel (2,3)
        let leds = [LedPoint { x: 0.0, y: 0.0 }];
        sample(&c, &leds, &Placement { x: 1.0, y: 2.0, scale: 2.0 }, &mut out);
        assert_eq!(out, vec![Rgb::new(10, 20, 30)]);
    }

    #[test]
    fn grid_size_is_bounding_box() {
        let leds = [LedPoint { x: 0.0, y: 0.0 }, LedPoint { x: 17.0, y: 5.0 }];
        assert_eq!(grid_size(&leds), (18.0, 6.0));
        assert_eq!(grid_size(&[]), (1.0, 1.0));
    }

    #[test]
    fn auto_place_avoids_overlap() {
        let first = auto_place(&[], (18.0, 6.0), (320, 200));
        let rect = (first.x, first.y, 18.0 * first.scale, 6.0 * first.scale);
        let second = auto_place(&[rect], (18.0, 6.0), (320, 200));
        let no_overlap = second.x >= rect.0 + rect.2
            || second.y >= rect.1 + rect.3
            || second.x + 18.0 * second.scale <= rect.0
            || second.y + 6.0 * second.scale <= rect.1;
        assert!(no_overlap, "{first:?} vs {second:?}");
    }

    #[test]
    fn auto_place_fits_long_strips_on_the_canvas() {
        let p = auto_place(&[], (300.0, 1.0), (320, 200));
        assert_eq!(p.scale, 1.0);
        assert!(p.x + 300.0 * p.scale <= 320.0);
        let p = auto_place(&[], (1000.0, 1.0), (320, 200));
        assert!(p.x + 1000.0 * p.scale <= 320.0, "{p:?}");
        // Absurdly long devices bottom out at the minimum scale instead of vanishing.
        assert_eq!(auto_place(&[], (100_000.0, 1.0), (320, 200)).scale, MIN_SCALE);
    }

    #[test]
    fn pixel_of_is_clamped_and_survives_nan() {
        let led = LedPoint { x: 0.0, y: 0.0 };
        assert_eq!(pixel_of(&led, &Placement { x: -50.0, y: -50.0, scale: 1.0 }, 320, 200), (0, 0));
        assert_eq!(pixel_of(&led, &Placement { x: 9999.0, y: 9999.0, scale: 1.0 }, 320, 200), (319, 199));
        assert_eq!(pixel_of(&led, &Placement { x: f32::NAN, y: 3.0, scale: 1.0 }, 320, 200), (0, 3));
    }

    #[test]
    fn placement_clamps_bad_values() {
        let p = Placement { x: f32::NAN, y: 5.0, scale: 1e9 }.clamped();
        assert_eq!(p.x, 0.0);
        assert_eq!(p.scale, MAX_SCALE);
    }
}
