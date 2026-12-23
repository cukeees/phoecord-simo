//! PDSTheme's eight curated looks and its palette randomizer.
//!
//! Ported from PDSTheme by PrikolProvider (https://github.com/PrikolProvider/PDSTheme),
//! `pds/presets.py` and `Backend.applyPreset` / `Backend.randomize` in `pds/backend.py` at
//! commit ef6e60d. PDSTheme is under the MIT licence; its notice is kept in `NOTICE`.

use super::color::{hsl_hex, py_mod};
use super::model::{BUTTON_STYLES, Settings};
use serde_json::Value;

/// One preset: a key (the name PDSTheme translates) and the settings it changes; every other
/// setting stays as it is.
pub struct Preset {
    pub key: &'static str,
    pub accent: &'static str,
    pub bg_primary: &'static str,
    pub bg_secondary: &'static str,
    pub bg_tertiary: &'static str,
    pub text_color: &'static str,
    pub muted_color: &'static str,
    pub bg_type: &'static str,
    pub bg_color: &'static str,
    pub grad_color1: &'static str,
    pub grad_color2: &'static str,
    pub radius: i64,
    pub button_style: &'static str,
    pub avatar_shape: &'static str,
    pub message_style: &'static str,
}

impl Preset {
    /// The preset's values as `.pds.json` pairs, in PDSTheme's order.
    pub fn values(&self) -> [(&'static str, Value); 14] {
        [
            ("accent", self.accent.into()),
            ("bgPrimary", self.bg_primary.into()),
            ("bgSecondary", self.bg_secondary.into()),
            ("bgTertiary", self.bg_tertiary.into()),
            ("textColor", self.text_color.into()),
            ("mutedColor", self.muted_color.into()),
            ("bgType", self.bg_type.into()),
            ("bgColor", self.bg_color.into()),
            ("gradColor1", self.grad_color1.into()),
            ("gradColor2", self.grad_color2.into()),
            ("radius", self.radius.into()),
            ("buttonStyle", self.button_style.into()),
            ("avatarShape", self.avatar_shape.into()),
            ("messageStyle", self.message_style.into()),
        ]
    }

    /// `applyPreset`.
    pub fn apply(&self, s: &mut Settings) {
        s.apply(self.values());
    }
}

#[rustfmt::skip]
pub const PRESETS: [Preset; 8] = [
    Preset { key: "midnightTide", accent: "#2dd4bf", bg_primary: "#102028", bg_secondary: "#0b1820", bg_tertiary: "#071117", text_color: "#e8f3f5", muted_color: "#8fa9b3", bg_type: "gradient", bg_color: "#071018", grad_color1: "#0c2b2c", grad_color2: "#071018", radius: 14, button_style: "filled", avatar_shape: "circle", message_style: "flat" },
    Preset { key: "ember", accent: "#ff7a45", bg_primary: "#231711", bg_secondary: "#1a100c", bg_tertiary: "#120b08", text_color: "#f7e9e0", muted_color: "#b39c8d", bg_type: "gradient", bg_color: "#140b08", grad_color1: "#3a1b0f", grad_color2: "#140b08", radius: 12, button_style: "soft", avatar_shape: "squircle", message_style: "bubble" },
    Preset { key: "cyberLime", accent: "#a3e635", bg_primary: "#141a12", bg_secondary: "#0e130c", bg_tertiary: "#090d08", text_color: "#eef6e2", muted_color: "#9caf8c", bg_type: "gradient", bg_color: "#0a0f07", grad_color1: "#26340f", grad_color2: "#0a0f07", radius: 10, button_style: "outline", avatar_shape: "square", message_style: "flat" },
    Preset { key: "sakura", accent: "#fb7185", bg_primary: "#23161c", bg_secondary: "#1a1015", bg_tertiary: "#120a0e", text_color: "#f9e9ef", muted_color: "#b69aa5", bg_type: "gradient", bg_color: "#120a0e", grad_color1: "#3a1a28", grad_color2: "#120a0e", radius: 16, button_style: "soft", avatar_shape: "squircle", message_style: "bubble" },
    Preset { key: "glacier", accent: "#38bdf8", bg_primary: "#141e2a", bg_secondary: "#0e1620", bg_tertiary: "#091017", text_color: "#e7f3fb", muted_color: "#8fa6b8", bg_type: "gradient", bg_color: "#081018", grad_color1: "#123349", grad_color2: "#081018", radius: 16, button_style: "glass", avatar_shape: "circle", message_style: "flat" },
    Preset { key: "mono", accent: "#e5e7eb", bg_primary: "#16181a", bg_secondary: "#101214", bg_tertiary: "#0a0c0d", text_color: "#f2f3f4", muted_color: "#9aa0a6", bg_type: "solid", bg_color: "#0a0c0d", grad_color1: "#16181a", grad_color2: "#0a0c0d", radius: 8, button_style: "outline", avatar_shape: "square", message_style: "flat" },
    Preset { key: "forest", accent: "#34d399", bg_primary: "#111f19", bg_secondary: "#0b1712", bg_tertiary: "#07100c", text_color: "#e6f4ec", muted_color: "#92ac9d", bg_type: "gradient", bg_color: "#07100c", grad_color1: "#123328", grad_color2: "#07100c", radius: 18, button_style: "soft", avatar_shape: "circle", message_style: "flat" },
    Preset { key: "amber", accent: "#fbbf24", bg_primary: "#211a0e", bg_secondary: "#17120a", bg_tertiary: "#100c07", text_color: "#f7eedb", muted_color: "#b4a385", bg_type: "gradient", bg_color: "#100c07", grad_color1: "#3a2a0c", grad_color2: "#100c07", radius: 12, button_style: "outline", avatar_shape: "squircle", message_style: "bubble" },
];

#[cfg_attr(not(test), allow(dead_code))] // used by the tests; saving as a PhoeCord theme (3.1.3) is next
/// The preset with this key.
pub fn preset(key: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.key == key)
}

/// PDSTheme's palette randomizer: a fresh accent hue (never in the purple 250–320° band,
/// PDSTheme's rule), surfaces and text derived from it, a gradient background and a random
/// radius, button style, avatar shape and message style. `rng` gives numbers in `[0, 1)`.
pub fn randomize(s: &mut Settings, rng: &mut impl FnMut() -> f64) {
    const HUES: [f64; 12] = [
        8.0, 20.0, 32.0, 45.0, 145.0, 158.0, 172.0, 188.0, 200.0, 212.0, 340.0, 352.0,
    ];
    let mut uniform = |a: f64, b: f64| a + (b - a) * rng();
    let hue = choice(&HUES, uniform(0.0, 1.0));
    let h = py_mod(hue + uniform(-6.0, 6.0), 360.0);
    let accent = hsl_hex(h, uniform(0.62, 0.82), uniform(0.52, 0.62));
    let primary = hsl_hex(h, uniform(0.18, 0.30), 0.10);
    let secondary = hsl_hex(h, uniform(0.16, 0.26), 0.072);
    let tertiary = hsl_hex(h, uniform(0.14, 0.24), 0.05);
    let text = hsl_hex(h, 0.18, 0.94);
    let muted = hsl_hex(h, 0.12, 0.66);
    let grad1 = hsl_hex(h, uniform(0.35, 0.5), 0.16);
    let grad2 = hsl_hex(py_mod(h + 25.0, 360.0), 0.4, 0.05);
    let angle = choice(&[120_i64, 135, 150, 165, 200], uniform(0.0, 1.0));
    let radius = choice(&[8_i64, 10, 12, 14, 16, 18, 20], uniform(0.0, 1.0));
    let button = choice(BUTTON_STYLES, uniform(0.0, 1.0));
    let avatar = choice(&["circle", "squircle"], uniform(0.0, 1.0));
    let message = choice(&["flat", "bubble"], uniform(0.0, 1.0));
    s.apply([
        ("accent", accent.into()),
        ("bgPrimary", primary.into()),
        ("bgSecondary", secondary.into()),
        ("bgTertiary", tertiary.into()),
        ("textColor", text.into()),
        ("mutedColor", muted.into()),
        ("bgColor", grad2.clone().into()),
        ("gradColor1", grad1.into()),
        ("gradColor2", grad2.into()),
        ("gradAngle", angle.into()),
        ("radius", radius.into()),
        ("buttonStyle", button.into()),
        ("avatarShape", avatar.into()),
        ("messageStyle", message.into()),
        ("bgType", "gradient".into()),
    ]);
}

/// `random.choice` with the draw `r` in `[0, 1)` passed in.
fn choice<T: Copy>(items: &[T], r: f64) -> T {
    let i = ((r * items.len() as f64) as usize).min(items.len() - 1);
    items[i]
}

/// A randomizer source seeded from the clock, for the editor's button.
pub fn clock_rng() -> impl FnMut() -> f64 {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let mut rng = fastrand::Rng::with_seed(seed);
    move || rng.f64()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pds::color::hex_to_rgb;

    #[test]
    fn eight_presets_with_unique_keys() {
        let mut keys: Vec<_> = PRESETS.iter().map(|p| p.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 8);
        assert!(preset("sakura").is_some());
        assert!(preset("nope").is_none());
    }

    /// The hue of a `#rrggbb` colour in degrees.
    fn hue(hex: &str) -> f64 {
        let (r, g, b) = hex_to_rgb(hex);
        let (r, g, b) = (f64::from(r), f64::from(g), f64::from(b));
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let d = max - min;
        if d == 0.0 {
            return 0.0;
        }
        let h = if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        h * 60.0
    }

    #[test]
    fn randomizer_keeps_out_of_purple_and_stays_valid() {
        let mut rng = fastrand::Rng::with_seed(7);
        let mut next = move || rng.f64();
        for _ in 0..500 {
            let mut s = Settings {
                bg_type: "solid".into(),
                ..Settings::default()
            };
            randomize(&mut s, &mut next);
            let h = hue(&s.accent);
            assert!(
                !(244.0..=326.0).contains(&h),
                "accent {} has hue {h}",
                s.accent
            );
            assert_eq!(s.bg_type, "gradient");
            assert_eq!(s.bg_color, s.grad_color2);
            assert!([8, 10, 12, 14, 16, 18, 20].contains(&s.radius));
            assert!([120, 135, 150, 165, 200].contains(&s.grad_angle));
            assert!(["circle", "squircle"].contains(&s.avatar_shape.as_str()));
        }
    }

    #[test]
    fn edge_draws_stay_in_range() {
        let mut low = || 0.0;
        let mut s = Settings::default();
        randomize(&mut s, &mut low);
        let mut high = || 1.0 - f64::EPSILON;
        randomize(&mut s, &mut high);
        assert_eq!(s.message_style, "bubble");
        let mut clock = clock_rng();
        randomize(&mut s, &mut clock);
        assert!((0..1000).map(|_| clock()).all(|x| (0.0..1.0).contains(&x)));
    }
}
