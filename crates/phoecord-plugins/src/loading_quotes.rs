//! LoadingQuotes: your own lines on the loading screen instead of Discord's tips (Vencord:
//! LoadingQuotes).
//!
//! Ported from Vencord `src/plugins/loadingQuotes` (GPL-3.0-or-later, Copyright (c) 2023
//! Vendicated and contributors; authors Ven, KraXen72, UlyssesZhan), which replaces the web
//! client's list of loading lines.
//!
//! Phoenix draws "Did you know" and a tip while it connects. The loader answers with one of the
//! quotes when the client asks for that tip (`phoecord_loader::hooks::loading_tip`, structural
//! locator `phoecord_sigs::locate::loading_tip`). This plugin is the switch, its settings and the
//! rules for the quotes ([`quotes`], [`pick`]), and reacts to no traffic.
//!
//! Settings (`[plugins.loading_quotes]`, off by default), with Vencord's keys: `additionalQuotes`
//! (empty), your quotes in one text; `additionalQuotesDelimiter` (`|`), what separates them;
//! `enableDiscordPresetQuotes` (`false`), Discord's own tips in the same draw. With no quote the
//! client's tips stay. Not ported: Vencord's own list of quotes (`enablePluginPresetQuotes`) and
//! `replaceEvents`, as Phoenix has no separate list for events. Switching the plugin on needs a
//! client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

pub const PLUGIN_ID: &str = "loading_quotes";
/// The setting with the quotes.
pub const QUOTES: &str = "additionalQuotes";
/// The setting with what separates them.
pub const DELIMITER: &str = "additionalQuotesDelimiter";
/// The setting that keeps Discord's tips in the draw.
pub const PRESETS: &str = "enableDiscordPresetQuotes";
/// What separates the quotes unless the user says otherwise.
pub const DEFAULT_DELIMITER: &str = "|";

/// The most quotes that are read, and the most characters of one.
const QUOTES_MAX: usize = 500;
const QUOTE_CHARS: usize = 300;

/// The quotes in `text`, separated by `delimiter`: each on one line, without the blank ones. An
/// empty delimiter leaves the text whole.
pub fn quotes(text: &str, delimiter: &str) -> Vec<String> {
    let parts: Vec<&str> = if delimiter.is_empty() {
        vec![text]
    } else {
        text.split(delimiter).collect()
    };
    parts
        .into_iter()
        .map(|part| {
            let line = part
                .split(|c: char| c.is_whitespace() || c.is_control())
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            line.chars().take(QUOTE_CHARS).collect::<String>()
        })
        .filter(|quote| !quote.is_empty())
        .take(QUOTES_MAX)
        .collect()
}

/// Which of `quotes` quotes stands in for the client's tip `index`; `None` for the client's own,
/// one of `presets` in the same draw. The client asks again each time it draws the screen, so
/// one `seed` always gives one tip the same answer.
pub fn pick(seed: u64, index: u64, quotes: usize, presets: usize) -> Option<usize> {
    if quotes == 0 {
        return None;
    }
    // SplitMix64's finaliser: neighbouring tips land far apart.
    let mut z = seed.wrapping_add(index.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    let at = (z % (quotes as u64 + presets as u64)) as usize;
    (at < quotes).then_some(at)
}

pub struct LoadingQuotes {
    manifest: Manifest,
}

impl LoadingQuotes {
    pub fn new() -> LoadingQuotes {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "LoadingQuotes",
            env!("CARGO_PKG_VERSION"),
            "Show your own quotes on Discord's loading screen",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("LoadingQuotes".into());
        LoadingQuotes { manifest: m }
    }
}

impl Default for LoadingQuotes {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for LoadingQuotes {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader answers for the tip; nothing in the traffic changes.
    fn wants(&self, _: &EventKind) -> bool {
        false
    }

    fn on_event(&self, _: &mut dyn Host, _: Event<'_>) -> Verdict {
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_core::Val;

    #[test]
    fn it_is_a_switch_with_vencords_settings() {
        let p = LoadingQuotes::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
        let specs = crate::settings::specs(PLUGIN_ID);
        let of = |key: &str| {
            let spec = specs.iter().find(|s| s.key == key);
            spec.map(|s| s.default.clone())
        };
        assert_eq!(specs.len(), 3);
        assert_eq!(of(QUOTES), Some(Val::Str("".into())));
        assert_eq!(of(DELIMITER), Some(Val::Str(DEFAULT_DELIMITER.into())));
        assert_eq!(of(PRESETS), Some(Val::Bool(false)));
    }

    #[test]
    fn quotes_are_split_trimmed_and_kept_on_one_line() {
        assert_eq!(
            quotes(" Hello there | |second\nline|", "|"),
            ["Hello there", "second line"]
        );
        assert_eq!(quotes("a|b;;c", ";;"), ["a|b", "c"]);
        assert_eq!(quotes("a|b", ""), ["a|b"]);
        assert!(quotes("  ", "|").is_empty());
        assert_eq!(quotes(&"й".repeat(1000), "|")[0].chars().count(), 300);
        assert_eq!(quotes(&"a|".repeat(2000), "|").len(), 500);
    }

    #[test]
    fn a_tip_keeps_its_quote_and_other_tips_get_others() {
        let all: Vec<_> = (0..58).map(|i| pick(7, i, 5, 0)).collect();
        assert_eq!(all, (0..58).map(|i| pick(7, i, 5, 0)).collect::<Vec<_>>());
        for quote in 0..5 {
            assert!(all.contains(&Some(quote)), "{quote} never shows");
        }
        assert!(all.iter().all(Option::is_some), "no preset was asked for");
        assert_ne!(all, (0..58).map(|i| pick(8, i, 5, 0)).collect::<Vec<_>>());
    }

    #[test]
    fn the_clients_tips_stay_without_quotes_or_when_asked_for() {
        assert_eq!(pick(7, 3, 0, 58), None);
        assert_eq!(pick(7, 3, 0, 0), None);
        let own = (0..1000).filter(|&i| pick(7, i, 58, 58).is_some()).count();
        assert!((400..600).contains(&own), "{own} of 1000");
    }
}
