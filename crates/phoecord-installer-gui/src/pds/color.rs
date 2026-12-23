//! Colour helpers shared by the CSS generator, the randomizer and the preview.
//!
//! Ported from PDSTheme by PrikolProvider (https://github.com/PrikolProvider/PDSTheme),
//! `pds/utils.py` and `colorsys.hls_to_rgb` at commit ef6e60d. PDSTheme is under the MIT
//! licence; its notice is kept in `NOTICE`.
//!
//! Python's `round()` rounds halves to even, so every rounding here is `round_ties_even`; the
//! output has to match PDSTheme's byte for byte.

/// `#rrggbb` (lowercase) from `#rgb`, `#argb`, `#rrggbb` (the `#` optional for these three) or
/// Qt's `#aarrggbb` (alpha dropped); `None` when the text is none of them.
pub fn parse_hex(value: &str) -> Option<String> {
    let value = super::py::strip(value);
    let hex = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit());
    let body = value.strip_prefix('#');
    let bare = body.unwrap_or(value);
    if bare.len() == 6 && hex(bare) {
        return Some(format!("#{}", bare.to_ascii_lowercase()));
    }
    if let Some(body) = body
        && body.len() == 8
        && hex(body)
    {
        return Some(format!("#{}", body[2..].to_ascii_lowercase()));
    }
    if (bare.len() == 3 || bare.len() == 4) && hex(bare) {
        let digits = if bare.len() == 4 { &bare[1..] } else { bare };
        let mut out = String::from("#");
        for ch in digits.chars() {
            out.push(ch.to_ascii_lowercase());
            out.push(ch.to_ascii_lowercase());
        }
        return Some(out);
    }
    None
}

/// `norm_hex`: [`parse_hex`] or `fallback`.
pub fn norm_hex(value: &str, fallback: &str) -> String {
    parse_hex(value).unwrap_or_else(|| fallback.to_string())
}

/// `(r, g, b)` of a colour; anything invalid reads as black, as in PDSTheme.
pub fn hex_to_rgb(value: &str) -> (u8, u8, u8) {
    let v = norm_hex(value, "#000000");
    let byte = |i: usize| u8::from_str_radix(&v[i..i + 2], 16).unwrap_or(0);
    (byte(1), byte(3), byte(5))
}

fn channel(x: f64) -> u8 {
    // Python: max(0, min(255, round(x))). NaN never reaches here (inputs are finite).
    x.round_ties_even().clamp(0.0, 255.0) as u8
}

pub fn rgb_to_hex(r: f64, g: f64, b: f64) -> String {
    format!("#{:02x}{:02x}{:02x}", channel(r), channel(g), channel(b))
}

/// Blend `a` towards `b` by `amount` (0..1).
pub fn mix(a: &str, b: &str, amount: f64) -> String {
    let amount = amount.clamp(0.0, 1.0);
    let (ar, ag, ab) = hex_to_rgb(a);
    let (br, bg, bb) = hex_to_rgb(b);
    let step = |x: u8, y: u8| f64::from(x) + (f64::from(y) - f64::from(x)) * amount;
    rgb_to_hex(step(ar, br), step(ag, bg), step(ab, bb))
}

/// CSS `rgba()` from a hex colour and a 0..1 alpha.
pub fn rgba(value: &str, alpha: f64) -> String {
    let (r, g, b) = hex_to_rgb(value);
    format!("rgba({r}, {g}, {b}, {:.3})", alpha.clamp(0.0, 1.0))
}

pub fn luminance(value: &str) -> f64 {
    let (r, g, b) = hex_to_rgb(value);
    let (r, g, b) = (
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
    );
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Dark or light text colour that reads well on `value`.
pub fn readable_on(value: &str) -> &'static str {
    if luminance(value) > 0.55 {
        "#081014"
    } else {
        "#ffffff"
    }
}

/// `hsl_hex(h, s, l)`: hue in degrees, saturation and lightness 0..1.
pub fn hsl_hex(h: f64, s: f64, l: f64) -> String {
    let (r, g, b) = hls_to_rgb(
        py_mod(h, 360.0) / 360.0,
        l.clamp(0.0, 1.0),
        s.clamp(0.0, 1.0),
    );
    rgb_to_hex(r * 255.0, g * 255.0, b * 255.0)
}

/// Python's float `%`: the result takes the divisor's sign.
pub fn py_mod(a: f64, b: f64) -> f64 {
    let m = a % b;
    if m != 0.0 && (m < 0.0) != (b < 0.0) {
        m + b
    } else {
        m
    }
}

/// `colorsys.hls_to_rgb`.
fn hls_to_rgb(h: f64, l: f64, s: f64) -> (f64, f64, f64) {
    const ONE_THIRD: f64 = 1.0 / 3.0;
    const ONE_SIXTH: f64 = 1.0 / 6.0;
    const TWO_THIRD: f64 = 2.0 / 3.0;
    if s == 0.0 {
        return (l, l, l);
    }
    let m2 = if l <= 0.5 {
        l * (1.0 + s)
    } else {
        l + s - (l * s)
    };
    let m1 = 2.0 * l - m2;
    let v = |hue: f64| {
        let hue = py_mod(hue, 1.0);
        if hue < ONE_SIXTH {
            m1 + (m2 - m1) * hue * 6.0
        } else if hue < 0.5 {
            m2
        } else if hue < TWO_THIRD {
            m1 + (m2 - m1) * (TWO_THIRD - hue) * 6.0
        } else {
            m1
        }
    };
    (v(h + ONE_THIRD), v(h), v(h - ONE_THIRD))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_forms() {
        assert_eq!(parse_hex("#2DD4BF").as_deref(), Some("#2dd4bf"));
        assert_eq!(parse_hex("2dd4bf").as_deref(), Some("#2dd4bf"));
        assert_eq!(parse_hex("#ff2dd4bf").as_deref(), Some("#2dd4bf"));
        assert_eq!(parse_hex("#abc").as_deref(), Some("#aabbcc"));
        assert_eq!(parse_hex("fabc").as_deref(), Some("#aabbcc"));
        assert_eq!(parse_hex(" #abc ").as_deref(), Some("#aabbcc"));
        assert_eq!(parse_hex("ff2dd4bf"), None);
        assert_eq!(parse_hex("#ggg"), None);
        assert_eq!(parse_hex(""), None);
    }

    #[test]
    fn rounding_is_half_to_even() {
        // 0 + (255 - 0) * 0.5 = 127.5 -> 128 (even); 1 + (2 - 1) * 0.5 = 1.5 -> 2.
        assert_eq!(mix("#000000", "#ff0000", 0.5), "#800000");
        assert_eq!(rgb_to_hex(2.5, 3.5, 0.5), "#020400");
    }

    #[test]
    fn rgba_and_readable_text() {
        assert_eq!(rgba("#2dd4bf", 0.075), "rgba(45, 212, 191, 0.075)");
        assert_eq!(rgba("#2dd4bf", 1.5), "rgba(45, 212, 191, 1.000)");
        assert_eq!(rgba("nope", 0.5), "rgba(0, 0, 0, 0.500)");
        assert!(luminance("#ffffff") > 0.99);
        assert_eq!(readable_on("#e5e7eb"), "#081014");
        assert_eq!(readable_on("#2dd4bf"), "#081014");
        assert_eq!(readable_on("#102028"), "#ffffff");
    }

    #[test]
    fn hsl_matches_colorsys() {
        assert_eq!(hsl_hex(0.0, 1.0, 0.5), "#ff0000");
        assert_eq!(hsl_hex(120.0, 1.0, 0.5), "#00ff00");
        assert_eq!(hsl_hex(-120.0, 1.0, 0.5), "#0000ff");
        assert_eq!(hsl_hex(200.0, 0.0, 0.5), "#808080");
    }
}
