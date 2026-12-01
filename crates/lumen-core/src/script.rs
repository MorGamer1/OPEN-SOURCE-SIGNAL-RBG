//! Scripts people write to make their own effects: where they are kept, what they declare, and the
//! examples that come with the program.
//!
//! A script is plain text in the Rhai language (see `script_fx` for how it runs and `docs/scripting.md`
//! for what it can do). It can start with `// @param` lines that declare settings for the UI:
//!
//! ```text
//! // @param speed "Speed" number 0 10 3
//! // @param tint  "Tint"  color #ff2d55
//! // @param glow  "Glow"  bool true
//! // @param mode  "Mode"  list wave|pulse|rain wave
//! // @param hue   "Hue"   hue 200
//! ```

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};

use thiserror::Error;

use crate::params::ParamSpec;

/// Largest script, in bytes of text.
pub const MAX_SOURCE_BYTES: usize = 64 * 1024;
pub const MAX_SCRIPTS: usize = 50;
pub const MAX_NAME_CHARS: usize = 40;
/// Most settings one script may declare.
pub const MAX_PARAMS: usize = 16;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ScriptLibraryError {
    #[error("a script's name needs 1 to {MAX_NAME_CHARS} characters")]
    BadName,
    #[error("that script is {0} bytes; the limit is {MAX_SOURCE_BYTES}")]
    TooBig(usize),
    #[error("at most {MAX_SCRIPTS} scripts can be kept; delete one first")]
    TooMany,
}

/// Tidies a script's name: trimmed, 1 to 40 characters, no control characters.
pub fn clean_name(raw: &str) -> Result<String, ScriptLibraryError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(ScriptLibraryError::BadName);
    }
    Ok(name.to_string())
}

/// The scripts that are kept, by name, and what is wrong with them. Shared between whoever stores
/// them and the effects that run them; `version` changes whenever a script is added, changed or
/// removed, so a running effect picks up an edit on its next frame.
#[derive(Debug, Default)]
pub struct ScriptLibrary {
    sources: RwLock<BTreeMap<String, std::sync::Arc<str>>>,
    version: AtomicU64,
    /// What is wrong with a script right now (it does not compile, or it failed while running).
    problems: Mutex<BTreeMap<String, String>>,
    problems_version: AtomicU64,
}

impl ScriptLibrary {
    /// Keeps a script under a name, replacing one with that name. Whether it compiles is not checked
    /// here: a script that is half written is still kept.
    pub fn insert(&self, name: &str, source: &str) -> Result<(), ScriptLibraryError> {
        let name = clean_name(name)?;
        if source.len() > MAX_SOURCE_BYTES {
            return Err(ScriptLibraryError::TooBig(source.len()));
        }
        {
            let mut sources = self.sources.write().unwrap_or_else(|e| e.into_inner());
            if !sources.contains_key(&name) && sources.len() >= MAX_SCRIPTS {
                return Err(ScriptLibraryError::TooMany);
            }
            sources.insert(name, source.into());
        }
        self.version.fetch_add(1, Ordering::Release);
        Ok(())
    }

    /// Forgets a script and what was wrong with it. Returns false if there was none.
    pub fn remove(&self, name: &str) -> bool {
        let gone = self.sources.write().unwrap_or_else(|e| e.into_inner()).remove(name).is_some();
        if gone {
            self.version.fetch_add(1, Ordering::Release);
            self.set_problem(name, None);
        }
        gone
    }

    pub fn get(&self, name: &str) -> Option<std::sync::Arc<str>> {
        self.sources.read().unwrap_or_else(|e| e.into_inner()).get(name).cloned()
    }

    pub fn names(&self) -> Vec<String> {
        self.sources.read().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect()
    }

    /// Changes whenever a script is added, changed or removed.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// Says what is wrong with a script (`Some`) or that nothing is (`None`). Only a real change
    /// counts as one, so an effect that fails every frame does not keep stirring things up.
    pub fn set_problem(&self, name: &str, problem: Option<String>) {
        let mut problems = self.problems.lock().unwrap_or_else(|e| e.into_inner());
        let changed = match problem {
            Some(text) => problems.insert(name.to_string(), text.clone()).as_deref() != Some(text.as_str()),
            None => problems.remove(name).is_some(),
        };
        if changed {
            self.problems_version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn problem(&self, name: &str) -> Option<String> {
        self.problems.lock().unwrap_or_else(|e| e.into_inner()).get(name).cloned()
    }

    /// Changes whenever [`set_problem`](Self::set_problem) really changes something.
    pub fn problems_version(&self) -> u64 {
        self.problems_version.load(Ordering::Acquire)
    }
}

/// A script that ships with the program, to start from.
pub struct Example {
    pub name: &'static str,
    pub description: &'static str,
    pub source: &'static str,
}

pub const EXAMPLES: &[Example] = &[
    Example {
        name: "Sound bars",
        description: "One bar per band of the sound, rising from the bottom. Uses sound.",
        source: include_str!("../scripts/sound_bars.rhai"),
    },
    Example {
        name: "Beat rings",
        description: "A ring spreads out from a random spot on every beat. Uses sound.",
        source: include_str!("../scripts/beat_rings.rhai"),
    },
    Example {
        name: "Bouncing ball",
        description: "A glowing ball bouncing round the canvas with a trail. Geometry only.",
        source: include_str!("../scripts/bouncing_ball.rhai"),
    },
    Example {
        name: "Plasma (per LED)",
        description: "Swirling colours, worked out for every LED at its position.",
        source: include_str!("../scripts/plasma_pixels.rhai"),
    },
    Example {
        name: "Radar sweep",
        description: "A line turning round the middle, written per LED with angle and distance.",
        source: include_str!("../scripts/radar_sweep.rhai"),
    },
    Example {
        name: "Fireflies",
        description: "Soft lights drifting on smooth noise. Geometry and noise only.",
        source: include_str!("../scripts/fireflies.rhai"),
    },
];

/// Whether the script reads the sound: it mentions `.level`, `.bass`, `.mid`, `.treble`, `.beat`,
/// `.band` or `.bands` outside a comment. Only then does anything need to listen to the sound.
pub fn uses_sound(source: &str) -> bool {
    const WORDS: [&str; 7] = ["level", "bass", "mid", "treble", "beat", "band", "bands"];
    source.lines().any(|line| {
        let code = line.split("//").next().unwrap_or("");
        code.match_indices('.').any(|(i, _)| {
            let rest = code[i + 1..].trim_start();
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
            WORDS.contains(&&rest[..end])
        })
    })
}

/// The settings a script declares with `// @param` lines, and what was wrong with the lines that
/// could not be used (each as a sentence for the person writing the script).
pub fn parse_params(source: &str) -> (Vec<ParamSpec>, Vec<String>) {
    let mut specs: Vec<ParamSpec> = Vec::new();
    let mut problems = Vec::new();
    for (index, line) in source.lines().enumerate() {
        let Some(rest) = line.trim().strip_prefix("//").map(str::trim).and_then(|l| l.strip_prefix("@param")) else { continue };
        let at = format!("line {}", index + 1);
        match parse_param_line(rest.trim()) {
            Ok(spec) => {
                if specs.iter().any(|s| s.property == spec.property) {
                    problems.push(format!("{at}: the setting '{}' is declared twice", spec.property));
                } else if specs.len() >= MAX_PARAMS {
                    problems.push(format!("{at}: a script can declare {MAX_PARAMS} settings at most"));
                } else {
                    specs.push(spec);
                }
            }
            Err(why) => problems.push(format!("{at}: {why}")),
        }
    }
    (specs, problems)
}

const PARAM_HELP: &str = "write it like: // @param name \"Label\" number 0 10 3";

fn parse_param_line(text: &str) -> Result<ParamSpec, String> {
    let (name, rest) =
        text.split_once(char::is_whitespace).ok_or_else(|| format!("a @param needs a name, a label in quotes and a type; {PARAM_HELP}"))?;
    let valid_name = name.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !valid_name || name == "script" {
        return Err(format!(
            "'{name}' is not a usable setting name (lowercase letters, digits and _, starting with a letter; not 'script')"
        ));
    }
    let rest = rest.trim_start();
    let after_quote = rest.strip_prefix('"').ok_or_else(|| format!("the label of '{name}' must be in double quotes; {PARAM_HELP}"))?;
    let (label, rest) = after_quote.split_once('"').ok_or_else(|| format!("the label of '{name}' is missing its closing quote"))?;
    if label.trim().is_empty() || label.chars().count() > 40 {
        return Err(format!("the label of '{name}' needs 1 to 40 characters"));
    }
    let mut words = rest.split_whitespace();
    let kind = words.next().ok_or_else(|| format!("'{name}' needs a type: number, hue, bool, color or list"))?;
    let args: Vec<&str> = words.collect();
    let number = |what: &str, text: &str| {
        text.parse::<f64>().ok().filter(|n| n.is_finite()).ok_or_else(|| format!("'{name}': {what} must be a number, not '{text}'"))
    };
    match kind {
        "number" => {
            let [min, max, default] = args[..] else {
                return Err(format!("'{name}' is a number, so it needs a smallest, a largest and a starting value: number 0 10 3"));
            };
            let (min, max, default) =
                (number("the smallest value", min)?, number("the largest value", max)?, number("the starting value", default)?);
            if min >= max {
                return Err(format!("'{name}': the smallest value ({min}) must be below the largest ({max})"));
            }
            Ok(ParamSpec::number(name, label, min, max, default.clamp(min, max)))
        }
        "hue" => {
            let [default] = args[..] else { return Err(format!("'{name}' is a hue, so it needs a starting value in degrees: hue 200")) };
            Ok(ParamSpec::hue(name, label, number("the starting hue", default)?.rem_euclid(360.0)))
        }
        "bool" | "boolean" => {
            let [default] = args[..] else { return Err(format!("'{name}' is a bool, so it needs true or false: bool true")) };
            match default {
                "true" => Ok(ParamSpec::boolean(name, label, true)),
                "false" => Ok(ParamSpec::boolean(name, label, false)),
                other => Err(format!("'{name}': a bool starts as true or false, not '{other}'")),
            }
        }
        "color" | "colour" => {
            let [default] = args[..] else { return Err(format!("'{name}' is a colour, so it needs a starting colour: color #ff2d55")) };
            let colour = crate::Rgb::from_hex(default).ok_or_else(|| format!("'{name}': '{default}' is not a colour like #ff2d55"))?;
            Ok(ParamSpec::color(name, label, &colour.to_hex()))
        }
        "list" => {
            let [options, default] = args[..] else {
                return Err(format!("'{name}' is a list, so it needs the choices and the starting one: list wave|pulse|rain wave"));
            };
            let choices: Vec<&str> = options.split('|').filter(|c| !c.is_empty()).collect();
            if choices.len() < 2 || choices.len() > 12 {
                return Err(format!("'{name}': a list needs 2 to 12 choices separated by | with no spaces"));
            }
            if !choices.contains(&default) {
                return Err(format!("'{name}': the starting choice '{default}' is not one of {}", choices.join(", ")));
            }
            Ok(ParamSpec::list(name, label, &choices, default))
        }
        other => Err(format!("'{name}': '{other}' is not a type. Use number, hue, bool, color or list")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::{ParamKind, ParamValue};

    #[test]
    fn the_library_keeps_scripts_names_limits_and_a_version() {
        let lib = ScriptLibrary::default();
        assert_eq!(lib.version(), 0);
        lib.insert("  Waves ", "fn draw(g, f) {}").unwrap();
        assert_eq!(lib.get("Waves").as_deref(), Some("fn draw(g, f) {}"), "names are trimmed");
        assert_eq!(lib.names(), vec!["Waves".to_string()]);
        assert_eq!(lib.version(), 1);
        lib.insert("Waves", "// new").unwrap();
        assert_eq!((lib.names().len(), lib.version()), (1, 2), "the same name replaces, and counts as a change");
        assert_eq!(lib.insert("   ", "x").unwrap_err(), ScriptLibraryError::BadName);
        assert_eq!(lib.insert(&"x".repeat(41), "x").unwrap_err(), ScriptLibraryError::BadName);
        assert_eq!(lib.insert("tab\there", "x").unwrap_err(), ScriptLibraryError::BadName);
        assert_eq!(lib.insert("big", &"x".repeat(MAX_SOURCE_BYTES + 1)).unwrap_err(), ScriptLibraryError::TooBig(MAX_SOURCE_BYTES + 1));
        assert!(lib.insert("exact", &"x".repeat(MAX_SOURCE_BYTES)).is_ok());
        assert!(lib.remove("exact") && !lib.remove("exact"));
        for i in 0..MAX_SCRIPTS - 1 {
            lib.insert(&format!("s{i}"), "").unwrap();
        }
        assert_eq!(lib.insert("one too many", "").unwrap_err(), ScriptLibraryError::TooMany);
        lib.insert("s0", "// replacing is fine when full").unwrap();
    }

    #[test]
    fn problems_are_remembered_and_only_real_changes_count() {
        let lib = ScriptLibrary::default();
        lib.insert("a", "").unwrap();
        assert_eq!((lib.problem("a"), lib.problems_version()), (None, 0));
        lib.set_problem("a", Some("line 3: oops".into()));
        assert_eq!((lib.problem("a").as_deref(), lib.problems_version()), (Some("line 3: oops"), 1));
        lib.set_problem("a", Some("line 3: oops".into()));
        assert_eq!(lib.problems_version(), 1, "the same problem again is not a change");
        lib.set_problem("a", Some("line 4: other".into()));
        assert_eq!(lib.problems_version(), 2);
        lib.set_problem("a", None);
        lib.set_problem("a", None);
        assert_eq!((lib.problem("a"), lib.problems_version()), (None, 3));
        lib.set_problem("a", Some("again".into()));
        assert!(lib.remove("a"));
        assert_eq!(lib.problem("a"), None, "removing a script forgets what was wrong with it");
    }

    #[test]
    fn sound_use_is_found_in_code_but_not_in_comments() {
        assert!(uses_sound("let b = f.bass * 2.0;"));
        assert!(uses_sound("g.glow(1, 2, f . beat, c)"));
        assert!(uses_sound("let v = frame.band(3);"));
        assert!(uses_sound("for b in f.bands { }"));
        assert!(!uses_sound("let bass = 2.0; let x = bass * 3;"), "a variable called bass is not the sound");
        assert!(!uses_sound("// f.bass is the bass\nlet x = 1;"));
        assert!(!uses_sound("let x = 1.5; let y = x.floor();"));
        assert!(uses_sound("// a comment\nlet v = f.level;"));
        assert!(!uses_sound(""));
    }

    fn spec_of(line: &str) -> ParamSpec {
        let (specs, problems) = parse_params(line);
        assert!(problems.is_empty(), "{problems:?}");
        specs.into_iter().next().expect("one setting")
    }

    #[test]
    fn every_kind_of_setting_can_be_declared() {
        let n = spec_of("// @param speed \"Speed\" number 0 10 3");
        assert_eq!((n.property.as_str(), n.label.as_str(), n.default.clone()), ("speed", "Speed", ParamValue::Number(3.0)));
        assert!(matches!(n.kind, ParamKind::Number { min, max } if min == 0.0 && max == 10.0));
        let h = spec_of("//@param hue \"Hue\" hue 200");
        assert!(matches!(h.kind, ParamKind::Hue { .. }) && h.default == ParamValue::Number(200.0));
        assert_eq!(spec_of("// @param glow \"Glow\" bool true").default, ParamValue::Bool(true));
        assert_eq!(spec_of("// @param glow \"Glow\" boolean false").default, ParamValue::Bool(false));
        assert_eq!(spec_of("// @param tint \"Tint\" color #F00").default, ParamValue::Text("#ff0000".into()));
        let l = spec_of("// @param mode \"Mode\" list wave|pulse|rain pulse");
        assert!(matches!(&l.kind, ParamKind::List { values } if values == &["wave", "pulse", "rain"]));
        assert_eq!(l.default, ParamValue::Text("pulse".into()));
    }

    #[test]
    fn settings_come_out_in_order_and_other_comments_are_ignored() {
        let (specs, problems) = parse_params(
            "// a note\n// @param a \"A\" number 0 1 0.5\nfn draw(g, f) {}\n  // @param b \"B\" bool false\n// @paramz nope\n",
        );
        assert_eq!(specs.iter().map(|s| s.property.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        assert_eq!(problems.len(), 1, "@paramz is not a @param: {problems:?}");
    }

    #[test]
    fn a_starting_value_outside_its_range_is_pulled_in() {
        assert_eq!(spec_of("// @param x \"X\" number 0 10 99").default, ParamValue::Number(10.0));
        assert_eq!(spec_of("// @param h \"H\" hue 400").default, ParamValue::Number(40.0));
    }

    #[test]
    fn mistakes_are_explained_with_the_line_they_are_on() {
        let bad = [
            ("// @param", "needs a name"),
            ("// @param speed", "needs a name"),
            ("// @param speed Speed number 0 1 0", "double quotes"),
            ("// @param speed \"Speed number 0 1 0", "closing quote"),
            ("// @param speed \"\" number 0 1 0", "1 to 40 characters"),
            ("// @param speed \"Speed\"", "needs a type"),
            ("// @param speed \"Speed\" slider 0 1 0", "not a type"),
            ("// @param speed \"Speed\" number 0 1", "smallest, a largest and a starting"),
            ("// @param speed \"Speed\" number 0 x 1", "must be a number"),
            ("// @param speed \"Speed\" number 5 5 5", "must be below"),
            ("// @param Speed \"Speed\" number 0 1 0", "not a usable setting name"),
            ("// @param script \"Script\" number 0 1 0", "not a usable setting name"),
            ("// @param on \"On\" bool maybe", "true or false"),
            ("// @param c \"C\" color red", "not a colour"),
            ("// @param m \"M\" list one one", "2 to 12 choices"),
            ("// @param m \"M\" list a|b c", "not one of"),
        ];
        for (line, expect) in bad {
            let (specs, problems) = parse_params(&format!("\n{line}"));
            assert!(specs.is_empty(), "{line}");
            assert_eq!(problems.len(), 1, "{line}: {problems:?}");
            assert!(problems[0].starts_with("line 2: ") && problems[0].contains(expect), "{line}: {}", problems[0]);
        }
    }

    #[test]
    fn a_setting_declared_twice_or_too_many_are_reported_and_the_rest_still_work() {
        let (specs, problems) = parse_params("// @param a \"A\" bool true\n// @param a \"Again\" bool false\n// @param b \"B\" bool true");
        assert_eq!(specs.len(), 2);
        assert!(problems[0].contains("declared twice"));
        let many: String = (0..MAX_PARAMS + 2).map(|i| format!("// @param p{i} \"P\" bool true\n")).collect();
        let (specs, problems) = parse_params(&many);
        assert_eq!(specs.len(), MAX_PARAMS);
        assert_eq!(problems.len(), 2);
        assert!(problems[0].contains("16 settings at most"));
    }

    #[test]
    fn the_examples_are_named_and_declare_valid_settings() {
        assert!(EXAMPLES.len() >= 5);
        let mut names = std::collections::BTreeSet::new();
        for e in EXAMPLES {
            assert!(names.insert(e.name), "{} appears twice", e.name);
            assert!(clean_name(e.name).is_ok() && !e.description.is_empty());
            let (_, problems) = parse_params(e.source);
            assert!(problems.is_empty(), "{}: {problems:?}", e.name);
            assert!(e.source.len() < MAX_SOURCE_BYTES);
        }
    }
}
