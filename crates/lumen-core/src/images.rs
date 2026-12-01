//! Pictures the image effect can show: decoded, in memory, shared with the effect.
//!
//! The core does no file or network work and decodes no image formats. A picture arrives as
//! plain RGB bytes (the web UI decodes and shrinks it first), one block per frame. A still
//! picture has one frame; an animated GIF has many, each with a delay.
//!
//! Everything has a limit, because a picture is held in memory for as long as it is kept.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use thiserror::Error;

use crate::color::Rgb;

/// Longest side, in pixels. The canvas is 320 x 200, so more than this is wasted.
pub const MAX_SIDE: u32 = 2048;
pub const MAX_FRAMES: usize = 300;
/// Memory one picture may take (3 bytes per pixel per frame).
pub const MAX_IMAGE_BYTES: usize = 24 * 1024 * 1024;
pub const MAX_IMAGES: usize = 24;
/// Memory all kept pictures may take together.
pub const MAX_TOTAL_BYTES: usize = 160 * 1024 * 1024;
pub const MAX_NAME_CHARS: usize = 40;
/// Browsers show a GIF frame that asks for less than this for longer; so do we.
pub const MIN_DELAY_MS: u32 = 20;
pub const MAX_DELAY_MS: u32 = 10_000;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ImageError {
    #[error("a picture needs a width and height of at least 1 pixel, at most {MAX_SIDE}")]
    BadSize,
    #[error("a picture has 1 to {MAX_FRAMES} frames")]
    BadFrameCount,
    #[error("{got} bytes of pixels do not match {frames} frame(s) of {width} x {height} (3 bytes per pixel, {want} expected)")]
    LengthMismatch { got: usize, frames: usize, width: u32, height: u32, want: usize },
    #[error("that picture would take {bytes} bytes of memory; the limit is {MAX_IMAGE_BYTES}. Use a smaller picture or fewer frames")]
    TooBig { bytes: usize },
    #[error("a name needs 1 to {MAX_NAME_CHARS} characters")]
    BadName,
    #[error("at most {MAX_IMAGES} pictures can be kept; delete one first")]
    TooMany,
    #[error("the pictures kept already take {used} bytes and this one needs {needed} more; all of them together may take {MAX_TOTAL_BYTES}. Delete one first")]
    LibraryFull { used: usize, needed: usize },
}

/// A decoded picture: one or more frames of RGB pixels.
#[derive(Debug)]
pub struct Image {
    width: u32,
    height: u32,
    /// `frames * width * height` pixels, frame after frame, row by row.
    pixels: Vec<Rgb>,
    /// How long each frame shows, in milliseconds. One entry per frame.
    delays: Vec<u32>,
    /// When each frame ends, counted from the start of the animation.
    ends: Vec<u32>,
}

impl Image {
    /// Builds a picture from `rgb` (3 bytes per pixel, frames one after another) and one delay per
    /// frame. A still picture passes one frame; its delay does not matter. Delays are kept between
    /// 20 ms and 10 s.
    pub fn new(width: u32, height: u32, rgb: &[u8], delays: &[u32]) -> Result<Image, ImageError> {
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(ImageError::BadSize);
        }
        let frames = delays.len();
        if frames == 0 || frames > MAX_FRAMES {
            return Err(ImageError::BadFrameCount);
        }
        let per_frame = width as usize * height as usize * 3;
        let want = per_frame * frames;
        if want > MAX_IMAGE_BYTES {
            return Err(ImageError::TooBig { bytes: want });
        }
        if rgb.len() != want {
            return Err(ImageError::LengthMismatch { got: rgb.len(), frames, width, height, want });
        }
        let pixels = rgb.chunks_exact(3).map(|c| Rgb::new(c[0], c[1], c[2])).collect();
        let delays: Vec<u32> = delays.iter().map(|d| (*d).clamp(MIN_DELAY_MS, MAX_DELAY_MS)).collect();
        let mut total = 0u32;
        let ends = delays
            .iter()
            .map(|d| {
                total += d;
                total
            })
            .collect();
        Ok(Image { width, height, pixels, delays, ends })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn frames(&self) -> usize {
        self.delays.len()
    }

    pub fn delays(&self) -> &[u32] {
        &self.delays
    }

    pub fn animated(&self) -> bool {
        self.frames() > 1
    }

    /// Memory the pixels take.
    pub fn bytes(&self) -> usize {
        self.pixels.len() * 3
    }

    /// Length of one run of the animation, in milliseconds.
    pub fn duration_ms(&self) -> u32 {
        self.ends.last().copied().unwrap_or(0)
    }

    /// The frame showing `ms` milliseconds into the animation, which repeats forever.
    pub fn frame_at(&self, ms: f64) -> usize {
        if !self.animated() {
            return 0;
        }
        let t = ms.rem_euclid(f64::from(self.duration_ms())) as u32;
        self.ends.partition_point(|end| *end <= t).min(self.frames() - 1)
    }

    fn at(&self, frame: usize, x: i64, y: i64) -> Rgb {
        let (w, h) = (i64::from(self.width), i64::from(self.height));
        let x = x.clamp(0, w - 1) as usize;
        let y = y.clamp(0, h - 1) as usize;
        self.pixels[frame * self.width as usize * self.height as usize + y * self.width as usize + x]
    }

    /// The pixel at integer coordinates, clamped to the picture.
    pub fn pixel(&self, frame: usize, x: u32, y: u32) -> Rgb {
        self.at(frame.min(self.frames() - 1), i64::from(x), i64::from(y))
    }

    /// The colour at `(u, v)`, in pixels with the first pixel's centre at (0.5, 0.5), blending the
    /// four nearest pixels. Outside the picture it is black, unless `wrap` repeats the picture
    /// instead.
    pub fn sample(&self, frame: usize, u: f32, v: f32, wrap: bool) -> Rgb {
        let (w, h) = (self.width as f32, self.height as f32);
        let (u, v) = if wrap {
            (u.rem_euclid(w), v.rem_euclid(h))
        } else if u < 0.0 || v < 0.0 || u >= w || v >= h || !u.is_finite() || !v.is_finite() {
            return Rgb::BLACK;
        } else {
            (u, v)
        };
        let frame = frame.min(self.frames() - 1);
        let (fx, fy) = (u - 0.5, v - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        // Next to an edge a wrapped picture blends with the far side; an unwrapped one repeats its edge.
        let tap = |x: i64, y: i64| {
            if wrap {
                self.at(frame, x.rem_euclid(i64::from(self.width)), y.rem_euclid(i64::from(self.height)))
            } else {
                self.at(frame, x, y)
            }
        };
        let top = tap(x0, y0).lerp(tap(x0 + 1, y0), tx);
        let bottom = tap(x0, y0 + 1).lerp(tap(x0 + 1, y0 + 1), tx);
        top.lerp(bottom, ty)
    }
}

/// What the UI is told about a picture.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ImageInfo {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub frames: usize,
    pub bytes: usize,
}

/// Tidies a picture's name: trimmed, 1 to 40 characters, no control characters.
pub fn clean_name(raw: &str) -> Result<String, ImageError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(ImageError::BadName);
    }
    Ok(name.to_string())
}

/// The pictures that are kept, by name. Shared between whoever stores them and the effect that
/// shows them; every change bumps `version`, so the effect notices without being told.
#[derive(Debug, Default)]
pub struct ImageLibrary {
    images: RwLock<BTreeMap<String, Arc<Image>>>,
    version: AtomicU64,
}

impl ImageLibrary {
    fn read(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<String, Arc<Image>>> {
        self.images.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Keeps a picture under a name, replacing one with the same name.
    pub fn insert(&self, name: &str, image: Image) -> Result<(), ImageError> {
        let name = clean_name(name)?;
        {
            let mut images = self.images.write().unwrap_or_else(|e| e.into_inner());
            if !images.contains_key(&name) && images.len() >= MAX_IMAGES {
                return Err(ImageError::TooMany);
            }
            // A picture replacing one with the same name only needs the difference.
            let used: usize = images.iter().filter(|(n, _)| **n != name).map(|(_, img)| img.bytes()).sum();
            if used + image.bytes() > MAX_TOTAL_BYTES {
                return Err(ImageError::LibraryFull { used, needed: image.bytes() });
            }
            images.insert(name, Arc::new(image));
        }
        self.version.fetch_add(1, Ordering::Release);
        Ok(())
    }

    /// Forgets a picture. Returns false if there was none by that name.
    pub fn remove(&self, name: &str) -> bool {
        let gone = self.images.write().unwrap_or_else(|e| e.into_inner()).remove(name).is_some();
        if gone {
            self.version.fetch_add(1, Ordering::Release);
        }
        gone
    }

    pub fn get(&self, name: &str) -> Option<Arc<Image>> {
        self.read().get(name).cloned()
    }

    pub fn list(&self) -> Vec<ImageInfo> {
        self.read()
            .iter()
            .map(|(name, img)| ImageInfo {
                name: name.clone(),
                width: img.width(),
                height: img.height(),
                frames: img.frames(),
                bytes: img.bytes(),
            })
            .collect()
    }

    /// Changes whenever a picture is added, replaced or removed.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }
}

/// What an effect may use besides its parameters. Cheap to clone; clones share the pictures.
#[derive(Clone, Debug, Default)]
pub struct Assets {
    pub images: Arc<ImageLibrary>,
    /// What the sound playing on the computer is doing (silence unless something captures it).
    pub audio: Arc<crate::audio::AudioFeed>,
    /// The scripts people wrote, for the script effect to run.
    pub scripts: Arc<crate::script::ScriptLibrary>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2 x 2: red, green / blue, white.
    fn quad() -> Image {
        Image::new(2, 2, &[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255], &[0]).unwrap()
    }

    #[test]
    fn a_picture_is_checked_when_it_is_made() {
        assert_eq!(Image::new(0, 2, &[], &[0]).unwrap_err(), ImageError::BadSize);
        assert_eq!(Image::new(MAX_SIDE + 1, 1, &[], &[0]).unwrap_err(), ImageError::BadSize);
        assert_eq!(Image::new(1, 1, &[0, 0, 0], &[]).unwrap_err(), ImageError::BadFrameCount);
        assert_eq!(Image::new(1, 1, &[], &vec![0; MAX_FRAMES + 1]).unwrap_err(), ImageError::BadFrameCount);
        let err = Image::new(2, 2, &[0; 11], &[0]).unwrap_err();
        assert!(matches!(err, ImageError::LengthMismatch { got: 11, want: 12, .. }), "{err:?}");
        assert!(err.to_string().contains("12 expected"));
        // 2000 x 2000 x 3 bytes x 3 frames is 36 MB: over the limit, and refused before any pixel is read.
        let big = Image::new(2000, 2000, &[], &[0, 0, 0]).unwrap_err();
        assert!(matches!(big, ImageError::TooBig { .. }), "{big:?}");
    }

    #[test]
    fn pixels_are_read_back_where_they_were_put() {
        let img = quad();
        assert_eq!((img.width(), img.height(), img.frames(), img.bytes()), (2, 2, 1, 12));
        assert_eq!(img.pixel(0, 0, 0), Rgb::new(255, 0, 0));
        assert_eq!(img.pixel(0, 1, 0), Rgb::new(0, 255, 0));
        assert_eq!(img.pixel(0, 0, 1), Rgb::new(0, 0, 255));
        assert_eq!(img.pixel(0, 1, 1), Rgb::WHITE);
        assert_eq!(img.pixel(0, 9, 9), Rgb::WHITE, "outside is clamped to the edge");
    }

    #[test]
    fn sampling_blends_the_four_nearest_pixels() {
        let img = quad();
        // At a pixel's centre: that pixel.
        assert_eq!(img.sample(0, 0.5, 0.5, false), Rgb::new(255, 0, 0));
        assert_eq!(img.sample(0, 1.5, 1.5, false), Rgb::WHITE);
        // Halfway between red and green along the top.
        assert_eq!(img.sample(0, 1.0, 0.5, false), Rgb::new(128, 128, 0));
        // The very middle: all four.
        assert_eq!(img.sample(0, 1.0, 1.0, false), Rgb::new(128, 128, 128));
        // Between the picture's edge and its first pixel centre the edge colour carries on.
        assert_eq!(img.sample(0, 0.0, 0.0, false), Rgb::new(255, 0, 0));
    }

    #[test]
    fn outside_the_picture_is_black_unless_it_repeats() {
        let img = quad();
        for (u, v) in [(-0.1, 1.0), (2.0, 1.0), (1.0, -0.1), (1.0, 2.0), (f32::NAN, 1.0)] {
            assert_eq!(img.sample(0, u, v, false), Rgb::BLACK, "({u}, {v})");
        }
        assert_eq!(img.sample(0, 2.5, 0.5, true), Rgb::new(255, 0, 0), "one picture to the right is the same pixel");
        assert_eq!(img.sample(0, -0.5, 0.5, true), Rgb::new(0, 255, 0), "just left of the start is the last column");
        assert_eq!(img.sample(0, 0.5, -0.5, true), Rgb::new(0, 0, 255));
        assert_ne!(img.sample(0, f32::NAN, 1.0, true), Rgb::new(1, 2, 3), "a broken number never panics");
    }

    #[test]
    fn an_animation_picks_its_frame_by_time_and_repeats() {
        // 3 frames of 1 x 1: 100 ms, 200 ms, 100 ms.
        let img = Image::new(1, 1, &[1, 1, 1, 2, 2, 2, 3, 3, 3], &[100, 200, 100]).unwrap();
        assert!(img.animated());
        assert_eq!(img.duration_ms(), 400);
        let at = |ms: f64| img.frame_at(ms);
        assert_eq!((at(0.0), at(99.9), at(100.0), at(299.9), at(300.0), at(399.9)), (0, 0, 1, 1, 2, 2));
        assert_eq!((at(400.0), at(550.0), at(1150.0), at(-1.0)), (0, 1, 2, 2), "it loops, and time before the start loops back");
        assert_eq!(img.pixel(2, 0, 0), Rgb::new(3, 3, 3));
        assert_eq!(quad().frame_at(12_345.0), 0, "a still has one frame whatever the time");
    }

    #[test]
    fn frame_delays_are_kept_sensible() {
        let img = Image::new(1, 1, &[0; 9], &[0, 5, 99_999]).unwrap();
        assert_eq!(img.delays(), &[MIN_DELAY_MS, MIN_DELAY_MS, MAX_DELAY_MS]);
    }

    #[test]
    fn the_library_keeps_names_limits_and_a_version() {
        let lib = ImageLibrary::default();
        assert_eq!(lib.version(), 0);
        lib.insert("  Sunset ", quad()).unwrap();
        assert_eq!(lib.version(), 1);
        assert!(lib.get("Sunset").is_some(), "names are trimmed");
        assert_eq!(lib.list(), vec![ImageInfo { name: "Sunset".into(), width: 2, height: 2, frames: 1, bytes: 12 }]);
        lib.insert("Sunset", quad()).unwrap();
        assert_eq!((lib.list().len(), lib.version()), (1, 2), "the same name replaces, and still counts as a change");
        assert_eq!(lib.insert("   ", quad()).unwrap_err(), ImageError::BadName);
        assert_eq!(lib.insert(&"x".repeat(41), quad()).unwrap_err(), ImageError::BadName);
        assert_eq!(lib.insert("two\nlines", quad()).unwrap_err(), ImageError::BadName);
        assert!(lib.remove("Sunset"));
        assert!(!lib.remove("Sunset"));
        assert_eq!(lib.version(), 3, "removing something that is not there changes nothing");
        for i in 0..MAX_IMAGES {
            lib.insert(&format!("p{i}"), quad()).unwrap();
        }
        assert_eq!(lib.insert("one too many", quad()).unwrap_err(), ImageError::TooMany);
        lib.insert("p0", quad()).unwrap(); // replacing is still allowed when full
    }

    #[test]
    fn all_pictures_together_have_a_memory_limit_too() {
        let lib = ImageLibrary::default();
        // Each of these is 20 MB (1000 x 1000 x 3 bytes x 7 frames, rounded down by the single-picture limit).
        let big = || Image::new(1000, 1000, &vec![1u8; 1000 * 1000 * 3 * 7], &[0; 7]).unwrap();
        for i in 0..7 {
            lib.insert(&format!("b{i}"), big()).unwrap();
        }
        let err = lib.insert("b7", big()).unwrap_err();
        assert!(matches!(err, ImageError::LibraryFull { .. }), "{err:?}");
        assert!(err.to_string().contains("Delete one first"));
        lib.insert("b0", big()).unwrap(); // replacing needs only the difference
        assert!(lib.remove("b1"));
        lib.insert("b7", big()).unwrap();
    }

    #[test]
    fn clones_of_the_assets_share_the_pictures() {
        let a = Assets::default();
        let b = a.clone();
        a.images.insert("x", quad()).unwrap();
        assert!(b.images.get("x").is_some());
    }
}
