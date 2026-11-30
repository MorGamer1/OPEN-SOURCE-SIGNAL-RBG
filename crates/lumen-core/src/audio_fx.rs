//! Effects that follow sound: a spectrum of dancing bars, and a colour that pulses with the music.
//!
//! They read the shared [`AudioFeed`](crate::audio::AudioFeed) once per frame. Sound that has stopped
//! arriving (nothing is playing) counts as silence, so the lights fall dark instead of freezing on
//! the last bars.

use std::time::Duration;

use crate::audio::{Levels, BANDS};
use crate::effects::{Effect, FrameCtx};
use crate::images::Assets;
use crate::params::{ParamSet, ParamSpec};
use crate::Rgb;

/// Sound older than this counts as silence.
const MAX_AGE: Duration = Duration::from_millis(300);

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// How much to scale the levels: 50 leaves them as they are, 1 is a quarter, 100 about four times.
fn gain(sensitivity: f32) -> f32 {
    10f32.powf((sensitivity - 50.0) / 50.0 * 0.6)
}

/// How fast a bar may fall, in full heights per second: 100 smoothing falls slowly, 0 almost at once.
fn fall_per_second(smoothing: f32) -> f32 {
    lerp(10.0, 1.2, (smoothing / 100.0).clamp(0.0, 1.0))
}

/// Rises at once, falls at most `fall * dt`.
fn follow(current: &mut f32, target: f32, fall: f32, dt: f32) {
    *current = if target >= *current { target } else { (*current - fall * dt).max(target) };
}

pub fn spectrum_specs() -> Vec<ParamSpec> {
    vec![
        ParamSpec::number("sensitivity", "Sensitivity", 1.0, 100.0, 50.0).with_tooltip("How tall the bars get for the same sound"),
        ParamSpec::number("smoothing", "Smoothing", 0.0, 100.0, 50.0).with_tooltip("How slowly the bars fall back"),
        ParamSpec::hue("hue", "Start Hue", 200.0),
        ParamSpec::number("hue_range", "Colour Spread", 0.0, 360.0, 160.0)
            .with_tooltip("How far the colour changes from the lowest sounds to the highest"),
        ParamSpec::boolean("mirror", "Mirror from the middle", false).with_tooltip("Bass in the middle, treble at both edges"),
    ]
}

pub struct Spectrum {
    assets: Assets,
    bars: [f32; BANDS],
    mirror: bool,
    hue: f32,
    range: f32,
    width: f32,
    height: f32,
}

impl Spectrum {
    pub fn new(assets: Assets) -> Self {
        Self { assets, bars: [0.0; BANDS], mirror: false, hue: 200.0, range: 160.0, width: 320.0, height: 200.0 }
    }
}

impl Effect for Spectrum {
    fn update(&mut self, ctx: &FrameCtx, p: &ParamSet) {
        let levels = self.assets.audio.fresh(MAX_AGE);
        let (g, fall) = (gain(p.num("sensitivity")), fall_per_second(p.num("smoothing")));
        for (bar, band) in self.bars.iter_mut().zip(levels.bands) {
            follow(bar, (band * g).clamp(0.0, 1.0), fall, ctx.dt);
        }
        self.mirror = p.flag("mirror");
        self.hue = p.num("hue");
        self.range = p.num("hue_range");
        (self.width, self.height) = (ctx.width, ctx.height);
    }

    fn color_at(&self, x: u32, y: u32) -> Rgb {
        let across = (x as f32 / (self.width - 1.0).max(1.0)).clamp(0.0, 1.0);
        let t = if self.mirror { (across * 2.0 - 1.0).abs() } else { across };
        let at = t * (BANDS - 1) as f32;
        let i = (at.floor() as usize).min(BANDS - 1);
        let bar = lerp(self.bars[i], self.bars[(i + 1).min(BANDS - 1)], at - i as f32);
        let from_bottom = 1.0 - (y as f32 / (self.height - 1.0).max(1.0)).clamp(0.0, 1.0);
        if bar <= 0.0 || from_bottom > bar {
            return Rgb::BLACK;
        }
        // Brighter towards the top of the bar, with a soft top edge.
        let body = lerp(1.0, 0.45, from_bottom / bar);
        let edge = ((bar - from_bottom) / 0.04).clamp(0.0, 1.0);
        Rgb::from_hsv(self.hue + self.range * t, 1.0, body * edge)
    }
}

pub fn pulse_specs() -> Vec<ParamSpec> {
    vec![
        ParamSpec::color("color", "Color", "#ff2d55"),
        ParamSpec::list("source", "React to", &["volume", "bass", "mid", "treble", "beat"], "volume")
            .with_tooltip("Volume follows how loud it is, beat flashes on each drum hit"),
        ParamSpec::number("sensitivity", "Sensitivity", 1.0, 100.0, 50.0),
        ParamSpec::number("smoothing", "Smoothing", 0.0, 100.0, 40.0),
        ParamSpec::number("floor", "Minimum Brightness", 0.0, 50.0, 5.0).with_tooltip("How bright it stays when it is quiet, in percent"),
        ParamSpec::boolean("rainbow", "Cycle the colour", false).with_tooltip("Ignore the colour and drift round the colour wheel"),
    ]
}

pub struct Pulse {
    assets: Assets,
    value: f32,
    hue: f32,
    color: Rgb,
    rainbow: bool,
    floor: f32,
}

impl Pulse {
    pub fn new(assets: Assets) -> Self {
        Self { assets, value: 0.0, hue: 0.0, color: Rgb::BLACK, rainbow: false, floor: 0.0 }
    }

    fn pick(levels: &Levels, source: &str) -> f32 {
        match source {
            "bass" => levels.bass,
            "mid" => levels.mid,
            "treble" => levels.treble,
            "beat" => levels.beat,
            _ => levels.level,
        }
    }
}

impl Effect for Pulse {
    fn update(&mut self, ctx: &FrameCtx, p: &ParamSet) {
        let levels = self.assets.audio.fresh(MAX_AGE);
        let target = (Self::pick(&levels, p.text("source")) * gain(p.num("sensitivity"))).clamp(0.0, 1.0);
        follow(&mut self.value, target, fall_per_second(p.num("smoothing")), ctx.dt);
        self.hue = (self.hue + ctx.dt * 30.0).rem_euclid(360.0);
        self.rainbow = p.flag("rainbow");
        self.color = p.color("color");
        self.floor = (p.num("floor") / 100.0).clamp(0.0, 0.5);
    }

    fn color_at(&self, _: u32, _: u32) -> Rgb {
        // Silence is dark, whatever the minimum brightness: that setting is for quiet music.
        let silent = self.value <= 0.0;
        let brightness = if silent { 0.0 } else { lerp(self.floor, 1.0, self.value) };
        if self.rainbow {
            Rgb::from_hsv(self.hue, 1.0, brightness)
        } else {
            self.color.scaled(brightness)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Levels;
    use crate::effects::find;
    use crate::params::ParamValue;
    use crate::{CANVAS_HEIGHT, CANVAS_WIDTH};

    fn ctx(dt: f32) -> FrameCtx {
        FrameCtx { t: 0.0, dt, width: CANVAS_WIDTH as f32, height: CANVAS_HEIGHT as f32 }
    }

    fn make(assets: &Assets, id: &str, set: &[(&str, ParamValue)]) -> (Box<dyn Effect>, ParamSet) {
        let def = find(id).expect("registered");
        let mut params = ParamSet::new((def.specs)());
        for (k, v) in set {
            params.set(k, v).unwrap();
        }
        let mut fx = (def.create)(assets);
        fx.update(&ctx(0.0), &params);
        (fx, params)
    }

    fn text(s: &str) -> ParamValue {
        ParamValue::Text(s.into())
    }

    fn num(n: f64) -> ParamValue {
        ParamValue::Number(n)
    }

    fn play(assets: &Assets, levels: Levels) {
        assets.audio.set(levels);
    }

    fn lit(c: Rgb) -> bool {
        c != Rgb::BLACK
    }

    #[test]
    fn both_are_registered_and_say_they_need_sound() {
        for id in ["spectrum", "audio_pulse"] {
            let def = find(id).unwrap();
            assert!(def.audio, "{id}");
            assert!(!(def.specs)().is_empty());
        }
        assert!(!find("solid").unwrap().audio && !find("image").unwrap().audio);
    }

    #[test]
    fn with_no_sound_both_are_dark() {
        let assets = Assets::default();
        for id in ["spectrum", "audio_pulse"] {
            let (fx, _) = make(&assets, id, &[]);
            assert!(!lit(fx.color_at(160, 100)) && !lit(fx.color_at(5, 195)), "{id}");
        }
    }

    #[test]
    fn a_loud_band_makes_a_tall_bar_in_its_column() {
        let assets = Assets::default();
        let (mut fx, params) = make(&assets, "spectrum", &[]);
        let mut bands = [0.0; BANDS];
        bands[0] = 1.0; // the lowest sounds only
        play(&assets, Levels { level: 1.0, bands, ..Levels::default() });
        fx.update(&ctx(0.016), &params);
        assert!(lit(fx.color_at(2, 195)), "the bottom of the left edge is lit");
        assert!(lit(fx.color_at(2, 20)), "and the bar is tall: it reaches near the top");
        assert!(!lit(fx.color_at(160, 195)), "the middle of the canvas is quiet");
        assert!(!lit(fx.color_at(317, 195)), "so is the right edge");
    }

    #[test]
    fn a_half_height_bar_stops_half_way_up() {
        let assets = Assets::default();
        let (mut fx, params) = make(&assets, "spectrum", &[("sensitivity", num(50.0))]);
        play(&assets, Levels { bands: [0.5; BANDS], ..Levels::default() });
        fx.update(&ctx(0.016), &params);
        assert!(lit(fx.color_at(100, 150)), "below the middle");
        assert!(!lit(fx.color_at(100, 40)), "above the bar");
    }

    #[test]
    fn mirror_puts_the_bass_in_the_middle() {
        let assets = Assets::default();
        let mut bands = [0.0; BANDS];
        bands[0] = 1.0;
        play(&assets, Levels { bands, ..Levels::default() });
        let (mut plain, params) = make(&assets, "spectrum", &[]);
        plain.update(&ctx(0.016), &params);
        assert!(lit(plain.color_at(2, 195)) && !lit(plain.color_at(160, 195)));
        let (mut mirrored, params) = make(&assets, "spectrum", &[("mirror", ParamValue::Bool(true))]);
        mirrored.update(&ctx(0.016), &params);
        assert!(lit(mirrored.color_at(160, 195)), "bass in the middle");
        assert!(!lit(mirrored.color_at(2, 195)) && !lit(mirrored.color_at(317, 195)), "and not at the edges");
    }

    #[test]
    fn sensitivity_makes_the_same_sound_taller() {
        let assets = Assets::default();
        play(&assets, Levels { bands: [0.3; BANDS], ..Levels::default() });
        let height_of = |sensitivity: f64| {
            let (mut fx, params) = make(&assets, "spectrum", &[("sensitivity", num(sensitivity))]);
            fx.update(&ctx(0.016), &params);
            (0..200).filter(|y| lit(fx.color_at(100, *y))).count()
        };
        let (low, normal, high) = (height_of(10.0), height_of(50.0), height_of(90.0));
        assert!(low < normal && normal < high, "{low} < {normal} < {high}");
    }

    #[test]
    fn bars_fall_back_slowly_when_the_sound_stops_and_faster_with_less_smoothing() {
        let assets = Assets::default();
        let after_half_a_second = |smoothing: f64| {
            let (mut fx, params) = make(&assets, "spectrum", &[("smoothing", num(smoothing))]);
            play(&assets, Levels { bands: [1.0; BANDS], ..Levels::default() });
            fx.update(&ctx(0.016), &params);
            assets.audio.clear(); // the sound stops
            for _ in 0..30 {
                fx.update(&ctx(1.0 / 60.0), &params);
            }
            (0..200).filter(|y| lit(fx.color_at(100, *y))).count()
        };
        let (smooth, snappy) = (after_half_a_second(100.0), after_half_a_second(0.0));
        assert!(smooth > snappy, "smooth {smooth} vs snappy {snappy}");
        assert!(smooth > 0, "a very smooth bar is still falling after half a second");
        assert_eq!(snappy, 0, "a snappy one is gone");
    }

    #[test]
    fn the_colour_runs_across_the_bars() {
        let assets = Assets::default();
        play(&assets, Levels { bands: [1.0; BANDS], ..Levels::default() });
        let (mut fx, params) = make(&assets, "spectrum", &[("hue", num(0.0)), ("hue_range", num(240.0))]);
        fx.update(&ctx(0.016), &params);
        let (left, right) = (fx.color_at(2, 190), fx.color_at(317, 190));
        assert!(left.r > left.b, "the left is reddish: {left:?}");
        assert!(right.b > right.r, "the right is bluish: {right:?}");
    }

    #[test]
    fn pulse_follows_the_chosen_part_of_the_sound() {
        let assets = Assets::default();
        let levels = Levels { level: 0.2, bass: 0.9, treble: 0.1, beat: 0.0, ..Levels::default() };
        play(&assets, levels);
        let brightness = |source: &str| {
            let (mut fx, params) = make(
                &assets,
                "audio_pulse",
                &[("source", text(source)), ("color", text("#ffffff")), ("floor", num(0.0)), ("smoothing", num(0.0))],
            );
            fx.update(&ctx(0.016), &params);
            fx.color_at(0, 0).r
        };
        assert!(brightness("bass") > brightness("volume") && brightness("volume") > brightness("treble"));
        assert_eq!(brightness("beat"), 0, "no beat right now");
        play(&assets, Levels { beat: 1.0, ..levels });
        assert!(brightness("beat") > 200, "a beat flashes");
    }

    #[test]
    fn pulse_is_dark_in_silence_even_with_a_minimum_brightness() {
        let assets = Assets::default();
        let (mut fx, params) = make(&assets, "audio_pulse", &[("floor", num(40.0))]);
        fx.update(&ctx(0.016), &params);
        assert_eq!(fx.color_at(0, 0), Rgb::BLACK, "the minimum is for quiet music, not for no music");
        play(&assets, Levels { level: 0.02, ..Levels::default() });
        fx.update(&ctx(0.016), &params);
        assert!(lit(fx.color_at(0, 0)), "very quiet music keeps at least the minimum");
    }

    #[test]
    fn pulse_can_cycle_the_colour() {
        let assets = Assets::default();
        play(&assets, Levels { level: 1.0, ..Levels::default() });
        let (mut fx, params) = make(&assets, "audio_pulse", &[("rainbow", ParamValue::Bool(true))]);
        fx.update(&ctx(0.016), &params);
        let before = fx.color_at(0, 0);
        for _ in 0..120 {
            play(&assets, Levels { level: 1.0, ..Levels::default() });
            fx.update(&ctx(1.0 / 60.0), &params);
        }
        assert_ne!(fx.color_at(0, 0), before, "two seconds later the colour has moved");
    }

    #[test]
    fn stale_sound_counts_as_silence() {
        let assets = Assets::default();
        let (mut fx, params) = make(&assets, "audio_pulse", &[("smoothing", num(0.0))]);
        play(&assets, Levels { level: 1.0, ..Levels::default() });
        fx.update(&ctx(0.016), &params);
        assert!(lit(fx.color_at(0, 0)));
        std::thread::sleep(MAX_AGE + Duration::from_millis(60));
        fx.update(&ctx(0.5), &params);
        assert_eq!(fx.color_at(0, 0), Rgb::BLACK, "nothing arrived for a while: dark");
    }

    #[test]
    fn two_effects_with_different_feeds_do_not_hear_each_other() {
        let (a, b) = (Assets::default(), Assets::default());
        play(&a, Levels { level: 1.0, ..Levels::default() });
        let (mut fa, pa) = make(&a, "audio_pulse", &[]);
        let (mut fb, pb) = make(&b, "audio_pulse", &[]);
        fa.update(&ctx(0.016), &pa);
        fb.update(&ctx(0.016), &pb);
        assert!(lit(fa.color_at(0, 0)) && !lit(fb.color_at(0, 0)));
    }

    #[test]
    fn the_scene_says_whether_any_shown_layer_needs_sound() {
        let mut s = crate::Scene::new();
        assert!(!s.uses_audio());
        let layer = s.add_layer("spectrum").unwrap();
        assert!(s.uses_audio());
        s.patch_layer(layer, crate::LayerPatch { enabled: Some(false), ..Default::default() }).unwrap();
        assert!(!s.uses_audio(), "a layer that is switched off needs no sound");
        s.patch_layer(layer, crate::LayerPatch { enabled: Some(true), ..Default::default() }).unwrap();
        s.set_layer_effect(layer, "solid").unwrap();
        assert!(!s.uses_audio(), "and neither does one that now shows a solid colour");
    }
}
