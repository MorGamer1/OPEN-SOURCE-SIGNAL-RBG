//! The picture effect: shows an uploaded picture (or animated GIF) on the canvas.
//!
//! Like every effect it is a function of position: `update` works out, once per frame, how canvas
//! pixels map onto the picture, and `color_at` reads the picture at that spot. Only the places
//! where an LED sits are ever read.

use std::sync::Arc;

use crate::effects::{Effect, FrameCtx};
use crate::images::{Assets, Image};
use crate::params::{ParamSet, ParamSpec};
use crate::Rgb;

pub fn specs() -> Vec<ParamSpec> {
    vec![
        ParamSpec::image("image", "Picture"),
        ParamSpec::list("fit", "Fit", &["cover", "contain", "stretch"], "cover").with_tooltip(
            "Cover fills the canvas and crops the picture. Contain shows all of it. Stretch fills the canvas and squashes the picture",
        ),
        ParamSpec::number("zoom", "Zoom", 10.0, 400.0, 100.0),
        ParamSpec::number("offset_x", "Move Left / Right", -100.0, 100.0, 0.0).with_tooltip("In percent of the canvas width"),
        ParamSpec::number("offset_y", "Move Up / Down", -100.0, 100.0, 0.0).with_tooltip("In percent of the canvas height"),
        ParamSpec::number("scroll_x", "Scroll Left / Right", -20.0, 20.0, 0.0)
            .with_tooltip("Percent of the picture per second. Positive moves it right. Scrolling repeats the picture"),
        ParamSpec::number("scroll_y", "Scroll Up / Down", -20.0, 20.0, 0.0)
            .with_tooltip("Percent of the picture per second. Positive moves it down"),
        ParamSpec::boolean("repeat", "Repeat the picture", false).with_tooltip("Fill the space the picture does not reach by repeating it"),
        ParamSpec::number("speed", "Animation Speed", 0.0, 400.0, 100.0).with_tooltip("For animated GIFs, in percent of normal speed"),
    ]
}

pub struct ImageFx {
    assets: Assets,
    /// The picture asked for, and the library version it was looked up at.
    name: String,
    seen: u64,
    image: Option<Arc<Image>>,
    /// Where we are in the animation, and how far the picture has scrolled, in picture pixels.
    clock_ms: f64,
    scroll_x: f32,
    scroll_y: f32,
    frame: usize,
    wrap: bool,
    /// Picture coordinates of canvas pixel centre `(X, Y)`: `u = X * ax + bx`, `v = Y * ay + by`.
    ax: f32,
    bx: f32,
    ay: f32,
    by: f32,
}

impl ImageFx {
    pub fn new(assets: Assets) -> Self {
        // `seen` starts out of step with the library, so the first `update` looks the picture up.
        Self {
            assets,
            name: String::new(),
            seen: u64::MAX,
            image: None,
            clock_ms: 0.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            frame: 0,
            wrap: false,
            ax: 1.0,
            bx: 0.0,
            ay: 1.0,
            by: 0.0,
        }
    }
}

impl Effect for ImageFx {
    fn update(&mut self, ctx: &FrameCtx, p: &ParamSet) {
        let wanted = p.text("image");
        let version = self.assets.images.version();
        if wanted != self.name || version != self.seen {
            if wanted != self.name {
                self.clock_ms = 0.0;
                self.scroll_x = 0.0;
                self.scroll_y = 0.0;
            }
            self.name = wanted.to_string();
            self.seen = version;
            self.image = self.assets.images.get(wanted);
        }
        let Some(img) = &self.image else { return };

        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let (cw, ch) = (ctx.width, ctx.height);
        let (mut sx, mut sy) = match p.text("fit") {
            "contain" => {
                let s = (cw / iw).min(ch / ih);
                (s, s)
            }
            "stretch" => (cw / iw, ch / ih),
            _ => {
                let s = (cw / iw).max(ch / ih);
                (s, s)
            }
        };
        let zoom = (p.num("zoom") / 100.0).clamp(0.1, 4.0);
        sx *= zoom;
        sy *= zoom;

        let (speed_x, speed_y) = (p.num("scroll_x"), p.num("scroll_y"));
        self.scroll_x = (self.scroll_x + ctx.dt * speed_x / 100.0 * iw).rem_euclid(iw);
        self.scroll_y = (self.scroll_y + ctx.dt * speed_y / 100.0 * ih).rem_euclid(ih);
        self.wrap = p.flag("repeat") || speed_x != 0.0 || speed_y != 0.0;

        let (off_x, off_y) = (p.num("offset_x") / 100.0 * cw, p.num("offset_y") / 100.0 * ch);
        self.ax = 1.0 / sx;
        self.ay = 1.0 / sy;
        self.bx = iw / 2.0 - (cw / 2.0 + off_x) * self.ax - self.scroll_x;
        self.by = ih / 2.0 - (ch / 2.0 + off_y) * self.ay - self.scroll_y;

        if img.animated() {
            self.clock_ms =
                (self.clock_ms + f64::from(ctx.dt) * 1000.0 * f64::from(p.num("speed")) / 100.0).rem_euclid(f64::from(img.duration_ms()));
            self.frame = img.frame_at(self.clock_ms);
        } else {
            self.frame = 0;
        }
    }

    fn color_at(&self, x: u32, y: u32) -> Rgb {
        match &self.image {
            Some(img) => img.sample(self.frame, (x as f32 + 0.5) * self.ax + self.bx, (y as f32 + 0.5) * self.ay + self.by, self.wrap),
            None => Rgb::BLACK,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::find;
    use crate::images::Image;
    use crate::params::ParamValue;
    use crate::{CANVAS_HEIGHT, CANVAS_WIDTH};

    const RED: Rgb = Rgb::new(255, 0, 0);
    const BLUE: Rgb = Rgb::new(0, 0, 255);

    fn ctx(dt: f32) -> FrameCtx {
        FrameCtx { t: 0.0, dt, width: CANVAS_WIDTH as f32, height: CANVAS_HEIGHT as f32 }
    }

    /// The image effect, with `assets`, and its parameters set from `(name, value)` pairs.
    fn make(assets: &Assets, set: &[(&str, ParamValue)]) -> (Box<dyn Effect>, ParamSet) {
        let def = find("image").expect("the effect is registered");
        let mut params = ParamSet::new((def.specs)());
        for (key, value) in set {
            params.set(key, value).unwrap();
        }
        let mut effect = (def.create)(assets);
        effect.update(&ctx(0.0), &params);
        (effect, params)
    }

    /// Bilinear blending means a colour is only exact at a pixel's centre; this allows a little blend.
    fn near(got: Rgb, want: Rgb) {
        let close = |a: u8, b: u8| a.abs_diff(b) <= 8;
        assert!(close(got.r, want.r) && close(got.g, want.g) && close(got.b, want.b), "{got:?} is not near {want:?}");
    }

    fn text(s: &str) -> ParamValue {
        ParamValue::Text(s.into())
    }

    fn num(n: f64) -> ParamValue {
        ParamValue::Number(n)
    }

    /// Two pixels side by side: red on the left, blue on the right.
    fn left_right(assets: &Assets, name: &str) {
        assets.images.insert(name, Image::new(2, 1, &[255, 0, 0, 0, 0, 255], &[0]).unwrap()).unwrap();
    }

    #[test]
    fn it_is_a_registered_effect_with_a_picture_control() {
        let def = find("image").unwrap();
        let specs = (def.specs)();
        assert!(specs.iter().any(|s| s.property == "image"));
        let json = serde_json::to_value(&specs[0]).unwrap();
        assert_eq!(json["type"], "image");
    }

    #[test]
    fn without_a_picture_it_is_dark() {
        let assets = Assets::default();
        let (fx, _) = make(&assets, &[]);
        assert_eq!(fx.color_at(100, 100), Rgb::BLACK);
        let (fx, _) = fx_named(&assets, "nothing stored under this name");
        assert_eq!(fx.color_at(100, 100), Rgb::BLACK);
    }

    fn fx_named(assets: &Assets, name: &str) -> (Box<dyn Effect>, ParamSet) {
        make(assets, &[("image", text(name))])
    }

    #[test]
    fn cover_fills_the_canvas_and_crops_the_picture() {
        let assets = Assets::default();
        // A 2 x 1 picture on a 320 x 200 canvas is scaled to 400 x 200, so 40 pixels are cut off each side.
        left_right(&assets, "p");
        let (fx, _) = fx_named(&assets, "p");
        assert_eq!(fx.color_at(5, 100), RED);
        assert_eq!(fx.color_at(314, 100), BLUE);
        // In between, red turns into blue.
        let middle = fx.color_at(160, 100);
        assert!(middle.r > 100 && middle.b > 100 && middle.g == 0, "{middle:?}");
        assert!(fx.color_at(100, 100).r > fx.color_at(220, 100).r, "red fades towards the right");
        assert_eq!(fx.color_at(5, 2), RED, "top and bottom are filled too");
        assert_eq!(fx.color_at(314, 197), BLUE);
    }

    #[test]
    fn contain_shows_all_of_it_with_bars() {
        let assets = Assets::default();
        left_right(&assets, "p");
        let (fx, _) = make(&assets, &[("image", text("p")), ("fit", text("contain"))]);
        // 2 x 1 scaled to 320 x 160: bars 20 pixels high above and below.
        assert_eq!(fx.color_at(10, 100), RED);
        assert_eq!(fx.color_at(310, 100), BLUE);
        assert_eq!(fx.color_at(10, 10), Rgb::BLACK, "the bar above");
        assert_eq!(fx.color_at(10, 190), Rgb::BLACK, "the bar below");
        // Repeating fills the bars with more of the picture instead.
        let (fx, _) = make(&assets, &[("image", text("p")), ("fit", text("contain")), ("repeat", ParamValue::Bool(true))]);
        assert_ne!(fx.color_at(10, 10), Rgb::BLACK);
    }

    #[test]
    fn stretch_squashes_to_the_canvas() {
        let assets = Assets::default();
        // A tall 1 x 2 picture: red above blue.
        assets.images.insert("tall", Image::new(1, 2, &[255, 0, 0, 0, 0, 255], &[0]).unwrap()).unwrap();
        let (fx, _) = make(&assets, &[("image", text("tall")), ("fit", text("stretch"))]);
        assert_eq!(fx.color_at(0, 5), RED);
        assert_eq!(fx.color_at(319, 195), BLUE);
        assert_eq!(fx.color_at(160, 40), RED);
        assert_eq!(fx.color_at(160, 160), BLUE);
    }

    #[test]
    fn zoom_and_moving_pick_a_part_of_the_picture() {
        let assets = Assets::default();
        // Three red pixels and a blue one, stretched over the canvas: blue is the right-hand quarter.
        assets.images.insert("wide", Image::new(4, 1, &[255, 0, 0, 255, 0, 0, 255, 0, 0, 0, 0, 255], &[0]).unwrap()).unwrap();
        let (plain, _) = make(&assets, &[("image", text("wide")), ("fit", text("stretch"))]);
        assert_eq!(plain.color_at(280, 100), BLUE);
        assert_eq!(plain.color_at(100, 100), RED);
        // Zoomed in to 200 % around the middle, the blue quarter is pushed off the right edge.
        let (zoomed, _) = make(&assets, &[("image", text("wide")), ("fit", text("stretch")), ("zoom", num(200.0))]);
        assert!(zoomed.color_at(280, 100).b < 100, "{:?}", zoomed.color_at(280, 100));
        assert_eq!(zoomed.color_at(100, 100), RED);

        // Moving a 2 x 1 picture left by half the canvas: blue is now under the left half, and the
        // right half is beyond the picture.
        left_right(&assets, "p");
        let (moved, _) = make(&assets, &[("image", text("p")), ("fit", text("stretch")), ("offset_x", num(-50.0))]);
        assert_eq!(moved.color_at(80, 100), BLUE);
        assert_eq!(moved.color_at(240, 100), Rgb::BLACK);
    }

    #[test]
    fn scrolling_moves_the_picture_and_repeats_it() {
        let assets = Assets::default();
        left_right(&assets, "p");
        let (mut fx, params) = make(&assets, &[("image", text("p")), ("fit", text("stretch")), ("scroll_x", num(10.0))]);
        near(fx.color_at(80, 100), RED);
        near(fx.color_at(240, 100), BLUE);
        // 10 % of the picture per second: after 5 s it has moved half its width (one pixel, which is
        // half of the canvas), so blue is now on the left and red on the right.
        for _ in 0..50 {
            fx.update(&ctx(0.1), &params);
        }
        near(fx.color_at(80, 100), BLUE);
        near(fx.color_at(240, 100), RED);
        // After a full 10 s it is back where it started.
        for _ in 0..50 {
            fx.update(&ctx(0.1), &params);
        }
        near(fx.color_at(80, 100), RED);
    }

    #[test]
    fn an_animated_picture_plays_at_the_speed_asked_for() {
        let assets = Assets::default();
        // Red for 100 ms, then blue for 100 ms.
        assets.images.insert("gif", Image::new(1, 1, &[255, 0, 0, 0, 0, 255], &[100, 100]).unwrap()).unwrap();
        let (mut fx, params) = fx_named(&assets, "gif");
        assert_eq!(fx.color_at(10, 10), RED);
        fx.update(&ctx(0.12), &params);
        assert_eq!(fx.color_at(10, 10), BLUE);
        fx.update(&ctx(0.1), &params);
        assert_eq!(fx.color_at(10, 10), RED, "it loops");

        // At half speed the same 0.12 s only gets 60 ms in: still the first frame.
        let (mut slow, params) = make(&assets, &[("image", text("gif")), ("speed", num(50.0))]);
        slow.update(&ctx(0.12), &params);
        assert_eq!(slow.color_at(10, 10), RED);
        // Speed 0 holds the first frame for ever.
        let (mut held, params) = make(&assets, &[("image", text("gif")), ("speed", num(0.0))]);
        for _ in 0..20 {
            held.update(&ctx(0.1), &params);
        }
        assert_eq!(held.color_at(10, 10), RED);
    }

    #[test]
    fn a_picture_uploaded_later_or_replaced_shows_up_without_changing_the_settings() {
        let assets = Assets::default();
        let (mut fx, params) = fx_named(&assets, "later");
        assert_eq!(fx.color_at(100, 100), Rgb::BLACK);
        assets.images.insert("later", Image::new(1, 1, &[10, 20, 30], &[0]).unwrap()).unwrap();
        fx.update(&ctx(0.016), &params);
        assert_eq!(fx.color_at(100, 100), Rgb::new(10, 20, 30), "found on the next frame");
        assets.images.insert("later", Image::new(1, 1, &[40, 50, 60], &[0]).unwrap()).unwrap();
        fx.update(&ctx(0.016), &params);
        assert_eq!(fx.color_at(100, 100), Rgb::new(40, 50, 60), "replaced");
        assets.images.remove("later");
        fx.update(&ctx(0.016), &params);
        assert_eq!(fx.color_at(100, 100), Rgb::BLACK, "removed: dark, not a crash");
    }

    #[test]
    fn two_effects_with_different_libraries_do_not_see_each_other() {
        let (a, b) = (Assets::default(), Assets::default());
        a.images.insert("x", Image::new(1, 1, &[9, 9, 9], &[0]).unwrap()).unwrap();
        let (fa, _) = fx_named(&a, "x");
        let (fb, _) = fx_named(&b, "x");
        assert_eq!(fa.color_at(1, 1), Rgb::new(9, 9, 9));
        assert_eq!(fb.color_at(1, 1), Rgb::BLACK);
    }

    #[test]
    fn odd_numbers_never_panic() {
        let assets = Assets::default();
        left_right(&assets, "p");
        for set in [
            vec![("zoom", num(10.0)), ("fit", text("contain"))],
            vec![("zoom", num(400.0)), ("offset_x", num(100.0)), ("offset_y", num(-100.0))],
            vec![("scroll_x", num(-20.0)), ("scroll_y", num(20.0))],
        ] {
            let mut all = vec![("image", text("p"))];
            all.extend(set);
            let (mut fx, params) = make(&assets, &all);
            for _ in 0..30 {
                fx.update(&ctx(0.25), &params);
            }
            for (x, y) in [(0, 0), (319, 199), (160, 100)] {
                let _ = fx.color_at(x, y);
            }
        }
    }
}
