//! The surface a script draws on: shapes with soft edges, trails, and blend modes.
//!
//! This is plain Rust with no scripting in it, so it can be tested on its own. The script engine
//! (`script_fx`) hands it numbers and colours. Pixels are kept as floats from 0 to 1, so fading a
//! picture by 0.9 a frame for a long time leaves smooth trails instead of getting stuck on a faint
//! grey. Every drawing call is clipped to the canvas, and nonsense numbers (NaN, infinity, huge)
//! draw nothing instead of breaking anything.

use crate::blend::BlendMode;
use crate::color::Rgb;

/// A colour with transparency, each part 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        let clean = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        Self { r: clean(r), g: clean(g), b: clean(b), a: clean(a) }
    }

    /// From 0 to 255 per channel and 0 to 1 transparency.
    pub fn from_bytes(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self::new(r / 255.0, g / 255.0, b / 255.0, a)
    }

    pub fn from_rgb(c: Rgb) -> Self {
        Self::from_bytes(f32::from(c.r), f32::from(c.g), f32::from(c.b), 1.0)
    }

    pub fn to_rgb(self) -> Rgb {
        let byte = |v: f32| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        Rgb::new(byte(self.r), byte(self.g), byte(self.b))
    }

    /// Hue in degrees (any value), saturation and value 0 to 1.
    pub fn from_hsv(h: f32, s: f32, v: f32, a: f32) -> Self {
        let h = if h.is_finite() { h } else { 0.0 };
        let rgb =
            Rgb::from_hsv(h, if s.is_finite() { s.clamp(0.0, 1.0) } else { 0.0 }, if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 });
        Self { a: if a.is_finite() { a.clamp(0.0, 1.0) } else { 1.0 }, ..Self::from_rgb(rgb) }
    }

    /// `#rrggbb` or `#rgb` (the `#` is optional).
    pub fn from_hex(text: &str) -> Option<Self> {
        Rgb::from_hex(text).map(Self::from_rgb)
    }

    pub fn scaled(self, k: f32) -> Self {
        Self::new(self.r * k, self.g * k, self.b * k, self.a)
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Self::new(self.r, self.g, self.b, a)
    }

    /// `t = 0` is `self`, `t = 1` is `other`.
    pub fn mix(self, other: Self, t: f32) -> Self {
        let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
        let l = |a: f32, b: f32| a + (b - a) * t;
        Self::new(l(self.r, other.r), l(self.g, other.g), l(self.b, other.b), l(self.a, other.a))
    }
}

/// Coverage of a pixel whose centre is `d` pixels from the edge of a shape (negative inside): 1 well
/// inside, 0 well outside, a soft ramp over one pixel on the edge.
fn edge(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

/// How much of the pixel `[p - 0.5, p + 0.5]` lies inside `[lo, hi]`.
fn overlap(p: f32, lo: f32, hi: f32) -> f32 {
    ((p + 0.5).min(hi) - (p - 0.5).max(lo)).clamp(0.0, 1.0)
}

fn finite(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite() && v.abs() < 1e6)
}

fn mix_channel(base: f32, top: f32, mode: BlendMode, amount: f32) -> f32 {
    let mixed = match mode {
        BlendMode::Normal => top,
        BlendMode::Add => (base + top).min(1.0),
        BlendMode::Multiply => base * top,
        BlendMode::Screen => 1.0 - (1.0 - base) * (1.0 - top),
    };
    base + (mixed - base) * amount
}

pub struct Surface {
    width: usize,
    height: usize,
    px: Vec<[f32; 3]>,
    mode: BlendMode,
}

impl Surface {
    pub fn new(width: usize, height: usize) -> Self {
        assert!(width > 0 && height > 0);
        Self { width, height, px: vec![[0.0; 3]; width * height], mode: BlendMode::Normal }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// How later drawing mixes with what is already there.
    pub fn set_blend(&mut self, mode: BlendMode) {
        self.mode = mode;
    }

    pub fn blend(&self) -> BlendMode {
        self.mode
    }

    /// Paints everything one colour (ignoring the blend mode).
    pub fn clear(&mut self, c: Color) {
        self.px.fill([c.r * c.a, c.g * c.a, c.b * c.a]);
    }

    /// Multiplies every pixel by `k` (0 to 1): drawing a little less each frame leaves trails.
    pub fn fade(&mut self, k: f32) {
        let k = if k.is_finite() { k.clamp(0.0, 1.0) } else { 0.0 };
        for p in &mut self.px {
            *p = [p[0] * k, p[1] * k, p[2] * k];
        }
    }

    /// The colour of a pixel; outside the canvas is black.
    pub fn at(&self, x: i64, y: i64) -> Color {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return Color::new(0.0, 0.0, 0.0, 1.0);
        }
        let p = self.px[y as usize * self.width + x as usize];
        Color::new(p[0], p[1], p[2], 1.0)
    }

    pub fn rgb_at(&self, x: u32, y: u32) -> Rgb {
        let (x, y) = ((x as usize).min(self.width - 1), (y as usize).min(self.height - 1));
        let p = self.px[y * self.width + x];
        Color::new(p[0], p[1], p[2], 1.0).to_rgb()
    }

    fn plot(&mut self, x: usize, y: usize, c: Color, coverage: f32) {
        let amount = coverage * c.a;
        if amount <= 0.0 {
            return;
        }
        let mode = self.mode;
        let p = &mut self.px[y * self.width + x];
        p[0] = mix_channel(p[0], c.r, mode, amount);
        p[1] = mix_channel(p[1], c.g, mode, amount);
        p[2] = mix_channel(p[2], c.b, mode, amount);
    }

    /// The pixels a shape within `[x0, x1] x [y0, y1]` can touch, clipped to the canvas.
    fn bounds(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Option<(usize, usize, usize, usize)> {
        let (lo_x, hi_x) = ((x0.floor() - 1.0).max(0.0), (x1.ceil() + 1.0).min(self.width as f32));
        let (lo_y, hi_y) = ((y0.floor() - 1.0).max(0.0), (y1.ceil() + 1.0).min(self.height as f32));
        (lo_x < hi_x && lo_y < hi_y).then_some((lo_x as usize, lo_y as usize, hi_x as usize, hi_y as usize))
    }

    /// Fills every pixel in the box where `coverage(centre x, centre y)` is above zero.
    fn fill(&mut self, bounds: Option<(usize, usize, usize, usize)>, c: Color, coverage: impl Fn(f32, f32) -> f32) {
        let Some((x0, y0, x1, y1)) = bounds else { return };
        for y in y0..y1 {
            for x in x0..x1 {
                let k = coverage(x as f32 + 0.5, y as f32 + 0.5);
                if k > 0.0 {
                    self.plot(x, y, c, k);
                }
            }
        }
    }

    pub fn dot(&mut self, x: f32, y: f32, c: Color) {
        if finite(&[x, y]) && x >= 0.0 && y >= 0.0 && (x as usize) < self.width && (y as usize) < self.height {
            self.plot(x as usize, y as usize, c, 1.0);
        }
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color) {
        if !finite(&[x, y, w, h]) {
            return;
        }
        let (x0, y0, x1, y1) = (x.min(x + w), y.min(y + h), x.max(x + w), y.max(y + h));
        let bounds = self.bounds(x0, y0, x1, y1);
        self.fill(bounds, c, |px, py| overlap(px, x0, x1) * overlap(py, y0, y1));
    }

    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, c: Color) {
        if !finite(&[cx, cy, r]) || r <= 0.0 {
            return;
        }
        let bounds = self.bounds(cx - r, cy - r, cx + r, cy + r);
        self.fill(bounds, c, |px, py| edge((px - cx).hypot(py - cy) - r));
    }

    /// A circle's outline, `thickness` pixels wide, centred on radius `r`.
    pub fn ring(&mut self, cx: f32, cy: f32, r: f32, thickness: f32, c: Color) {
        if !finite(&[cx, cy, r, thickness]) || r < 0.0 || thickness <= 0.0 {
            return;
        }
        let reach = r + thickness / 2.0;
        let bounds = self.bounds(cx - reach, cy - reach, cx + reach, cy + reach);
        self.fill(bounds, c, |px, py| edge(((px - cx).hypot(py - cy) - r).abs() - thickness / 2.0));
    }

    /// A straight line with round ends, `thickness` pixels wide.
    pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, thickness: f32, c: Color) {
        if !finite(&[x1, y1, x2, y2, thickness]) || thickness <= 0.0 {
            return;
        }
        let half = thickness / 2.0;
        let bounds = self.bounds(x1.min(x2) - half, y1.min(y2) - half, x1.max(x2) + half, y1.max(y2) + half);
        self.fill(bounds, c, |px, py| edge(distance_to_segment(px, py, x1, y1, x2, y2) - half));
    }

    pub fn triangle(&mut self, a: (f32, f32), b: (f32, f32), c3: (f32, f32), c: Color) {
        if !finite(&[a.0, a.1, b.0, b.1, c3.0, c3.1]) {
            return;
        }
        let bounds = self.bounds(a.0.min(b.0).min(c3.0), a.1.min(b.1).min(c3.1), a.0.max(b.0).max(c3.0), a.1.max(b.1).max(c3.1));
        let side = |p: (f32, f32), q: (f32, f32), x: f32, y: f32| (q.0 - p.0) * (y - p.1) - (q.1 - p.1) * (x - p.0);
        self.fill(bounds, c, |px, py| {
            let (s1, s2, s3) = (side(a, b, px, py), side(b, c3, px, py), side(c3, a, px, py));
            let inside = (s1 >= 0.0 && s2 >= 0.0 && s3 >= 0.0) || (s1 <= 0.0 && s2 <= 0.0 && s3 <= 0.0);
            let nearest = distance_to_segment(px, py, a.0, a.1, b.0, b.1)
                .min(distance_to_segment(px, py, b.0, b.1, c3.0, c3.1))
                .min(distance_to_segment(px, py, c3.0, c3.1, a.0, a.1));
            edge(if inside { -nearest } else { nearest })
        });
    }

    /// A soft round light: full at the centre, falling smoothly to nothing at radius `r`.
    pub fn glow(&mut self, cx: f32, cy: f32, r: f32, c: Color) {
        if !finite(&[cx, cy, r]) || r <= 0.0 {
            return;
        }
        let bounds = self.bounds(cx - r, cy - r, cx + r, cy + r);
        self.fill(bounds, c, |px, py| {
            let t = 1.0 - (px - cx).hypot(py - cy) / r;
            if t > 0.0 {
                t * t
            } else {
                0.0
            }
        });
    }

    /// A rectangle that changes from `from` to `to` along a direction (degrees: 0 is left to right,
    /// 90 is top to bottom).
    pub fn gradient(&mut self, x: f32, y: f32, w: f32, h: f32, (from, to): (Color, Color), angle: f32) {
        if !finite(&[x, y, w, h, angle]) {
            return;
        }
        let (x0, y0, x1, y1) = (x.min(x + w), y.min(y + h), x.max(x + w), y.max(y + h));
        let (dx, dy) = (angle.to_radians().cos(), angle.to_radians().sin());
        let (rw, rh) = (x1 - x0, y1 - y0);
        let length = (rw * dx.abs() + rh * dy.abs()).max(1e-3);
        // Where the rectangle's corner that comes first along the direction sits on the axis.
        let start = (if dx >= 0.0 { x0 } else { x1 }) * dx + (if dy >= 0.0 { y0 } else { y1 }) * dy;
        let bounds = self.bounds(x0, y0, x1, y1);
        let Some((bx0, by0, bx1, by1)) = bounds else { return };
        for py in by0..by1 {
            for px in bx0..bx1 {
                let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                let k = overlap(cx, x0, x1) * overlap(cy, y0, y1);
                if k > 0.0 {
                    let t = ((cx * dx + cy * dy - start) / length).clamp(0.0, 1.0);
                    self.plot(px, py, from.mix(to, t), k);
                }
            }
        }
    }
}

fn distance_to_segment(px: f32, py: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let (vx, vy) = (x2 - x1, y2 - y1);
    let length_squared = vx * vx + vy * vy;
    let t = if length_squared <= f32::EPSILON { 0.0 } else { (((px - x1) * vx + (py - y1) * vy) / length_squared).clamp(0.0, 1.0) };
    (px - (x1 + t * vx)).hypot(py - (y1 + t * vy))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Color = Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    const BLUE: Color = Color { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
    const WHITE: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

    fn surface() -> Surface {
        Surface::new(100, 60)
    }

    fn lit(s: &Surface, x: i64, y: i64) -> bool {
        let c = s.at(x, y);
        c.r > 0.01 || c.g > 0.01 || c.b > 0.01
    }

    fn lit_count(s: &Surface) -> usize {
        (0..60).flat_map(|y| (0..100).map(move |x| (x, y))).filter(|(x, y)| lit(s, *x, *y)).count()
    }

    #[test]
    fn colours_are_tidied_and_convert_both_ways() {
        let c = Color::from_bytes(255.0, 128.0, 0.0, 1.0);
        assert_eq!(c.to_rgb(), Rgb::new(255, 128, 0));
        assert_eq!(Color::new(f32::NAN, 2.0, -1.0, f32::INFINITY), Color { r: 0.0, g: 1.0, b: 0.0, a: 0.0 });
        assert_eq!(Color::from_hex("#00ff80").unwrap().to_rgb(), Rgb::new(0, 255, 128));
        assert!(Color::from_hex("nonsense").is_none());
        assert_eq!(Color::from_hsv(0.0, 1.0, 1.0, 1.0).to_rgb(), Rgb::new(255, 0, 0));
        assert_eq!(Color::from_hsv(120.0 + 360.0, 1.0, 1.0, 1.0).to_rgb(), Rgb::new(0, 255, 0), "hue wraps");
        assert_eq!(RED.mix(BLUE, 0.5).to_rgb(), Rgb::new(128, 0, 128));
        assert_eq!(RED.scaled(0.5).to_rgb(), Rgb::new(128, 0, 0));
        assert_eq!(RED.with_alpha(0.25).a, 0.25);
    }

    #[test]
    fn a_circle_is_solid_inside_empty_outside_and_soft_on_the_edge() {
        let mut s = surface();
        s.circle(50.0, 30.0, 10.0, RED);
        assert!(s.at(50, 30).r > 0.99, "the middle");
        assert!(s.at(57, 30).r > 0.99, "well inside");
        assert!(!lit(&s, 65, 30), "well outside");
        let edge_pixel = s.at(56, 37).r; // its centre is 9.9 from the middle, a hair inside the edge
        assert!(edge_pixel > 0.0 && edge_pixel < 1.0, "soft edge, got {edge_pixel}");
        let area = lit_count(&s) as f32;
        assert!((area - std::f32::consts::PI * 100.0).abs() < 40.0, "about pi r squared pixels, got {area}");
    }

    #[test]
    fn a_ring_is_hollow() {
        let mut s = surface();
        s.ring(50.0, 30.0, 15.0, 3.0, RED);
        assert!(!lit(&s, 50, 30), "nothing in the middle");
        assert!(s.at(65, 30).r > 0.5 || s.at(64, 30).r > 0.5, "the ring itself");
        assert!(!lit(&s, 72, 30), "nothing outside");
    }

    #[test]
    fn a_rectangle_has_exact_edges_when_it_sits_on_pixels() {
        let mut s = surface();
        s.rect(10.0, 10.0, 20.0, 5.0, RED);
        assert_eq!(lit_count(&s), 100);
        assert!(s.at(10, 10).r > 0.99 && s.at(29, 14).r > 0.99);
        assert!(!lit(&s, 30, 14) && !lit(&s, 9, 10) && !lit(&s, 10, 15));
        // Half a pixel in: the edge pixels are half lit.
        let mut s = surface();
        s.rect(10.5, 10.0, 5.0, 1.0, RED);
        assert!((s.at(10, 10).r - 0.5).abs() < 0.01, "{}", s.at(10, 10).r);
        // A negative size draws the same rectangle the other way round.
        let mut a = surface();
        a.rect(30.0, 20.0, -10.0, -5.0, RED);
        let mut b = surface();
        b.rect(20.0, 15.0, 10.0, 5.0, RED);
        assert_eq!(lit_count(&a), lit_count(&b));
    }

    #[test]
    fn a_line_has_the_thickness_asked_for_and_round_ends() {
        let mut s = surface();
        s.line(10.0, 30.0, 90.0, 30.0, 4.0, RED);
        assert!(lit(&s, 50, 29) && lit(&s, 50, 30), "the two rows of a 4 pixel line around y = 30");
        assert!(lit(&s, 50, 28) || lit(&s, 50, 31));
        assert!(!lit(&s, 50, 26) && !lit(&s, 50, 34));
        assert!(lit(&s, 9, 30), "a round end sticks out past the point");
        assert!(!lit(&s, 5, 30));
        // A diagonal line goes where it says.
        let mut d = surface();
        d.line(0.0, 0.0, 50.0, 50.0, 2.0, RED);
        assert!(lit(&d, 25, 25) && lit(&d, 40, 40) && !lit(&d, 40, 10));
        // A zero-length line is a dot, not a crash.
        let mut z = surface();
        z.line(20.0, 20.0, 20.0, 20.0, 5.0, RED);
        assert!(lit(&z, 20, 20));
    }

    #[test]
    fn a_triangle_fills_its_inside() {
        let mut s = surface();
        s.triangle((10.0, 10.0), (50.0, 10.0), (10.0, 50.0), RED);
        assert!(lit(&s, 15, 15) && lit(&s, 12, 40) && lit(&s, 40, 12));
        assert!(!lit(&s, 45, 45), "beyond the long side");
        assert!(!lit(&s, 5, 5));
        let area = lit_count(&s) as f32;
        assert!((area - 800.0).abs() < 60.0, "half of 40 x 40, got {area}");
    }

    #[test]
    fn a_glow_is_brightest_in_the_middle_and_fades_to_nothing_at_its_radius() {
        let mut s = surface();
        s.glow(50.0, 30.0, 20.0, WHITE);
        let (centre, mid, near_edge) = (s.at(50, 30).r, s.at(60, 30).r, s.at(68, 30).r);
        assert!(centre > 0.9 && centre > mid && mid > near_edge && near_edge > 0.0, "{centre} {mid} {near_edge}");
        assert!(!lit(&s, 72, 30), "nothing past the radius");
    }

    #[test]
    fn a_gradient_runs_from_one_colour_to_the_other() {
        let mut s = surface();
        s.gradient(0.0, 0.0, 100.0, 10.0, (RED, BLUE), 0.0);
        assert!(s.at(1, 5).r > 0.95 && s.at(1, 5).b < 0.05, "red at the left");
        assert!(s.at(98, 5).b > 0.95 && s.at(98, 5).r < 0.05, "blue at the right");
        let mid = s.at(50, 5);
        assert!((mid.r - 0.5).abs() < 0.05 && (mid.b - 0.5).abs() < 0.05, "{mid:?}");
        // Top to bottom.
        let mut v = surface();
        v.gradient(0.0, 0.0, 10.0, 60.0, (RED, BLUE), 90.0);
        assert!(v.at(5, 1).r > 0.9 && v.at(5, 58).b > 0.9);
        // Right to left reverses it.
        let mut r = surface();
        r.gradient(0.0, 0.0, 100.0, 10.0, (RED, BLUE), 180.0);
        assert!(r.at(98, 5).r > 0.9 && r.at(1, 5).b > 0.9);
    }

    #[test]
    fn fading_leaves_a_smooth_tail_instead_of_sticking() {
        let mut s = surface();
        s.clear(WHITE);
        for _ in 0..60 {
            s.fade(0.9);
        }
        let v = s.at(5, 5).r;
        assert!(v > 0.0 && v < 0.01, "0.9 to the 60th is about 0.0018, got {v}");
        s.fade(0.0);
        assert_eq!(s.at(5, 5).r, 0.0);
        s.clear(WHITE);
        s.fade(f32::NAN);
        assert_eq!(s.at(5, 5).r, 0.0, "a nonsense factor blanks it rather than doing something odd");
    }

    #[test]
    fn blend_modes_change_how_shapes_mix() {
        let mix = |mode: BlendMode| {
            let mut s = surface();
            s.clear(Color::new(0.5, 0.0, 0.0, 1.0));
            s.set_blend(mode);
            s.rect(0.0, 0.0, 100.0, 60.0, Color::new(0.5, 0.5, 0.0, 1.0));
            s.at(10, 10)
        };
        assert_eq!((mix(BlendMode::Normal).r, mix(BlendMode::Normal).g), (0.5, 0.5));
        assert_eq!((mix(BlendMode::Add).r, mix(BlendMode::Add).g), (1.0, 0.5));
        assert_eq!((mix(BlendMode::Multiply).r, mix(BlendMode::Multiply).g), (0.25, 0.0));
        assert!((mix(BlendMode::Screen).r - 0.75).abs() < 1e-5);
    }

    #[test]
    fn transparency_makes_a_shape_partly_see_through() {
        let mut s = surface();
        s.clear(BLUE);
        s.rect(0.0, 0.0, 100.0, 60.0, RED.with_alpha(0.5));
        let c = s.at(10, 10);
        assert!((c.r - 0.5).abs() < 0.01 && (c.b - 0.5).abs() < 0.01, "{c:?}");
    }

    #[test]
    fn drawing_outside_the_canvas_is_clipped_and_nonsense_draws_nothing() {
        let mut s = surface();
        s.circle(-500.0, -500.0, 10.0, RED);
        s.rect(1e9, 0.0, 10.0, 10.0, RED);
        s.line(f32::NAN, 0.0, 10.0, 10.0, 2.0, RED);
        s.circle(10.0, 10.0, f32::INFINITY, RED);
        s.glow(10.0, 10.0, -5.0, RED);
        s.ring(10.0, 10.0, 5.0, 0.0, RED);
        s.triangle((0.0, 0.0), (f32::NAN, 1.0), (5.0, 5.0), RED);
        s.dot(-3.0, 4.0, RED);
        s.dot(1000.0, 4.0, RED);
        assert_eq!(lit_count(&s), 0);
        // A shape that is half off the canvas draws its visible half.
        s.circle(0.0, 30.0, 10.0, RED);
        assert!(lit(&s, 3, 30) && lit_count(&s) > 100);
        assert_eq!(s.at(-1, 0), Color::new(0.0, 0.0, 0.0, 1.0), "reading outside gives black");
    }

    #[test]
    fn reading_back_as_bytes_clamps_to_the_canvas() {
        let mut s = surface();
        s.clear(RED);
        assert_eq!(s.rgb_at(5, 5), Rgb::new(255, 0, 0));
        assert_eq!(s.rgb_at(5000, 5000), Rgb::new(255, 0, 0), "past the edge reads the edge");
    }
}
