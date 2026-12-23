//! CSS colours that [`super::parse`]'s basic forms do not cover: `oklch()`, `color-mix()` and
//! `transparent`, as the Midnight theme (refact0r, MIT) writes them.
//!
//! Everything is computed in `f64` and follows CSS Color 4 / CSS Color 5: `oklch` goes through
//! OKLab and XYZ-D65 with the matrices of the specification and is clipped to the sRGB gamut the
//! way browsers paint it (each channel clamped), and `color-mix(in <space>, A p%, B q%)` mixes in
//! `srgb`, `hsl` or `oklch` with premultiplied alpha, the shorter hue arc and the percentage
//! rules of Color 5 (omitted percentages, normalisation, a sum under 100% lowers the alpha). A
//! component the other colour has no say in (the hue of a grey, of `transparent`) is taken from
//! the other colour, as the specification's "missing component" rule says.

// The matrices below are the specification's, with all its digits.
#![allow(clippy::excessive_precision)]

use super::Hsla;
use super::parse::{parse_color, rgb_to_hsla};

/// A colour in gamma-encoded sRGB, each channel `0.0..=1.0`, alpha `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Rgba {
    /// As the 8-bit `[r, g, b, a]` a browser paints (each channel rounded).
    pub(super) fn to_rgba8(self) -> [u8; 4] {
        let q = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        [q(self.r), q(self.g), q(self.b), q(self.a)]
    }

    pub(super) fn to_hsla(self) -> Hsla {
        rgb_to_hsla(self.r as f32, self.g as f32, self.b as f32, self.a as f32)
    }

    fn from_hsla(c: Hsla) -> Self {
        let [r, g, b] = hsl_to_rgb(f64::from(c.h) * 360.0, f64::from(c.s), f64::from(c.l));
        Rgba {
            r,
            g,
            b,
            a: f64::from(c.a),
        }
    }
}

/// Whether `lower` (trimmed, lower case) is a colour this module reads.
pub(super) fn is_css5_color(lower: &str) -> bool {
    lower == "transparent" || lower.starts_with("oklch(") || lower.starts_with("color-mix(")
}

/// Reads `transparent`, `oklch(…)`, `color-mix(…)` and, inside a mix, the basic forms.
pub(super) fn parse(text: &str) -> Option<Rgba> {
    let t = text.trim();
    let lower = t.to_ascii_lowercase();
    if lower == "transparent" {
        return Some(Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        });
    }
    if let Some(args) = function_args(&lower, "oklch") {
        return parse_oklch(args);
    }
    if let Some(args) = function_args(&lower, "color-mix") {
        return parse_mix(args);
    }
    parse_color(t).ok().map(Rgba::from_hsla)
}

/// `args` of `name(args)` when `text` is exactly that call.
fn function_args<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.strip_prefix(name)?
        .trim_start()
        .strip_prefix('(')?
        .strip_suffix(')')
}

/// A hue in degrees: a number, or one with `deg`, `grad`, `rad` or `turn`.
pub(super) fn hue_degrees(p: &str) -> Option<f64> {
    let p = p.trim();
    let (num, per_unit) = if let Some(n) = p.strip_suffix("deg") {
        (n, 1.0)
    } else if let Some(n) = p.strip_suffix("grad") {
        (n, 0.9)
    } else if let Some(n) = p.strip_suffix("rad") {
        (n, 180.0 / std::f64::consts::PI)
    } else if let Some(n) = p.strip_suffix("turn") {
        (n, 360.0)
    } else {
        (p, 1.0)
    };
    let v = num.parse::<f64>().ok()? * per_unit;
    v.is_finite().then_some(v)
}

/// `none`, a number or a percentage of `full`.
fn component(p: &str, full: f64) -> Option<f64> {
    if p == "none" {
        return Some(0.0);
    }
    let v = match p.strip_suffix('%') {
        Some(pct) => pct.parse::<f64>().ok()? / 100.0 * full,
        None => p.parse::<f64>().ok()?,
    };
    v.is_finite().then_some(v)
}

fn parse_oklch(args: &str) -> Option<Rgba> {
    let parts: Vec<&str> = args
        .split([',', ' ', '/'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    let l = component(parts[0], 1.0)?.clamp(0.0, 1.0);
    let c = component(parts[1], 0.4)?.max(0.0);
    let h = if parts[2] == "none" {
        0.0
    } else {
        hue_degrees(parts[2])?
    };
    let a = match parts.get(3) {
        Some(p) => component(p, 1.0)?.clamp(0.0, 1.0),
        None => 1.0,
    };
    let [r, g, b] = oklch_to_rgb(l, c, h);
    Some(Rgba { r, g, b, a })
}

// --- colour space maths -----------------------------------------------------------------------

fn mul(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

const OKLAB_TO_LMS: [[f64; 3]; 3] = [
    [1.0, 0.396_337_777_376_174_9, 0.215_803_757_309_913_6],
    [1.0, -0.105_561_345_815_658_6, -0.063_854_172_825_813_3],
    [1.0, -0.089_484_177_529_811_9, -1.291_485_548_019_409_2],
];
const LMS_TO_XYZ: [[f64; 3]; 3] = [
    [
        1.226_879_875_845_924_3,
        -0.557_814_994_460_217_1,
        0.281_391_045_665_964_7,
    ],
    [
        -0.040_575_745_214_800_8,
        1.112_286_803_280_317,
        -0.071_711_058_065_516_4,
    ],
    [
        -0.076_372_936_674_660_1,
        -0.421_493_332_402_243_2,
        1.586_924_019_836_781_6,
    ],
];
const XYZ_TO_LINEAR: [[f64; 3]; 3] = [
    [
        3.240_969_941_904_522_6,
        -1.537_383_177_570_093_9,
        -0.498_610_760_293_003_4,
    ],
    [
        -0.969_243_636_280_879_6,
        1.875_967_501_507_720_8,
        0.041_555_057_407_175_6,
    ],
    [
        0.055_630_079_696_993_6,
        -0.203_976_958_888_976_5,
        1.056_971_514_242_878_6,
    ],
];
const LINEAR_TO_XYZ: [[f64; 3]; 3] = [
    [
        0.412_390_799_265_959_34,
        0.357_584_339_383_878,
        0.180_480_788_401_834_3,
    ],
    [
        0.212_639_005_871_510_27,
        0.715_168_678_767_756,
        0.072_192_315_360_733_71,
    ],
    [
        0.019_330_818_715_591_82,
        0.119_194_779_794_625_98,
        0.950_532_152_249_660_7,
    ],
];
const XYZ_TO_LMS: [[f64; 3]; 3] = [
    [
        0.819_022_437_996_703,
        0.361_906_260_052_890_4,
        -0.128_873_781_520_987_9,
    ],
    [
        0.032_983_653_932_388_5,
        0.929_286_861_548_532_7,
        0.036_144_666_350_642_4,
    ],
    [
        0.048_177_189_359_626_4,
        0.264_239_531_752_730_8,
        0.633_547_828_469_430_9,
    ],
];
const LMS_TO_OKLAB: [[f64; 3]; 3] = [
    [
        0.210_454_268_309_314,
        0.793_617_774_702_305_4,
        -0.004_072_043_011_619_3,
    ],
    [
        1.977_998_532_431_168_4,
        -2.428_592_242_048_580,
        0.450_593_709_617_411,
    ],
    [
        0.025_904_042_465_529_6,
        0.782_771_712_457_529_6,
        -0.808_675_754_923_077_4,
    ],
];

fn encode(v: f64) -> f64 {
    let a = v.abs();
    let e = if a > 0.003_130_8 {
        1.055 * a.powf(1.0 / 2.4) - 0.055
    } else {
        12.92 * a
    };
    e.copysign(v)
}

fn decode(v: f64) -> f64 {
    let a = v.abs();
    let l = if a <= 0.040_45 {
        a / 12.92
    } else {
        ((a + 0.055) / 1.055).powf(2.4)
    };
    l.copysign(v)
}

/// OKLCH (`l` `0..=1`, hue in degrees) to gamma-encoded sRGB, each channel clipped to `0..=1`.
fn oklch_to_rgb(l: f64, c: f64, h: f64) -> [f64; 3] {
    let hr = h.to_radians();
    let lms = mul(&OKLAB_TO_LMS, [l, c * hr.cos(), c * hr.sin()]);
    let xyz = mul(&LMS_TO_XYZ, lms.map(|v| v * v * v));
    mul(&XYZ_TO_LINEAR, xyz).map(|v| encode(v).clamp(0.0, 1.0))
}

/// Gamma-encoded sRGB to OKLCH: `[l, c, h]` with the hue in degrees.
fn rgb_to_oklch(rgb: [f64; 3]) -> [f64; 3] {
    let xyz = mul(&LINEAR_TO_XYZ, rgb.map(decode));
    let lms = mul(&XYZ_TO_LMS, xyz).map(f64::cbrt);
    let [l, a, b] = mul(&LMS_TO_OKLAB, lms);
    [l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0)]
}

/// HSL (hue in degrees, `s` and `l` in `0..=1`) to sRGB.
fn hsl_to_rgb(h: f64, s: f64, l: f64) -> [f64; 3] {
    let h = h.rem_euclid(360.0);
    let f = |n: f64| {
        let k = (n + h / 30.0) % 12.0;
        l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    [f(0.0), f(8.0), f(4.0)]
}

/// sRGB to HSL: `[h in degrees, s, l]`.
fn rgb_to_hsl(rgb: [f64; 3]) -> [f64; 3] {
    let [r, g, b] = rgb;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return [0.0, 0.0, l];
    }
    let s = if l == 0.0 || l == 1.0 {
        0.0
    } else {
        (max - l) / l.min(1.0 - l)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } * 60.0;
    [h, s, l]
}

// --- color-mix --------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Space {
    Srgb,
    Hsl,
    Oklch,
}

impl Space {
    /// Index of the hue among the three components, if the space has one.
    fn hue(self) -> Option<usize> {
        match self {
            Space::Srgb => None,
            Space::Hsl => Some(0),
            Space::Oklch => Some(2),
        }
    }

    /// The colour's components in this space, `None` for a powerless hue.
    fn components(self, c: Rgba) -> [Option<f64>; 3] {
        let rgb = [c.r, c.g, c.b];
        match self {
            Space::Srgb => rgb.map(Some),
            Space::Hsl => {
                let [h, s, l] = rgb_to_hsl(rgb);
                [(s > 1e-9).then_some(h), Some(s), Some(l)]
            }
            Space::Oklch => {
                let [l, ch, h] = rgb_to_oklch(rgb);
                [Some(l), Some(ch), (ch > 1e-6).then_some(h)]
            }
        }
    }

    fn to_rgb(self, v: [f64; 3]) -> [f64; 3] {
        match self {
            Space::Srgb => v,
            Space::Hsl => hsl_to_rgb(v[0], v[1].clamp(0.0, 1.0), v[2]),
            Space::Oklch => oklch_to_rgb(v[0], v[1].max(0.0), v[2]),
        }
    }
}

/// Splits on commas that are not inside brackets.
fn split_top(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0);
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[start..].trim());
    out
}

/// One mix operand: a colour with an optional percentage in front of it or behind it.
fn operand(text: &str) -> Option<(Rgba, Option<f64>)> {
    let text = text.trim();
    let pct = |s: &str| -> Option<f64> {
        let v = s.trim().strip_suffix('%')?.trim().parse::<f64>().ok()?;
        (0.0..=100.0).contains(&v).then_some(v)
    };
    if let Some(i) = text.rfind(char::is_whitespace) {
        let (head, tail) = (text[..i].trim(), text[i..].trim());
        if let Some(p) = pct(tail) {
            return Some((parse(head)?, Some(p)));
        }
    }
    if let Some(i) = text.find(char::is_whitespace) {
        let (head, tail) = (text[..i].trim(), text[i..].trim());
        if let Some(p) = pct(head) {
            return Some((parse(tail)?, Some(p)));
        }
    }
    Some((parse(text)?, None))
}

fn parse_mix(args: &str) -> Option<Rgba> {
    let parts = split_top(args);
    if parts.len() != 3 {
        return None;
    }
    let mut words = parts[0].split_whitespace();
    if words.next()? != "in" {
        return None;
    }
    let space = match words.next()? {
        "srgb" => Space::Srgb,
        "hsl" => Space::Hsl,
        "oklch" => Space::Oklch,
        _ => return None,
    };
    // Hue interpolation: only the default (shorter) is read.
    match (words.next(), words.next(), words.next()) {
        (None, ..) | (Some("shorter"), Some("hue"), None) => {}
        _ => return None,
    }
    let (c1, p1) = operand(parts[1])?;
    let (c2, p2) = operand(parts[2])?;
    let (p1, p2) = match (p1, p2) {
        (None, None) => (50.0, 50.0),
        (Some(a), None) => (a, 100.0 - a),
        (None, Some(b)) => (100.0 - b, b),
        (Some(a), Some(b)) => (a, b),
    };
    let sum = p1 + p2;
    if sum <= 0.0 {
        return None;
    }
    let (w1, w2) = (p1 / sum, p2 / sum);
    let alpha_mult = if sum < 100.0 { sum / 100.0 } else { 1.0 };

    let (v1, v2) = (space.components(c1), space.components(c2));
    let hue = space.hue();
    let mut out = [0.0f64; 3];
    for i in 0..3 {
        if Some(i) == hue {
            out[i] = match (v1[i], v2[i]) {
                (None, None) => 0.0,
                (Some(h), None) | (None, Some(h)) => h,
                (Some(h1), Some(h2)) => {
                    let d = h2 - h1;
                    let h2 = if d > 180.0 {
                        h2 - 360.0
                    } else if d < -180.0 {
                        h2 + 360.0
                    } else {
                        h2
                    };
                    (h1 * w1 + h2 * w2).rem_euclid(360.0)
                }
            };
        } else {
            // Premultiplied: a transparent colour has no say in the other components.
            out[i] = v1[i].unwrap_or(0.0) * c1.a * w1 + v2[i].unwrap_or(0.0) * c2.a * w2;
        }
    }
    let a = c1.a * w1 + c2.a * w2;
    if a > 0.0 {
        for (i, v) in out.iter_mut().enumerate() {
            if Some(i) != hue {
                *v /= a;
            }
        }
    }
    let [r, g, b] = space.to_rgb(out);
    Some(Rgba {
        r: r.clamp(0.0, 1.0),
        g: g.clamp(0.0, 1.0),
        b: b.clamp(0.0, 1.0),
        a: a * alpha_mult,
    })
}

/// `#rrggbb`, or `#rrggbbaa` when not opaque: how a computed colour is written into a theme.
pub(super) fn to_hex(c: Rgba) -> String {
    let [r, g, b, a] = c.to_rgba8();
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba8(text: &str) -> [u8; 4] {
        parse(text)
            .unwrap_or_else(|| panic!("{text} did not parse"))
            .to_rgba8()
    }

    fn near(a: [u8; 4], b: [u8; 4]) {
        for i in 0..4 {
            assert!(a[i].abs_diff(b[i]) <= 1, "{a:?} vs {b:?}");
        }
    }

    #[test]
    fn oklch_matches_known_colours() {
        // Chrome's canvas, 2026-12-16: oklch(70% 0.1 215) painted as rgb(70, 174, 197).
        assert_eq!(rgba8("oklch(70% 0.1 215)"), [70, 174, 197, 255]);
        // sRGB red is oklch(62.8% 0.2577 29.23); white and black.
        near(rgba8("oklch(62.8% 0.2577 29.23)"), [255, 0, 0, 255]);
        assert_eq!(rgba8("oklch(100% 0 0)"), [255, 255, 255, 255]);
        assert_eq!(rgba8("oklch(0% 0 0)"), [0, 0, 0, 255]);
        // Tailwind v4's documented hex for its oklch palette.
        near(rgba8("oklch(63.7% 0.237 25.331)"), [0xfb, 0x2c, 0x36, 255]);
        near(rgba8("oklch(62.3% 0.214 259.815)"), [0x2b, 0x7f, 0xff, 255]);
        near(rgba8("oklch(69.6% 0.17 162.48)"), [0x00, 0xbc, 0x7d, 255]);
    }

    #[test]
    fn oklch_forms_and_alpha() {
        assert_eq!(rgba8("OKLCH(0.7 0.1 215)"), rgba8("oklch(70% 0.1 215)"));
        assert_eq!(rgba8("oklch(70% 0.1 215deg)"), rgba8("oklch(70% 0.1 215)"));
        assert_eq!(rgba8("oklch(70% 0.1 0.5turn)"), rgba8("oklch(70% 0.1 180)"));
        assert_eq!(rgba8("oklch(70% 0.1 215 / 50%)")[3], 128);
        assert_eq!(rgba8("oklch(70% 0.1 215 / 0.25)")[3], 64);
        // Out of the sRGB gamut: clipped per channel, like a browser.
        let hot = rgba8("oklch(70% 0.4 30)");
        assert_eq!(hot[0], 255);
        assert!(parse("oklch(70% 0.1)").is_none());
        assert!(parse("oklch(a b c)").is_none());
    }

    #[test]
    fn rgb_oklch_round_trip() {
        for rgb in [[0.2, 0.4, 0.8], [0.9, 0.1, 0.3], [0.5, 0.5, 0.5]] {
            let [l, c, h] = rgb_to_oklch(rgb);
            let back = oklch_to_rgb(l, c, h);
            for i in 0..3 {
                assert!((back[i] - rgb[i]).abs() < 1e-6, "{rgb:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn mixing_with_transparent_keeps_the_colour_and_scales_the_alpha() {
        // Chrome serialises color-mix(in hsl, oklch(70% 0.1 215), transparent 90%) as
        // color(srgb 0.274154 0.682667 0.773214 / 0.1). Chrome's own oklch conversion differs
        // from the specification's matrices by up to 2e-4, so compare what is painted.
        let c = parse("color-mix(in hsl, oklch(70% 0.1 215), transparent 90%)").unwrap();
        assert!((c.r - 0.274_154).abs() < 3e-4, "{c:?}");
        assert!((c.g - 0.682_667).abs() < 3e-4, "{c:?}");
        assert!((c.b - 0.773_214).abs() < 3e-4, "{c:?}");
        assert_eq!(c.to_rgba8(), [70, 174, 197, 26]);
        assert!((c.a - 0.1).abs() < 1e-12);
        // Chrome: color(srgb 0.52 0.573333 0.68 / 0.05), exact for a plain hsl colour.
        let c = parse("color-mix(in hsl, hsl(220, 20%, 60%), transparent 95%)").unwrap();
        assert!(
            (c.r - 0.52).abs() < 1e-5 && (c.g - 0.573_333).abs() < 1e-5,
            "{c:?}"
        );
        assert!(
            (c.b - 0.68).abs() < 1e-5 && (c.a - 0.05).abs() < 1e-12,
            "{c:?}"
        );
        // The same in the other spaces.
        for space in ["srgb", "oklch"] {
            let m = parse(&format!(
                "color-mix(in {space}, hsl(220, 20%, 60%), transparent 95%)"
            ))
            .unwrap();
            assert!(
                (m.r - 0.52).abs() < 1e-4 && (m.a - 0.05).abs() < 1e-9,
                "{m:?}"
            );
        }
    }

    #[test]
    fn mixing_two_colours() {
        // Half and half in sRGB: the channel mean.
        let c = parse("color-mix(in srgb, #ff0000, #0000ff)").unwrap();
        assert!((c.r - 0.5).abs() < 1e-6 && (c.b - 0.5).abs() < 1e-6 && c.g.abs() < 1e-6);
        // 25% of the first: the second gets the rest.
        let c = parse("color-mix(in srgb, #000000 25%, #ffffff)").unwrap();
        assert!((c.r - 0.75).abs() < 1e-6);
        let c = parse("color-mix(in srgb, #000000, #ffffff 25%)").unwrap();
        assert!((c.r - 0.25).abs() < 1e-6);
        // A sum over 100% is normalised; under 100% it lowers the alpha.
        let c = parse("color-mix(in srgb, #000000 60%, #ffffff 60%)").unwrap();
        assert!((c.r - 0.5).abs() < 1e-6 && c.a == 1.0);
        let c = parse("color-mix(in srgb, #000000 20%, #ffffff 20%)").unwrap();
        assert!((c.r - 0.5).abs() < 1e-6 && (c.a - 0.4).abs() < 1e-9);
        // Hue takes the shorter arc: red (0) and blue-red (300) meet at 330, not 150.
        let c = parse("color-mix(in hsl, hsl(0, 100%, 50%), hsl(300, 100%, 50%))").unwrap();
        let [h, ..] = rgb_to_hsl([c.r, c.g, c.b]);
        assert!((h - 330.0).abs() < 1e-3, "{h}");
        for bad in [
            "color-mix(in lab, red, blue)",
            "color-mix(hsl, #fff, #000)",
            "color-mix(in hsl, #fff)",
            "color-mix(in hsl, #fff 0%, #000 0%)",
            "color-mix(in hsl, nope, #000)",
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn hex_output() {
        assert_eq!(to_hex(parse("oklch(70% 0.1 215)").unwrap()), "#46aec5");
        assert_eq!(
            to_hex(parse("color-mix(in hsl, #ffffff, transparent 90%)").unwrap()),
            "#ffffff1a"
        );
        assert_eq!(to_hex(parse("transparent").unwrap()), "#00000000");
    }

    #[test]
    fn hue_units() {
        assert_eq!(hue_degrees("90"), Some(90.0));
        assert_eq!(hue_degrees("0.25turn"), Some(90.0));
        assert_eq!(hue_degrees("100grad"), Some(90.0));
        assert!((hue_degrees("1.5707963267948966rad").unwrap() - 90.0).abs() < 1e-9);
        assert_eq!(hue_degrees("x"), None);
    }
}
