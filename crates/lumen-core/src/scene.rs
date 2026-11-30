//! A `Scene` owns the active effect and the placed devices, and turns one frame of
//! effect into one colour buffer per device.
//!
//! The effect is evaluated only where an LED sits (see `effects`), so a frame costs
//! a few hundred colour lookups rather than a full 320x200 repaint.

use thiserror::Error;

use crate::canvas::{Canvas, CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::color::Rgb;
use crate::effects::{self, Effect, EffectDef, FrameCtx};
use crate::images::Assets;
use crate::layout::{self, LedPoint, Placement};
use crate::params::{ParamError, ParamSet, ParamValue};

pub const DEFAULT_EFFECT: &str = "color_cycle";

/// Longest step an effect is asked to simulate. After a stall (sleep, debugger) the
/// animation resumes instead of fast-forwarding.
const MAX_DT: f32 = 0.25;

#[derive(Debug, Error)]
pub enum SceneError {
    #[error("unknown effect '{0}'")]
    UnknownEffect(String),
    #[error(transparent)]
    Param(#[from] ParamError),
}

#[derive(Clone, Debug)]
pub struct SceneDevice {
    pub id: String,
    pub leds: Vec<LedPoint>,
    pub placement: Placement,
    pub enabled: bool,
    /// 0.0..=1.0, multiplied with the global brightness.
    pub brightness: f32,
}

pub struct Scene {
    width: usize,
    height: usize,
    assets: Assets,
    def: &'static EffectDef,
    effect: Box<dyn Effect>,
    params: ParamSet,
    brightness: f32,
    gamma: f32,
    gamma_lut: [u8; 256],
    devices: Vec<SceneDevice>,
    scratch: Vec<Rgb>,
    t: f32,
}

fn build_gamma_lut(gamma: f32) -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (i, v) in lut.iter_mut().enumerate() {
        *v = ((i as f32 / 255.0).powf(gamma) * 255.0 + 0.5) as u8;
    }
    lut
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl Scene {
    pub fn new() -> Self {
        Self::with_assets(Assets::default())
    }

    /// A scene whose effects can use `assets` (the pictures the image effect shows).
    pub fn with_assets(assets: Assets) -> Self {
        let def = effects::find(DEFAULT_EFFECT).expect("default effect is registered");
        let mut scene = Self {
            width: CANVAS_WIDTH,
            height: CANVAS_HEIGHT,
            effect: (def.create)(&assets),
            assets,
            def,
            params: ParamSet::new((def.specs)()),
            brightness: 1.0,
            gamma: 1.0,
            gamma_lut: build_gamma_lut(1.0),
            devices: Vec::new(),
            scratch: Vec::new(),
            t: 0.0,
        };
        scene.prime();
        scene
    }

    /// Canvas size in pixels: the coordinate space devices are placed in.
    pub fn canvas_size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    pub fn effect(&self) -> &'static EffectDef {
        self.def
    }

    pub fn params(&self) -> &ParamSet {
        &self.params
    }

    /// Lets a freshly created effect compute its first frame (zero time step) so that
    /// sampling it right away returns real colours instead of defaults.
    fn prime(&mut self) {
        let ctx = self.ctx(0.0);
        self.effect.update(&ctx, &self.params);
    }

    fn ctx(&self, dt: f32) -> FrameCtx {
        FrameCtx { t: self.t, dt, width: self.width as f32, height: self.height as f32 }
    }

    /// Switches effect and resets its parameters to their defaults.
    pub fn set_effect(&mut self, id: &str) -> Result<(), SceneError> {
        let def = effects::find(id).ok_or_else(|| SceneError::UnknownEffect(id.into()))?;
        self.def = def;
        self.effect = (def.create)(&self.assets);
        self.params = ParamSet::new((def.specs)());
        self.prime();
        Ok(())
    }

    pub fn set_param(&mut self, key: &str, value: &ParamValue) -> Result<(), SceneError> {
        Ok(self.params.set(key, value)?)
    }

    pub fn brightness(&self) -> f32 {
        self.brightness
    }

    pub fn set_brightness(&mut self, b: f32) {
        self.brightness = if b.is_finite() { b.clamp(0.0, 1.0) } else { 1.0 };
    }

    pub fn gamma(&self) -> f32 {
        self.gamma
    }

    pub fn set_gamma(&mut self, g: f32) {
        self.gamma = if g.is_finite() { g.clamp(0.5, 3.0) } else { 1.0 };
        self.gamma_lut = build_gamma_lut(self.gamma);
    }

    pub fn devices(&self) -> &[SceneDevice] {
        &self.devices
    }

    pub fn device(&self, id: &str) -> Option<&SceneDevice> {
        self.devices.iter().find(|d| d.id == id)
    }

    pub fn device_mut(&mut self, id: &str) -> Option<&mut SceneDevice> {
        self.devices.iter_mut().find(|d| d.id == id)
    }

    /// Adds a device, replacing any existing one with the same id.
    pub fn upsert_device(&mut self, dev: SceneDevice) {
        match self.devices.iter_mut().find(|d| d.id == dev.id) {
            Some(slot) => *slot = dev,
            None => self.devices.push(dev),
        }
    }

    pub fn retain_devices(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.devices.retain(|d| keep(&d.id));
    }

    /// Canvas rectangles `(x, y, w, h)` currently occupied by enabled or disabled devices.
    pub fn occupied_rects(&self) -> Vec<(f32, f32, f32, f32)> {
        self.devices
            .iter()
            .map(|d| {
                let (w, h) = layout::grid_size(&d.leds);
                (d.placement.x, d.placement.y, w * d.placement.scale, h * d.placement.scale)
            })
            .collect()
    }

    /// Advances the effect by one frame. `t` is seconds since start, `dt` seconds since
    /// the previous frame (clamped, so a stall does not fast-forward the animation).
    pub fn update(&mut self, t: f32, dt: f32) {
        self.t = if t.is_finite() { t } else { self.t };
        let dt = if dt.is_finite() { dt.clamp(0.0, MAX_DT) } else { 0.0 };
        let ctx = self.ctx(dt);
        self.effect.update(&ctx, &self.params);
    }

    /// Samples every enabled device at its LED positions, applies brightness and gamma,
    /// and hands `(device id, colours)` to `sink`. Disabled devices are skipped here; what
    /// to do with them (the engine sends them black) is up to the caller.
    pub fn sample_all(&mut self, mut sink: impl FnMut(&str, &[Rgb])) {
        let Scene { effect, devices, scratch, gamma_lut, brightness, width, height, .. } = self;
        for dev in devices.iter().filter(|d| d.enabled) {
            let k = *brightness * dev.brightness.clamp(0.0, 1.0);
            scratch.clear();
            scratch.extend(dev.leds.iter().map(|led| {
                let (x, y) = layout::pixel_of(led, &dev.placement, *width, *height);
                let c = effect.color_at(x, y).scaled(k);
                Rgb::new(gamma_lut[c.r as usize], gamma_lut[c.g as usize], gamma_lut[c.b as usize])
            }));
            sink(&dev.id, scratch);
        }
    }

    /// Coarse picture of the effect for a UI: every `factor`-th pixel as packed RGB
    /// bytes. Returns `(width, height, bytes)`. Costs `(w/factor) * (h/factor)` lookups,
    /// so call it only while somebody is watching.
    pub fn preview(&self, factor: usize) -> (usize, usize, Vec<u8>) {
        let f = factor.max(1);
        let (w, h) = (self.width / f, self.height / f);
        let mut out = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let c = self.effect.color_at((x * f) as u32, (y * f) as u32);
                out.extend_from_slice(&[c.r, c.g, c.b]);
            }
        }
        (w, h, out)
    }

    /// The whole current frame as a canvas (tests, exports).
    pub fn render_canvas(&self) -> Canvas {
        let mut canvas = Canvas::new(self.width, self.height);
        effects::paint(self.effect.as_ref(), &mut canvas);
        canvas
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(id: &str, n: usize, placement: Placement) -> SceneDevice {
        SceneDevice {
            id: id.into(),
            leds: (0..n).map(|i| LedPoint { x: i as f32, y: 0.0 }).collect(),
            placement,
            enabled: true,
            brightness: 1.0,
        }
    }

    fn sample(scene: &mut Scene, id: &str) -> Vec<Rgb> {
        let mut got = Vec::new();
        scene.sample_all(|i, c| {
            if i == id {
                got = c.to_vec();
            }
        });
        got
    }

    #[test]
    fn solid_reaches_every_led() {
        let mut s = Scene::new();
        s.set_effect("solid").unwrap();
        s.set_param("color", &ParamValue::Text("#102030".into())).unwrap();
        s.upsert_device(strip("a", 5, Placement { x: 10.0, y: 10.0, scale: 4.0 }));
        s.update(0.0, 0.016);
        assert_eq!(sample(&mut s, "a"), vec![Rgb::new(0x10, 0x20, 0x30); 5]);
    }

    #[test]
    fn position_decides_the_colour() {
        let mut s = Scene::new();
        s.set_effect("gradient").unwrap();
        s.set_param("speed", &ParamValue::Number(0.0)).unwrap();
        s.set_param("color_a", &ParamValue::Text("#000000".into())).unwrap();
        s.set_param("color_b", &ParamValue::Text("#ffffff".into())).unwrap();
        // Gradient axis is left->right; triangle wave: 0 at x=0, 1 at the middle, 0 at the right edge.
        s.upsert_device(strip("left", 1, Placement { x: 0.0, y: 0.0, scale: 1.0 }));
        s.upsert_device(strip("mid", 1, Placement { x: 160.0, y: 0.0, scale: 1.0 }));
        s.update(0.0, 0.016);
        let left = sample(&mut s, "left")[0];
        let mid = sample(&mut s, "mid")[0];
        assert!(left.r < 10, "left should be near black, got {left:?}");
        assert!(mid.r > 245, "middle should be near white, got {mid:?}");
    }

    #[test]
    fn brightness_and_device_gain_multiply() {
        let mut s = Scene::new();
        s.set_effect("solid").unwrap();
        s.set_param("color", &ParamValue::Text("#c8c8c8".into())).unwrap();
        s.set_brightness(0.5);
        let mut d = strip("a", 1, Placement { x: 0.0, y: 0.0, scale: 1.0 });
        d.brightness = 0.5;
        s.upsert_device(d);
        s.update(0.0, 0.016);
        assert_eq!(sample(&mut s, "a")[0], Rgb::new(50, 50, 50));
    }

    #[test]
    fn gamma_darkens_midtones() {
        let mut s = Scene::new();
        s.set_effect("solid").unwrap();
        s.set_param("color", &ParamValue::Text("#808080".into())).unwrap();
        s.set_gamma(2.2);
        s.upsert_device(strip("a", 1, Placement { x: 0.0, y: 0.0, scale: 1.0 }));
        s.update(0.0, 0.016);
        let c = sample(&mut s, "a")[0];
        assert!(c.r > 40 && c.r < 70, "expected ~56, got {c:?}");
    }

    #[test]
    fn disabled_devices_are_skipped() {
        let mut s = Scene::new();
        let mut d = strip("a", 2, Placement { x: 0.0, y: 0.0, scale: 1.0 });
        d.enabled = false;
        s.upsert_device(d);
        s.update(0.0, 0.016);
        assert!(sample(&mut s, "a").is_empty());
    }

    #[test]
    fn set_effect_resets_params_and_rejects_unknown() {
        let mut s = Scene::new();
        s.set_effect("solid").unwrap();
        s.set_param("color", &ParamValue::Text("#000001".into())).unwrap();
        s.set_effect("solid").unwrap();
        assert_eq!(s.params().color("color"), Rgb::from_hex("#ff5a1f").unwrap());
        assert!(matches!(s.set_effect("nope"), Err(SceneError::UnknownEffect(_))));
        assert!(s.set_param("nope", &ParamValue::Number(1.0)).is_err());
    }

    #[test]
    fn retain_and_upsert() {
        let mut s = Scene::new();
        s.upsert_device(strip("a", 1, Placement { x: 0.0, y: 0.0, scale: 1.0 }));
        s.upsert_device(strip("b", 1, Placement { x: 0.0, y: 0.0, scale: 1.0 }));
        s.upsert_device(strip("a", 3, Placement { x: 0.0, y: 0.0, scale: 1.0 }));
        assert_eq!(s.devices().len(), 2);
        assert_eq!(s.devices()[0].leds.len(), 3);
        assert!(s.device("b").is_some() && s.device("zz").is_none());
        s.retain_devices(|id| id == "b");
        assert_eq!(s.devices().len(), 1);
    }

    #[test]
    fn a_new_effect_is_usable_before_its_first_frame() {
        let mut s = Scene::new();
        s.set_effect("solid").unwrap();
        s.upsert_device(strip("a", 1, Placement { x: 0.0, y: 0.0, scale: 1.0 }));
        assert_eq!(sample(&mut s, "a")[0], Rgb::from_hex("#ff5a1f").unwrap());
    }

    #[test]
    fn a_stalled_frame_does_not_fast_forward_the_animation() {
        let mut a = Scene::new();
        let mut b = Scene::new();
        a.upsert_device(strip("d", 1, Placement { x: 0.0, y: 0.0, scale: 1.0 }));
        b.upsert_device(strip("d", 1, Placement { x: 0.0, y: 0.0, scale: 1.0 }));
        a.update(0.0, 3600.0); // an hour-long stall...
        b.update(0.0, MAX_DT); // ...behaves like the longest allowed step
        assert_eq!(sample(&mut a, "d"), sample(&mut b, "d"));
        a.update(0.0, f32::NAN);
        a.update(0.0, -5.0); // must not panic or go backwards
    }

    #[test]
    fn preview_has_the_expected_shape_and_matches_the_effect() {
        let mut s = Scene::new();
        s.set_effect("solid").unwrap();
        s.update(0.0, 0.016);
        let (w, h, px) = s.preview(4);
        assert_eq!((w, h, px.len()), (80, 50, 80 * 50 * 3));
        assert_eq!(&px[..3], &[0xff, 0x5a, 0x1f]);
        let canvas = s.render_canvas();
        assert_eq!((canvas.width(), canvas.height()), s.canvas_size());
        assert_eq!(canvas.get(7, 9), Rgb::from_hex("#ff5a1f").unwrap());
    }
}
