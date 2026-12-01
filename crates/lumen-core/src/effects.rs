//! Built-in native effects. All of them are original implementations.
//!
//! An effect is a function of position and time. Each frame the scene calls
//! `update` once (advance animation state, cache per-frame constants) and then
//! `color_at` once per LED, so the cost of a frame grows with the number of LEDs,
//! not with the 64 000 pixels of the canvas. The full canvas is only painted on
//! demand (UI preview, tests). A host for HTML canvas "lightscripts" would
//! implement the same trait: `update` runs the script into its own canvas and
//! `color_at` reads a pixel back.
//!
//! Animation phases accumulate `dt * speed` instead of using `t * speed`, so moving
//! a speed slider never makes the animation jump, and phases wrap so precision does
//! not degrade after days of uptime.

use std::f32::consts::TAU;

use crate::audio_fx;
use crate::canvas::Canvas;
use crate::color::Rgb;
use crate::image_fx;
use crate::images::Assets;
use crate::params::{ParamSet, ParamSpec};
use crate::script_fx;

#[derive(Clone, Copy, Debug)]
pub struct FrameCtx {
    /// Seconds since the engine started (informational; effects accumulate `dt`).
    pub t: f32,
    /// Seconds since the previous frame.
    pub dt: f32,
    /// Canvas size in pixels.
    pub width: f32,
    pub height: f32,
}

pub trait Effect: Send {
    /// Called once per frame before any `color_at`: advance animation state and cache
    /// whatever the per-pixel path needs (parameters are read here, not per pixel).
    fn update(&mut self, ctx: &FrameCtx, params: &ParamSet);

    /// Colour of canvas pixel `(x, y)` for the frame prepared by `update`.
    /// Must be cheap and free of side effects.
    fn color_at(&self, x: u32, y: u32) -> Rgb;

    /// For an effect whose settings are not fixed (a script declares its own): the settings it has
    /// now, and a number that changes whenever they do. `None` for every ordinary effect.
    fn dynamic_specs(&self) -> Option<(u64, Vec<ParamSpec>)> {
        None
    }

    /// Whether it reads the sound right now, beyond what `EffectDef::audio` says. A script does only if
    /// it uses the sound.
    fn wants_audio(&self) -> bool {
        false
    }
}

/// Paints the effect's current frame over the whole canvas.
pub fn paint(effect: &dyn Effect, canvas: &mut Canvas) {
    for (y, row) in canvas.rows_mut() {
        for (x, px) in row.iter_mut().enumerate() {
            *px = effect.color_at(x as u32, y as u32);
        }
    }
}

pub struct EffectDef {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub specs: fn() -> Vec<ParamSpec>,
    /// Makes a fresh effect. `assets` is what the effect may use besides its parameters.
    pub create: fn(&Assets) -> Box<dyn Effect>,
    /// Whether the effect follows the sound playing on the computer, so something has to listen to it.
    pub audio: bool,
}

pub static REGISTRY: &[EffectDef] = &[
    EffectDef {
        id: "solid",
        name: "Solid Color",
        description: "One colour on every device.",
        specs: || vec![ParamSpec::color("color", "Color", "#ff5a1f")],
        create: |_| Box::<Solid>::default(),
        audio: false,
    },
    EffectDef {
        id: "color_cycle",
        name: "Color Cycle",
        description: "The whole canvas slowly walks around the colour wheel.",
        specs: || {
            vec![
                ParamSpec::number("speed", "Cycle Speed", 1.0, 10.0, 3.0),
                ParamSpec::number("saturation", "Saturation", 0.0, 100.0, 100.0),
            ]
        },
        create: |_| Box::<ColorCycle>::default(),
        audio: false,
    },
    EffectDef {
        id: "rainbow_wave",
        name: "Rainbow Wave",
        description: "A rainbow that sweeps across the canvas in any direction.",
        specs: || {
            vec![
                ParamSpec::number("speed", "Speed", 0.0, 10.0, 3.0),
                ParamSpec::number("scale", "Wave Size", 1.0, 100.0, 40.0).with_tooltip("Larger = wider bands"),
                ParamSpec::number("angle", "Direction", 0.0, 360.0, 0.0),
                ParamSpec::number("saturation", "Saturation", 0.0, 100.0, 100.0),
            ]
        },
        create: |_| Box::<RainbowWave>::default(),
        audio: false,
    },
    EffectDef {
        id: "plasma",
        name: "Plasma",
        description: "Soft interfering sine fields blended between two hues.",
        specs: || {
            vec![
                ParamSpec::number("speed", "Speed", 0.0, 10.0, 3.0),
                ParamSpec::number("scale", "Scale", 1.0, 100.0, 30.0),
                ParamSpec::hue("hue_a", "Hue A", 260.0),
                ParamSpec::hue("hue_b", "Hue B", 330.0),
            ]
        },
        create: |_| Box::<Plasma>::default(),
        audio: false,
    },
    EffectDef {
        id: "breathing",
        name: "Breathing",
        description: "One colour fading in and out.",
        specs: || {
            vec![
                ParamSpec::color("color", "Color", "#2f8bff"),
                ParamSpec::number("speed", "Speed", 1.0, 10.0, 3.0),
                ParamSpec::number("floor", "Minimum Brightness", 0.0, 100.0, 5.0),
            ]
        },
        create: |_| Box::<Breathing>::default(),
        audio: false,
    },
    EffectDef {
        id: "gradient",
        name: "Gradient",
        description: "A two-colour gradient that can drift across the canvas.",
        specs: || {
            vec![
                ParamSpec::color("color_a", "Color A", "#ff3d81"),
                ParamSpec::color("color_b", "Color B", "#2f8bff"),
                ParamSpec::number("angle", "Direction", 0.0, 360.0, 0.0),
                ParamSpec::number("speed", "Drift Speed", 0.0, 10.0, 2.0),
            ]
        },
        create: |_| Box::<Gradient>::default(),
        audio: false,
    },
    EffectDef {
        id: "image",
        name: "Picture",
        description: "A picture or animated GIF you upload, fitted to the canvas. It can zoom, move and scroll.",
        specs: image_fx::specs,
        create: |assets| Box::new(image_fx::ImageFx::new(assets.clone())),
        audio: false,
    },
    EffectDef {
        id: "script",
        name: "Script",
        description: "Your own effect, written in code: shapes, maths, and the sound if you like.",
        specs: || vec![ParamSpec::script("script", "Script")],
        create: |assets| Box::new(script_fx::ScriptFx::new(assets.clone())),
        audio: false,
    },
    EffectDef {
        id: "spectrum",
        name: "Spectrum",
        description: "Bars that dance to the sound playing on your PC.",
        specs: audio_fx::spectrum_specs,
        create: |assets| Box::new(audio_fx::Spectrum::new(assets.clone())),
        audio: true,
    },
    EffectDef {
        id: "audio_pulse",
        name: "Sound Pulse",
        description: "One colour that breathes with the music: its volume, bass, treble or beat.",
        specs: audio_fx::pulse_specs,
        create: |assets| Box::new(audio_fx::Pulse::new(assets.clone())),
        audio: true,
    },
];

pub fn find(id: &str) -> Option<&'static EffectDef> {
    REGISTRY.iter().find(|e| e.id == id)
}

/// Adds `delta` to a phase and wraps it into `0..period`.
fn advance(phase: &mut f32, delta: f32, period: f32) {
    *phase = (*phase + delta).rem_euclid(period);
}

/// Unit direction vector for an angle in degrees (0 = left-to-right, 90 = top-to-bottom).
fn direction(deg: f32) -> (f32, f32) {
    let r = deg.to_radians();
    (r.cos(), r.sin())
}

#[derive(Default)]
struct Solid {
    color: Rgb,
}
impl Effect for Solid {
    fn update(&mut self, _: &FrameCtx, p: &ParamSet) {
        self.color = p.color("color");
    }
    fn color_at(&self, _: u32, _: u32) -> Rgb {
        self.color
    }
}

#[derive(Default)]
struct ColorCycle {
    hue: f32,
    color: Rgb,
}
impl Effect for ColorCycle {
    fn update(&mut self, ctx: &FrameCtx, p: &ParamSet) {
        advance(&mut self.hue, ctx.dt * p.num("speed") * 12.0, 360.0);
        self.color = Rgb::from_hsv(self.hue, p.num("saturation") / 100.0, 1.0);
    }
    fn color_at(&self, _: u32, _: u32) -> Rgb {
        self.color
    }
}

#[derive(Default)]
struct RainbowWave {
    phase: f32,
    dx: f32,
    dy: f32,
    /// Degrees of hue per canvas pixel along the direction vector.
    k: f32,
    sat: f32,
}
impl Effect for RainbowWave {
    fn update(&mut self, ctx: &FrameCtx, p: &ParamSet) {
        advance(&mut self.phase, ctx.dt * p.num("speed") * 30.0, 360.0);
        (self.dx, self.dy) = direction(p.num("angle"));
        // `scale` 1..100 -> 3.2..320 canvas pixels per full colour cycle.
        self.k = 360.0 / (p.num("scale") * 3.2).max(1.0);
        self.sat = p.num("saturation") / 100.0;
    }
    fn color_at(&self, x: u32, y: u32) -> Rgb {
        let d = x as f32 * self.dx + y as f32 * self.dy;
        Rgb::from_hsv(d * self.k - self.phase, self.sat, 1.0)
    }
}

#[derive(Default)]
struct Plasma {
    t: f32,
    s: f32,
    hue_a: f32,
    hue_b: f32,
    cx: f32,
    cy: f32,
}
impl Effect for Plasma {
    fn update(&mut self, ctx: &FrameCtx, p: &ParamSet) {
        // The sine terms run at 1x, 0.7x, 1.3x and 0.9x of `t`; wrapping at 20π keeps every
        // one of them on a whole number of turns, so the wrap is seamless.
        advance(&mut self.t, ctx.dt * p.num("speed") * 0.5, 10.0 * TAU);
        self.s = p.num("scale") * 0.0008 + 0.004;
        self.hue_a = p.num("hue_a");
        self.hue_b = p.num("hue_b");
        self.cx = ctx.width * 0.5;
        self.cy = ctx.height * 0.5;
    }
    fn color_at(&self, x: u32, y: u32) -> Rgb {
        let (xf, yf, s, t) = (x as f32, y as f32, self.s, self.t);
        let v = (xf * s * 2.0 + t).sin()
            + (yf * s * 2.1 + t * 0.7).sin()
            + ((xf + yf) * s * 1.2 + t * 1.3).sin()
            + (((xf - self.cx).powi(2) + (yf - self.cy).powi(2)).sqrt() * s * 2.4 - t * 0.9).sin();
        let n = (v * 0.25 + 0.5).clamp(0.0, 1.0);
        Rgb::from_hsv(self.hue_a + (self.hue_b - self.hue_a) * n, 0.9, 0.35 + 0.65 * n)
    }
}

#[derive(Default)]
struct Breathing {
    phase: f32,
    color: Rgb,
}
impl Effect for Breathing {
    fn update(&mut self, ctx: &FrameCtx, p: &ParamSet) {
        advance(&mut self.phase, ctx.dt * p.num("speed") * 0.6, TAU);
        let floor = p.num("floor") / 100.0;
        let wave = self.phase.sin() * 0.5 + 0.5;
        self.color = p.color("color").scaled(floor + (1.0 - floor) * wave * wave);
    }
    fn color_at(&self, _: u32, _: u32) -> Rgb {
        self.color
    }
}

#[derive(Default)]
struct Gradient {
    drift: f32,
    a: Rgb,
    b: Rgb,
    dx: f32,
    dy: f32,
    span: f32,
}
impl Effect for Gradient {
    fn update(&mut self, ctx: &FrameCtx, p: &ParamSet) {
        advance(&mut self.drift, ctx.dt * p.num("speed") * 0.05, 1.0);
        self.a = p.color("color_a");
        self.b = p.color("color_b");
        (self.dx, self.dy) = direction(p.num("angle"));
        // Length of the canvas projected on the gradient axis, so 0..1 spans it exactly.
        self.span = (ctx.width * self.dx.abs() + ctx.height * self.dy.abs()).max(1.0);
    }
    fn color_at(&self, x: u32, y: u32) -> Rgb {
        let u = ((x as f32 * self.dx + y as f32 * self.dy) / self.span + self.drift).rem_euclid(1.0);
        // Triangle wave so the drift loops without a hard seam.
        self.a.lerp(self.b, 1.0 - (u * 2.0 - 1.0).abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{CANVAS_HEIGHT, CANVAS_WIDTH};

    const DT: f32 = 1.0 / 60.0;

    fn ctx(dt: f32) -> FrameCtx {
        FrameCtx { t: 0.0, dt, width: CANVAS_WIDTH as f32, height: CANVAS_HEIGHT as f32 }
    }

    /// A running effect with default parameters, advanced by `frames` frames.
    fn run(id: &str, frames: usize) -> (Box<dyn Effect>, ParamSet) {
        let def = find(id).unwrap();
        let params = ParamSet::new((def.specs)());
        let mut fx = (def.create)(&Assets::default());
        fx.update(&ctx(0.0), &params);
        for _ in 0..frames {
            fx.update(&ctx(DT), &params);
        }
        (fx, params)
    }

    fn canvas_after(id: &str, frames: usize) -> Canvas {
        let (fx, _) = run(id, frames);
        let mut c = Canvas::standard();
        paint(fx.as_ref(), &mut c);
        c
    }

    fn max_channel_diff(a: Rgb, b: Rgb) -> u8 {
        a.r.abs_diff(b.r).max(a.g.abs_diff(b.g)).max(a.b.abs_diff(b.b))
    }

    #[test]
    fn every_effect_renders_and_is_not_blank() {
        for def in REGISTRY {
            // The picture effect has nothing to show until a picture is chosen (see `image_fx`), and the
            // sound effects nothing until there is sound (see `audio_fx`).
            if def.id == "image" || def.id == "script" || def.audio {
                continue;
            }
            let c = canvas_after(def.id, 100);
            let first = c.pixels()[0];
            let varied = c.pixels().iter().any(|p| *p != first);
            let lit = c.pixels().iter().any(|p| *p != Rgb::BLACK);
            assert!(lit, "{} rendered only black", def.id);
            // solid / colour cycle / breathing are uniform by design.
            if !matches!(def.id, "solid" | "color_cycle" | "breathing") {
                assert!(varied, "{} rendered a flat canvas", def.id);
            }
        }
    }

    #[test]
    fn effects_are_deterministic() {
        for def in REGISTRY {
            assert!(canvas_after(def.id, 200).pixels() == canvas_after(def.id, 200).pixels(), "{}", def.id);
        }
    }

    #[test]
    fn animated_effects_change_over_time() {
        for id in ["color_cycle", "rainbow_wave", "plasma", "breathing", "gradient"] {
            assert!(canvas_after(id, 30).pixels() != canvas_after(id, 120).pixels(), "{id} is static");
        }
    }

    #[test]
    fn rainbow_wave_direction_zero_varies_along_x_only() {
        let c = canvas_after("rainbow_wave", 10);
        assert_eq!(c.get(10, 0), c.get(10, 199));
        assert_ne!(c.get(10, 0), c.get(60, 0));
    }

    #[test]
    fn effect_ids_are_unique() {
        let mut ids: Vec<_> = REGISTRY.iter().map(|e| e.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), REGISTRY.len());
    }

    #[test]
    fn changing_speed_does_not_make_the_animation_jump() {
        // With `t * speed` phases, doubling the speed after a minute would teleport the
        // colour by tens of degrees in a single frame. Accumulated phases move by one
        // frame's worth.
        let def = find("color_cycle").unwrap();
        let mut params = ParamSet::new((def.specs)());
        let mut fx = (def.create)(&Assets::default());
        for _ in 0..3600 {
            fx.update(&ctx(DT), &params);
        }
        let before = fx.color_at(0, 0);
        params.set("speed", &crate::ParamValue::Number(6.0)).unwrap();
        fx.update(&ctx(DT), &params);
        let after = fx.color_at(0, 0);
        assert!(max_channel_diff(before, after) <= 12, "colour jumped from {before:?} to {after:?}");
    }

    #[test]
    fn precision_survives_days_of_uptime() {
        // 3 simulated days at 20 fps; a phase based on absolute time would be badly
        // quantised by now.
        let (mut fx, params) = run("plasma", 0);
        for _ in 0..(3 * 24 * 3600 * 20) {
            fx.update(&ctx(0.05), &params);
        }
        let mut c = Canvas::standard();
        paint(fx.as_ref(), &mut c);
        let first = c.pixels()[0];
        assert!(c.pixels().iter().any(|p| *p != first));
        // Neighbouring pixels still differ smoothly (no quantisation staircase).
        assert!(max_channel_diff(c.get(100, 100), c.get(101, 100)) < 40);
    }

    #[test]
    fn plasma_wrap_is_seamless() {
        let def = find("plasma").unwrap();
        let params = ParamSet::new((def.specs)());
        let mut a = (def.create)(&Assets::default());
        let mut b = (def.create)(&Assets::default());
        a.update(&ctx(0.0), &params);
        b.update(&ctx(0.0), &params);
        // `a` runs exactly one wrap period (20π / (speed 3 * 0.5) seconds) ahead of `b`.
        let period_s = 10.0 * TAU / (3.0 * 0.5);
        for _ in 0..1000 {
            a.update(&ctx(period_s / 1000.0), &params);
        }
        let (mut ca, mut cb) = (Canvas::standard(), Canvas::standard());
        paint(a.as_ref(), &mut ca);
        paint(b.as_ref(), &mut cb);
        for (x, y) in [(0, 0), (50, 20), (160, 100), (319, 199)] {
            assert!(max_channel_diff(ca.get(x, y), cb.get(x, y)) <= 3, "({x},{y}) {:?} vs {:?}", ca.get(x, y), cb.get(x, y));
        }
    }

    #[test]
    fn sampling_equals_painting() {
        for def in REGISTRY {
            let (fx, _) = run(def.id, 77);
            let mut c = Canvas::standard();
            paint(fx.as_ref(), &mut c);
            for (x, y) in [(0u32, 0u32), (1, 1), (159, 99), (200, 3), (319, 199)] {
                assert_eq!(fx.color_at(x, y), c.get(x as i32, y as i32), "{} at ({x},{y})", def.id);
            }
        }
    }
}
