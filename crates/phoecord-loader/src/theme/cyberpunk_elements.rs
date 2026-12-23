//! The built-in Cyberpunk theme (`themes/cyberpunk.toml`): its palette and `[elements]` read
//! with no problem, Rajdhani stands for Discord's main family, and every selector matches an
//! element path recorded on a live client.
//!
//! No recording was made for this theme: its selectors use element IDs the earlier ports
//! recorded. `cyberpunk/element-paths.txt` holds the paths of Midnight's (Stable 2.0.101321),
//! system24's (2.0.101652) and ClearVision's (2.0.101652) files that its rules match, matched as
//! for Midnight (see `midnight_elements.rs`). `PHOECORD_REGEN_CYBERPUNK=1 cargo test` writes the
//! file again from those three.

use super::Theme;
use super::midnight_elements::{matches, paths};

const CYBERPUNK_TOML: &str = include_str!("../../../../themes/cyberpunk.toml");
const PATHS: &str = include_str!("cyberpunk/element-paths.txt");

fn theme() -> Theme {
    let (theme, problems) = Theme::from_toml(CYBERPUNK_TOML, "cyberpunk").expect("cyberpunk.toml");
    assert!(problems.is_empty(), "{problems:?}");
    theme
}

#[test]
fn cyberpunk_reads_with_no_problem() {
    let theme = theme();
    assert_eq!(theme.name, "Cyberpunk");
    assert!(theme.background.is_none());
    // The neon red lines, cyan text and yellow mentions.
    for (token, hex) in [
        ("border-strong", "#ff003c"),
        ("text-strong", "#72eaf8"),
        ("mention-foreground", "#f3e600"),
        ("background-base-lower", "#170d16"),
    ] {
        let one = format!("[colors]\n{token} = \"{hex}\"\n");
        let (want, _) = Theme::from_toml(&one, "x").unwrap();
        assert_eq!(theme.colors[token], want.colors[token], "{token}");
    }
    let elements = theme.elements.expect("an [elements] table");
    assert!(elements.problems.is_empty(), "{:?}", elements.problems);
    assert!(
        elements.dark.rules.len() > 25,
        "{}",
        elements.dark.rules.len()
    );
    // Rajdhani in its four weights, standing for Discord's main family.
    assert_eq!(elements.faces.len(), 4, "{:?}", elements.faces);
    assert_eq!(elements.faces[0].family, "gg sans");
}

#[test]
fn every_cyberpunk_selector_matches_a_recorded_path() {
    let theme = theme();
    let elements = theme.elements.expect("an [elements] table");
    let mut recorded = paths(PATHS);
    assert!(!recorded.is_empty());
    recorded.extend(paths(super::builtin_101989::PATHS));
    let unmatched: Vec<String> = elements
        .dark
        .rules
        .iter()
        .filter(|rule| !recorded.iter().any(|path| matches(rule, path)))
        .map(|rule| format!("{:?}", rule.selector))
        .collect();
    assert!(unmatched.is_empty(), "no recorded path for {unmatched:#?}");
}

/// Writes `cyberpunk/element-paths.txt` from the earlier ports' recorded paths, when
/// `PHOECORD_REGEN_CYBERPUNK` is set: for each rule, the shortest recorded path it matches.
#[test]
fn regenerate_the_recorded_paths_when_asked() {
    if std::env::var_os("PHOECORD_REGEN_CYBERPUNK").is_none() {
        return;
    }
    let sources = [
        include_str!("midnight/element-paths.txt"),
        include_str!("system24/element-paths.txt"),
        include_str!("clearvision/element-paths.txt"),
    ];
    let mut all: Vec<Vec<&str>> = sources.iter().flat_map(|text| paths(text)).collect();
    all.sort_by_key(|p| (p.len(), p.join(" > ")));
    all.dedup();
    let theme = theme();
    let elements = theme.elements.expect("an [elements] table");
    let mut kept: Vec<String> = Vec::new();
    for rule in &elements.dark.rules {
        if let Some(path) = all.iter().find(|path| matches(rule, path)) {
            let line = path.join(" > ");
            if !kept.contains(&line) {
                kept.push(line);
            }
        }
    }
    kept.sort();
    let out = format!(
        "# Element paths themes/cyberpunk.toml's selectors match, taken from the earlier ports'\n\
         # recordings (midnight/, system24/ and clearvision/element-paths.txt: Discord Phoenix\n\
         # Stable 2.0.101321 and 2.0.101652 on Windows); see theme/cyberpunk_elements.rs.\n{}\n",
        kept.join("\n")
    );
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/theme/cyberpunk/element-paths.txt"
    );
    std::fs::write(path, out).unwrap();
}
