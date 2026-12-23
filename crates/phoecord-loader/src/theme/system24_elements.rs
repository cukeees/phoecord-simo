//! The built-in system24 theme's `[elements]` (`themes/system24.toml`): it reads with no problem,
//! and every selector in it matches an element path recorded on a live client.
//!
//! The paths are `system24/element-paths.txt`: those of an element ID recording made on Stable
//! 2.0.101652 on Windows (`phoecord theme elements dump`, 2026-12-18) that the theme's selectors
//! match, written as Midnight's are (see `midnight_elements.rs`).
//! `PHOECORD_ELEMENT_IDS=<element-ids.json> PHOECORD_REGEN_SYSTEM24=1 cargo test` writes the file
//! again from a whole recording.

use super::Theme;
use super::midnight_elements::{matches, paths};

const SYSTEM24_TOML: &str = include_str!("../../../../themes/system24.toml");
const PATHS: &str = include_str!("system24/element-paths.txt");

/// Selectors of the theme for views the recording did not visit (it is not a full one): a forum
/// and a thread, an open server folder, someone typing, an app or an official account in the
/// lists, a server still to be joined, the invite button over a banner, the new-messages bar's
/// button, the user panel's quest card or voice block; and the Friends header, recorded on Stable
/// 2.0.101321 (Midnight's paths) but not in this recording. Each is held to the reader, not to a path.
const NOT_RECORDED: &str = "
#forum-page, #thread-header, #thread-pane, #friends-header, #folder-items, #typing-row,
#member-app-tag, #dm-official, #mark-as-read,
#forum-page::before, #thread-header::before, #friends-header::before,
#forum-page::after, #thread-header::after, #friends-header::after,
#member-app-tag svg, #dm-official svg,
PendingGuildMemberNotice > div,
#guild-header-invite > div > div:nth-child(2) svg,
#user-panels > div[id]:not(#account-row) > div,
#app-body > div > div > div > div:not([id]) > div:not([id]):nth-child(2)
";

/// The selectors of [`NOT_RECORDED`], as the reader makes them (`Debug`, which is what a test
/// can compare), with a `color` so a container's extra rules for its text and icons are made too.
fn not_recorded() -> Vec<String> {
    let toml = format!("[elements]\ncss = '''\n{NOT_RECORDED} {{ color: #fff; }}\n'''\n");
    let (theme, _) = Theme::from_toml(&toml, "x").unwrap();
    let elements = theme.elements.expect("rules");
    assert!(elements.problems.is_empty(), "{:?}", elements.problems);
    elements
        .dark
        .rules
        .iter()
        .map(|rule| format!("{:?}", rule.selector))
        .collect()
}

fn theme() -> Theme {
    let (theme, problems) = Theme::from_toml(SYSTEM24_TOML, "system24").expect("system24.toml");
    assert!(problems.is_empty(), "{problems:?}");
    theme
}

#[test]
fn system24_elements_read_with_no_problem() {
    let theme = theme();
    let elements = theme.elements.expect("an [elements] table");
    assert!(elements.problems.is_empty(), "{:?}", elements.problems);
    assert!(
        elements.dark.rules.len() > 60,
        "{}",
        elements.dark.rules.len()
    );
    // DM Mono in its two weights, standing for Discord's main and code families.
    assert!(
        elements.faces.iter().any(|face| face.family == "gg sans"),
        "{:?}",
        elements.faces
    );
}

#[test]
fn every_system24_selector_matches_a_recorded_path() {
    let theme = theme();
    let elements = theme.elements.expect("an [elements] table");
    let mut recorded = paths(PATHS);
    assert!(!recorded.is_empty());
    recorded.extend(paths(super::builtin_101989::PATHS));
    let exempt = not_recorded();
    let unmatched: Vec<String> = elements
        .dark
        .rules
        .iter()
        .filter(|rule| !exempt.contains(&format!("{:?}", rule.selector)))
        .filter(|rule| !recorded.iter().any(|path| matches(rule, path)))
        .map(|rule| format!("{:?}", rule.selector))
        .collect();
    assert!(unmatched.is_empty(), "no recorded path for {unmatched:#?}");
}

/// Writes `system24/element-paths.txt` from the recording `PHOECORD_ELEMENT_IDS` names, when
/// `PHOECORD_REGEN_SYSTEM24` is set: for each rule, the shortest recorded path it matches.
#[test]
fn regenerate_the_recorded_paths_when_asked() {
    let (Some(_), Some(json)) = (
        std::env::var_os("PHOECORD_REGEN_SYSTEM24"),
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
    let out = format!(
        "# Element paths recorded on Discord Phoenix Stable {build} on Windows (phoecord theme\n\
         # elements dump, 2026-12-18) that themes/system24.toml's selectors match; see\n\
         # theme/system24_elements.rs.\n{}\n",
        kept.join("\n")
    );
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/theme/system24/element-paths.txt"
    );
    std::fs::write(path, out).unwrap();
}
