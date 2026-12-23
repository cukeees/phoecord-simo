//! Colours outside the palette (task 3.1.4): `theme.toml`'s `[remap]` table, hex → hex.
//!
//! ```toml
//! [remap]
//! "#1a1a1e" = "#101014"        # this RGB at any alpha; the alpha is kept
//! "#5865f266" = "#ff007766"    # this exact colour, alpha included
//! "#2b2c31" = "#20202880"      # this RGB at any alpha, drawn at alpha 0x80
//! ```
//!
//! Phoenix builds every colour it draws from a packed `0xRRGGBBAA` through one function (the
//! `rgba(u32) -> Hsla` builder, [`crate::locators::colour`]): literal colours written in the
//! client's code and palette colours alike. [`crate::hooks::colour_remap`] looks each value up in
//! a [`Remap`] before the builder runs, so a remap of a value the palette also holds changes both.
//!
//! A key with 8 digits matches that exact colour; a key with 6 (or 3) digits matches the RGB at
//! any alpha. An exact key wins over an RGB key. A value with 8 (or 4) digits sets the alpha too;
//! a value with 6 (or 3) keeps the alpha of the colour it replaces.

use super::Problem;

/// Most entries a `[remap]` table may hold; the rest are skipped and reported. A lookup runs for
/// every colour the client builds, so the table stays small.
pub const MAX_ENTRIES: usize = 256;

/// `[remap]`, resolved for lookups.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Remap {
    /// `(0xRRGGBBAA, rule)`, sorted by the key.
    exact: Vec<(u32, Rule)>,
    /// `(0x00RRGGBB, rule)`, sorted by the key.
    rgb: Vec<(u32, Rule)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rule {
    /// `0xRRGGBBAA`.
    to: u32,
    /// The colour's own alpha stays (the value had no alpha digits).
    keep_alpha: bool,
}

impl Rule {
    fn apply(self, rgba: u32) -> u32 {
        if self.keep_alpha {
            (self.to & 0xFFFF_FF00) | (rgba & 0xFF)
        } else {
            self.to
        }
    }
}

/// A hex colour: `0xRRGGBBAA` and whether the text gave the alpha.
fn parse_hex(text: &str) -> Option<(u32, bool)> {
    let hex = text.trim().strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let digit = |i: usize| u32::from_str_radix(&hex[i..i + 1], 16).ok();
    let pair = |i: usize| u32::from_str_radix(&hex[i..i + 2], 16).ok();
    let (r, g, b, a) = match hex.len() {
        3 | 4 => {
            let short = |i| digit(i).map(|d| d * 0x11);
            let a = if hex.len() == 4 { short(3)? } else { 0xFF };
            (short(0)?, short(1)?, short(2)?, a)
        }
        6 | 8 => {
            let a = if hex.len() == 8 { pair(6)? } else { 0xFF };
            (pair(0)?, pair(2)?, pair(4)?, a)
        }
        _ => return None,
    };
    Some((
        (r << 24) | (g << 16) | (b << 8) | a,
        matches!(hex.len(), 4 | 8),
    ))
}

impl Remap {
    /// Reads a `[remap]` table; every bad entry is skipped and reported as `remap.<key>`.
    pub fn from_table(table: &toml::Table, problems: &mut Vec<Problem>) -> Remap {
        let mut exact = Vec::new();
        let mut rgb = Vec::new();
        for (key, value) in table {
            let mut problem = |reason: &str| {
                problems.push(Problem {
                    key: format!("remap.{key}"),
                    reason: reason.into(),
                })
            };
            let Some((from, exact_key)) = parse_hex(key) else {
                problem("a key is a hex colour, e.g. \"#1a1a1e\" or \"#1a1a1eff\"");
                continue;
            };
            let to = match value {
                toml::Value::String(s) => parse_hex(s),
                _ => None,
            };
            let Some((to, has_alpha)) = to else {
                problem("a value is a hex colour, e.g. \"#101014\" or \"#10101480\"");
                continue;
            };
            if exact.len() + rgb.len() >= MAX_ENTRIES {
                problem("more than 256 entries; the rest are skipped");
                continue;
            }
            let rule = Rule {
                to,
                keep_alpha: !has_alpha,
            };
            if exact_key {
                exact.push((from, rule));
            } else {
                rgb.push((from >> 8, rule));
            }
        }
        // Two spellings of one key ("#fff", "#ffffff"): one entry is kept.
        for list in [&mut exact, &mut rgb] {
            list.reverse();
            list.sort_by_key(|(k, _)| *k);
            list.dedup_by_key(|(k, _)| *k);
        }
        Remap { exact, rgb }
    }

    pub fn is_empty(&self) -> bool {
        self.exact.is_empty() && self.rgb.is_empty()
    }

    pub fn len(&self) -> usize {
        self.exact.len() + self.rgb.len()
    }

    /// The colour to draw for `rgba` (`0xRRGGBBAA`): its remap, or `rgba` itself.
    #[inline]
    pub fn apply(&self, rgba: u32) -> u32 {
        if let Ok(i) = self.exact.binary_search_by_key(&rgba, |(k, _)| *k) {
            return self.exact[i].1.apply(rgba);
        }
        match self.rgb.binary_search_by_key(&(rgba >> 8), |(k, _)| *k) {
            Ok(i) => self.rgb[i].1.apply(rgba),
            Err(_) => rgba,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remap(text: &str) -> (Remap, Vec<Problem>) {
        let table: toml::Table = text.parse().unwrap();
        let mut problems = Vec::new();
        (Remap::from_table(&table, &mut problems), problems)
    }

    #[test]
    fn hex_forms() {
        assert_eq!(parse_hex("#1a1a1e"), Some((0x1a1a1eff, false)));
        assert_eq!(parse_hex("#5865F266"), Some((0x5865f266, true)));
        assert_eq!(parse_hex("#fff"), Some((0xffffffff, false)));
        assert_eq!(parse_hex("#fff8"), Some((0xffffff88, true)));
        for bad in ["1a1a1e", "#12345", "#zzzzzz", "#", "#1a1a1e1", "#ü12345"] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
    }

    #[test]
    fn exact_keys_win_over_rgb_keys_and_alpha_is_kept_or_set() {
        let (r, problems) = remap(
            r##"
            "#1a1a1e" = "#101014"
            "#5865f266" = "#ff007766"
            "#5865f2" = "#000000"
            "#2b2c31" = "#20202880"
            "##,
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(r.len(), 4);
        // RGB key, value without alpha: the alpha stays.
        assert_eq!(r.apply(0x1a1a1eff), 0x101014ff);
        assert_eq!(r.apply(0x1a1a1e40), 0x10101440);
        // Exact key wins; other alphas fall to the RGB key.
        assert_eq!(r.apply(0x5865f266), 0xff007766);
        assert_eq!(r.apply(0x5865f2ff), 0x000000ff);
        // Value with alpha sets it.
        assert_eq!(r.apply(0x2b2c31ff), 0x20202880);
        // Anything else is untouched.
        assert_eq!(r.apply(0x99aab5ff), 0x99aab5ff);
        assert_eq!(Remap::default().apply(0x12345678), 0x12345678);
    }

    #[test]
    fn bad_entries_are_reported_and_skipped() {
        let (r, problems) = remap(
            r##"
            "#1a1a1e" = "#101014"
            "red" = "#000000"
            "#000000" = 5
            "#111111" = "blue"
            "##,
        );
        assert_eq!(r.len(), 1);
        let keys: Vec<_> = problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["remap.#000000", "remap.#111111", "remap.red"]);
    }

    #[test]
    fn two_spellings_of_one_key_keep_one_entry() {
        let (r, _) = remap(
            r##"
            "#fff" = "#000000"
            "#ffffff" = "#111111"
            "##,
        );
        assert_eq!(r.len(), 1);
        assert!(matches!(r.apply(0xffffffff), 0x000000ff | 0x111111ff));
    }

    #[test]
    fn the_table_is_capped() {
        let mut text = String::new();
        for i in 0..(MAX_ENTRIES + 3) {
            text.push_str(&format!("\"#{i:06x}\" = \"#000000\"\n"));
        }
        let (r, problems) = remap(&text);
        assert_eq!(r.len(), MAX_ENTRIES);
        assert_eq!(problems.len(), 3);
    }
}
