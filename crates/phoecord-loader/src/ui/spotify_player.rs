//! SpotifyControls' card (task 2.3.17) as plain data: the table in `config.toml` and how wide the
//! progress bar is drawn, and the card's colours and side margins for the theme in effect. The hook
//! that draws it is [`crate::hooks::spotify_player`].
//!
//! ```toml
//! [plugins.spotify_controls]
//! enabled = true
//! look = "vencord"   # or "phoecord", the card as it was up to 1.5.2
//! ```

use super::contrast::{BLACK, ICON_RATIO, TEXT_RATIO, WHITE, mix, ratio, reach};
use crate::theme::Theme;
use crate::theme::elements::props::{Block, Edges, Len, Prop};
use crate::theme::elements::selector::{Level, Target};
use phoecord_transport::config::Config;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{PoisonError, RwLock};

/// The table in `config.toml`.
pub const ID: &str = "spotify_controls";

/// The card's element ID (element rules, docs/element-rules.md).
pub const CARD_ID: &str = "phoecord-spotify-card";

/// Whether the card is wanted: the table is enabled.
pub fn wanted(config: &Config) -> bool {
    config.is_enabled(ID)
}

/// Which of the two cards is drawn (the plugin's setting `look`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    /// As Vencord's player.
    #[default]
    Vencord,
    /// PhoeCord's own, smaller: the buttons above a bar between the two times.
    Phoecord,
}

/// The look `config` asks for; anything unknown is Vencord's.
pub fn look(config: &Config) -> Look {
    use phoecord_plugins::spotify_controls::{LOOK, LOOK_PHOECORD};
    let set = config.plugins.get(ID).and_then(|t| t.get(LOOK));
    match set.and_then(|v| v.as_str()) {
        Some(LOOK_PHOECORD) => Look::Phoecord,
        _ => Look::Vencord,
    }
}

/// The border of Discord's own panels in the dark theme, over the sidebar (off a screenshot of
/// Stable 2.0.101989).
const PANEL_BORDER: u32 = 0x25_25_29;

/// The card's colours, `0xRRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colours {
    pub background: u32,
    pub border: u32,
    /// The track's name, its artists and its album.
    pub text: u32,
    /// The times.
    pub quiet: u32,
    /// The buttons' icons.
    pub icon: u32,
    /// The progress bar, and what is played of it.
    pub track: u32,
    pub fill: u32,
    /// Behind shuffle and repeat while they are on, faint.
    pub on: u32,
}

impl Colours {
    /// The card's own look, with no theme: Vencord's player in Discord's dark theme, with the
    /// blurple of Discord's own sliders.
    pub const DEFAULT: Self = Self {
        background: 0x20_20_24,
        border: 0x002e_2e32,
        text: 0xfb_fb_fb,
        quiet: 0xef_ef_f1,
        icon: 0xab_ac_b2,
        track: 0x47_48_51,
        fill: 0x58_65_f2,
        on: 0x1d_b9_54,
    };

    /// PhoeCord's own card with no theme: dark, with Discord's interactive gray and Spotify's green.
    pub const PHOECORD: Self = Self {
        background: 0x16_16_18,
        border: 0x2b_2b_2e,
        text: 0xf2_f3_f5,
        quiet: 0xb5_ba_c1,
        icon: 0xb5_ba_c1,
        track: 0x3f_41_45,
        fill: 0x1d_b9_54,
        on: 0x1d_b9_54,
    };

    fn plain(look: Look) -> Self {
        match look {
            Look::Vencord => Self::DEFAULT,
            Look::Phoecord => Self::PHOECORD,
        }
    }

    /// The card's border where it is joined to the panel below it: the panel's own, so that the two
    /// sides run on; [`Self::border`] is then the line between them.
    pub fn side(&self) -> u32 {
        if self.border == Self::DEFAULT.border {
            PANEL_BORDER
        } else {
            self.border
        }
    }

    /// The colours for `theme`'s palette. The icons take its icon colour; the rest stays
    /// the `look`'s own unless the theme's panels are light, where the card takes their colour and
    /// the theme's text. A colour too faint on the card is moved until it reads.
    pub fn of(theme: &Theme, look: Look) -> Self {
        // Colour and opacity of the first of `names` the theme sets and does not make see-through.
        let first = |names: &[&str], least: f32| {
            names
                .iter()
                .filter_map(|&name| theme.colors.get(name))
                .find(|color| color.a >= least)
                .map(|color| (color.to_packed_rgba() >> 8, f64::from(color.a)))
        };
        let panel = first(
            &[
                "panel-bg",
                "background-base-lowest",
                "background-base-lower",
            ],
            1.0,
        );
        let mut card = Self::plain(look);
        let light = panel.filter(|&(rgb, _)| ratio(rgb, BLACK) > ratio(rgb, WHITE));
        if let Some((background, _)) = light {
            let text = |names: &[&str], own: u32| {
                let (rgb, a) = first(names, 0.3).unwrap_or((own, 1.0));
                reach(mix(background, rgb, a), BLACK, &[background], TEXT_RATIO)
            };
            card.background = background;
            card.text = text(&["text-strong", "text-default"], 0x2e_33_38);
            card.quiet = text(&["text-subtle", "text-muted"], 0x4e_50_58);
            card.icon = card.quiet;
            card.border = mix(background, card.text, 0.12);
            card.track = mix(background, card.text, 0.2);
            card.fill = reach(card.fill, BLACK, &[background], ICON_RATIO);
        }
        if let Some((rgb, a)) = first(&["interactive-icon-default", "icon-default"], 0.3) {
            let ground = card.background;
            let limit = if light.is_some() { BLACK } else { WHITE };
            card.icon = reach(mix(ground, rgb, a), limit, &[ground], ICON_RATIO);
        }
        card
    }
}

/// [`Colours`] of the theme in effect, for each [`Look`].
static COLOURS: RwLock<[Colours; 2]> = RwLock::new([Colours::DEFAULT, Colours::PHOECORD]);

/// The theme in effect changed: the card's next draw, at most a second later while a track plays,
/// has its colours.
pub fn note_theme(theme: &Theme) {
    *COLOURS.write().unwrap_or_else(PoisonError::into_inner) =
        [Look::Vencord, Look::Phoecord].map(|look| Colours::of(theme, look));
    *MARGINS.write().unwrap_or_else(PoisonError::into_inner) = side_margins(theme);
    JOINED.store(theme.elements.is_none(), Ordering::Release);
}

/// Whether the card is one box with the panel below it, as Vencord's is. Not under a theme with
/// element rules: those shape the card and the panels themselves, some with a gap between them.
static JOINED: AtomicBool = AtomicBool::new(true);

/// See [`JOINED`].
pub fn joined() -> bool {
    JOINED.load(Ordering::Acquire)
}

/// [`side_margins`] of the theme in effect.
static MARGINS: RwLock<f32> = RwLock::new(0.0);

/// How many pixels narrower than the panel's host the theme in effect makes the card.
pub fn margins() -> f32 {
    *MARGINS.read().unwrap_or_else(PoisonError::into_inner)
}

/// The card's left and right margins together, as `theme`'s element rules set them; 0 without
/// such a rule. The dark sheet is the one in effect (`hooks::element_rules::apply`), and of two
/// rules the later one wins.
fn side_margins(theme: &Theme) -> f32 {
    let Some(elements) = &theme.elements else {
        return 0.0;
    };
    let named = |name: &'static str| Level {
        name: name.as_bytes(),
        ..Level::EMPTY
    };
    let path = [named("user-panels-host"), Level::EMPTY, named(CARD_ID)];
    let (mut left, mut right) = (0.0, 0.0);
    let rules = elements.dark.rules.iter().filter(|rule| {
        rule.block == Block::Set
            && rule.selector.target() == Target::Div
            && rule.selector.matches(&path)
    });
    for prop in rules.flat_map(|rule| rule.props.iter()) {
        let (side, px) = match prop {
            Prop::Edge(Edges::Margin, side, Len::Px(px) | Len::Dpx(px)) => (*side, *px),
            Prop::Edge(Edges::Margin, side, _) => (*side, 0.0),
            _ => continue,
        };
        match side {
            1 => right = px,
            3 => left = px,
            _ => {}
        }
    }
    left + right
}

/// The colours to draw the card with.
pub fn colours(look: Look) -> Colours {
    COLOURS.read().unwrap_or_else(PoisonError::into_inner)[look as usize]
}

/// How many pixels of a bar `full` pixels wide are filled `position` seconds into a track of
/// `length` seconds. An empty track fills nothing; a position past the end fills all of it.
pub fn filled(position: u64, length: u64, full: f32) -> f32 {
    if length == 0 {
        return 0.0;
    }
    (position.min(length) as f32 / length as f32) * full
}

/// The characters of `secs` as Vencord's player writes a time: `02:13`, or `01:02:13` from an hour
/// on. One by one, so that each can have a cell of the same width and the time does not shift
/// while it runs.
pub fn clock(secs: u64) -> Vec<&'static str> {
    const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    let (hours, minutes, seconds) = (secs / 3600 % 100, secs / 60 % 60, secs % 60);
    let mut out = Vec::with_capacity(8);
    for part in [(hours > 0).then_some(hours), Some(minutes), Some(seconds)]
        .into_iter()
        .flatten()
    {
        if !out.is_empty() {
            out.push(":");
        }
        out.extend([part / 10, part % 10].map(|digit| DIGITS[digit as usize]));
    }
    out
}

/// How wide `letter` is in the client's font, for one pixel of its size: by groups, measured on
/// screenshots of the card (2026-12-23; a line comes out up to 3 % too wide, none too narrow).
fn letter_width(letter: char) -> f32 {
    match letter {
        ' ' => 0.236,
        'i' | 'j' | 'l' | 'I' | '\'' | '!' | '|' | '.' | ',' | ':' | ';' => 0.255,
        'f' | 'r' | 't' | '(' | ')' | '[' | ']' | '-' | '"' | '/' | '\\' | '`' | '*' => 0.36,
        'c' | 'k' | 'v' | 'x' | 'y' | 's' | 'z' | 'J' | '?' | '_' => 0.473,
        'm' | 'M' | 'W' | '@' | '%' => 0.85,
        'w' | 'O' | 'Q' | 'G' | 'D' | 'N' | 'H' | '&' | '+' | '=' | '<' | '>' | '~' | '#' => 0.7,
        'A'..='Z' => 0.586,
        '…' => 0.756,
        // Typographic quotes and the en dash, common in titles; otherwise they count as squares.
        '‘' | '’' | '‚' => 0.255,
        '“' | '”' | '„' => 0.44,
        '–' => 0.6,
        '\u{0}'..='\u{24f}' => 0.54,
        // Greek and Cyrillic have more wide letters; the scripts of East Asia and emoji fill the
        // square.
        '\u{250}'..='\u{10ff}' => 0.65,
        _ => 1.0,
    }
}

/// How wide `text` comes out in the client's font at `size` pixels, a little too wide if anything.
pub fn text_width(text: &str, size: f32) -> f32 {
    text.chars().map(letter_width).sum::<f32>() * size
}

/// `text` cut to fit `width` pixels at `size` pixels a letter, ending in `…` when it was cut
/// (GPUI's text has no ellipsis of its own here, and a long title would otherwise wrap and push
/// the card's rows).
pub fn ellipsize(text: &str, width: f32, size: f32) -> String {
    let long = |text: &str| text.chars().map(letter_width).sum::<f32>() * size;
    if long(text) <= width {
        return text.to_string();
    }
    let mut left = width - letter_width('…') * size;
    let fits = |letter: &char| {
        left -= letter_width(*letter) * size;
        left >= 0.0
    };
    let mut cut: String = text.chars().take_while(fits).collect();
    let kept = cut.trim_end().len();
    cut.truncate(kept);
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built_in(text: &str) -> Colours {
        Colours::of(
            &Theme::from_toml(text, "x").expect("a theme").0,
            Look::Vencord,
        )
    }

    #[test]
    fn a_theme_that_sets_no_icon_colour_keeps_the_cards_look() {
        assert_eq!(
            Colours::of(&Theme::default(), Look::Vencord),
            Colours::DEFAULT
        );
        assert_eq!(
            Colours::of(&Theme::default(), Look::Phoecord),
            Colours::PHOECORD
        );
        let default = include_str!("../../../../themes/default.toml");
        assert_eq!(built_in(default), Colours::DEFAULT);
    }

    #[test]
    fn a_dark_theme_gives_the_icons_its_colour_only() {
        let mocha = built_in(include_str!("../../../../themes/catppuccin-mocha.toml"));
        let want = Colours {
            icon: 0xcd_d6_f4,
            ..Colours::DEFAULT
        };
        assert_eq!(mocha, want);
        let contrasty = built_in(include_str!("../../../../themes/high-contrast.toml"));
        let want = Colours {
            icon: 0xff_ff_ff,
            ..Colours::DEFAULT
        };
        assert_eq!(contrasty, want);
    }

    #[test]
    fn a_light_theme_makes_the_card_light() {
        let latte = built_in(include_str!("../../../../themes/catppuccin-latte.toml"));
        assert_eq!(latte.background, 0xe6_e9_ef);
        assert_eq!((latte.text, latte.icon), (0x4c_4f_69, 0x4c_4f_69));
        let light = built_in(include_str!("../../../../themes/light.toml"));
        assert_eq!(light.background, 0xf2_f3_f5);
        assert_eq!(light.text, 0x06_06_07);
        assert_eq!((light.quiet, light.icon), (0x4e_50_58, 0x4e_50_58));
        let glass = built_in(include_str!("../../../../themes/modern-glass-light.toml"));
        assert_eq!(glass.icon, 0x4f_56_60);
    }

    #[test]
    fn the_card_reads_in_every_built_in_theme() {
        for (name, text) in [
            (
                "clearvision",
                include_str!("../../../../themes/clearvision.toml"),
            ),
            (
                "cyberpunk",
                include_str!("../../../../themes/cyberpunk.toml"),
            ),
            (
                "frappe",
                include_str!("../../../../themes/catppuccin-frappe.toml"),
            ),
            (
                "high contrast",
                include_str!("../../../../themes/high-contrast.toml"),
            ),
            (
                "latte",
                include_str!("../../../../themes/catppuccin-latte.toml"),
            ),
            ("light", include_str!("../../../../themes/light.toml")),
            (
                "macchiato",
                include_str!("../../../../themes/catppuccin-macchiato.toml"),
            ),
            ("midnight", include_str!("../../../../themes/midnight.toml")),
            (
                "glass",
                include_str!("../../../../themes/modern-glass.toml"),
            ),
            (
                "glass light",
                include_str!("../../../../themes/modern-glass-light.toml"),
            ),
            ("system24", include_str!("../../../../themes/system24.toml")),
        ] {
            let card = built_in(text);
            let on = |rgb| ratio(rgb, card.background);
            assert!(on(card.text) >= TEXT_RATIO, "{name}: {card:x?}");
            assert!(on(card.quiet) >= TEXT_RATIO, "{name}: {card:x?}");
            assert!(on(card.icon) >= ICON_RATIO, "{name}: {card:x?}");
            assert!(on(card.fill) >= ICON_RATIO, "{name}: {card:x?}");
        }
    }

    #[test]
    fn only_midnight_makes_the_card_narrower() {
        let of = |text: &str| side_margins(&Theme::from_toml(text, "x").expect("a theme").0);
        let midnight = of(include_str!("../../../../themes/midnight.toml"));
        assert!((midnight - 94.8).abs() < 0.01, "{midnight}");
        for text in [
            include_str!("../../../../themes/default.toml"),
            include_str!("../../../../themes/clearvision.toml"),
            include_str!("../../../../themes/cyberpunk.toml"),
            include_str!("../../../../themes/catppuccin-frappe.toml"),
            include_str!("../../../../themes/catppuccin-latte.toml"),
            include_str!("../../../../themes/catppuccin-macchiato.toml"),
            include_str!("../../../../themes/light.toml"),
            include_str!("../../../../themes/modern-glass.toml"),
            include_str!("../../../../themes/modern-glass-light.toml"),
            include_str!("../../../../themes/system24.toml"),
        ] {
            assert_eq!(of(text), 0.0);
        }
        assert_eq!(side_margins(&Theme::default()), 0.0);
    }

    #[test]
    fn a_later_rule_sets_the_cards_margin_and_others_do_not() {
        let of = |css: &str| {
            let text = format!("[elements]\ncss = '''\n{css}\n'''\n");
            side_margins(&Theme::from_toml(&text, "x").expect("a theme").0)
        };
        let card = "#phoecord-spotify-card { margin: 0 10px 0 20px; }";
        assert_eq!(of(card), 30.0);
        assert_eq!(
            of(&format!(
                "{card}\n#user-panels-host #phoecord-spotify-card {{ margin-left: 0; }}"
            )),
            10.0
        );
        assert_eq!(of("#phoecord-spotify-title { margin: 0 10px; }"), 0.0);
        assert_eq!(of("#phoecord-spotify-card { padding: 0 10px; }"), 0.0);
    }

    #[test]
    fn a_time_is_written_as_vencords() {
        for (secs, time) in [
            (0, "00:00"),
            (62, "01:02"),
            (133, "02:13"),
            (3599, "59:59"),
            (3733, "01:02:13"),
        ] {
            assert_eq!(clock(secs).concat(), time);
        }
        assert!(clock(3733).iter().all(|part| part.len() == 1));
    }

    #[test]
    fn a_long_line_is_cut_with_an_ellipsis_and_a_short_one_is_left() {
        assert_eq!(ellipsize("short", 280.0, 14.0), "short");
        let cut = ellipsize(
            "ERROR: Soul Not Found (FNAF: Secret of the Mimic)",
            200.0,
            14.0,
        );
        assert!(cut.ends_with('…'), "{cut}");
        assert!((26..=32).contains(&cut.chars().count()), "{cut}");
        // As far as Vencord's in the same card, within a few letters.
        let album = "Goodbye Yellow Brick Road (40th Anniversary Celebration / Super Deluxe)";
        let vencords = "Goodbye Yellow Brick Road (40th Anniversary Celebration / S…";
        let count = ellipsize(album, 326.0, 12.0).chars().count();
        assert!(vencords.chars().count().abs_diff(count) <= 2, "{count}");
        // A curly apostrophe is as narrow as a straight one.
        let curly = "Don’t Call Me Angel (Charlie’s Angels) (with Miley Cyrus & Lana Del Rey)";
        let straight = curly.replace('’', "'");
        for width in [200.0, 279.0, 326.0] {
            let (curly, straight) = (
                ellipsize(curly, width, 14.0),
                ellipsize(&straight, width, 14.0),
            );
            assert_eq!(curly.replace('’', "'"), straight);
        }
        assert!(text_width("„‚", 14.0) < 14.0, "low quotes are narrow too");
        // Wide scripts get fewer letters.
        assert_eq!(ellipsize("音楽音楽音楽", 50.0, 12.0), "音楽音…");
        assert_eq!(ellipsize("ééééé", 1.0, 14.0), "…");
    }

    #[test]
    fn the_bar_fills_with_the_position() {
        assert_eq!(filled(0, 200, 100.0), 0.0);
        assert_eq!(filled(50, 200, 100.0), 25.0);
        assert_eq!(filled(200, 200, 100.0), 100.0);
    }

    #[test]
    fn a_position_past_the_end_or_an_empty_track_stays_inside_the_bar() {
        assert_eq!(filled(900, 200, 100.0), 100.0);
        assert_eq!(filled(5, 0, 100.0), 0.0);
    }

    #[test]
    fn it_is_wanted_only_when_enabled() {
        assert!(!wanted(&Config::default()));
    }

    #[test]
    fn the_look_is_vencords_unless_phoecords_is_set() {
        let of = |table: &str| look(&toml::from_str(table).unwrap());
        assert_eq!(of(""), Look::Vencord);
        let set = |look: &str| of(&format!("[plugins.spotify_controls]\nlook = {look}"));
        assert_eq!(set("\"vencord\""), Look::Vencord);
        assert_eq!(set("\"phoecord\""), Look::Phoecord);
        assert_eq!(set("\"other\""), Look::Vencord);
        assert_eq!(set("3"), Look::Vencord);
    }
}
