//! Effect parameter model.
//!
//! The control types (`number`, `hue`, `boolean`, `color`, `textfield`, `list`)
//! and attribute names (`property`, `label`, `default`, `tooltip`, `min`, `max`,
//! `values`) intentionally mirror the lightscript `<meta>` tags documented at
//! https://docs.signalrgb.com/developer/lightscripts/meta-tags-.md so that a
//! lightscript host can reuse the same schema later.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::color::Rgb;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamValue {
    Bool(bool),
    Number(f64),
    Text(String),
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type")]
pub enum ParamKind {
    #[serde(rename = "number")]
    Number { min: f64, max: f64 },
    #[serde(rename = "hue")]
    Hue { min: f64, max: f64 },
    #[serde(rename = "boolean")]
    Boolean,
    #[serde(rename = "color")]
    Color,
    #[serde(rename = "textfield")]
    TextField,
    #[serde(rename = "list")]
    List { values: Vec<String> },
    /// The name of a picture the user has uploaded. The UI offers the pictures that exist.
    #[serde(rename = "image")]
    Image,
    /// The name of a script the user has written. The UI offers the scripts that exist.
    #[serde(rename = "script")]
    Script,
}

#[derive(Clone, Debug, Serialize)]
pub struct ParamSpec {
    pub property: String,
    pub label: String,
    #[serde(flatten)]
    pub kind: ParamKind,
    pub default: ParamValue,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
}

#[derive(Debug, Error, PartialEq)]
pub enum ParamError {
    #[error("unknown parameter '{0}'")]
    Unknown(String),
    #[error("invalid value for '{0}'")]
    Invalid(String),
}

impl ParamSpec {
    fn new(property: &str, label: &str, kind: ParamKind, default: ParamValue) -> Self {
        Self { property: property.into(), label: label.into(), kind, default, tooltip: None }
    }

    pub fn number(property: &str, label: &str, min: f64, max: f64, default: f64) -> Self {
        Self::new(property, label, ParamKind::Number { min, max }, ParamValue::Number(default))
    }

    pub fn hue(property: &str, label: &str, default: f64) -> Self {
        Self::new(property, label, ParamKind::Hue { min: 0.0, max: 360.0 }, ParamValue::Number(default))
    }

    pub fn boolean(property: &str, label: &str, default: bool) -> Self {
        Self::new(property, label, ParamKind::Boolean, ParamValue::Bool(default))
    }

    pub fn color(property: &str, label: &str, default_hex: &str) -> Self {
        Self::new(property, label, ParamKind::Color, ParamValue::Text(default_hex.into()))
    }

    pub fn list(property: &str, label: &str, values: &[&str], default: &str) -> Self {
        let values = values.iter().map(|s| s.to_string()).collect();
        Self::new(property, label, ParamKind::List { values }, ParamValue::Text(default.into()))
    }

    /// A script chosen by name. Empty means none yet.
    pub fn script(property: &str, label: &str) -> Self {
        Self::new(property, label, ParamKind::Script, ParamValue::Text(String::new()))
    }

    /// A picture chosen by name. Empty means none yet.
    pub fn image(property: &str, label: &str) -> Self {
        Self::new(property, label, ParamKind::Image, ParamValue::Text(String::new()))
    }

    pub fn with_tooltip(mut self, t: &str) -> Self {
        self.tooltip = Some(t.into());
        self
    }

    /// Coerces `v` into a valid value for this control, or `None` if it cannot be used.
    pub fn sanitize(&self, v: &ParamValue) -> Option<ParamValue> {
        match (&self.kind, v) {
            (ParamKind::Number { min, max } | ParamKind::Hue { min, max }, ParamValue::Number(n)) => {
                n.is_finite().then(|| ParamValue::Number(n.clamp(*min, *max)))
            }
            (ParamKind::Boolean, ParamValue::Bool(b)) => Some(ParamValue::Bool(*b)),
            (ParamKind::Boolean, ParamValue::Number(n)) => Some(ParamValue::Bool(*n != 0.0)),
            (ParamKind::Color, ParamValue::Text(s)) => Rgb::from_hex(s).map(|c| ParamValue::Text(c.to_hex())),
            // Any name is accepted, even one nothing is stored under (yet): the picture may be uploaded
            // later, and removing it must not make the saved setting invalid.
            (ParamKind::Image | ParamKind::Script, ParamValue::Text(s)) => {
                Some(ParamValue::Text(s.trim().chars().take(crate::images::MAX_NAME_CHARS).collect()))
            }
            (ParamKind::TextField, ParamValue::Text(s)) => Some(ParamValue::Text(s.chars().take(256).collect())),
            (ParamKind::List { values }, ParamValue::Text(s)) => values.iter().any(|x| x == s).then(|| ParamValue::Text(s.clone())),
            _ => None,
        }
    }
}

/// Specs plus current values for one effect instance.
#[derive(Clone, Debug, Default)]
pub struct ParamSet {
    specs: Vec<ParamSpec>,
    values: BTreeMap<String, ParamValue>,
}

impl ParamSet {
    pub fn new(specs: Vec<ParamSpec>) -> Self {
        let values = specs.iter().map(|s| (s.property.clone(), s.default.clone())).collect();
        Self { specs, values }
    }

    /// Swaps in a new list of settings (a script that was edited declares different ones). A value
    /// whose setting is still there, and still fits, is kept; new settings start at their defaults.
    pub fn replace_specs(&mut self, specs: Vec<ParamSpec>) {
        let values = specs
            .iter()
            .map(|spec| {
                let kept = self.values.get(&spec.property).and_then(|v| spec.sanitize(v));
                (spec.property.clone(), kept.unwrap_or_else(|| spec.default.clone()))
            })
            .collect();
        self.specs = specs;
        self.values = values;
    }

    pub fn specs(&self) -> &[ParamSpec] {
        &self.specs
    }

    pub fn values(&self) -> &BTreeMap<String, ParamValue> {
        &self.values
    }

    pub fn set(&mut self, key: &str, v: &ParamValue) -> Result<(), ParamError> {
        let spec = self.specs.iter().find(|s| s.property == key).ok_or_else(|| ParamError::Unknown(key.into()))?;
        let clean = spec.sanitize(v).ok_or_else(|| ParamError::Invalid(key.into()))?;
        self.values.insert(key.into(), clean);
        Ok(())
    }

    pub fn get(&self, key: &str) -> Option<&ParamValue> {
        self.values.get(key)
    }

    /// Number value, or 0.0 if missing (an effect asking for a key it did not declare).
    pub fn num(&self, key: &str) -> f32 {
        match self.values.get(key) {
            Some(ParamValue::Number(n)) => *n as f32,
            Some(ParamValue::Bool(b)) => *b as u8 as f32,
            _ => 0.0,
        }
    }

    pub fn flag(&self, key: &str) -> bool {
        matches!(self.values.get(key), Some(ParamValue::Bool(true)))
    }

    /// Text value, or "" if missing.
    pub fn text(&self, key: &str) -> &str {
        match self.values.get(key) {
            Some(ParamValue::Text(s)) => s,
            _ => "",
        }
    }

    pub fn color(&self, key: &str) -> Rgb {
        match self.values.get(key) {
            Some(ParamValue::Text(s)) => Rgb::from_hex(s).unwrap_or(Rgb::BLACK),
            _ => Rgb::BLACK,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set() -> ParamSet {
        ParamSet::new(vec![
            ParamSpec::number("speed", "Speed", 1.0, 10.0, 3.0),
            ParamSpec::color("color", "Colour", "#ff0000"),
            ParamSpec::boolean("flip", "Flip", false),
            ParamSpec::list("mode", "Mode", &["a", "b"], "a"),
        ])
    }

    #[test]
    fn defaults_and_clamping() {
        let mut p = set();
        assert_eq!(p.num("speed"), 3.0);
        p.set("speed", &ParamValue::Number(99.0)).unwrap();
        assert_eq!(p.num("speed"), 10.0);
        assert_eq!(p.color("color"), Rgb::new(255, 0, 0));
    }

    #[test]
    fn rejects_bad_input() {
        let mut p = set();
        assert_eq!(p.set("nope", &ParamValue::Number(1.0)), Err(ParamError::Unknown("nope".into())));
        assert!(p.set("speed", &ParamValue::Text("x".into())).is_err());
        assert!(p.set("speed", &ParamValue::Number(f64::NAN)).is_err());
        assert!(p.set("color", &ParamValue::Text("blue".into())).is_err());
        assert!(p.set("mode", &ParamValue::Text("c".into())).is_err());
        p.set("flip", &ParamValue::Number(1.0)).unwrap();
        assert!(p.flag("flip"));
        p.set("color", &ParamValue::Text("#0F0".into())).unwrap();
        assert_eq!(p.color("color"), Rgb::new(0, 255, 0));
    }

    #[test]
    fn replacing_the_specs_keeps_what_still_fits() {
        let mut p = ParamSet::new(vec![
            ParamSpec::number("speed", "Speed", 0.0, 10.0, 3.0),
            ParamSpec::number("size", "Size", 0.0, 10.0, 4.0),
            ParamSpec::boolean("glow", "Glow", false),
        ]);
        p.set("speed", &ParamValue::Number(8.0)).unwrap();
        p.set("glow", &ParamValue::Bool(true)).unwrap();
        p.replace_specs(vec![
            ParamSpec::number("speed", "Speed", 0.0, 5.0, 1.0),  // still there, but the range shrank
            ParamSpec::color("glow", "Glow", "#ff0000"),         // same name, a different kind
            ParamSpec::number("fresh", "Fresh", 0.0, 1.0, 0.25), // new
        ]);
        assert_eq!(p.num("speed"), 5.0, "the old value is clamped to the new range");
        assert_eq!(p.color("glow"), Rgb::new(255, 0, 0), "a value of the wrong kind falls back to the default");
        assert_eq!(p.num("fresh"), 0.25);
        assert!(p.get("size").is_none(), "a setting that is gone is gone");
        assert_eq!(p.specs().len(), 3);
        assert!(p.set("size", &ParamValue::Number(1.0)).is_err());
    }

    #[test]
    fn a_picture_parameter_takes_any_short_name() {
        let mut p = ParamSet::new(vec![ParamSpec::image("image", "Picture")]);
        assert_eq!(p.text("image"), "", "none yet");
        p.set("image", &ParamValue::Text("  Sunset  ".into())).unwrap();
        assert_eq!(p.text("image"), "Sunset");
        p.set("image", &ParamValue::Text("x".repeat(100))).unwrap();
        assert_eq!(p.text("image").chars().count(), 40);
        assert!(p.set("image", &ParamValue::Number(1.0)).is_err());
        let json = serde_json::to_value(ParamSpec::image("image", "Picture")).unwrap();
        assert_eq!((json["type"].as_str(), json["default"].as_str()), (Some("image"), Some("")));
    }

    #[test]
    fn json_shape_matches_ui_contract() {
        let json = serde_json::to_value(ParamSpec::number("speed", "Speed", 1.0, 10.0, 3.0)).unwrap();
        assert_eq!(json["type"], "number");
        assert_eq!(json["property"], "speed");
        assert_eq!(json["max"], 10.0);
        assert_eq!(json["default"], 3.0);
        let v: ParamValue = serde_json::from_str("true").unwrap();
        assert_eq!(v, ParamValue::Bool(true));
        let v: ParamValue = serde_json::from_str("4.5").unwrap();
        assert_eq!(v, ParamValue::Number(4.5));
        let v: ParamValue = serde_json::from_str("\"#fff\"").unwrap();
        assert_eq!(v, ParamValue::Text("#fff".into()));
    }
}
