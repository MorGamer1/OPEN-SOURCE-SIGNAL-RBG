//! A `Scene` owns the layers (each an effect laid over the ones below it) and the placed
//! devices, and turns one frame of effects into one colour buffer per device.
//!
//! An effect is evaluated only where an LED sits (see `effects`), so a frame costs a few hundred
//! colour lookups per layer rather than a full 320x200 repaint.
//!
//! Layers run from the bottom (index 0, the "base") to the top. Each one has a blend mode and an
//! opacity, can be switched off, and can be aimed at chosen devices; a device that no layer is aimed
//! at stays dark. The methods that predate layers (`effect`, `params`, `set_effect`, `set_param`)
//! work on the base layer, so a scene with one layer behaves exactly as it always did.

use thiserror::Error;

use crate::blend::{blend, BlendMode};
use crate::canvas::{Canvas, CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::color::Rgb;
use crate::effects::{self, Effect, EffectDef, FrameCtx};
use crate::images::Assets;
use crate::layout::{self, LedPoint, Placement};
use crate::params::{ParamError, ParamSet, ParamValue};

pub const DEFAULT_EFFECT: &str = "color_cycle";

/// Most layers a scene may have.
pub const MAX_LAYERS: usize = 16;
/// Most devices one layer may be aimed at.
pub const MAX_TARGETS: usize = 64;
pub const MAX_LAYER_NAME_CHARS: usize = 40;

/// Longest step an effect is asked to simulate. After a stall (sleep, debugger) the
/// animation resumes instead of fast-forwarding.
const MAX_DT: f32 = 0.25;

#[derive(Debug, Error)]
pub enum SceneError {
    #[error("unknown effect '{0}'")]
    UnknownEffect(String),
    #[error(transparent)]
    Param(#[from] ParamError),
    #[error("there is no layer {0}")]
    NoSuchLayer(u32),
    #[error("a scene can have at most {MAX_LAYERS} layers")]
    TooManyLayers,
    #[error("a scene needs at least one layer")]
    LastLayer,
    #[error("a layer can be aimed at {MAX_TARGETS} devices at most")]
    TooManyTargets,
    #[error("a layer's name needs 1 to {MAX_LAYER_NAME_CHARS} characters")]
    BadLayerName,
    #[error("'{0}' is not a number")]
    NotANumber(&'static str),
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

/// One effect laid over the layers below it.
pub struct Layer {
    id: u32,
    pub name: String,
    pub enabled: bool,
    pub blend: BlendMode,
    /// 0.0..=1.0.
    pub opacity: f32,
    /// The devices (or parts) it is aimed at. Empty means every device. A device id also covers the
    /// parts of that device (`<id>~<part>`).
    pub targets: Vec<String>,
    def: &'static EffectDef,
    effect: Box<dyn Effect>,
    params: ParamSet,
    /// Which version of an effect's own settings (a script's) `params` was last made from.
    specs_seen: u64,
}

impl Layer {
    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn effect(&self) -> &'static EffectDef {
        self.def
    }

    pub fn params(&self) -> &ParamSet {
        &self.params
    }

    /// Whether the layer follows the sound: its effect is one that does, or it is a script that reads it.
    pub fn follows_sound(&self) -> bool {
        self.def.audio || self.effect.wants_audio()
    }

    /// Whether this layer reaches the device with this id.
    pub fn applies_to(&self, device: &str) -> bool {
        self.targets.is_empty()
            || self.targets.iter().any(|t| t == device || device.strip_prefix(t.as_str()).is_some_and(|rest| rest.starts_with('~')))
    }
}

/// What to change about a layer. Whatever is `None` stays as it is.
#[derive(Clone, Debug, Default)]
pub struct LayerPatch {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub blend: Option<BlendMode>,
    pub opacity: Option<f32>,
    pub targets: Option<Vec<String>>,
}

/// A whole layer, described: what [`Scene::set_layers`] builds a stack from.
#[derive(Clone, Debug)]
pub struct LayerSpec {
    pub name: String,
    pub enabled: bool,
    pub effect: String,
    pub params: Vec<(String, ParamValue)>,
    pub blend: BlendMode,
    pub opacity: f32,
    pub targets: Vec<String>,
}

pub struct Scene {
    width: usize,
    height: usize,
    assets: Assets,
    layers: Vec<Layer>,
    next_layer_id: u32,
    brightness: f32,
    gamma: f32,
    gamma_lut: [u8; 256],
    devices: Vec<SceneDevice>,
    scratch: Vec<Rgb>,
    /// Which layers reach the device being sampled (indexes into `layers`).
    active: Vec<usize>,
    /// The version of what is wrong with the scripts, as of the last frame.
    problems_seen: u64,
    t: f32,
}

fn build_gamma_lut(gamma: f32) -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (i, v) in lut.iter_mut().enumerate() {
        *v = ((i as f32 / 255.0).powf(gamma) * 255.0 + 0.5) as u8;
    }
    lut
}

fn clean_layer_name(raw: &str) -> Result<String, SceneError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > MAX_LAYER_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(SceneError::BadLayerName);
    }
    Ok(name.to_string())
}

fn clean_targets(targets: Vec<String>) -> Result<Vec<String>, SceneError> {
    let mut out: Vec<String> = Vec::new();
    for t in targets {
        let t = t.trim().to_string();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    if out.len() > MAX_TARGETS {
        return Err(SceneError::TooManyTargets);
    }
    Ok(out)
}

fn clean_opacity(opacity: f32) -> Result<f32, SceneError> {
    if opacity.is_finite() {
        Ok(opacity.clamp(0.0, 1.0))
    } else {
        Err(SceneError::NotANumber("opacity"))
    }
}

/// The colour of canvas pixel `(x, y)` with the layers at `order` laid over each other, bottom first.
fn composite(layers: &[Layer], order: &[usize], x: u32, y: u32) -> Rgb {
    let mut out = Rgb::BLACK;
    for &i in order {
        let layer = &layers[i];
        out = blend(out, layer.effect.color_at(x, y), layer.blend, layer.opacity);
    }
    out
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
        let mut scene = Self {
            width: CANVAS_WIDTH,
            height: CANVAS_HEIGHT,
            assets,
            layers: Vec::new(),
            next_layer_id: 1,
            brightness: 1.0,
            gamma: 1.0,
            gamma_lut: build_gamma_lut(1.0),
            devices: Vec::new(),
            scratch: Vec::new(),
            active: Vec::new(),
            problems_seen: 0,
            t: 0.0,
        };
        let id = scene.fresh_layer(DEFAULT_EFFECT, "Base").expect("the default effect is registered");
        debug_assert_eq!(id, scene.layers[0].id);
        scene
    }

    /// Canvas size in pixels: the coordinate space devices are placed in.
    pub fn canvas_size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    // ---- layers ---------------------------------------------------------------------

    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    pub fn layer(&self, id: u32) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    fn layer_index(&self, id: u32) -> Result<usize, SceneError> {
        self.layers.iter().position(|l| l.id == id).ok_or(SceneError::NoSuchLayer(id))
    }

    /// Builds a layer with the effect's defaults, without adding it.
    fn make_layer(&mut self, effect: &str, name: &str) -> Result<Layer, SceneError> {
        let def = effects::find(effect).ok_or_else(|| SceneError::UnknownEffect(effect.into()))?;
        let id = self.next_layer_id;
        self.next_layer_id += 1;
        let mut layer = Layer {
            id,
            name: name.to_string(),
            enabled: true,
            blend: BlendMode::Normal,
            opacity: 1.0,
            targets: Vec::new(),
            def,
            effect: (def.create)(&self.assets),
            params: ParamSet::new((def.specs)()),
            specs_seen: u64::MAX,
        };
        Self::prime(&mut layer, self.t, self.width, self.height);
        Ok(layer)
    }

    /// Adds a layer on top with the effect's defaults and returns its id.
    fn fresh_layer(&mut self, effect: &str, name: &str) -> Result<u32, SceneError> {
        let layer = self.make_layer(effect, name)?;
        let id = layer.id;
        self.layers.push(layer);
        Ok(id)
    }

    /// Lets a freshly created effect compute its first frame (zero time step) so that sampling it
    /// right away returns real colours instead of defaults.
    fn prime(layer: &mut Layer, t: f32, width: usize, height: usize) {
        let ctx = FrameCtx { t, dt: 0.0, width: width as f32, height: height as f32 };
        layer.effect.update(&ctx, &layer.params);
        Self::sync_specs(layer);
    }

    /// An effect that declares its own settings (a script) says so when they change: adopt them.
    /// Returns true if they changed.
    fn sync_specs(layer: &mut Layer) -> bool {
        match layer.effect.dynamic_specs() {
            Some((version, specs)) if version != layer.specs_seen => {
                layer.specs_seen = version;
                layer.params.replace_specs(specs);
                true
            }
            _ => false,
        }
    }

    /// Adds a layer on top of the others and returns its id. It starts as the effect's defaults,
    /// blended normally at full opacity, aimed at every device.
    pub fn add_layer(&mut self, effect: &str) -> Result<u32, SceneError> {
        if self.layers.len() >= MAX_LAYERS {
            return Err(SceneError::TooManyLayers);
        }
        // "Layer 2", "Layer 3"...: the lowest number not already used as a name.
        let number = (2..).find(|n| !self.layers.iter().any(|l| l.name == format!("Layer {n}"))).expect("there are only a few layers");
        self.fresh_layer(effect, &format!("Layer {number}"))
    }

    /// Removes a layer. The last one cannot be removed.
    pub fn remove_layer(&mut self, id: u32) -> Result<(), SceneError> {
        let at = self.layer_index(id)?;
        if self.layers.len() == 1 {
            return Err(SceneError::LastLayer);
        }
        self.layers.remove(at);
        Ok(())
    }

    /// Moves a layer to position `to` in the stack (0 is the bottom). A position past the top means the top.
    pub fn move_layer(&mut self, id: u32, to: usize) -> Result<(), SceneError> {
        let at = self.layer_index(id)?;
        let layer = self.layers.remove(at);
        self.layers.insert(to.min(self.layers.len()), layer);
        Ok(())
    }

    /// Changes what the patch names, and nothing else. Checked first: a bad value changes nothing.
    pub fn patch_layer(&mut self, id: u32, patch: LayerPatch) -> Result<(), SceneError> {
        let at = self.layer_index(id)?;
        let name = patch.name.as_deref().map(clean_layer_name).transpose()?;
        let opacity = patch.opacity.map(clean_opacity).transpose()?;
        let targets = patch.targets.map(clean_targets).transpose()?;
        let layer = &mut self.layers[at];
        if let Some(name) = name {
            layer.name = name;
        }
        if let Some(enabled) = patch.enabled {
            layer.enabled = enabled;
        }
        if let Some(mode) = patch.blend {
            layer.blend = mode;
        }
        if let Some(opacity) = opacity {
            layer.opacity = opacity;
        }
        if let Some(targets) = targets {
            layer.targets = targets;
        }
        Ok(())
    }

    /// Switches a layer to another effect, with that effect's default parameters.
    pub fn set_layer_effect(&mut self, id: u32, effect: &str) -> Result<(), SceneError> {
        let at = self.layer_index(id)?;
        let def = effects::find(effect).ok_or_else(|| SceneError::UnknownEffect(effect.into()))?;
        let (t, w, h) = (self.t, self.width, self.height);
        let layer = &mut self.layers[at];
        layer.def = def;
        layer.effect = (def.create)(&self.assets);
        layer.params = ParamSet::new((def.specs)());
        layer.specs_seen = u64::MAX;
        Self::prime(layer, t, w, h);
        Ok(())
    }

    pub fn set_layer_param(&mut self, id: u32, key: &str, value: &ParamValue) -> Result<(), SceneError> {
        let at = self.layer_index(id)?;
        let (t, w, h) = (self.t, self.width, self.height);
        let layer = &mut self.layers[at];
        layer.params.set(key, value)?;
        // Choosing another script changes which other settings exist: work them out now, so the
        // settings shown are the right ones straight away rather than after the next frame.
        if key == "script" {
            Self::prime(layer, t, w, h);
        }
        Ok(())
    }

    /// Replaces the whole stack. All or nothing: if any layer cannot be built (an unknown effect, a bad
    /// name, too many layers) the scene is left as it was. A parameter that does not fit its effect is
    /// skipped, and said so in the returned list, so a saved look from an older version still loads.
    pub fn set_layers(&mut self, specs: Vec<LayerSpec>) -> Result<Vec<String>, SceneError> {
        if specs.is_empty() {
            return Err(SceneError::LastLayer);
        }
        if specs.len() > MAX_LAYERS {
            return Err(SceneError::TooManyLayers);
        }
        let (saved_next, mut warnings, mut built) = (self.next_layer_id, Vec::new(), Vec::new());
        for spec in specs {
            let result = (|| -> Result<Layer, SceneError> {
                let name = clean_layer_name(&spec.name)?;
                let opacity = clean_opacity(spec.opacity)?;
                let targets = clean_targets(spec.targets)?;
                let mut layer = self.make_layer(&spec.effect, &name)?;
                layer.enabled = spec.enabled;
                layer.blend = spec.blend;
                layer.opacity = opacity;
                layer.targets = targets;
                // The script a layer runs decides which other settings exist, so it is set first.
                let (t, w, h) = (self.t, self.width, self.height);
                let (script, rest): (Vec<_>, Vec<_>) = spec.params.iter().partition(|(key, _)| key == "script");
                for phase in [script, rest] {
                    for (key, value) in phase {
                        if let Err(e) = layer.params.set(key, value) {
                            warnings.push(format!("layer '{name}': {e}"));
                        }
                    }
                    Self::prime(&mut layer, t, w, h);
                }
                Ok(layer)
            })();
            match result {
                Ok(layer) => built.push(layer),
                Err(e) => {
                    self.next_layer_id = saved_next;
                    return Err(e);
                }
            }
        }
        self.layers = built;
        Ok(warnings)
    }

    // ---- the base layer (what a scene with one layer always had) ----------------------

    /// The effect of the base layer.
    pub fn effect(&self) -> &'static EffectDef {
        self.layers[0].def
    }

    pub fn params(&self) -> &ParamSet {
        &self.layers[0].params
    }

    /// Switches the base layer's effect and resets its parameters to their defaults.
    pub fn set_effect(&mut self, id: &str) -> Result<(), SceneError> {
        let base = self.layers[0].id;
        self.set_layer_effect(base, id)
    }

    pub fn set_param(&mut self, key: &str, value: &ParamValue) -> Result<(), SceneError> {
        let base = self.layers[0].id;
        self.set_layer_param(base, key, value)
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

    /// Advances every enabled layer by one frame. `t` is seconds since start, `dt` seconds since
    /// the previous frame (clamped, so a stall does not fast-forward the animation). Returns true if
    /// something the UI shows changed on its own: a script declared different settings, or what is
    /// wrong with a script changed.
    pub fn update(&mut self, t: f32, dt: f32) -> bool {
        self.t = if t.is_finite() { t } else { self.t };
        let dt = if dt.is_finite() { dt.clamp(0.0, MAX_DT) } else { 0.0 };
        let ctx = FrameCtx { t: self.t, dt, width: self.width as f32, height: self.height as f32 };
        let mut changed = false;
        for layer in self.layers.iter_mut().filter(|l| l.enabled) {
            layer.effect.update(&ctx, &layer.params);
            changed |= Self::sync_specs(layer);
        }
        let problems = self.assets.scripts.problems_version();
        if problems != self.problems_seen {
            self.problems_seen = problems;
            changed = true;
        }
        changed
    }

    /// Samples every enabled device at its LED positions, applies brightness and gamma,
    /// and hands `(device id, colours)` to `sink`. Disabled devices are skipped here; what
    /// to do with them (the engine sends them black) is up to the caller.
    pub fn sample_all(&mut self, mut sink: impl FnMut(&str, &[Rgb])) {
        let Scene { layers, devices, scratch, active, gamma_lut, brightness, width, height, .. } = self;
        for dev in devices.iter().filter(|d| d.enabled) {
            let k = *brightness * dev.brightness.clamp(0.0, 1.0);
            active.clear();
            active.extend(layers.iter().enumerate().filter(|(_, l)| l.enabled && l.applies_to(&dev.id)).map(|(i, _)| i));
            scratch.clear();
            scratch.extend(dev.leds.iter().map(|led| {
                let (x, y) = layout::pixel_of(led, &dev.placement, *width, *height);
                let c = composite(layers, active, x, y).scaled(k);
                Rgb::new(gamma_lut[c.r as usize], gamma_lut[c.g as usize], gamma_lut[c.b as usize])
            }));
            sink(&dev.id, scratch);
        }
    }

    /// Whether any shown layer follows sound, so something has to be listening to it.
    pub fn uses_audio(&self) -> bool {
        self.layers.iter().any(|l| l.enabled && l.follows_sound())
    }

    /// The enabled layers laid over each other, whatever devices they are aimed at.
    fn enabled_order(&self) -> Vec<usize> {
        self.layers.iter().enumerate().filter(|(_, l)| l.enabled).map(|(i, _)| i).collect()
    }

    /// Coarse picture of the canvas for a UI: every `factor`-th pixel as packed RGB
    /// bytes. Returns `(width, height, bytes)`. Costs `(w/factor) * (h/factor)` lookups per layer,
    /// so call it only while somebody is watching.
    pub fn preview(&self, factor: usize) -> (usize, usize, Vec<u8>) {
        let f = factor.max(1);
        let (w, h) = (self.width / f, self.height / f);
        let order = self.enabled_order();
        let mut out = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let c = composite(&self.layers, &order, (x * f) as u32, (y * f) as u32);
                out.extend_from_slice(&[c.r, c.g, c.b]);
            }
        }
        (w, h, out)
    }

    /// The whole current frame as a canvas (tests, exports).
    pub fn render_canvas(&self) -> Canvas {
        let order = self.enabled_order();
        let mut canvas = Canvas::new(self.width, self.height);
        for (y, row) in canvas.rows_mut() {
            for (x, px) in row.iter_mut().enumerate() {
                *px = composite(&self.layers, &order, x as u32, y as u32);
            }
        }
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

    // ---- layers -------------------------------------------------------------------------

    fn solid(scene: &mut Scene, id: u32, hex: &str) {
        scene.set_layer_effect(id, "solid").unwrap();
        scene.set_layer_param(id, "color", &ParamValue::Text(hex.into())).unwrap();
    }

    fn base_id(s: &Scene) -> u32 {
        s.layers()[0].id()
    }

    /// A scene with a one-LED device named `name` sitting on the canvas.
    fn with_dot(name: &str) -> Scene {
        let mut s = Scene::new();
        s.upsert_device(strip(name, 1, Placement { x: 10.0, y: 10.0, scale: 1.0 }));
        s
    }

    #[test]
    fn a_new_scene_has_one_base_layer_and_the_old_methods_use_it() {
        let mut s = Scene::new();
        assert_eq!(s.layers().len(), 1);
        assert_eq!(s.layers()[0].name, "Base");
        assert_eq!(s.effect().id, DEFAULT_EFFECT);
        s.set_effect("solid").unwrap();
        s.set_param("color", &ParamValue::Text("#010203".into())).unwrap();
        assert_eq!(s.layers()[0].effect().id, "solid");
        assert_eq!(s.layers()[0].params().color("color"), Rgb::new(1, 2, 3));
    }

    #[test]
    fn layers_stack_bottom_to_top_and_the_top_covers_the_bottom() {
        let mut s = with_dot("a");
        let base = base_id(&s);
        solid(&mut s, base, "#0000ff");
        let top = s.add_layer("solid").unwrap();
        solid(&mut s, top, "#ff0000");
        s.update(0.0, 0.016);
        assert_eq!(sample(&mut s, "a")[0], Rgb::new(255, 0, 0), "normal at full opacity covers");

        s.patch_layer(top, LayerPatch { opacity: Some(0.5), ..Default::default() }).unwrap();
        assert_eq!(sample(&mut s, "a")[0], Rgb::new(128, 0, 128), "half way");

        s.patch_layer(top, LayerPatch { blend: Some(BlendMode::Add), opacity: Some(1.0), ..Default::default() }).unwrap();
        assert_eq!(sample(&mut s, "a")[0], Rgb::new(255, 0, 255), "added");

        s.patch_layer(top, LayerPatch { blend: Some(BlendMode::Multiply), ..Default::default() }).unwrap();
        assert_eq!(sample(&mut s, "a")[0], Rgb::BLACK, "red times blue");
    }

    #[test]
    fn a_switched_off_layer_does_nothing_and_does_not_advance() {
        let mut s = with_dot("a");
        let base = base_id(&s);
        solid(&mut s, base, "#0000ff");
        let top = s.add_layer("color_cycle").unwrap();
        s.patch_layer(top, LayerPatch { enabled: Some(false), ..Default::default() }).unwrap();
        s.update(0.0, 0.016);
        assert_eq!(sample(&mut s, "a")[0], Rgb::new(0, 0, 255), "only the base shows");
        s.patch_layer(top, LayerPatch { enabled: Some(true), ..Default::default() }).unwrap();
        s.update(0.0, 0.016);
        assert_ne!(sample(&mut s, "a")[0], Rgb::new(0, 0, 255), "now it covers the base");
    }

    #[test]
    fn a_layer_aimed_at_a_device_leaves_the_others_alone() {
        let mut s = Scene::new();
        s.upsert_device(strip("fans", 1, Placement { x: 10.0, y: 10.0, scale: 1.0 }));
        s.upsert_device(strip("strip", 1, Placement { x: 10.0, y: 10.0, scale: 1.0 }));
        let base = base_id(&s);
        solid(&mut s, base, "#0000ff");
        let top = s.add_layer("solid").unwrap();
        solid(&mut s, top, "#ff0000");
        s.patch_layer(top, LayerPatch { targets: Some(vec!["fans".into()]), ..Default::default() }).unwrap();
        s.update(0.0, 0.016);
        assert_eq!(sample(&mut s, "fans")[0], Rgb::new(255, 0, 0), "the aimed layer covers the fans");
        assert_eq!(sample(&mut s, "strip")[0], Rgb::new(0, 0, 255), "and the strip only has the base");
    }

    #[test]
    fn a_device_no_layer_reaches_stays_dark() {
        let mut s = Scene::new();
        s.upsert_device(strip("a", 2, Placement { x: 10.0, y: 10.0, scale: 1.0 }));
        s.upsert_device(strip("b", 2, Placement { x: 10.0, y: 10.0, scale: 1.0 }));
        let base = base_id(&s);
        solid(&mut s, base, "#00ff00");
        s.patch_layer(base, LayerPatch { targets: Some(vec!["a".into()]), ..Default::default() }).unwrap();
        s.update(0.0, 0.016);
        assert_eq!(sample(&mut s, "a"), vec![Rgb::new(0, 255, 0); 2]);
        assert_eq!(sample(&mut s, "b"), vec![Rgb::BLACK; 2], "nothing is aimed at b");
    }

    #[test]
    fn aiming_at_a_device_covers_its_parts_and_a_part_covers_only_itself() {
        let layer = |targets: &[&str]| {
            let mut s = Scene::new();
            for id in ["pc:board~fan-1", "pc:board~strip", "pc:other"] {
                s.upsert_device(strip(id, 1, Placement { x: 10.0, y: 10.0, scale: 1.0 }));
            }
            let base = base_id(&s);
            s.patch_layer(base, LayerPatch { targets: Some(targets.iter().map(|t| t.to_string()).collect()), ..Default::default() })
                .unwrap();
            s
        };
        let reaches = |s: &Scene, id: &str| s.layers()[0].applies_to(id);
        let whole = layer(&["pc:board"]);
        assert!(reaches(&whole, "pc:board~fan-1") && reaches(&whole, "pc:board~strip") && reaches(&whole, "pc:board"));
        assert!(!reaches(&whole, "pc:other"));
        let part = layer(&["pc:board~fan-1"]);
        assert!(reaches(&part, "pc:board~fan-1"));
        assert!(!reaches(&part, "pc:board~strip") && !reaches(&part, "pc:board"));
        // A name that merely starts the same way is a different device.
        let prefix = layer(&["pc:boar"]);
        assert!(!reaches(&prefix, "pc:board~fan-1") && !reaches(&prefix, "pc:board"));
        assert!(layer(&[]).layers()[0].applies_to("anything"), "no targets means every device");
    }

    #[test]
    fn layers_can_be_added_removed_and_moved() {
        let mut s = Scene::new();
        let a = base_id(&s);
        let b = s.add_layer("solid").unwrap();
        let c = s.add_layer("plasma").unwrap();
        let order = |s: &Scene| s.layers().iter().map(|l| l.id()).collect::<Vec<_>>();
        assert_eq!(order(&s), vec![a, b, c]);
        assert_eq!((s.layer(b).unwrap().name.as_str(), s.layer(c).unwrap().name.as_str()), ("Layer 2", "Layer 3"));
        assert!(b != a && c != b, "ids are never reused");

        s.move_layer(c, 0).unwrap();
        assert_eq!(order(&s), vec![c, a, b]);
        assert_eq!(s.effect().id, "plasma", "the base is whatever is at the bottom");
        s.move_layer(c, 99).unwrap();
        assert_eq!(order(&s), vec![a, b, c], "past the top means the top");

        s.remove_layer(b).unwrap();
        assert_eq!(order(&s), vec![a, c]);
        let d = s.add_layer("solid").unwrap();
        assert!(d > c, "a removed id does not come back");
        s.remove_layer(a).unwrap();
        s.remove_layer(c).unwrap();
        assert!(matches!(s.remove_layer(d), Err(SceneError::LastLayer)), "one layer always remains");
        assert!(matches!(s.remove_layer(999), Err(SceneError::NoSuchLayer(999))));
        assert!(matches!(s.move_layer(999, 0), Err(SceneError::NoSuchLayer(999))));
    }

    #[test]
    fn there_is_a_limit_on_layers() {
        let mut s = Scene::new();
        for _ in 1..MAX_LAYERS {
            s.add_layer("solid").unwrap();
        }
        assert_eq!(s.layers().len(), MAX_LAYERS);
        assert!(matches!(s.add_layer("solid"), Err(SceneError::TooManyLayers)));
        assert!(matches!(s.add_layer("nope"), Err(SceneError::TooManyLayers)), "full is reported before an unknown effect");
        let mut t = Scene::new();
        assert!(matches!(t.add_layer("nope"), Err(SceneError::UnknownEffect(_))));
        assert_eq!(t.layers().len(), 1, "and a failed add adds nothing");
    }

    #[test]
    fn a_bad_patch_changes_nothing() {
        let mut s = Scene::new();
        let id = base_id(&s);
        let before = (s.layers()[0].name.clone(), s.layers()[0].opacity);
        let bad = [
            LayerPatch { name: Some("  ".into()), opacity: Some(0.1), ..Default::default() },
            LayerPatch { name: Some("x".repeat(41)), opacity: Some(0.1), ..Default::default() },
            LayerPatch { opacity: Some(f32::NAN), name: Some("New".into()), ..Default::default() },
            LayerPatch {
                targets: Some((0..=MAX_TARGETS).map(|i| format!("d{i}")).collect()),
                name: Some("New".into()),
                ..Default::default()
            },
        ];
        for patch in bad {
            assert!(s.patch_layer(id, patch).is_err());
            assert_eq!((s.layers()[0].name.clone(), s.layers()[0].opacity), before, "nothing was half applied");
        }
        // Good values are tidied: trimmed name, opacity clamped, duplicate and empty targets dropped.
        s.patch_layer(
            id,
            LayerPatch {
                name: Some("  Glow ".into()),
                opacity: Some(7.0),
                targets: Some(vec![" a ".into(), "a".into(), "".into(), "b".into()]),
                ..Default::default()
            },
        )
        .unwrap();
        let l = &s.layers()[0];
        assert_eq!((l.name.as_str(), l.opacity, l.targets.clone()), ("Glow", 1.0, vec!["a".to_string(), "b".to_string()]));
    }

    #[test]
    fn each_layer_keeps_its_own_effect_and_settings() {
        let mut s = Scene::new();
        let a = base_id(&s);
        let b = s.add_layer("solid").unwrap();
        solid(&mut s, a, "#111111");
        solid(&mut s, b, "#222222");
        assert_eq!(s.layer(a).unwrap().params().color("color"), Rgb::new(0x11, 0x11, 0x11));
        assert_eq!(s.layer(b).unwrap().params().color("color"), Rgb::new(0x22, 0x22, 0x22));
        s.set_layer_effect(b, "plasma").unwrap();
        assert_eq!(s.layer(b).unwrap().effect().id, "plasma");
        assert_eq!(s.layer(a).unwrap().effect().id, "solid");
        assert!(s.set_layer_param(b, "color", &ParamValue::Text("#000000".into())).is_err(), "plasma has no colour");
        assert!(matches!(s.set_layer_effect(b, "nope"), Err(SceneError::UnknownEffect(_))));
        assert!(matches!(s.set_layer_param(999, "color", &ParamValue::Number(1.0)), Err(SceneError::NoSuchLayer(999))));
    }

    fn spec(effect: &str) -> LayerSpec {
        LayerSpec {
            name: "L".into(),
            enabled: true,
            effect: effect.into(),
            params: vec![],
            blend: BlendMode::Normal,
            opacity: 1.0,
            targets: vec![],
        }
    }

    #[test]
    fn a_whole_stack_can_be_set_at_once() {
        let mut s = with_dot("a");
        let old = base_id(&s);
        let warnings = s
            .set_layers(vec![
                LayerSpec { name: "Back".into(), params: vec![("color".into(), ParamValue::Text("#0000ff".into()))], ..spec("solid") },
                LayerSpec {
                    name: "Front".into(),
                    params: vec![("color".into(), ParamValue::Text("#ff0000".into())), ("not_a_param".into(), ParamValue::Number(1.0))],
                    blend: BlendMode::Add,
                    opacity: 0.5,
                    targets: vec!["a".into()],
                    ..spec("solid")
                },
            ])
            .unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("not_a_param") && warnings[0].contains("Front"));
        assert_eq!(s.layers().iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), vec!["Back", "Front"]);
        assert!(s.layer(old).is_none(), "the old layers are gone, with new ids");
        s.update(0.0, 0.016);
        assert_eq!(sample(&mut s, "a")[0], Rgb::new(128, 0, 255), "blue plus half of red");
    }

    #[test]
    fn a_stack_that_cannot_be_built_leaves_the_scene_as_it_was() {
        let mut s = Scene::new();
        let before: Vec<u32> = s.layers().iter().map(|l| l.id()).collect();
        assert!(matches!(s.set_layers(vec![]), Err(SceneError::LastLayer)));
        assert!(matches!(s.set_layers(vec![spec("solid"), spec("nope")]), Err(SceneError::UnknownEffect(_))));
        assert!(matches!(s.set_layers(vec![LayerSpec { name: "".into(), ..spec("solid") }]), Err(SceneError::BadLayerName)));
        assert!(matches!(s.set_layers(vec![LayerSpec { opacity: f32::NAN, ..spec("solid") }]), Err(SceneError::NotANumber(_))));
        assert!(matches!(s.set_layers((0..=MAX_LAYERS).map(|_| spec("solid")).collect()), Err(SceneError::TooManyLayers)));
        assert_eq!(s.layers().iter().map(|l| l.id()).collect::<Vec<_>>(), before);
        // The ids that the failed attempts used up are handed out again.
        let next = s.add_layer("solid").unwrap();
        assert_eq!(next, before[0] + 1);
    }

    #[test]
    fn the_preview_shows_all_enabled_layers_together() {
        let mut s = Scene::new();
        let base = base_id(&s);
        solid(&mut s, base, "#0000ff");
        let top = s.add_layer("solid").unwrap();
        solid(&mut s, top, "#ff0000");
        s.patch_layer(
            top,
            LayerPatch { blend: Some(BlendMode::Add), targets: Some(vec!["only-this-device".into()]), ..Default::default() },
        )
        .unwrap();
        s.update(0.0, 0.016);
        let (_, _, px) = s.preview(4);
        assert_eq!(&px[..3], &[255, 0, 255], "the picture of the canvas ignores which devices a layer is aimed at");
        assert_eq!(s.render_canvas().get(3, 3), Rgb::new(255, 0, 255));
        s.patch_layer(top, LayerPatch { enabled: Some(false), ..Default::default() }).unwrap();
        assert_eq!(&s.preview(4).2[..3], &[0, 0, 255]);
    }

    #[test]
    fn brightness_and_gamma_apply_after_the_layers_are_combined() {
        let mut s = with_dot("a");
        let base = base_id(&s);
        solid(&mut s, base, "#800000");
        let top = s.add_layer("solid").unwrap();
        solid(&mut s, top, "#000080");
        s.patch_layer(top, LayerPatch { blend: Some(BlendMode::Add), ..Default::default() }).unwrap();
        s.set_brightness(0.5);
        s.update(0.0, 0.016);
        assert_eq!(sample(&mut s, "a")[0], Rgb::new(64, 0, 64));
    }
}
