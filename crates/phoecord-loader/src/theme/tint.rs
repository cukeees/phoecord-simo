//! ClientTheme's colour math (task 2.4.15): the client's grey shades recoloured from one colour.
//!
//! Ported from Vencord `src/plugins/clientTheme/utils/styleUtils.ts` and `colorUtils.ts`
//! (GPL-3.0-or-later, Copyright (c) 2023-2025 Vendicated and contributors; author Nuckyz).
//! Vencord reads the lightness of every `--neutral-N-hsl` variable in Discord's stylesheets and
//! rewrites each one as `hsl(H, S, L + (its lightness − the base's lightness))`, where H, S, L
//! are the picked colour and the base is the shade the old chat background used (`--neutral-69`
//! in the dark theme, `--neutral-2` in the light one). Every grey keeps its distance in lightness
//! from the base; only hue and saturation change, and the lightness of the whole set moves with
//! the picked colour's.
//!
//! Phoenix has no stylesheets: its colours are the 749 palette tokens of the live colour table.
//! Here the neutral shades are the tokens whose own colour is a grey ([`is_neutral`]: red, green
//! and blue within [`MAX_CHROMA`] of each other), and the base is the client's own
//! [`BASE_TOKEN`], so the dark and the light themes each keep their own base, as in Vencord.
//! Alpha is kept, so the translucent `*-mod-*` greys stay translucent.

use super::Hsla;
use super::parse::rgb_to_hsla;

/// The token whose colour is the base every grey keeps its distance from: the chat background,
/// the shade Vencord's default colour (`313338`) was taken from.
pub const BASE_TOKEN: &str = "chat-background";

/// Vencord's default `color`: the old dark chat background.
pub const DEFAULT_COLOR: &str = "313338";

/// The widest spread between the red, green and blue of a colour that still counts as a grey
/// (Discord's neutral shades spread by at most 16, its accents by over 100).
pub const MAX_CHROMA: u8 = 24;

/// The picked colour, opaque `[r, g, b]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tint(pub [u8; 3]);

impl Tint {
    /// ClientTheme's `color` setting: six hex digits, with or without a leading `#` (Vencord keeps
    /// it without). Anything else is `None`.
    pub fn parse(text: &str) -> Option<Tint> {
        let hex = text.trim();
        let hex = hex.strip_prefix('#').unwrap_or(hex);
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        Some(Tint([byte(0)?, byte(2)?, byte(4)?]))
    }

    fn hsla(self) -> Hsla {
        let [r, g, b] = self.0;
        hsla_of(u32::from_be_bytes([r, g, b, 0xff]))
    }
}

/// `0xRRGGBBAA` → HSLA.
fn hsla_of(rgba: u32) -> Hsla {
    let [r, g, b, a] = rgba.to_be_bytes();
    let f = |v: u8| f32::from(v) / 255.0;
    rgb_to_hsla(f(r), f(g), f(b), f(a))
}

/// Whether `rgba` (`0xRRGGBBAA`) is a grey: one of the shades ClientTheme recolours.
pub fn is_neutral(rgba: u32) -> bool {
    let [r, g, b, _] = rgba.to_be_bytes();
    r.max(g).max(b) - r.min(g).min(b) <= MAX_CHROMA
}

/// The theme's colours that stand for its background, the first one it sets first: the ones its
/// other surfaces are derived from.
pub const SURFACE_SOURCES: [&str; 5] = [
    "background-base-low",
    "chat-background",
    "chat-background-default",
    "background-base-lower",
    "background-base-lowest",
];

/// Whether the token `name` colours a surface something is drawn on (a panel, a menu, a popout,
/// an input), not a text, an icon or a border.
pub fn is_surface(name: &str) -> bool {
    name.split('-')
        .any(|part| matches!(part, "background" | "bg" | "surface"))
}

/// The lightness of `rgba`, `0.0..=1.0`.
pub fn lightness(rgba: u32) -> f32 {
    hsla_of(rgba).l
}

/// `rgba` recoloured from `tint` against a base of lightness `base_l` (Vencord's
/// `generateNewColorVars`); a colour that is not a grey comes back unchanged.
pub fn tinted(rgba: u32, tint: Tint, base_l: f32) -> u32 {
    if !is_neutral(rgba) {
        return rgba;
    }
    let own = hsla_of(rgba);
    let t = tint.hsla();
    Hsla {
        h: t.h,
        s: t.s,
        // CSS clamps a lightness past 0% or 100% the same way.
        l: (t.l + (own.l - base_l)).clamp(0.0, 1.0),
        a: own.a,
    }
    .to_packed_rgba()
}

/// Recolours a whole table: `colours` are the client's own values (`0xRRGGBBAA`), `base` its
/// value of [`BASE_TOKEN`]. `None` when the base is not a grey itself (a theme of the client's
/// that ClientTheme cannot read a base from): nothing is changed then.
pub fn tint_all(colours: &mut [u32], tint: Tint, base: u32) -> Option<usize> {
    if !is_neutral(base) {
        return None;
    }
    let base_l = lightness(base);
    let mut changed = 0;
    for c in colours.iter_mut() {
        let next = tinted(*c, tint, base_l);
        if next != *c {
            *c = next;
            changed += 1;
        }
    }
    Some(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DARK_CHAT: u32 = 0x313338ff;
    const DARK_LOWEST: u32 = 0x1e1f22ff;
    const TEXT_NORMAL: u32 = 0xdbdee1ff;
    const BRAND: u32 = 0x5865f2ff;

    fn rgb(rgba: u32) -> [u8; 4] {
        rgba.to_be_bytes()
    }

    #[test]
    fn the_setting_parses_as_vencord_keeps_it() {
        assert_eq!(Tint::parse("313338"), Some(Tint([0x31, 0x33, 0x38])));
        assert_eq!(Tint::parse("#FF8000"), Some(Tint([0xff, 0x80, 0x00])));
        assert_eq!(Tint::parse(" 00ff00 "), Some(Tint([0, 0xff, 0])));
        for bad in ["", "fff", "12345", "1234567", "gg0000", "#", "#12345z"] {
            assert_eq!(Tint::parse(bad), None, "{bad}");
        }
        assert!(Tint::parse(DEFAULT_COLOR).is_some());
        assert_eq!(DEFAULT_COLOR, phoecord_plugins::client_theme::DEFAULT_COLOR);
    }

    #[test]
    fn greys_are_neutral_and_accents_are_not() {
        for grey in [
            DARK_CHAT,
            DARK_LOWEST,
            TEXT_NORMAL,
            0xffffffff,
            0x00000000,
            0x949ba4ff,
        ] {
            assert!(is_neutral(grey), "{grey:08x}");
        }
        for accent in [BRAND, 0x23a55aff, 0xf23f43ff, 0x00a8fcff] {
            assert!(!is_neutral(accent), "{accent:08x}");
        }
    }

    #[test]
    fn the_default_colour_leaves_the_dark_greys_almost_as_they_are() {
        let tint = Tint::parse(DEFAULT_COLOR).unwrap();
        let base_l = lightness(DARK_CHAT);
        for grey in [DARK_CHAT, DARK_LOWEST, 0x2b2d31ff, TEXT_NORMAL, 0xffffffff] {
            let got = rgb(tinted(grey, tint, base_l));
            let want = rgb(grey);
            for (g, w) in got.iter().zip(want.iter()) {
                assert!(g.abs_diff(*w) <= 3, "{grey:08x}: {got:?} vs {want:?}");
            }
        }
        // The base itself comes back as the picked colour.
        assert_eq!(
            rgb(tinted(DARK_CHAT, tint, base_l)),
            [0x31, 0x33, 0x38, 0xff]
        );
    }

    #[test]
    fn a_colour_moves_every_grey_by_its_own_offset_and_keeps_alpha() {
        let tint = Tint::parse("1a2b4c").unwrap(); // a dark blue
        let base_l = lightness(DARK_CHAT);
        let chat = tinted(DARK_CHAT, tint, base_l);
        assert_eq!(rgb(chat), [0x1a, 0x2b, 0x4c, 0xff]);
        let lowest = tinted(DARK_LOWEST, tint, base_l);
        let (c, l) = (hsla_of(chat), hsla_of(lowest));
        // Same hue, darker by the client's own distance between the two shades.
        assert!((c.h - l.h).abs() < 0.01);
        let want = lightness(DARK_LOWEST) - base_l;
        assert!(((l.l - c.l) - want).abs() < 0.01, "{} vs {want}", l.l - c.l);
        // A translucent grey keeps its alpha; an accent is left alone.
        assert_eq!(rgb(tinted(0x4e505899, tint, base_l))[3], 0x99);
        assert_eq!(tinted(BRAND, tint, base_l), BRAND);
    }

    #[test]
    fn surfaces_are_told_from_texts_icons_and_borders() {
        for name in [
            "background-surface-high",
            "background-surface-highest",
            "bg-surface-raised",
            "modal-background",
            "panel-bg",
            "user-profile-overlay-background",
        ] {
            assert!(is_surface(name), "{name}");
        }
        for name in [
            "text-default",
            "input-border-default",
            "icon-muted",
            "white",
        ] {
            assert!(!is_surface(name), "{name}");
        }
        for name in SURFACE_SOURCES {
            assert!(is_surface(name), "{name}");
        }
    }

    #[test]
    fn lightness_past_the_ends_clamps() {
        let white = Tint::parse("ffffff").unwrap();
        let base_l = lightness(DARK_CHAT);
        assert_eq!(
            rgb(tinted(TEXT_NORMAL, white, base_l)),
            [0xff, 0xff, 0xff, 0xff]
        );
        let black = Tint::parse("000000").unwrap();
        assert_eq!(rgb(tinted(DARK_LOWEST, black, base_l)), [0, 0, 0, 0xff]);
    }

    #[test]
    fn a_table_is_tinted_against_its_own_base() {
        let tint = Tint::parse("4c1a2b").unwrap();
        let mut table = [DARK_CHAT, DARK_LOWEST, BRAND, TEXT_NORMAL];
        assert_eq!(tint_all(&mut table, tint, DARK_CHAT), Some(3));
        assert_eq!(rgb(table[0]), [0x4c, 0x1a, 0x2b, 0xff]);
        assert_eq!(table[2], BRAND);
        // A base that is no grey: nothing is touched.
        let mut table = [DARK_CHAT, DARK_LOWEST];
        assert_eq!(tint_all(&mut table, tint, BRAND), None);
        assert_eq!(table, [DARK_CHAT, DARK_LOWEST]);
        // The light theme keeps its own base: its chat background becomes the picked colour.
        let light_base = 0xffffffff;
        let mut light = [light_base, 0xe3e5e8ff];
        tint_all(&mut light, Tint::parse("ffe0f0").unwrap(), light_base);
        assert_eq!(rgb(light[0]), [0xff, 0xe0, 0xf0, 0xff]);
    }
}
