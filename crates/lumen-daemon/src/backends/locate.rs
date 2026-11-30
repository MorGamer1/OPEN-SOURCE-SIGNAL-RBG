//! "Where is this LED?": lights a run of a device's LEDs and turns everything else off, for a
//! little while, so a person can see which physical fan, cooler or strip a range of LEDs is.
//!
//! This is what the setup tools stand on. A lighting header drives a whole chain as one long
//! list of LEDs, and nothing in the list says where one fan ends and the next begins; the person
//! steps through it and watches the lights.
//!
//! The frame replaces the effect's colours for that device only, and only until it is cancelled
//! or runs out of time. The effect keeps running underneath and takes over again afterwards.

use lumen_core::Rgb;
use serde::{Deserialize, Serialize};

pub const DEFAULT_SECONDS: u32 = 20;
pub const MAX_SECONDS: u32 = 120;

/// A short run is bright; a long one is dimmer, because an addressable header can only feed so
/// much current and a long chain at full white is the way to trip its protection.
const BRIGHT: u8 = 200;
const DIM: u8 = 110;
const SHORT_RUN: u32 = 8;
/// In `Direction` mode, the LEDs after the first three are shown faintly.
const FAINT: u8 = 30;

const _: () = assert!(DIM < BRIGHT, "a long run must be dimmer than a short one");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocateMode {
    /// Every LED in the run is lit white.
    #[default]
    Range,
    /// The first LED of the run is red, the second green and the third blue, the rest faint white:
    /// the way the chain runs is the way red, green, blue go. Meant for finding the start of a ring
    /// and which way round it goes.
    Direction,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocateSpec {
    /// The first LED of the run, counted from 0 along the device's LEDs.
    pub first: u32,
    pub count: u32,
    #[serde(default)]
    pub mode: LocateMode,
    /// How long it stays lit unless asked again or cancelled.
    #[serde(default = "default_seconds")]
    pub seconds: u32,
}

fn default_seconds() -> u32 {
    DEFAULT_SECONDS
}

impl LocateSpec {
    /// Checks the run against a device with `leds` LEDs, in plain words.
    pub fn check(&self, leds: usize) -> Result<(), String> {
        if self.count == 0 {
            return Err("pick at least 1 LED to light".into());
        }
        let end = u64::from(self.first) + u64::from(self.count);
        if end > leds as u64 {
            return Err(format!("LEDs {}..{} do not exist; the device has {leds}", self.first, end - 1));
        }
        if self.seconds == 0 || self.seconds > MAX_SECONDS {
            return Err(format!("seconds must be between 1 and {MAX_SECONDS}"));
        }
        Ok(())
    }

    /// One colour per LED of the device: the run lit, everything else black.
    pub fn frame(&self, leds: usize) -> Vec<Rgb> {
        let mut frame = vec![Rgb::BLACK; leds];
        let white = if self.count <= SHORT_RUN { BRIGHT } else { DIM };
        let first = self.first as usize;
        for offset in 0..self.count as usize {
            let Some(led) = frame.get_mut(first + offset) else { break };
            *led = match self.mode {
                LocateMode::Range => Rgb::new(white, white, white),
                LocateMode::Direction => match offset {
                    0 => Rgb::new(255, 0, 0),
                    1 => Rgb::new(0, 255, 0),
                    2 => Rgb::new(0, 0, 255),
                    _ => Rgb::new(FAINT, FAINT, FAINT),
                },
            };
        }
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(first: u32, count: u32, mode: LocateMode) -> LocateSpec {
        LocateSpec { first, count, mode, seconds: 10 }
    }

    #[test]
    fn a_range_lights_only_its_leds() {
        let frame = spec(2, 3, LocateMode::Range).frame(8);
        let lit: Vec<usize> = frame.iter().enumerate().filter(|(_, c)| **c != Rgb::BLACK).map(|(i, _)| i).collect();
        assert_eq!(lit, vec![2, 3, 4]);
        assert_eq!(frame.len(), 8);
        assert_eq!(frame[2], Rgb::new(BRIGHT, BRIGHT, BRIGHT));
    }

    #[test]
    fn a_long_run_is_dimmer_than_a_short_one() {
        let long = spec(0, 60, LocateMode::Range).frame(60);
        assert!(long.iter().all(|c| *c == Rgb::new(DIM, DIM, DIM)));
        let short = spec(0, 8, LocateMode::Range).frame(60);
        assert_eq!(short[0], Rgb::new(BRIGHT, BRIGHT, BRIGHT));
    }

    #[test]
    fn direction_shows_red_green_blue_along_the_chain() {
        let frame = spec(10, 6, LocateMode::Direction).frame(20);
        assert_eq!(&frame[10..13], &[Rgb::new(255, 0, 0), Rgb::new(0, 255, 0), Rgb::new(0, 0, 255)]);
        assert_eq!(frame[13], Rgb::new(FAINT, FAINT, FAINT));
        assert_eq!(frame[9], Rgb::BLACK);
        assert_eq!(frame[16], Rgb::BLACK);
        // A run of one shows only the red start.
        let one = spec(4, 1, LocateMode::Direction).frame(8);
        assert_eq!(one[4], Rgb::new(255, 0, 0));
        assert_eq!(one.iter().filter(|c| **c != Rgb::BLACK).count(), 1);
    }

    #[test]
    fn a_run_past_the_end_is_refused_in_plain_words() {
        assert!(spec(0, 10, LocateMode::Range).check(10).is_ok());
        assert!(spec(5, 6, LocateMode::Range).check(10).unwrap_err().contains("do not exist"));
        assert!(spec(0, 0, LocateMode::Range).check(10).unwrap_err().contains("at least 1"));
        let mut slow = spec(0, 1, LocateMode::Range);
        slow.seconds = MAX_SECONDS + 1;
        assert!(slow.check(10).unwrap_err().contains("seconds"));
        slow.seconds = 0;
        assert!(slow.check(10).is_err());
        // Even absurd numbers cannot overflow the check.
        assert!(spec(u32::MAX, u32::MAX, LocateMode::Range).check(10).is_err());
    }

    #[test]
    fn the_request_body_has_sensible_defaults() {
        let s: LocateSpec = serde_json::from_str(r#"{"first": 3, "count": 2}"#).unwrap();
        assert_eq!((s.mode, s.seconds), (LocateMode::Range, DEFAULT_SECONDS));
        let d: LocateSpec = serde_json::from_str(r#"{"first": 0, "count": 3, "mode": "direction", "seconds": 5}"#).unwrap();
        assert_eq!((d.mode, d.seconds), (LocateMode::Direction, 5));
        assert!(serde_json::from_str::<LocateSpec>(r#"{"first": 0, "count": 1, "colour": "red"}"#).is_err(), "unknown fields are refused");
    }
}
