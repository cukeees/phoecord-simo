//! The built-in ClearVision theme (`themes/clearvision.toml`): it reads with no problem, its
//! background is ClearVision's own picture by link, and every selector in its `[elements]`
//! matches an element path recorded on a live client.
//!
//! The paths are `clearvision/element-paths.txt`, matched as for Midnight
//! ([`super::midnight_elements`]). `PHOECORD_ELEMENT_IDS=<element-ids.json>
//! PHOECORD_REGEN_CLEARVISION=1 cargo test` writes the paths a recording holds for the rules
//! again; the lines after the generated part are kept.

use super::midnight_elements::{matches, paths};
use super::{Picture, Theme};

const CLEARVISION_TOML: &str = include_str!("../../../../themes/clearvision.toml");
const PATHS: &str = include_str!("clearvision/element-paths.txt");
/// The line that starts the hand-written part of [`PATHS`].
const BY_HAND: &str = "# Added by hand";

fn theme() -> Theme {
    let (theme, problems) =
        Theme::from_toml(CLEARVISION_TOML, "clearvision").expect("clearvision.toml");
    assert!(problems.is_empty(), "{problems:?}");
    theme
}

#[test]
fn clearvision_reads_with_no_problem() {
    let theme = theme();
    assert_eq!(theme.name, "ClearVision");
    assert_eq!(
        theme.background.expect("a [background]").image,
        Picture::Url("https://clearvision.github.io/images/sapphire.jpg".into())
    );
    // The window's own surfaces are see-through, so the picture shows.
    for token in [
        "background-base-low",
        "background-base-lower",
        "background-base-lowest",
    ] {
        assert_eq!(theme.colors[token].a, 0.0, "{token}");
    }
    let elements = theme.elements.expect("an [elements] table");
    assert!(elements.problems.is_empty(), "{:?}", elements.problems);
    assert!(
        elements.dark.rules.len() > 25,
        "{}",
        elements.dark.rules.len()
    );
}

#[test]
fn every_clearvision_selector_matches_a_recorded_path() {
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

/// Writes `clearvision/element-paths.txt` from the recording `PHOECORD_ELEMENT_IDS` names, when
/// `PHOECORD_REGEN_CLEARVISION` is set: for each rule, the shortest recorded path it matches; the
/// hand-written lines (from [`BY_HAND`] on) are kept.
#[test]
fn regenerate_the_recorded_paths_when_asked() {
    let (Some(_), Some(json)) = (
        std::env::var_os("PHOECORD_REGEN_CLEARVISION"),
        std::env::var_os("PHOECORD_ELEMENT_IDS"),
    ) else {
        return;
    };
    let text = std::fs::read_to_string(json).expect("the recording");
    let dump: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    let build = dump["build"].as_str().unwrap_or("?").to_owned();
    let mut all: Vec<Vec<String>> = dump["elements"]
        .as_array()
        .expect("elements")
        .iter()
        .filter_map(|e| {
            e["path"].as_array().map(|p| {
                p.iter()
                    .filter_map(|n| n.as_str().map(str::to_owned))
                    .collect()
            })
        })
        .collect();
    all.sort_by_key(|p: &Vec<String>| (p.len(), p.join(" > ")));
    let theme = theme();
    let elements = theme.elements.expect("an [elements] table");
    let mut kept: Vec<String> = Vec::new();
    for rule in &elements.dark.rules {
        let found = all.iter().find(|path| {
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            matches(rule, &path)
        });
        if let Some(path) = found {
            let line = path.join(" > ");
            if !kept.contains(&line) {
                kept.push(line);
            }
        }
    }
    kept.sort();
    let by_hand = PATHS
        .find(BY_HAND)
        .map_or(String::new(), |at| PATHS[at..].replace('\r', ""));
    let out = format!(
        "# Element paths recorded on Discord Phoenix Stable {build} (phoecord theme elements dump)\n\
         # that themes/clearvision.toml's selectors match; see theme/clearvision_elements.rs.\n{}\n{by_hand}",
        kept.join("\n")
    );
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/theme/clearvision/element-paths.txt"
    );
    std::fs::write(path, out).unwrap();
}
