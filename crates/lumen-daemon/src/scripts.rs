//! Keeping the scripts people write: in memory, for the script effect to run, and on disk, so they
//! survive a restart.
//!
//! They live in a `scripts` folder next to the settings file, one `.rhai` file each. The file is the
//! script as written, with one extra first line, `//! name: <name>`, that says what it is called
//! (a file without it takes its name from the file name). Without a settings file (`--no-save`,
//! tests) scripts live in memory only.
//!
//! Saving a script never refuses it for being wrong: a half-written script is kept, and what is
//! wrong with it is reported, so editing can be done a little at a time.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use lumen_core::script::{clean_name, ScriptLibrary, ScriptLibraryError, MAX_SOURCE_BYTES};
use lumen_core::script_fx::{check, Check, ScriptError, ScriptMode};
use lumen_core::ParamSpec;
use serde::Serialize;
use thiserror::Error;

use crate::pictures::{file_stem, write_atomically};

const EXTENSION: &str = "rhai";
const HEADER: &str = "//! name: ";

#[derive(Debug, Error)]
pub enum ScriptStoreError {
    #[error(transparent)]
    Library(#[from] ScriptLibraryError),
    #[error("{0}")]
    Disk(String),
}

/// Where in the script something went wrong.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ErrorInfo {
    pub message: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

/// What checking a script found: whether it works, how it draws, what it declares.
#[derive(Clone, Debug, Serialize)]
pub struct CheckReport {
    pub ok: bool,
    pub error: Option<ErrorInfo>,
    /// `draw` or `pixel`.
    pub mode: Option<&'static str>,
    /// Whether it reads the sound.
    pub sound: bool,
    /// The settings it declares.
    pub params: Vec<ParamSpec>,
    /// `// @param` lines that could not be used, in words.
    pub param_problems: Vec<String>,
}

impl CheckReport {
    pub fn of(source: &str) -> Self {
        match check(source) {
            Ok(Check { mode, params, param_problems, sound }) => {
                Self { ok: true, error: None, mode: Some(mode_name(mode)), sound, params, param_problems }
            }
            Err(ScriptError { message, line, column }) => Self {
                ok: false,
                error: Some(ErrorInfo { message, line, column }),
                mode: None,
                sound: lumen_core::script::uses_sound(source),
                params: Vec::new(),
                param_problems: Vec::new(),
            },
        }
    }

    /// The one thing to tell a person is wrong, if anything is.
    fn problem(&self) -> Option<String> {
        match &self.error {
            Some(e) => Some(ScriptError { message: e.message.clone(), line: e.line, column: e.column }.to_string()),
            None => self.param_problems.first().cloned(),
        }
    }
}

fn mode_name(mode: ScriptMode) -> &'static str {
    match mode {
        ScriptMode::Draw => "draw",
        ScriptMode::Pixel => "pixel",
    }
}

/// What the UI is told about each script.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ScriptInfo {
    pub name: String,
    /// What is wrong with it right now, if anything.
    pub problem: Option<String>,
    pub mode: Option<&'static str>,
    pub sound: bool,
}

#[derive(Clone, Copy)]
struct Meta {
    mode: Option<&'static str>,
    sound: bool,
}

pub struct ScriptStore {
    library: Arc<ScriptLibrary>,
    dir: Option<PathBuf>,
    meta: Mutex<BTreeMap<String, Meta>>,
}

fn file_name(name: &str) -> String {
    format!("{}.{EXTENSION}", file_stem(name, "script"))
}

impl ScriptStore {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { library: Arc::default(), dir, meta: Mutex::default() }
    }

    /// What the script effect reads.
    pub fn library(&self) -> Arc<ScriptLibrary> {
        self.library.clone()
    }

    fn remember(&self, name: &str, report: &CheckReport) {
        self.meta.lock().unwrap_or_else(|e| e.into_inner()).insert(name.to_string(), Meta { mode: report.mode, sound: report.sound });
        self.library.set_problem(name, report.problem());
    }

    /// Reads every script in the folder. One that cannot be read is reported and skipped. Returns how
    /// many were loaded.
    pub fn load_all(&self) -> usize {
        let Some(dir) = &self.dir else { return 0 };
        let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
        let mut files: Vec<PathBuf> =
            entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == EXTENSION)).collect();
        files.sort();
        let mut loaded = 0;
        for path in files {
            let result = std::fs::metadata(&path)
                .map_err(|e| e.to_string())
                .and_then(|m| if m.len() > (MAX_SOURCE_BYTES + 512) as u64 { Err("the file is too big".to_string()) } else { Ok(()) })
                .and_then(|()| std::fs::read_to_string(&path).map_err(|e| e.to_string()))
                .and_then(|text| {
                    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let (name, source) = split_header(&text, &stem);
                    self.library.insert(&name, source).map_err(|e| e.to_string())?;
                    self.remember(&name, &CheckReport::of(source));
                    Ok(())
                });
            match result {
                Ok(()) => loaded += 1,
                Err(e) => tracing::warn!("skipping the script file {}: {e}", path.display()),
            }
        }
        loaded
    }

    /// Keeps a script under `name`, replacing one with that name, writes it to disk and says what
    /// is wrong with it, if anything. This does file work: call it off the async runtime.
    pub fn put(&self, name: &str, source: &str) -> Result<CheckReport, ScriptStoreError> {
        let name = clean_name(name)?;
        self.library.insert(&name, source)?;
        let report = CheckReport::of(source);
        self.remember(&name, &report);
        if let Some(dir) = &self.dir {
            write_atomically(&dir.join(file_name(&name)), format!("{HEADER}{name}\n{source}").as_bytes()).map_err(|e| {
                ScriptStoreError::Disk(format!("the script is in use but could not be saved, so it will be gone when OpenLumen stops: {e}"))
            })?;
        }
        Ok(report)
    }

    /// Forgets a script and deletes its file. `Ok(false)` if there was none.
    pub fn delete(&self, name: &str) -> Result<bool, ScriptStoreError> {
        let had = self.library.remove(name);
        self.meta.lock().unwrap_or_else(|e| e.into_inner()).remove(name);
        if let Some(dir) = &self.dir {
            match std::fs::remove_file(dir.join(file_name(name))) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(ScriptStoreError::Disk(format!("the script is gone but its file could not be deleted: {e}"))),
            }
        }
        Ok(had)
    }

    pub fn source(&self, name: &str) -> Option<String> {
        self.library.get(name).map(|s| s.to_string())
    }

    pub fn list(&self) -> Vec<ScriptInfo> {
        let meta = self.meta.lock().unwrap_or_else(|e| e.into_inner());
        self.library
            .names()
            .into_iter()
            .map(|name| {
                let m = meta.get(&name).copied().unwrap_or(Meta { mode: None, sound: false });
                ScriptInfo { problem: self.library.problem(&name), mode: m.mode, sound: m.sound, name }
            })
            .collect()
    }
}

/// The name and the script in a file: the name from the first line if it is the header, otherwise
/// from the file name.
fn split_header<'a>(text: &'a str, stem: &str) -> (String, &'a str) {
    if let Some(rest) = text.strip_prefix(HEADER) {
        let (name, source) = rest.split_once('\n').unwrap_or((rest, ""));
        return (name.trim_end_matches('\r').to_string(), source);
    }
    (stem.to_string(), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "// @param speed \"Speed\" number 0 10 3\nfn draw(g, f) { g.clear(rgb(1, 2, 3)); }";

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("openlumen-scripts-{tag}-{}", std::process::id())).join("scripts")
    }

    #[test]
    fn a_script_is_kept_checked_listed_and_deleted() {
        let store = ScriptStore::new(None);
        let report = store.put("  Waves ", GOOD).unwrap();
        assert!(report.ok && report.error.is_none());
        assert_eq!((report.mode, report.sound, report.params.len()), (Some("draw"), false, 1));
        assert_eq!(store.source("Waves").as_deref(), Some(GOOD), "the name was tidied and the text is as written");
        assert_eq!(store.list(), vec![ScriptInfo { name: "Waves".into(), problem: None, mode: Some("draw"), sound: false }]);
        assert!(store.delete("Waves").unwrap());
        assert!(!store.delete("Waves").unwrap());
        assert!(store.list().is_empty() && store.source("Waves").is_none());
    }

    #[test]
    fn a_script_that_is_wrong_is_still_kept_and_says_where() {
        let store = ScriptStore::new(None);
        let report = store.put("Broken", "fn draw(g, f) {\n  let x = ;\n}").unwrap();
        assert!(!report.ok);
        let e = report.error.expect("an error");
        assert_eq!(e.line, Some(2));
        assert!(store.source("Broken").is_some(), "work in progress is kept");
        let info = &store.list()[0];
        assert!(info.problem.as_deref().is_some_and(|p| p.starts_with("line 2")), "{info:?}");
        assert_eq!(info.mode, None);
        // Fixing it clears the problem.
        store.put("Broken", GOOD).unwrap();
        assert_eq!(store.list()[0].problem, None);
        // A script whose only trouble is a setting line works but says so.
        let report = store.put("Half", "// @param x \"X\" slider 0 1 0\nfn draw(g, f) { }").unwrap();
        assert!(report.ok && report.param_problems.len() == 1);
        assert!(store.list().iter().find(|i| i.name == "Half").unwrap().problem.as_deref().unwrap().contains("not a type"));
    }

    #[test]
    fn checking_does_not_keep_anything() {
        let report = CheckReport::of("fn pixel(x, y, f) { rgb(f.bass * 255.0, 0, 0) }");
        assert!(report.ok && report.sound && report.mode == Some("pixel"));
        assert!(!CheckReport::of("nonsense (").ok);
        assert!(CheckReport::of("let x = 1;").error.unwrap().message.contains("needs a function draw"));
    }

    #[test]
    fn names_and_sizes_are_checked() {
        let store = ScriptStore::new(None);
        assert!(matches!(store.put("  ", GOOD), Err(ScriptStoreError::Library(ScriptLibraryError::BadName))));
        assert!(matches!(
            store.put("big", &"x".repeat(MAX_SOURCE_BYTES + 1)),
            Err(ScriptStoreError::Library(ScriptLibraryError::TooBig(_)))
        ));
        for i in 0..lumen_core::script::MAX_SCRIPTS {
            store.put(&format!("s{i}"), GOOD).unwrap();
        }
        assert!(matches!(store.put("one too many", GOOD), Err(ScriptStoreError::Library(ScriptLibraryError::TooMany))));
        assert_eq!(store.list().len(), lumen_core::script::MAX_SCRIPTS, "nothing was half kept");
    }

    #[test]
    fn scripts_survive_a_restart_with_their_names_and_problems() {
        let dir = temp_dir("restart");
        let _ = std::fs::remove_dir_all(&dir);
        let store = ScriptStore::new(Some(dir.clone()));
        store.put("Näme / with: odd chars", GOOD).unwrap();
        store.put("Broken one", "fn draw(g, f) { let = }").unwrap();
        assert!(
            std::fs::read_to_string(dir.join(file_name("Broken one"))).unwrap().starts_with("//! name: Broken one\nfn draw"),
            "the file is the script with a name line"
        );

        let again = ScriptStore::new(Some(dir.clone()));
        assert_eq!(again.load_all(), 2);
        assert_eq!(again.source("Näme / with: odd chars").as_deref(), Some(GOOD), "the header is not part of the script");
        let list = again.list();
        assert_eq!(list.len(), 2);
        assert!(list.iter().find(|i| i.name == "Broken one").unwrap().problem.is_some(), "a broken script is flagged after a restart");
        assert_eq!(list.iter().find(|i| i.name.starts_with("Näme")).unwrap().mode, Some("draw"));

        assert!(again.delete("Broken one").unwrap());
        assert!(!dir.join(file_name("Broken one")).exists());
        assert_eq!(ScriptStore::new(Some(dir.clone())).load_all(), 1);
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_file_dropped_in_the_folder_by_hand_is_picked_up() {
        let dir = temp_dir("by-hand");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("my_glow.rhai"), "fn draw(g, f) { g.clear(rgb(9, 9, 9)); }").unwrap();
        std::fs::write(dir.join("crlf.rhai"), "//! name: With CRLF\r\nfn draw(g, f) { }").unwrap();
        std::fs::write(dir.join("notes.txt"), "ignored").unwrap();
        let store = ScriptStore::new(Some(dir.clone()));
        assert_eq!(store.load_all(), 2);
        assert!(store.source("my_glow").is_some(), "no header: the name comes from the file name");
        assert!(store.source("With CRLF").is_some(), "a Windows line ending after the name is fine");
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn damaged_files_are_skipped_not_fatal() {
        let dir = temp_dir("damaged");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("binary.rhai"), [0xff, 0xfe, 0x00, 0x80]).unwrap();
        std::fs::write(dir.join("huge.rhai"), "x".repeat(MAX_SOURCE_BYTES + 2000)).unwrap();
        std::fs::write(dir.join("noname.rhai"), "//! name: \nfn draw(g, f) { }").unwrap();
        std::fs::write(dir.join("fine.rhai"), "fn draw(g, f) { }").unwrap();
        let store = ScriptStore::new(Some(dir.clone()));
        assert_eq!(store.load_all(), 1, "only the good one");
        assert!(store.source("fine").is_some());
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn different_names_get_different_files() {
        let names = ["A B", "a-b", "a b", "a_b", "Ünï", "…"];
        let files: std::collections::BTreeSet<String> = names.iter().map(|n| file_name(n)).collect();
        assert_eq!(files.len(), names.len(), "{files:?}");
        assert!(files.iter().all(|f| f.ends_with(".rhai") && f.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')));
    }
}
