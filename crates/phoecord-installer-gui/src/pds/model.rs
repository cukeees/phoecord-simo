//! The theme project: every setting of PDSTheme's editor, read from and written to its
//! `.pds.json` files. Fields this version does not know are kept and written back.
//!
//! Ported from PDSTheme by PrikolProvider (https://github.com/PrikolProvider/PDSTheme),
//! `pds/backend.py` at commit ef6e60d (`SCHEMA`, `RANGES`, `ENUMS`, `Backend._set`,
//! `saveProject`, `loadProject`, `slugify`, `FONT_FAMILIES`). PDSTheme is under the MIT
//! licence; its notice is kept in `NOTICE`.
//!
//! A value is accepted the way PDSTheme's `_set` accepts it: converted to the field's type
//! (numbers from strings, `"yes"` / `"on"` for booleans), clamped to the field's range, colours
//! normalized to `#rrggbb`, and dropped when it cannot be converted or is not one of a choice
//! field's values. One difference: PDSTheme turns a list or an object given for a text field
//! into its Python spelling; here such a value is dropped.

use super::color::norm_hex;
use super::py;
use serde_json::{Map, Value};
use std::fmt;

/// What a setting holds and which values it accepts.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Text,
    Color,
    Choice(&'static [&'static str]),
    Int(i64, i64),
    Float(f64, f64),
    Bool,
}

/// One setting's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl From<String> for Val {
    fn from(v: String) -> Self {
        Val::Str(v)
    }
}
impl From<i64> for Val {
    fn from(v: i64) -> Self {
        Val::Int(v)
    }
}
impl From<f64> for Val {
    fn from(v: f64) -> Self {
        Val::Float(v)
    }
}
impl From<bool> for Val {
    fn from(v: bool) -> Self {
        Val::Bool(v)
    }
}

trait FromVal: Sized {
    fn from_val(v: Val) -> Option<Self>;
}
impl FromVal for String {
    fn from_val(v: Val) -> Option<Self> {
        match v {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }
}
impl FromVal for i64 {
    fn from_val(v: Val) -> Option<Self> {
        match v {
            Val::Int(i) => Some(i),
            _ => None,
        }
    }
}
impl FromVal for f64 {
    fn from_val(v: Val) -> Option<Self> {
        match v {
            Val::Float(f) => Some(f),
            _ => None,
        }
    }
}
impl FromVal for bool {
    fn from_val(v: Val) -> Option<Self> {
        match v {
            Val::Bool(b) => Some(b),
            _ => None,
        }
    }
}

pub const BG_TYPES: &[&str] = &["solid", "gradient", "image"];
pub const IMAGE_FITS: &[&str] = &["cover", "contain", "stretch"];
pub const BUTTON_STYLES: &[&str] = &["filled", "soft", "outline", "glass"];
pub const AVATAR_SHAPES: &[&str] = &["circle", "squircle", "square"];
pub const MESSAGE_STYLES: &[&str] = &["flat", "bubble"];
pub const SCROLLBAR_STYLES: &[&str] = &["accent", "minimal", "hidden"];
pub const ANIMATION_SPEEDS: &[&str] = &["fast", "normal", "slow"];

macro_rules! schema {
    ($($field:ident: $ty:ty = $key:literal, $kind:expr, $default:expr;)*) => {
        /// Every setting of a PDSTheme project, PDSTheme's defaults in [`Default`].
        #[derive(Clone, Debug, PartialEq)]
        pub struct Settings {
            $(pub $field: $ty,)*
        }

        impl Default for Settings {
            fn default() -> Self {
                Self { $($field: <$ty>::from($default),)* }
            }
        }

        /// The settings' keys in `.pds.json`, in PDSTheme's order, with their kinds.
        pub const SCHEMA: &[(&str, Kind)] = &[$(($key, $kind),)*];

        impl Settings {
            /// The value under a `.pds.json` key; `None` for a key PDSTheme does not have.
            pub fn get(&self, key: &str) -> Option<Val> {
                match key {
                    $($key => Some(Val::from(self.$field.clone())),)*
                    _ => None,
                }
            }

            fn put(&mut self, key: &str, val: Val) {
                match key {
                    $($key => {
                        if let Some(v) = <$ty as FromVal>::from_val(val) {
                            self.$field = v;
                        }
                    })*
                    _ => {}
                }
            }

            fn default_of(key: &str) -> Option<Val> {
                Settings::default().get(key)
            }
        }
    };
}

schema! {
    theme_name: String = "themeName", Kind::Text, "Midnight Tide";
    theme_description: String = "themeDescription", Kind::Text, "A calm, deep-sea theme with a teal glow.";
    theme_author: String = "themeAuthor", Kind::Text, "";
    theme_version: String = "themeVersion", Kind::Text, "1.0.0";
    // typography
    font_family: String = "fontFamily", Kind::Text, "JetBrainsMono Nerd Font";
    code_font: String = "codeFont", Kind::Text, "JetBrainsMono Nerd Font";
    base_size: i64 = "baseSize", Kind::Int(10, 24), 15;
    message_size: i64 = "messageSize", Kind::Int(10, 28), 16;
    font_weight: i64 = "fontWeight", Kind::Int(300, 700), 500;
    letter_spacing: f64 = "letterSpacing", Kind::Float(-1.0, 2.0), 0.0;
    // colours
    accent: String = "accent", Kind::Color, "#2dd4bf";
    bg_primary: String = "bgPrimary", Kind::Color, "#102028";
    bg_secondary: String = "bgSecondary", Kind::Color, "#0b1820";
    bg_tertiary: String = "bgTertiary", Kind::Color, "#071117";
    text_color: String = "textColor", Kind::Color, "#e8f3f5";
    muted_color: String = "mutedColor", Kind::Color, "#8fa9b3";
    surface_opacity: i64 = "surfaceOpacity", Kind::Int(20, 100), 86;
    // background
    bg_type: String = "bgType", Kind::Choice(BG_TYPES), "gradient";
    bg_color: String = "bgColor", Kind::Color, "#071018";
    grad_color1: String = "gradColor1", Kind::Color, "#0c2b2c";
    grad_color2: String = "gradColor2", Kind::Color, "#071018";
    grad_angle: i64 = "gradAngle", Kind::Int(0, 360), 135;
    bg_image: String = "bgImage", Kind::Text, "";
    image_blur: i64 = "imageBlur", Kind::Int(0, 40), 12;
    image_brightness: i64 = "imageBrightness", Kind::Int(20, 150), 80;
    image_fit: String = "imageFit", Kind::Choice(IMAGE_FITS), "cover";
    embed_image: bool = "embedImage", Kind::Bool, true;
    // shape
    radius: i64 = "radius", Kind::Int(0, 28), 14;
    button_style: String = "buttonStyle", Kind::Choice(BUTTON_STYLES), "filled";
    avatar_shape: String = "avatarShape", Kind::Choice(AVATAR_SHAPES), "circle";
    message_style: String = "messageStyle", Kind::Choice(MESSAGE_STYLES), "flat";
    scrollbar_style: String = "scrollbarStyle", Kind::Choice(SCROLLBAR_STYLES), "accent";
    // effects
    glass_blur: i64 = "glassBlur", Kind::Int(0, 32), 14;
    hover_animations: bool = "hoverAnimations", Kind::Bool, true;
    animation_speed: String = "animationSpeed", Kind::Choice(ANIMATION_SPEEDS), "normal";
    accent_glow: bool = "accentGlow", Kind::Bool, true;
    custom_css: String = "customCss", Kind::Text, "";
}

/// The fonts PDSTheme's typography editor offers.
pub const FONT_FAMILIES: &[&str] = &[
    "JetBrainsMono Nerd Font",
    "JetBrainsMonoNL Nerd Font",
    "JetBrainsMono Nerd Font Mono",
    "Iosevka Nerd Font",
    "FiraCode Nerd Font",
    "Hack Nerd Font",
    "CaskaydiaCove Nerd Font",
    "UbuntuSans Nerd Font",
    "Roboto",
    "Inter",
    "Noto Sans",
    "Montserrat",
    "Poppins",
    "Rubik",
    "Ubuntu",
    "DejaVu Sans",
    "gg sans",
];

pub fn kind_of(key: &str) -> Option<Kind> {
    SCHEMA
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, kind)| *kind)
}

/// Python's `min(a, b)` / `max(a, b)`: the first argument unless the second compares past it
/// (so a NaN `b` loses), as PDSTheme's `max(lo, min(hi, value))` clamp relies on.
fn py_clamp(value: f64, lo: f64, hi: f64) -> f64 {
    let v = if value < hi { value } else { hi };
    if v > lo { v } else { lo }
}

/// Python's `float(value)` for a JSON value; `None` where it raises.
fn to_float(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::Number(n) => n.as_f64(),
        Value::String(s) => py::parse_float(s),
        _ => None,
    }
}

/// Python's `str(value)` for a JSON scalar; `None` for a list or an object.
fn to_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(if *b { "True" } else { "False" }.into()),
        Value::Null => Some("None".into()),
        Value::Number(n) => Some(match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => i.to_string(),
            (_, Some(u)) => u.to_string(),
            _ => py::float_repr(n.as_f64().unwrap_or(f64::NAN)),
        }),
        Value::Array(_) | Value::Object(_) => None,
    }
}

/// Python's truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

impl Settings {
    /// PDSTheme's `_set`: convert, clamp and check `value` for `key`, then store it. Returns
    /// whether it was stored; an unknown key or an unusable value leaves the settings as they
    /// were.
    pub fn set(&mut self, key: &str, value: &Value) -> bool {
        let Some(kind) = kind_of(key) else {
            return false;
        };
        let val = match kind {
            Kind::Bool => Val::Bool(match value {
                Value::String(s) => {
                    matches!(
                        py::strip(s).to_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    )
                }
                other => truthy(other),
            }),
            Kind::Int(lo, hi) => {
                let Some(f) = to_float(value) else {
                    return false;
                };
                if !f.is_finite() {
                    // ValueError for NaN; an OverflowError PDSTheme does not catch for inf.
                    return false;
                }
                // int(round(f)), then max(lo, min(hi, ·)); clamping before the cast is the same.
                Val::Int(f.round_ties_even().clamp(lo as f64, hi as f64) as i64)
            }
            Kind::Float(lo, hi) => {
                let Some(f) = to_float(value) else {
                    return false;
                };
                Val::Float(py_clamp(f, lo, hi))
            }
            Kind::Text | Kind::Color | Kind::Choice(_) => {
                let Some(text) = to_text(value) else {
                    return false;
                };
                match kind {
                    Kind::Color => {
                        let fallback = match Settings::default_of(key) {
                            Some(Val::Str(d)) => d,
                            _ => "#000000".into(),
                        };
                        Val::Str(norm_hex(&text, &fallback))
                    }
                    Kind::Choice(options) if !options.contains(&text.as_str()) => return false,
                    _ => Val::Str(text),
                }
            }
        };
        self.put(key, val);
        true
    }

    /// PDSTheme's `_apply`: [`Settings::set`] for every pair, in order.
    pub fn apply<'a>(&mut self, values: impl IntoIterator<Item = (&'a str, Value)>) {
        for (key, value) in values {
            self.set(key, &value);
        }
    }

    /// `{key: value}` for every setting, in PDSTheme's order.
    pub fn to_json_map(&self) -> Map<String, Value> {
        SCHEMA
            .iter()
            .filter_map(|(key, _)| {
                let v = match self.get(key)? {
                    Val::Str(s) => Value::String(s),
                    Val::Int(i) => Value::from(i),
                    Val::Float(f) => Value::from(f),
                    Val::Bool(b) => Value::Bool(b),
                };
                Some(((*key).to_string(), v))
            })
            .collect()
    }
}

/// Why a `.pds.json` could not be opened.
#[derive(Debug)]
pub enum LoadError {
    Json(serde_json::Error),
    /// Valid JSON, but no `settings` object at the top.
    NotAProject,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Json(e) => write!(f, "not valid JSON: {e}"),
            LoadError::NotAProject => f.write_str("no \"settings\" object: not a PDSTheme project"),
        }
    }
}

impl std::error::Error for LoadError {}

/// A `.pds.json` project: the settings plus whatever else the file held.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    pub settings: Settings,
    /// Keys inside `settings` that PDSTheme does not have. A known key with a value that cannot
    /// be used is dropped, as PDSTheme drops it.
    extra_settings: Map<String, Value>,
    /// Top-level keys other than `app`, `format` and `settings`.
    extra_top: Map<String, Value>,
}

impl Project {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            ..Self::default()
        }
    }

    /// Open a `.pds.json` on top of PDSTheme's defaults.
    pub fn from_json(text: &str) -> Result<Self, LoadError> {
        Self::from_json_over(text, Settings::default())
    }

    /// Open a `.pds.json` on top of `base`, as PDSTheme's `loadProject` does over the editor's
    /// current state (a file PDSTheme saved has every key, so the base never shows).
    pub fn from_json_over(text: &str, base: Settings) -> Result<Self, LoadError> {
        let payload: Value = serde_json::from_str(text).map_err(LoadError::Json)?;
        let Value::Object(top) = payload else {
            return Err(LoadError::NotAProject);
        };
        let Some(Value::Object(values)) = top.get("settings") else {
            return Err(LoadError::NotAProject);
        };
        let mut project = Self::new(base);
        for (key, value) in values {
            if kind_of(key).is_some() {
                project.settings.set(key, value);
            } else {
                project.extra_settings.insert(key.clone(), value.clone());
            }
        }
        for (key, value) in &top {
            if !matches!(key.as_str(), "app" | "format" | "settings") {
                project.extra_top.insert(key.clone(), value.clone());
            }
        }
        Ok(project)
    }

    /// The file PDSTheme's `saveProject` writes (`json.dumps(indent=2, ensure_ascii=False)`),
    /// unknown fields after the known ones.
    pub fn to_json(&self) -> String {
        let mut settings = self.settings.to_json_map();
        for (k, v) in &self.extra_settings {
            settings.entry(k.clone()).or_insert_with(|| v.clone());
        }
        let mut top = Map::new();
        top.insert("app".into(), "PDSTheme".into());
        top.insert("format".into(), 1.into());
        top.insert("settings".into(), Value::Object(settings));
        for (k, v) in &self.extra_top {
            top.entry(k.clone()).or_insert_with(|| v.clone());
        }
        let mut out = Vec::new();
        let mut ser = serde_json::Serializer::with_formatter(&mut out, PyFormatter::default());
        serde::Serialize::serialize(&Value::Object(top), &mut ser)
            .expect("a JSON value always serializes");
        String::from_utf8(out).expect("serde_json writes UTF-8")
    }

    #[cfg_attr(not(test), allow(dead_code))] // used by the tests; saving as a PhoeCord theme (3.1.3) is next
    /// The fields of the file this version does not know, for showing or testing.
    pub fn unknown_settings(&self) -> &Map<String, Value> {
        &self.extra_settings
    }

    #[cfg_attr(not(test), allow(dead_code))] // used by the tests; saving as a PhoeCord theme (3.1.3) is next
    pub fn unknown_top(&self) -> &Map<String, Value> {
        &self.extra_top
    }
}

/// serde_json's two-space pretty printer with Python's float spelling (`1e-05`, not `1e-5`).
#[derive(Default)]
struct PyFormatter(serde_json::ser::PrettyFormatter<'static>);

impl serde_json::ser::Formatter for PyFormatter {
    fn write_f64<W: ?Sized + std::io::Write>(&mut self, w: &mut W, v: f64) -> std::io::Result<()> {
        w.write_all(py::float_repr(v).as_bytes())
    }
    fn begin_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.begin_array(w)
    }
    fn end_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_array(w)
    }
    fn begin_array_value<W: ?Sized + std::io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        self.0.begin_array_value(w, first)
    }
    fn end_array_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_array_value(w)
    }
    fn begin_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.begin_object(w)
    }
    fn end_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_object(w)
    }
    fn begin_object_key<W: ?Sized + std::io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        self.0.begin_object_key(w, first)
    }
    fn begin_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.begin_object_value(w)
    }
    fn end_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_object_value(w)
    }
}

/// PDSTheme's `slugify`: Cyrillic transliterated, everything else not `a-z0-9` collapsed to `-`.
pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in text.to_lowercase().chars() {
        let mapped: &str = match ch {
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' => "g",
            'д' => "d",
            'е' | 'ё' => "e",
            'ж' => "zh",
            'з' => "z",
            'и' => "i",
            'й' => "y",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' => "u",
            'ф' => "f",
            'х' => "h",
            'ц' => "ts",
            'ч' => "ch",
            'ш' => "sh",
            'щ' => "sch",
            'ъ' | 'ь' => "",
            'ы' => "y",
            'э' => "e",
            'ю' => "yu",
            'я' => "ya",
            _ => {
                if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
                    if dash && !out.is_empty() {
                        out.push('-');
                    }
                    dash = false;
                    out.push(ch);
                } else {
                    dash = true;
                }
                continue;
            }
        };
        for c in mapped.chars() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        }
    }
    if out.is_empty() {
        "pds-theme".into()
    } else {
        out
    }
}

/// `<slug>.css`, the name PDSTheme suggests when exporting.
pub fn suggested_css_name(s: &Settings) -> String {
    format!("{}.css", slugify(&s.theme_name))
}

/// `<slug>.pds.json`, the name PDSTheme suggests when saving.
pub fn suggested_project_name(s: &Settings) -> String {
    format!("{}.pds.json", slugify(&s.theme_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn set_converts_like_pdstheme() {
        let mut s = Settings::default();
        assert!(s.set("baseSize", &json!("99")));
        assert_eq!(s.base_size, 24);
        assert!(s.set("radius", &json!(12.5)));
        assert_eq!(s.radius, 12, "round half to even");
        assert!(s.set("radius", &json!(true)));
        assert_eq!(s.radius, 1);
        assert!(!s.set("radius", &json!("abc")));
        assert!(!s.set("radius", &json!(null)));
        assert!(!s.set("radius", &json!("inf")));
        assert_eq!(s.radius, 1);
        assert!(s.set("letterSpacing", &json!("nan")));
        assert_eq!(
            s.letter_spacing, 2.0,
            "Python's min/max let NaN through as the top"
        );
        assert!(s.set("letterSpacing", &json!("-inf")));
        assert_eq!(s.letter_spacing, -1.0);
        assert!(s.set("hoverAnimations", &json!(" Yes ")));
        assert!(s.hover_animations);
        assert!(s.set("hoverAnimations", &json!("no")));
        assert!(!s.hover_animations);
        assert!(s.set("hoverAnimations", &json!([1])));
        assert!(s.hover_animations);
        assert!(s.set("accent", &json!("#ABC")));
        assert_eq!(s.accent, "#aabbcc");
        assert!(s.set("accent", &json!("not a colour")));
        assert_eq!(s.accent, "#2dd4bf", "the default, not the previous value");
        assert!(!s.set("bgType", &json!("video")));
        assert_eq!(s.bg_type, "gradient");
        assert!(s.set("themeName", &json!(5)));
        assert_eq!(s.theme_name, "5");
        assert!(s.set("themeName", &json!(1.0)));
        assert_eq!(s.theme_name, "1.0");
        assert!(!s.set("nope", &json!(1)));
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("Midnight Tide"), "midnight-tide");
        assert_eq!(slugify("  Ночной Шёпот!! v2 "), "nochnoy-shepot-v2");
        assert_eq!(slugify("★★★"), "pds-theme");
        assert_eq!(slugify("Объём"), "obem");
        let s = Settings::default();
        assert_eq!(suggested_css_name(&s), "midnight-tide.css");
        assert_eq!(suggested_project_name(&s), "midnight-tide.pds.json");
    }

    #[test]
    fn default_fonts_are_offered() {
        let s = Settings::default();
        assert!(FONT_FAMILIES.contains(&s.font_family.as_str()));
        assert!(FONT_FAMILIES.contains(&"gg sans"));
    }
}
