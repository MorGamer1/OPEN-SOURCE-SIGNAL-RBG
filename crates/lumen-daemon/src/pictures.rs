//! Keeping pictures: in memory, for the image effect, and on disk, so they survive a restart.
//!
//! The pictures live in an `images` folder next to the settings file, one file each. Without a
//! settings file (`--no-save`, tests) they live in memory only.
//!
//! File layout (all numbers little-endian):
//!
//! ```text
//! "OLPIC" | version 1 | u16 name length | name (UTF-8) | u32 width | u32 height | u32 frames
//!         | frames x u32 delay in ms | width * height * frames * 3 bytes of RGB
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lumen_core::images::{clean_name, ImageError, MAX_IMAGE_BYTES};
use lumen_core::{Assets, Image, ImageLibrary};
use thiserror::Error;

const MAGIC: &[u8; 5] = b"OLPIC";
const VERSION: u8 = 1;
const EXTENSION: &str = "olpic";

#[derive(Debug, Error)]
pub enum PictureError {
    #[error(transparent)]
    Image(#[from] ImageError),
    #[error("{0}")]
    Disk(String),
}

pub struct PictureStore {
    library: Arc<ImageLibrary>,
    dir: Option<PathBuf>,
}

impl PictureStore {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { library: Arc::default(), dir }
    }

    /// What the effects get to see.
    pub fn assets(&self) -> Assets {
        Assets { images: self.library.clone(), ..Assets::default() }
    }

    pub fn library(&self) -> &ImageLibrary {
        &self.library
    }

    /// Reads every picture in the folder. A file that cannot be read is reported and skipped.
    /// Returns how many were loaded.
    pub fn load_all(&self) -> usize {
        let Some(dir) = &self.dir else { return 0 };
        let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
        let mut files: Vec<PathBuf> =
            entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == EXTENSION)).collect();
        files.sort();
        let mut loaded = 0;
        for path in files {
            match read_file(&path).and_then(|(name, image)| self.library.insert(&name, image).map_err(|e| e.to_string())) {
                Ok(()) => loaded += 1,
                Err(e) => tracing::warn!("skipping the picture file {}: {e}", path.display()),
            }
        }
        loaded
    }

    /// Keeps a picture under `name`, replacing one with that name, and writes it to disk. This does
    /// file work: call it off the async runtime.
    ///
    /// `rgb` is `frames * width * height` pixels of 3 bytes, one delay per frame.
    pub fn put(&self, name: &str, width: u32, height: u32, rgb: &[u8], delays: &[u32]) -> Result<(), PictureError> {
        let name = clean_name(name)?;
        let image = Image::new(width, height, rgb, delays)?;
        let bytes = encode(&name, &image, rgb);
        self.library.insert(&name, image)?;
        if let Some(dir) = &self.dir {
            write_atomically(&dir.join(file_name(&name)), &bytes).map_err(|e| {
                PictureError::Disk(format!("the picture is in use but could not be saved, so it will be gone when OpenLumen stops: {e}"))
            })?;
        }
        Ok(())
    }

    /// Forgets a picture and deletes its file. `Ok(false)` if there was none.
    pub fn delete(&self, name: &str) -> Result<bool, PictureError> {
        let had = self.library.remove(name);
        if let Some(dir) = &self.dir {
            match std::fs::remove_file(dir.join(file_name(name))) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(PictureError::Disk(format!("the picture is gone but its file could not be deleted: {e}"))),
            }
        }
        Ok(had)
    }
}

/// A name that is safe on every file system, and different for different picture names:
/// a readable start, then a hash of the exact name.
pub fn file_name(name: &str) -> String {
    format!("{}.{EXTENSION}", file_stem(name, "picture"))
}

/// The part of a file name that depends on `name`: a readable start (or `fallback` if the name has
/// nothing readable in it), then a hash of the exact name, so different names never share a file.
pub fn file_stem(name: &str, fallback: &str) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        let c = if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' };
        if c != '-' || !slug.ends_with('-') {
            slug.push(c);
        }
        if slug.len() >= 24 {
            break;
        }
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { fallback } else { slug };
    // FNV-1a over the exact name.
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{slug}-{hash:016x}")
}

fn encode(name: &str, image: &Image, rgb: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgb.len() + 64 + image.frames() * 4);
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(&image.width().to_le_bytes());
    out.extend_from_slice(&image.height().to_le_bytes());
    out.extend_from_slice(&(image.frames() as u32).to_le_bytes());
    for delay in image.delays() {
        out.extend_from_slice(&delay.to_le_bytes());
    }
    out.extend_from_slice(rgb);
    out
}

/// Reads bytes off the front of a slice, refusing to go past its end.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|end| *end <= self.bytes.len()).ok_or("the file is cut short")?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("4 bytes")))
    }
}

fn decode(bytes: &[u8]) -> Result<(String, Image), String> {
    let mut r = Cursor { bytes, at: 0 };
    if r.take(MAGIC.len())? != MAGIC {
        return Err("not a picture file".into());
    }
    if r.take(1)?[0] != VERSION {
        return Err("a picture file from a newer version".into());
    }
    let name_len = usize::from(u16::from_le_bytes(r.take(2)?.try_into().expect("2 bytes")));
    let name = String::from_utf8(r.take(name_len)?.to_vec()).map_err(|_| "the name is not text")?;
    let (width, height, frames) = (r.u32()?, r.u32()?, r.u32()? as usize);
    // Check before allocating: a corrupt count must not ask for gigabytes.
    if frames == 0 || frames > lumen_core::images::MAX_FRAMES {
        return Err(ImageError::BadFrameCount.to_string());
    }
    let mut delays = Vec::with_capacity(frames);
    for _ in 0..frames {
        delays.push(r.u32()?);
    }
    let rest = r.take(bytes.len() - r.at)?;
    let image = Image::new(width, height, rest, &delays).map_err(|e| e.to_string())?;
    Ok((name, image))
}

fn read_file(path: &Path) -> Result<(String, Image), String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > (MAX_IMAGE_BYTES + 4096) as u64 {
        return Err("the file is too big".into());
    }
    decode(&std::fs::read(path).map_err(|e| e.to_string())?)
}

pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, bytes)?;
    std::fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("openlumen-pictures-{tag}-{}", std::process::id())).join("images")
    }

    /// Two pixels (red, blue), two frames.
    const RGB: [u8; 12] = [255, 0, 0, 0, 0, 255, 0, 255, 0, 9, 9, 9];

    #[test]
    fn a_picture_survives_a_restart() {
        let dir = temp_dir("restart");
        let _ = std::fs::remove_dir_all(&dir);
        let store = PictureStore::new(Some(dir.clone()));
        store.put("  Night sky ", 2, 1, &RGB, &[100, 200]).unwrap();
        assert!(dir.join(file_name("Night sky")).is_file(), "written under the tidied name");

        let again = PictureStore::new(Some(dir.clone()));
        assert_eq!(again.load_all(), 1);
        let info = again.library().list();
        assert_eq!((info[0].name.as_str(), info[0].width, info[0].height, info[0].frames), ("Night sky", 2, 1, 2));
        let img = again.library().get("Night sky").unwrap();
        assert_eq!(img.delays(), &[100, 200]);
        assert_eq!(img.pixel(1, 1, 0), lumen_core::Rgb::new(9, 9, 9));
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn deleting_removes_the_file_and_says_whether_there_was_one() {
        let dir = temp_dir("delete");
        let _ = std::fs::remove_dir_all(&dir);
        let store = PictureStore::new(Some(dir.clone()));
        store.put("a", 1, 1, &[1, 2, 3], &[0]).unwrap();
        assert!(store.delete("a").unwrap());
        assert!(!dir.join(file_name("a")).exists());
        assert!(!store.delete("a").unwrap());
        assert_eq!(PictureStore::new(Some(dir.clone())).load_all(), 0);
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn without_a_folder_pictures_stay_in_memory() {
        let store = PictureStore::new(None);
        store.put("a", 1, 1, &[1, 2, 3], &[0]).unwrap();
        assert!(store.assets().images.get("a").is_some());
        assert_eq!(store.load_all(), 0);
        assert!(store.delete("a").unwrap());
    }

    #[test]
    fn bad_pictures_are_refused_before_anything_is_stored() {
        let dir = temp_dir("refuse");
        let _ = std::fs::remove_dir_all(&dir);
        let store = PictureStore::new(Some(dir.clone()));
        assert!(matches!(store.put("a", 2, 2, &[0; 5], &[0]), Err(PictureError::Image(ImageError::LengthMismatch { .. }))));
        assert!(matches!(store.put("  ", 1, 1, &[0; 3], &[0]), Err(PictureError::Image(ImageError::BadName))));
        assert!(matches!(store.put("a", 0, 1, &[], &[0]), Err(PictureError::Image(ImageError::BadSize))));
        assert!(store.library().list().is_empty());
        assert!(!dir.exists(), "no file was written");
    }

    #[test]
    fn different_names_get_different_files() {
        let long = "x".repeat(40);
        let names = ["A B", "a-b", "a b", "a_b", "Ünï", "…", long.as_str()];
        let files: std::collections::BTreeSet<String> = names.iter().map(|n| file_name(n)).collect();
        assert_eq!(files.len(), names.len(), "{files:?}");
        for f in &files {
            assert!(f.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.'), "{f}");
            assert!(f.ends_with(".olpic") && f.len() < 60, "{f}");
        }
        assert_eq!(file_name("Same"), file_name("Same"), "and always the same file for the same name");
    }

    #[test]
    fn damaged_files_are_skipped_not_fatal() {
        let dir = temp_dir("damaged");
        let _ = std::fs::remove_dir_all(&dir);
        let store = PictureStore::new(Some(dir.clone()));
        store.put("good", 2, 1, &RGB[..6], &[0]).unwrap();
        let good = std::fs::read(dir.join(file_name("good"))).unwrap();
        std::fs::write(dir.join("junk.olpic"), b"not a picture").unwrap();
        std::fs::write(dir.join("cut.olpic"), &good[..good.len() - 2]).unwrap();
        std::fs::write(dir.join("empty.olpic"), b"").unwrap();
        let mut huge_count = good.clone();
        let count_at = 5 + 1 + 2 + "good".len() + 8; // magic, version, name length, name, width and height
        huge_count[count_at..count_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(dir.join("huge.olpic"), &huge_count).unwrap();
        std::fs::write(dir.join("notes.txt"), b"ignored").unwrap();
        let again = PictureStore::new(Some(dir.clone()));
        assert_eq!(again.load_all(), 1, "only the good one");
        assert!(again.library().get("good").is_some());
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn every_cut_of_a_valid_file_is_an_error_never_a_panic() {
        let image = Image::new(2, 1, &RGB[..6], &[50]).unwrap();
        let bytes = encode("x", &image, &RGB[..6]);
        assert!(decode(&bytes).is_ok());
        for cut in 0..bytes.len() {
            assert!(decode(&bytes[..cut]).is_err(), "cut at {cut}");
        }
    }
}
