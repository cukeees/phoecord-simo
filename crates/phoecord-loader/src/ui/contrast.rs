//! Colours for PhoeCord's profile sections that read on the profile's own background (a Nitro
//! profile theme can be pale yellow as well as near black). The fixed tones of the kit are made
//! for a dark client: muted grey text and the white connection icons vanish on a light theme.
//!
//! The theme is `theme_colors` of the profile answer: `[primary, accent]`, `0xRRGGBB`. The
//! client paints a gradient between them, so a colour is checked against both ends and their
//! middle. Contrast is WCAG 2.x's: text 4.5:1, icons and dots 3:1.

use super::kit::Tone;
use super::profile::Status;

/// WCAG's minimum for text.
pub const TEXT_RATIO: f64 = 4.5;
/// WCAG's minimum for icons and other graphics.
pub const ICON_RATIO: f64 = 3.0;

/// The solid backing of a connection icon on a light theme: the icons are white marks.
const BACKING: u32 = 0x232428;
pub(super) const WHITE: u32 = 0xFF_FFFF;
pub(super) const BLACK: u32 = 0x00_0000;
/// The kit's own tones, the starting points that are moved only as far as contrast needs.
const MUTED_ON_DARK: u32 = 0xB5BAC1;
const MUTED_ON_LIGHT: u32 = 0x4E5058;
const ACCENT: u32 = 0x5865F2;
const SUCCESS: u32 = 0x23A55A;
const WARNING: u32 = 0xF0B232;
const DANGER: u32 = 0xF23F43;

fn channel(c: u32) -> f64 {
    let c = f64::from(c & 0xFF) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG relative luminance of `0xRRGGBB`.
pub fn luminance(rgb: u32) -> f64 {
    0.2126 * channel(rgb >> 16) + 0.7152 * channel(rgb >> 8) + 0.0722 * channel(rgb)
}

/// WCAG contrast ratio of two colours, 1.0 to 21.0.
pub fn ratio(a: u32, b: u32) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// `from` moved `t` (0 to 1) of the way to `to`, channel by channel.
pub(super) fn mix(from: u32, to: u32, t: f64) -> u32 {
    let one = |shift: u32| {
        let (a, b) = (
            f64::from((from >> shift) & 0xFF),
            f64::from((to >> shift) & 0xFF),
        );
        ((a + (b - a) * t).round() as u32).min(255) << shift
    };
    one(16) | one(8) | one(0)
}

/// The lowest contrast of `color` over the backgrounds.
fn worst(color: u32, backs: &[u32]) -> f64 {
    backs
        .iter()
        .map(|&b| ratio(color, b))
        .fold(f64::INFINITY, f64::min)
}

/// `color`, moved toward `limit` just far enough to reach `min` on every background (`limit`
/// itself if it never does).
pub(super) fn reach(color: u32, limit: u32, backs: &[u32], min: f64) -> u32 {
    (0..=20)
        .map(|step| mix(color, limit, f64::from(step) / 20.0))
        .find(|&c| worst(c, backs) >= min)
        .unwrap_or(limit)
}

/// The tones of the sections for one background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub text: Tone,
    pub muted: Tone,
    pub accent: Tone,
    pub online: Tone,
    pub idle: Tone,
    pub dnd: Tone,
    /// A solid fill behind a white connection icon; `None` where the icon reads as it is.
    pub backing: Option<Tone>,
}

impl Palette {
    /// The kit's own tones, for a background nothing is known about (the client's own text
    /// colour, grey muted text): what the sections always had.
    pub const DEFAULT: Palette = Palette {
        text: Tone::Text,
        muted: Tone::Muted,
        accent: Tone::Accent,
        online: Tone::Success,
        idle: Tone::Warning,
        dnd: Tone::Danger,
        backing: None,
    };

    /// The tones for a profile with `theme` (`[primary, accent]`); [`Palette::DEFAULT`] with
    /// none.
    pub fn for_theme(theme: Option<[u32; 2]>) -> Palette {
        let Some([primary, accent]) = theme.map(|t| t.map(|c| c & 0xFF_FFFF)) else {
            return Palette::DEFAULT;
        };
        let backs = [primary, accent, mix(primary, accent, 0.5)];
        // The text colour that reads worst-case best; ties go to light, the client's own.
        let light = worst(WHITE, &backs);
        let dark = worst(BLACK, &backs);
        let on_dark = light >= dark;
        let (ink, soft) = if on_dark {
            (WHITE, MUTED_ON_DARK)
        } else {
            (BLACK, MUTED_ON_LIGHT)
        };
        let text = reach(ink, ink, &backs, TEXT_RATIO);
        let tone = |base: u32, min: f64| Tone::Rgb(reach(base, ink, &backs, min));
        Palette {
            text: Tone::Rgb(text),
            muted: tone(soft, TEXT_RATIO),
            accent: tone(ACCENT, TEXT_RATIO),
            online: tone(SUCCESS, ICON_RATIO),
            idle: tone(WARNING, ICON_RATIO),
            dnd: tone(DANGER, ICON_RATIO),
            // The icons are white: they read on a dark theme and need a dark backing on others.
            backing: (worst(WHITE, &backs) < ICON_RATIO).then_some(Tone::Rgb(BACKING)),
        }
    }

    pub fn status(&self, status: Status) -> Tone {
        match status {
            Status::Online => self.online,
            Status::Idle => self.idle,
            Status::DoNotDisturb => self.dnd,
        }
    }
}

/// `theme_colors` of a profile answer: one or two colours as `0xRRGGBB`.
pub fn theme_of(colors: &[phoecord_core::Val]) -> Option<[u32; 2]> {
    let one = |i: usize| {
        let n = colors.get(i)?.as_i64()?;
        (0..=0xFF_FFFF).contains(&n).then_some(n as u32)
    };
    let primary = one(0)?;
    Some([primary, one(1).unwrap_or(primary)])
}

#[cfg(test)]
mod tests {
    use super::*;

    const PALE_YELLOW: u32 = 0xFFF7B0;
    const DARK: u32 = 0x1E1F22;
    const MID_GREY: u32 = 0x808080;

    fn rgb(tone: Tone) -> u32 {
        tone.rgb().expect("a fixed colour")
    }

    #[test]
    fn contrast_matches_wcag_reference_values() {
        assert!((ratio(WHITE, BLACK) - 21.0).abs() < 1e-9);
        assert!((ratio(WHITE, WHITE) - 1.0).abs() < 1e-9);
        // #767676 on white is the well-known 4.54:1.
        assert!((ratio(0x767676, WHITE) - 4.54).abs() < 0.01);
    }

    #[test]
    fn no_theme_keeps_the_kits_tones() {
        assert_eq!(Palette::for_theme(None), Palette::DEFAULT);
        assert_eq!(Palette::DEFAULT.text, Tone::Text);
        assert_eq!(Palette::DEFAULT.muted, Tone::Muted);
        assert_eq!(Palette::DEFAULT.backing, None);
    }

    fn assert_reads(theme: [u32; 2]) {
        let p = Palette::for_theme(Some(theme));
        let backs = [theme[0], theme[1], mix(theme[0], theme[1], 0.5)];
        for (name, tone) in [("text", p.text), ("muted", p.muted), ("accent", p.accent)] {
            let r = worst(rgb(tone), &backs);
            assert!(r >= TEXT_RATIO, "{name} {r:.2} on {theme:x?}");
        }
        for (name, tone) in [("online", p.online), ("idle", p.idle), ("dnd", p.dnd)] {
            let r = worst(rgb(tone), &backs);
            assert!(r >= ICON_RATIO, "{name} {r:.2} on {theme:x?}");
        }
        // The white icon is either seen as it is or sits on a backing it contrasts with.
        match p.backing {
            None => assert!(worst(WHITE, &backs) >= ICON_RATIO, "{theme:x?}"),
            Some(b) => assert!(ratio(WHITE, rgb(b)) >= ICON_RATIO, "{theme:x?}"),
        }
        if let Some(b) = p.backing {
            assert!(worst(rgb(b), &backs) >= ICON_RATIO, "backing on {theme:x?}");
        }
    }

    #[test]
    fn every_kind_of_theme_reads() {
        for theme in [
            [PALE_YELLOW, PALE_YELLOW],
            [PALE_YELLOW, 0xFFD6E0],
            [WHITE, WHITE],
            [DARK, DARK],
            [BLACK, 0x2B2D31],
            [MID_GREY, MID_GREY],
            [0x7289DA, 0xFFFFFF],
            [0xFF0000, 0x00FF00],
        ] {
            assert_reads(theme);
        }
    }

    #[test]
    fn a_light_theme_gets_dark_text_and_a_backing_for_the_white_icons() {
        let p = Palette::for_theme(Some([PALE_YELLOW, PALE_YELLOW]));
        assert!(luminance(rgb(p.text)) < 0.1);
        assert!(luminance(rgb(p.muted)) < 0.3);
        assert!(p.backing.is_some());
    }

    #[test]
    fn a_dark_theme_gets_light_text_and_no_backing() {
        let p = Palette::for_theme(Some([DARK, 0x2B2D31]));
        assert!(luminance(rgb(p.text)) > 0.9);
        assert_eq!(p.backing, None);
    }

    #[test]
    fn a_gradient_no_single_ink_reads_on_gets_the_better_worst_case() {
        // Black to white, or a bright blue to a deep one: 4.5:1 cannot hold at both ends.
        for theme in [[BLACK, WHITE], [0x3B82F6, 0x1E3A8A]] {
            let p = Palette::for_theme(Some(theme));
            let backs = [theme[0], theme[1], mix(theme[0], theme[1], 0.5)];
            let best = worst(WHITE, &backs).max(worst(BLACK, &backs));
            assert!(worst(rgb(p.text), &backs) >= best - 1e-9, "{theme:x?}");
        }
    }

    #[test]
    fn theme_colors_are_read_from_one_or_two_numbers() {
        use phoecord_core::Val;
        let n = |v: i64| Val::from_json(serde_json::json!(v));
        assert_eq!(
            theme_of(&[n(0xFFF7B0), n(0x112233)]),
            Some([0xFFF7B0, 0x112233])
        );
        assert_eq!(theme_of(&[n(5)]), Some([5, 5]));
        assert_eq!(theme_of(&[]), None);
        assert_eq!(theme_of(&[n(-1)]), None);
        assert_eq!(theme_of(&[Val::from_json(serde_json::json!("x"))]), None);
    }
}
