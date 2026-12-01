//! Persistent settings (one JSON file).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use lumen_core::scene::{MAX_LAYERS, MAX_LAYER_NAME_CHARS, MAX_TARGETS};
use lumen_core::{BlendMode, ParamValue};
use serde::{Deserialize, Serialize};

pub const DEFAULT_LISTEN: &str = "127.0.0.1:7878";

fn default_host() -> String {
    "127.0.0.1".into()
}

fn default_port() -> u16 {
    lumen_openrgb::proto::DEFAULT_PORT
}

/// The UDP ports of Govee's LAN API, and where the scan goes. Govee fixes them (see
/// `docs/govee-notes.md`), so a settings file never needs this; it exists so tests can run a
/// pretend light on free ports.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GoveePorts {
    /// Where lights listen for the scan.
    pub scan: u16,
    /// Where this program listens for answers (and sends from).
    pub listen: u16,
    /// Where lights listen for commands.
    pub control: u16,
    /// Send the scan here instead of to Govee's multicast group.
    pub scan_to: Option<std::net::Ipv4Addr>,
}

impl Default for GoveePorts {
    fn default() -> Self {
        Self { scan: 4001, listen: 4002, control: 4003, scan_to: None }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum BackendConfig {
    /// An OpenRGB SDK server (the OpenRGB app with "SDK Server" started, or `--server`).
    Openrgb {
        id: String,
        #[serde(default = "default_host")]
        host: String,
        #[serde(default = "default_port")]
        port: u16,
    },
    /// Govee lights on the local network (Govee's LAN API): found by a scan, plus any `addresses`
    /// to talk to directly.
    Govee {
        id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        addresses: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ports: Option<GoveePorts>,
    },
    /// Built-in virtual devices for trying the app without hardware.
    Sim { id: String },
}

impl BackendConfig {
    pub fn id(&self) -> &str {
        match self {
            Self::Openrgb { id, .. } | Self::Govee { id, .. } | Self::Sim { id } => id,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Openrgb { .. } => "openrgb",
            Self::Govee { .. } => "govee",
            Self::Sim { .. } => "sim",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EffectConfig {
    pub id: String,
    pub params: BTreeMap<String, ParamValue>,
}

impl Default for EffectConfig {
    fn default() -> Self {
        Self { id: lumen_core::scene::DEFAULT_EFFECT.into(), params: BTreeMap::new() }
    }
}

/// One layer of the look: an effect laid over the layers below it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LayerConfig {
    pub name: String,
    pub enabled: bool,
    pub effect: EffectConfig,
    pub blend: BlendMode,
    /// 0.0 to 1.0.
    pub opacity: f32,
    /// The devices (or parts) it is aimed at; empty means every device.
    pub targets: Vec<String>,
}

impl Default for LayerConfig {
    fn default() -> Self {
        Self {
            name: "Base".into(),
            enabled: true,
            effect: EffectConfig::default(),
            blend: BlendMode::Normal,
            opacity: 1.0,
            targets: Vec::new(),
        }
    }
}

impl LayerConfig {
    /// A single layer showing `effect`: what a look from before layers existed becomes.
    pub fn from_effect(effect: EffectConfig) -> Self {
        Self { effect, ..Self::default() }
    }

    /// Makes a hand-edited layer safe to build: a usable name, opacity in range, a bounded target list.
    fn tidy(&mut self, position: usize) {
        let name: String = self.name.chars().filter(|c| !c.is_control()).collect();
        let name = name.trim();
        self.name = if name.is_empty() { format!("Layer {}", position + 1) } else { name.chars().take(MAX_LAYER_NAME_CHARS).collect() };
        self.opacity = if self.opacity.is_finite() { self.opacity.clamp(0.0, 1.0) } else { 1.0 };
        self.targets.truncate(MAX_TARGETS);
    }
}

/// Tidies a list of layers from a settings file or a saved look: at most [`MAX_LAYERS`].
pub fn tidy_layers(layers: &mut Vec<LayerConfig>) {
    layers.truncate(MAX_LAYERS);
    for (i, layer) in layers.iter_mut().enumerate() {
        layer.tidy(i);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceConfig {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub enabled: bool,
    pub brightness: f32,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self { x: 4.0, y: 4.0, scale: 4.0, enabled: true, brightness: 1.0 }
    }
}

/// How the LEDs of a part are drawn on the canvas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PartShape {
    /// In a row, in the order the device lists them.
    #[default]
    Strip,
    /// On a circle, as the LEDs of a fan or a pump ring.
    Ring,
}

/// A named run of LEDs inside one device. An addressable lighting header drives a whole chain
/// (fans, a cooler, a strip) as one long list of LEDs; parts split that list into the physical
/// things so each can be placed on the canvas on its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartConfig {
    pub name: String,
    /// The first LED of the part, counted from 0 in the order the device lists its LEDs.
    pub first: u32,
    pub count: u32,
    #[serde(default)]
    pub shape: PartShape,
    /// Rings only: which LED of the part, counted from 0 along the chain, sits at the top of the
    /// ring (12 o'clock) as you look at it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub top: u32,
    /// Rings only: the chain runs counter-clockwise from the top, as seen from the front.
    #[serde(default, skip_serializing_if = "is_false")]
    pub reverse: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

pub const MAX_PARTS: usize = 64;

/// How many presets, and how many layouts, can be saved.
pub const MAX_SAVED: usize = 100;

/// A saved look: the effect with its settings, and the master brightness and gamma.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PresetConfig {
    /// The bottom layer's effect. Looks saved before layers existed have only this.
    pub effect: EffectConfig,
    /// The whole stack. Empty for a look saved before layers existed: it is one layer showing `effect`.
    pub layers: Vec<LayerConfig>,
    pub brightness: f32,
    pub gamma: f32,
}

impl Default for PresetConfig {
    fn default() -> Self {
        Self { effect: EffectConfig::default(), layers: Vec::new(), brightness: 1.0, gamma: 1.0 }
    }
}

/// A saved arrangement: where every device sits on the canvas (and whether it is lit and how
/// bright), and how devices are split into parts.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LayoutConfig {
    pub devices: BTreeMap<String, DeviceConfig>,
    pub splits: BTreeMap<String, Vec<PartConfig>>,
}

/// Tidies the name of a preset or layout: trimmed, 1 to 40 characters, no control characters.
pub fn clean_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err("a name needs 1 to 40 characters".into());
    }
    Ok(name.to_string())
}

/// Checks a list of parts against a device with `leds` LEDs and returns it tidied (names
/// trimmed). All or nothing: the first problem is reported in plain words.
pub fn validate_parts(parts: &[PartConfig], leds: usize) -> Result<Vec<PartConfig>, String> {
    if parts.len() > MAX_PARTS {
        return Err(format!("a device can have at most {MAX_PARTS} parts"));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(parts.len());
    for p in parts {
        let name = p.name.trim();
        if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
            return Err("every part needs a name of 1 to 40 characters".into());
        }
        if p.count == 0 {
            return Err(format!("part \"{name}\" needs at least 1 LED"));
        }
        let end = u64::from(p.first) + u64::from(p.count);
        if end > leds as u64 {
            return Err(format!("part \"{name}\" covers LEDs {}..{} but the device has only {leds}", p.first, end - 1));
        }
        if !seen.insert(crate::backends::layout::slug(name)) {
            return Err(format!("two parts are called \"{name}\" (or names that differ only in punctuation); give each its own name"));
        }
        if p.top >= p.count {
            return Err(format!("part \"{name}\" has {} LEDs, so its top LED must be one of them", p.count));
        }
        out.push(PartConfig { name: name.to_string(), first: p.first, count: p.count, shape: p.shape, top: p.top, reverse: p.reverse });
    }
    let mut spans: Vec<&PartConfig> = out.iter().collect();
    spans.sort_by_key(|p| p.first);
    for pair in spans.windows(2) {
        if u64::from(pair[0].first) + u64::from(pair[0].count) > u64::from(pair[1].first) {
            return Err(format!("parts \"{}\" and \"{}\" share LEDs; each LED can belong to one part only", pair[0].name, pair[1].name));
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub listen: String,
    /// Extra browser origins allowed to call the API (the Vite dev server by default).
    pub allowed_origins: Vec<String>,
    /// Render rate of the effect canvas.
    pub fps: u32,
    /// Maximum update rate per device; slow buses simply skip frames.
    pub device_fps: u32,
    /// When OpenLumen stops, put each device back in the mode it was in before OpenLumen took over.
    pub restore_on_exit: bool,
    pub brightness: f32,
    pub gamma: f32,
    pub backends: Vec<BackendConfig>,
    /// The bottom layer's effect. Kept in step with `layers`, and what a settings file from before
    /// layers existed has instead of them.
    pub effect: EffectConfig,
    /// The layers, bottom first. When this is empty the look is the single effect in `effect`.
    pub layers: Vec<LayerConfig>,
    /// Listening to the sound playing on the computer, for the effects that follow it.
    pub audio: crate::audio::AudioConfig,
    pub devices: BTreeMap<String, DeviceConfig>,
    /// Devices split into parts, by the id of the device that is split.
    pub splits: BTreeMap<String, Vec<PartConfig>>,
    /// Saved looks, by name.
    pub presets: BTreeMap<String, PresetConfig>,
    /// Saved arrangements of the devices, by name.
    pub layouts: BTreeMap<String, LayoutConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: DEFAULT_LISTEN.into(),
            allowed_origins: vec!["http://localhost:5173".into(), "http://127.0.0.1:5173".into()],
            fps: 60,
            device_fps: 30,
            restore_on_exit: true,
            brightness: 1.0,
            gamma: 1.0,
            backends: vec![BackendConfig::Openrgb { id: "openrgb".into(), host: default_host(), port: default_port() }],
            effect: EffectConfig::default(),
            layers: Vec::new(),
            audio: crate::audio::AudioConfig::default(),
            devices: BTreeMap::new(),
            splits: BTreeMap::new(),
            presets: BTreeMap::new(),
            layouts: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let mut cfg: Config =
                    serde_json::from_str(&text).with_context(|| format!("{} is not a valid config file", path.display()))?;
                cfg.normalize();
                Ok(cfg)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Clamps values a hand-edited file could get wrong.
    pub fn normalize(&mut self) {
        self.fps = self.fps.clamp(5, 240);
        self.device_fps = self.device_fps.clamp(1, 120);
        self.brightness = if self.brightness.is_finite() { self.brightness.clamp(0.0, 1.0) } else { 1.0 };
        self.gamma = if self.gamma.is_finite() { self.gamma.clamp(0.5, 3.0) } else { 1.0 };
        tidy_layers(&mut self.layers);
        for preset in self.presets.values_mut() {
            tidy_layers(&mut preset.layers);
        }
    }

    /// Writes via a temporary file so a crash never leaves a half-written config.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(())
    }
}

pub fn default_config_path() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.unwrap_or_else(|| PathBuf::from(".")).join("openlumen").join("config.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_object_gives_defaults() {
        let cfg: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg.fps, 60);
        assert_eq!(cfg.backends.len(), 1);
        assert_eq!(cfg.backends[0].kind(), "openrgb");
    }

    #[test]
    fn backend_defaults_fill_in_host_and_port() {
        let cfg: Config =
            serde_json::from_str(r#"{"backends":[{"kind":"openrgb","id":"pc2","host":"192.168.1.20"},{"kind":"sim","id":"sim"}]}"#)
                .unwrap();
        match &cfg.backends[0] {
            BackendConfig::Openrgb { host, port, .. } => assert_eq!((host.as_str(), *port), ("192.168.1.20", 6742)),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(cfg.backends[1].id(), "sim");
    }

    #[test]
    fn normalize_clamps() {
        let mut cfg: Config = serde_json::from_str(r#"{"fps":100000,"device_fps":0,"brightness":7,"gamma":-1}"#).unwrap();
        cfg.normalize();
        assert_eq!((cfg.fps, cfg.device_fps, cfg.brightness, cfg.gamma), (240, 1, 1.0, 0.5));
    }

    #[test]
    fn layers_are_tidied_like_any_hand_edited_value() {
        let layer = |name: &str, opacity: f32| LayerConfig { name: name.into(), opacity, ..LayerConfig::default() };
        let mut cfg = Config { layers: (0..MAX_LAYERS + 5).map(|i| layer(&format!("L{i}"), 1.0)).collect(), ..Config::default() };
        cfg.layers[0] = layer("  ", 9.0);
        cfg.layers[1] = layer(&"x".repeat(100), f32::NAN);
        cfg.layers[2].targets = (0..MAX_TARGETS + 10).map(|i| format!("d{i}")).collect();
        cfg.normalize();
        assert_eq!(cfg.layers.len(), MAX_LAYERS, "too many layers are cut off");
        assert_eq!(
            (cfg.layers[0].name.as_str(), cfg.layers[0].opacity),
            ("Layer 1", 1.0),
            "an empty name gets a number, opacity is clamped"
        );
        assert_eq!((cfg.layers[1].name.chars().count(), cfg.layers[1].opacity), (MAX_LAYER_NAME_CHARS, 1.0));
        assert_eq!(cfg.layers[2].targets.len(), MAX_TARGETS);
    }

    #[test]
    fn layers_round_trip_and_old_files_have_none() {
        let cfg = Config {
            layers: vec![
                LayerConfig { name: "Back".into(), ..LayerConfig::default() },
                LayerConfig {
                    name: "Glow".into(),
                    blend: BlendMode::Add,
                    opacity: 0.4,
                    targets: vec!["a:b".into()],
                    ..LayerConfig::default()
                },
            ],
            ..Config::default()
        };
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"blend\":\"add\""), "{json}");
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.layers, cfg.layers);
        let old: Config = serde_json::from_str(r#"{"effect":{"id":"plasma","params":{}}}"#).unwrap();
        assert!(old.layers.is_empty(), "a settings file from before layers still loads");
        assert_eq!(old.effect.id, "plasma");
        let preset: PresetConfig = serde_json::from_str(r#"{"effect":{"id":"solid","params":{}},"brightness":0.5,"gamma":1.0}"#).unwrap();
        assert!(preset.layers.is_empty(), "so does a look saved before layers");
        let single = LayerConfig::from_effect(EffectConfig { id: "solid".into(), params: BTreeMap::new() });
        assert_eq!((single.name.as_str(), single.opacity, single.enabled), ("Base", 1.0, true));
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("openlumen-test-{}", std::process::id()));
        let path = dir.join("nested").join("config.json");
        let mut cfg = Config::default();
        cfg.devices.insert("a:b".into(), DeviceConfig { x: 1.0, y: 2.0, scale: 3.0, enabled: false, brightness: 0.5 });
        cfg.effect.params.insert("speed".into(), ParamValue::Number(7.0));
        cfg.save(&path).unwrap();
        let back = Config::load(&path).unwrap();
        assert_eq!(back.devices["a:b"].scale, 3.0);
        assert!(!back.devices["a:b"].enabled);
        assert_eq!(back.effect.params["speed"], ParamValue::Number(7.0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_file_is_defaults_and_garbage_is_an_error() {
        let missing = std::env::temp_dir().join("openlumen-definitely-missing.json");
        assert!(Config::load(&missing).is_ok());
        let dir = std::env::temp_dir().join(format!("openlumen-garbage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("bad.json");
        std::fs::write(&bad, "{ not json").unwrap();
        assert!(Config::load(&bad).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn part(name: &str, first: u32, count: u32) -> PartConfig {
        PartConfig { name: name.into(), first, count, shape: PartShape::Strip, top: 0, reverse: false }
    }

    #[test]
    fn parts_are_validated_against_the_device() {
        let ok = validate_parts(&[part("  Fan 1 ", 0, 16), part("Fan 2", 16, 16), part("Strip", 40, 20)], 60).unwrap();
        assert_eq!(ok[0].name, "Fan 1", "names are trimmed");
        assert!(validate_parts(&[], 60).unwrap().is_empty(), "no parts means the whole device");

        let err = |parts: &[PartConfig]| validate_parts(parts, 60).unwrap_err();
        assert!(err(&[part("", 0, 4)]).contains("needs a name"));
        assert!(err(&[part("A", 0, 0)]).contains("at least 1 LED"));
        assert!(err(&[part("A", 50, 11)]).contains("covers LEDs 50..60 but the device has only 60"));
        assert!(err(&[part("Fan 1", 0, 4), part("fan-1", 4, 4)]).contains("two parts are called"));
        assert!(err(&[part("A", 0, 10), part("B", 9, 5)]).contains("share LEDs"));
        let many: Vec<PartConfig> = (0..65).map(|i| part(&format!("p{i}"), i, 1)).collect();
        assert!(validate_parts(&many, 100).unwrap_err().contains("at most 64"));
    }

    #[test]
    fn a_rings_top_must_be_one_of_its_leds() {
        let ring = |top: u32, reverse: bool| PartConfig { name: "Fan".into(), first: 0, count: 10, shape: PartShape::Ring, top, reverse };
        let ok = validate_parts(&[ring(9, true)], 60).unwrap();
        assert_eq!((ok[0].top, ok[0].reverse), (9, true), "the orientation is kept");
        assert!(validate_parts(&[ring(10, false)], 60).unwrap_err().contains("top LED must be one of them"));
    }

    #[test]
    fn orientation_is_only_written_when_it_is_not_the_default() {
        let plain = serde_json::to_value(part("A", 0, 4)).unwrap();
        assert_eq!(plain, serde_json::json!({"name": "A", "first": 0, "count": 4, "shape": "strip"}));
        let turned = PartConfig { name: "R".into(), first: 0, count: 8, shape: PartShape::Ring, top: 3, reverse: true };
        let json = serde_json::to_value(&turned).unwrap();
        assert_eq!(json["top"], 3);
        assert_eq!(json["reverse"], true);
        let back: PartConfig = serde_json::from_value(json).unwrap();
        assert_eq!(back, turned);
        let old: PartConfig = serde_json::from_str(r#"{"name":"A","first":0,"count":4}"#).unwrap();
        assert_eq!((old.top, old.reverse), (0, false), "settings from before orientation still load");
    }

    #[test]
    fn splits_round_trip_through_the_settings_file() {
        let dir = std::env::temp_dir().join(format!("openlumen-splits-{}", std::process::id()));
        let path = dir.join("config.json");
        let mut cfg = Config::default();
        cfg.splits.insert(
            "openrgb:board".into(),
            vec![
                PartConfig { name: "Fan".into(), first: 0, count: 16, shape: PartShape::Ring, top: 0, reverse: false },
                part("Strip", 16, 30),
            ],
        );
        cfg.save(&path).unwrap();
        let back = Config::load(&path).unwrap();
        assert_eq!(back.splits["openrgb:board"], cfg.splits["openrgb:board"]);
        assert_eq!(back.splits["openrgb:board"][0].shape, PartShape::Ring);
        std::fs::remove_dir_all(&dir).unwrap();
        // A hand-written file may leave the shape out.
        let c: Config = serde_json::from_str(r#"{"splits":{"a":[{"name":"X","first":0,"count":3}]}}"#).unwrap();
        assert_eq!(c.splits["a"][0].shape, PartShape::Strip);
    }

    #[test]
    fn names_are_trimmed_and_limited() {
        assert_eq!(clean_name("  Night mode ").unwrap(), "Night mode");
        assert_eq!(clean_name("Noite \u{2605}").unwrap(), "Noite \u{2605}");
        assert!(clean_name("   ").is_err());
        assert!(clean_name(&"x".repeat(41)).is_err());
        assert!(clean_name("two\nlines").is_err());
        assert!(clean_name(&"x".repeat(40)).is_ok());
    }

    #[test]
    fn presets_and_layouts_round_trip_and_default_when_missing() {
        let dir = std::env::temp_dir().join(format!("openlumen-saved-{}", std::process::id()));
        let path = dir.join("config.json");
        let mut cfg = Config::default();
        cfg.presets.insert("Calm".into(), PresetConfig { brightness: 0.4, gamma: 1.5, ..PresetConfig::default() });
        let mut layout = LayoutConfig::default();
        layout.devices.insert("a:b".into(), DeviceConfig { x: 9.0, y: 8.0, scale: 7.0, enabled: false, brightness: 0.5 });
        cfg.layouts.insert("Desk".into(), layout);
        cfg.save(&path).unwrap();
        let back = Config::load(&path).unwrap();
        assert_eq!(back.presets["Calm"].brightness, 0.4);
        assert_eq!(back.layouts["Desk"].devices["a:b"].scale, 7.0);
        std::fs::remove_dir_all(&dir).unwrap();
        let old: Config = serde_json::from_str("{}").unwrap();
        assert!(old.presets.is_empty() && old.layouts.is_empty(), "a settings file from before presets still loads");
    }
}
