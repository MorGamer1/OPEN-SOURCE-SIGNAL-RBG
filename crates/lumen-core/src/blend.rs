//! How one layer's colour is laid over the colours below it.

use serde::{Deserialize, Serialize};

use crate::color::Rgb;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlendMode {
    /// The layer covers what is below it (as much as its opacity says).
    #[default]
    Normal,
    /// The colours are added: light on light, never darker. Good for glows over a background.
    Add,
    /// The colours are multiplied: the layer darkens, and black cuts holes. Good for masks.
    Multiply,
    /// The opposite of multiply: the layer lightens, and black changes nothing.
    Screen,
}

impl BlendMode {
    pub const ALL: [BlendMode; 4] = [BlendMode::Normal, BlendMode::Add, BlendMode::Multiply, BlendMode::Screen];
}

/// Lays `top` over `base`. `opacity` (0 to 1) is how much of the blended result is used: 0 leaves
/// `base` alone, 1 gives the full result of the mode.
pub fn blend(base: Rgb, top: Rgb, mode: BlendMode, opacity: f32) -> Rgb {
    let t = if opacity.is_finite() { opacity.clamp(0.0, 1.0) } else { 0.0 };
    if t <= 0.0 {
        return base;
    }
    if mode == BlendMode::Normal && t >= 1.0 {
        return top;
    }
    let channel = |b: u8, s: u8| -> u8 {
        let (b, s) = (f32::from(b), f32::from(s));
        let mixed = match mode {
            BlendMode::Normal => s,
            BlendMode::Add => (b + s).min(255.0),
            BlendMode::Multiply => b * s / 255.0,
            BlendMode::Screen => 255.0 - (255.0 - b) * (255.0 - s) / 255.0,
        };
        (b + (mixed - b) * t + 0.5).clamp(0.0, 255.0) as u8
    };
    Rgb::new(channel(base.r, top.r), channel(base.g, top.g), channel(base.b, top.b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = Rgb::new(255, 0, 0);
    const BLUE: Rgb = Rgb::new(0, 0, 255);
    const GREY: Rgb = Rgb::new(128, 128, 128);

    #[test]
    fn normal_covers_in_proportion_to_opacity() {
        assert_eq!(blend(BLUE, RED, BlendMode::Normal, 1.0), RED);
        assert_eq!(blend(BLUE, RED, BlendMode::Normal, 0.0), BLUE);
        assert_eq!(blend(BLUE, RED, BlendMode::Normal, 0.5), Rgb::new(128, 0, 128));
        assert_eq!(blend(Rgb::BLACK, RED, BlendMode::Normal, 0.25), Rgb::new(64, 0, 0), "a base layer at 25 % is a dimmer one");
    }

    #[test]
    fn add_lightens_and_never_wraps() {
        assert_eq!(blend(RED, BLUE, BlendMode::Add, 1.0), Rgb::new(255, 0, 255));
        assert_eq!(blend(Rgb::new(200, 200, 200), Rgb::new(200, 100, 0), BlendMode::Add, 1.0), Rgb::new(255, 255, 200));
        assert_eq!(blend(Rgb::BLACK, RED, BlendMode::Add, 1.0), RED, "black below changes nothing");
        assert_eq!(blend(BLUE, RED, BlendMode::Add, 0.5), Rgb::new(128, 0, 255));
    }

    #[test]
    fn multiply_darkens_and_black_cuts_holes() {
        assert_eq!(blend(RED, BLUE, BlendMode::Multiply, 1.0), Rgb::BLACK, "no colour in common");
        assert_eq!(blend(RED, Rgb::WHITE, BlendMode::Multiply, 1.0), RED, "white changes nothing");
        assert_eq!(blend(RED, Rgb::BLACK, BlendMode::Multiply, 1.0), Rgb::BLACK);
        assert_eq!(blend(Rgb::WHITE, GREY, BlendMode::Multiply, 1.0), GREY);
        assert_eq!(blend(RED, Rgb::BLACK, BlendMode::Multiply, 0.5), Rgb::new(128, 0, 0), "half opacity: half way to the hole");
    }

    #[test]
    fn screen_lightens_and_black_changes_nothing() {
        assert_eq!(blend(RED, Rgb::BLACK, BlendMode::Screen, 1.0), RED);
        assert_eq!(blend(RED, BLUE, BlendMode::Screen, 1.0), Rgb::new(255, 0, 255));
        assert_eq!(blend(GREY, GREY, BlendMode::Screen, 1.0), Rgb::new(192, 192, 192));
        assert_eq!(blend(Rgb::WHITE, GREY, BlendMode::Screen, 1.0), Rgb::WHITE);
    }

    #[test]
    fn nonsense_opacity_is_harmless() {
        assert_eq!(blend(BLUE, RED, BlendMode::Normal, f32::NAN), BLUE);
        assert_eq!(blend(BLUE, RED, BlendMode::Normal, -3.0), BLUE);
        assert_eq!(blend(BLUE, RED, BlendMode::Normal, 9.0), RED);
        assert_eq!(blend(BLUE, RED, BlendMode::Add, f32::INFINITY), BLUE, "not a number we can use: nothing happens");
    }

    #[test]
    fn every_mode_keeps_the_channels_in_range() {
        let samples = [0u8, 1, 127, 128, 254, 255];
        for mode in BlendMode::ALL {
            for &a in &samples {
                for &b in &samples {
                    for t in [0.0, 0.3, 1.0] {
                        let out = blend(Rgb::new(a, b, a), Rgb::new(b, a, b), mode, t);
                        // u8 cannot leave 0..=255; this checks that nothing panics on the way.
                        let _ = out;
                    }
                }
            }
        }
    }

    #[test]
    fn modes_are_named_in_lowercase_in_json() {
        assert_eq!(serde_json::to_string(&BlendMode::Multiply).unwrap(), "\"multiply\"");
        assert_eq!(serde_json::from_str::<BlendMode>("\"screen\"").unwrap(), BlendMode::Screen);
        assert!(serde_json::from_str::<BlendMode>("\"dodge\"").is_err());
        assert_eq!(BlendMode::default(), BlendMode::Normal);
    }
}
