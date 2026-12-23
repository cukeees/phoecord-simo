//! The built-in Modern Glass theme (`themes/modern-glass.toml`, and its light version
//! `themes/modern-glass-light.toml`): each reads with no problem, the two carry the same tokens
//! and the same rules, and every selector matches an element path recorded on a live client.
//!
//! `modern_glass/element-paths.txt` holds those paths: from recordings on Windows
//! Stable 2.0.101989 (2026-12-22) and, for what those do not have, 2.0.101652, and from
//! Midnight's file for the user settings no recording visited; matched as for Midnight (see `midnight_elements.rs`).
//! `PHOECORD_ELEMENT_IDS=<element-ids.json> PHOECORD_REGEN_MODERN_GLASS=1 cargo test` writes the
//! file again from a recording and Midnight's file.

use super::Theme;
use super::midnight_elements::{matches, paths};

const DARK: &str = include_str!("../../../../themes/modern-glass.toml");
const LIGHT: &str = include_str!("../../../../themes/modern-glass-light.toml");
const PATHS: &str = include_str!("modern_glass/element-paths.txt");

/// The parts of PhoeCord's own Spotify card (`hooks::spotify_player`), newer than the recordings:
/// a path under the host the card is put in stands for each.
const SPOTIFY: [&str; 12] = [
    "phoecord-spotify-card",
    "phoecord-spotify-title",
    "phoecord-spotify-artist",
    "phoecord-spotify-buttons",
    "phoecord-spotify-times",
    "phoecord-spotify-track",
    "phoecord-spotify-progress",
    "spotify-shuffle",
    "spotify-previous",
    "spotify-toggle",
    "spotify-next",
    "spotify-repeat",
];

/// Where the settings end and the rules both versions share begin.
const RULES: &str = "/* ==== Rules ==== */";

fn theme(text: &str) -> Theme {
    let (theme, problems) = Theme::from_toml(text, "modern-glass").expect("a theme");
    assert!(problems.is_empty(), "{problems:?}");
    theme
}

#[test]
fn modern_glass_reads_with_no_problem() {
    for (text, name, base, accent, ink) in [
        (DARK, "Modern Glass", "#1d1d1d", "#ececf1", "#141416"),
        (LIGHT, "Modern Glass Light", "#f2f3f5", "#1c1c21", "#f5f5f7"),
    ] {
        let theme = theme(text);
        assert_eq!(theme.name, name);
        assert!(theme.background.is_none());
        for (token, hex) in [
            ("background-base-lower", base),
            ("control-primary-background-default", accent),
            ("control-primary-text-default", ink),
        ] {
            let one = format!("[colors]\n{token} = \"{hex}\"\n");
            let (want, _) = Theme::from_toml(&one, "x").unwrap();
            assert_eq!(theme.colors[token], want.colors[token], "{name}: {token}");
        }
        let elements = theme.elements.expect("an [elements] table");
        assert!(elements.problems.is_empty(), "{:?}", elements.problems);
        assert!(
            elements.dark.rules.len() > 60,
            "{}",
            elements.dark.rules.len()
        );
        // Segoe UI, a family already installed, stands for Discord's: no file is shipped.
        assert_eq!(elements.faces.len(), 1, "{:?}", elements.faces);
        assert_eq!(elements.faces[0].family, "gg sans");
    }
}

#[test]
fn the_two_versions_differ_in_colours_and_settings_only() {
    let shared = |text: &'static str| text.split_once(RULES).expect("the rules' heading").1;
    assert_eq!(shared(DARK), shared(LIGHT));
    let tokens = |text| theme(text).colors.keys().cloned().collect::<Vec<_>>();
    assert_eq!(tokens(DARK), tokens(LIGHT));
}

#[test]
fn every_modern_glass_selector_matches_a_recorded_path() {
    let elements = theme(DARK).elements.expect("an [elements] table");
    let mut recorded = paths(PATHS);
    recorded.extend(SPOTIFY.map(|id| vec!["user-panels-host", id]));
    let unmatched: Vec<String> = elements
        .dark
        .rules
        .iter()
        .filter(|rule| !recorded.iter().any(|path| matches(rule, path)))
        .map(|rule| format!("{:?}", rule.selector))
        .collect();
    assert!(unmatched.is_empty(), "no recorded path for {unmatched:#?}");
}

/// Writes `modern_glass/element-paths.txt` from the recording `PHOECORD_ELEMENT_IDS` names and
/// Midnight's paths, when `PHOECORD_REGEN_MODERN_GLASS` is set: for each rule, the shortest path
/// of the recording it matches, or of the present file or Midnight's where the recording has none.
#[test]
fn regenerate_the_recorded_paths_when_asked() {
    let (Some(_), Some(json)) = (
        std::env::var_os("PHOECORD_REGEN_MODERN_GLASS"),
        std::env::var_os("PHOECORD_ELEMENT_IDS"),
    ) else {
        return;
    };
    let text = std::fs::read_to_string(json).expect("the recording");
    let dump: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    let build = dump["build"].as_str().unwrap_or("?");
    let mut all: Vec<Vec<&str>> = dump["elements"]
        .as_array()
        .expect("elements")
        .iter()
        .filter_map(|e| Some(e["path"].as_array()?.iter().filter_map(|n| n.as_str())))
        .map(Iterator::collect)
        .collect();
    all.sort_by_key(|p| (p.len(), p.join(" > ")));
    all.extend(paths(PATHS));
    all.extend(paths(include_str!("midnight/element-paths.txt")));
    let elements = theme(DARK).elements.expect("an [elements] table");
    let mut kept: Vec<String> = elements
        .dark
        .rules
        .iter()
        .filter_map(|rule| all.iter().find(|path| matches(rule, path)))
        .map(|path| path.join(" > "))
        .collect();
    kept.sort();
    kept.dedup();
    let out = format!(
        "# Element paths themes/modern-glass.toml's selectors match, recorded on Discord Phoenix\n\
         # Stable {build} on Windows (phoecord theme elements dump, 2026-12-22), some on\n\
         # 2.0.101652, the user settings' from midnight/element-paths.txt; see theme/modern_glass_elements.rs.\n{}\n",
        kept.join("\n")
    );
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/theme/modern_glass/element-paths.txt"
    );
    std::fs::write(path, out).unwrap();
}
