//! Midnight, system24, ClearVision and Cyberpunk held to Stable 2.0.101989, which lays some of the
//! client out differently from the builds their rules were written on: the `SurfaceFill` containers
//! are gone, so their siblings' `:nth-child` places moved, and the Friends header has no ID of its
//! own. A rule that matches nothing does no harm; one that now matches another element does, so
//! the places that moved are held to the selectors meant for them.
//!
//! `builtin_101989/element-paths.txt` holds the paths the four themes' selectors match in
//! recordings made on Windows (`phoecord theme elements dump`: the channel view and settings,
//! popouts, the pickers, pins), matched as for Midnight (see `midnight_elements.rs`). The
//! recordings were made under Modern Glass, so an element it hides may be missing.
//! `PHOECORD_ELEMENT_IDS=<a.json;b.json> PHOECORD_REGEN_101989=1 cargo test` writes the file again
//! (`:` separates the files off Windows).

use super::Theme;
use super::elements::props::Prop;
use super::elements::rules::Rule;
use super::elements::selector::Target;
use super::midnight_elements::{matches, matches_last, paths};

pub(super) const PATHS: &str = include_str!("builtin_101989/element-paths.txt");

/// The server's name, the arrow beside it and the invite button's icon over a banner. Discord puts
/// the box of each in one more there, behind a layer of blurred dark copies of it: read in
/// 2.0.101989's code, as the recordings have no banner (2.0.101652's has the name at this place).
pub(super) const OVER_BANNER: &str = "
guild-header > div:nth-child(2) > div:nth-child(2) > div:nth-child(2) > mana_gpui::components::text::Text > div
guild-header > div:nth-child(3) > div:nth-child(2)
guild-header-invite > div > div:nth-child(2)
";

const THEMES: [(&str, &str); 4] = [
    ("midnight", include_str!("../../../../themes/midnight.toml")),
    ("system24", include_str!("../../../../themes/system24.toml")),
    (
        "clearvision",
        include_str!("../../../../themes/clearvision.toml"),
    ),
    (
        "cyberpunk",
        include_str!("../../../../themes/cyberpunk.toml"),
    ),
];

/// Each theme's selectors with no path on 2.0.101989: those for older builds' `SurfaceFill`s and
/// Friends header, and those for what the recordings did not visit (a thread, a forum, a DM's
/// profile, a server with a banner or still to be joined, someone typing, new messages, embeds,
/// the APP and OFFICIAL tags).
const UNMATCHED: [(&str, &str); 4] = [
    (
        "midnight",
        "
#app-body > div:not([id]) > div:not([id]) > SurfaceFill > div,
#rail-nav > div:not([id]) > SurfaceFill > div, #rail-nav > SurfaceFill > div,
#sidebar-nav > SurfaceFill > div, #user-panels > SurfaceFill > div,
#friends-header, #dm-profile-aside, #embed-article-*, #phoecord-spotify-card,
#guild-header > div:nth-child(2) > div:nth-child(2) > div:nth-child(2) > Text > div,
#guild-header > div:nth-child(3) > div:nth-child(2) svg,
#guild-header-invite > div > div:nth-child(2) svg
",
    ),
    (
        "system24",
        "
#rail-nav > div:not([id]) > SurfaceFill > div, #rail-nav > SurfaceFill > div,
#sidebar-nav > SurfaceFill > div, #user-panels > SurfaceFill > div,
#app-body > div:not([id]) > div:not([id]) > SurfaceFill > div,
#sidebar-nav > div > div:not([id]),
#friends-header, #friends-header::before, #friends-header::after, #friends-header:hover,
#forum-page, #forum-page::before, #forum-page::after, #forum-page:hover,
#thread-header, #thread-header::before, #thread-header::after, #thread-header:hover,
#thread-pane, #dm-profile-aside, #dm-profile-aside:hover, #side-panel-dm-profile,
#user-panels > div[id]:not(#account-row) > div,
#app-body > div > div > div > div:not([id]) > div:not([id]):nth-child(2),
#typing-row, #member-app-tag, #dm-official, #member-app-tag svg, #dm-official svg,
PendingGuildMemberNotice > div, #new-messages-bar-controls, #new-messages-bar-controls::box,
#mark-as-read:hover,
#guild-header > div:nth-child(2) > div:nth-child(2) > div:nth-child(2) > Text > div,
#guild-header-invite > div > div:nth-child(2) svg
",
    ),
    (
        "clearvision",
        "
#app-body > div:not([id]) > div:not([id]) > SurfaceFill > div,
#rail-nav > div:not([id]) > SurfaceFill > div, #rail-nav > SurfaceFill > div,
#sidebar-nav > SurfaceFill > div, #user-panels > SurfaceFill > div,
#friends-header, #dm-profile-aside
",
    ),
    (
        "cyberpunk",
        "
#user-panels > SurfaceFill > div, #friends-header, #dm-profile-aside, #embed-article-*,
#new-messages-bar-controls::box
",
    ),
];

/// The rail's three layers and the empty slot of the typing row: what was recorded at each place,
/// and the container selectors of each theme that are meant for it.
const MOVED: [(&str, [&str; 4]); 4] = [
    // The scrollbar's strip.
    (
        "app-body > div > rail-nav > div:nth-child(2)",
        [
            "#rail-nav > div:not([id]), #rail-nav > div:nth-child(2):not([id])",
            "#rail-nav > div:nth-child(2):not([id])",
            "#rail-nav > div:not([id])",
            "",
        ],
    ),
    // A full-size layer.
    (
        "app-body > div > rail-nav > div:nth-child(3)",
        [
            "#rail-nav > div:not([id])",
            "#rail-nav > div:nth-child(3):not([id])",
            "#rail-nav > div:not([id])",
            "",
        ],
    ),
    // The bottom fade.
    (
        "app-body > div > rail-nav > div:nth-child(4)",
        [
            "#rail-nav > div:not([id]), #rail-nav > div:nth-child(4):not([id])",
            "#rail-nav > div:nth-child(4):not([id])",
            "#rail-nav > div:not([id])",
            "",
        ],
    ),
    // The typing row's slot: no theme styles it (system24 moves #typing-row inside it).
    (
        "app-body > div > chat-pane > div:nth-child(3) > composer-area > div:nth-child(3)",
        ["", "", "", ""],
    ),
];

fn rules(name: &str, text: &str) -> Vec<Rule> {
    let (theme, problems) = Theme::from_toml(text, name).expect("a theme");
    assert!(problems.is_empty(), "{name}: {problems:?}");
    let elements = theme.elements.expect("an [elements] table");
    assert!(elements.problems.is_empty(), "{:?}", elements.problems);
    elements.dark.rules.clone()
}

/// The names a selector's `Debug` form spells as bytes, for a readable failure.
fn names(selector: &str) -> String {
    selector
        .split("Pattern([")
        .skip(1)
        .filter_map(|rest| rest.split_once("])"))
        .map(|(bytes, _)| {
            let bytes: Vec<u8> = bytes.split(", ").filter_map(|b| b.parse().ok()).collect();
            String::from_utf8_lossy(&bytes).into_owned()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The selectors of a list, as the reader makes them (`Debug`, which is what a test can compare).
fn selectors(list: &str) -> Vec<Rule> {
    if list.trim().is_empty() {
        return Vec::new();
    }
    // `::box` takes no `color`, the other targets take it (and a container then gets the rules
    // for its text and icons too, as a theme's `color` would make them).
    let css: String = list
        .split(',')
        .map(str::trim)
        .map(|s| match s.ends_with("::box") {
            true => format!("{s} {{ background: #000; }}\n"),
            false => format!("{s} {{ color: #fff; }}\n"),
        })
        .collect();
    let toml = format!("[elements]\ncss = '''\n{css}'''\n");
    rules("list", &toml)
}

fn debug(rule: &Rule) -> String {
    format!("{:?}", rule.selector)
}

#[test]
fn every_selector_matches_2_0_101989_or_is_listed() {
    let recorded = paths(PATHS);
    for ((name, text), (of, list)) in THEMES.into_iter().zip(UNMATCHED) {
        assert_eq!(name, of);
        let listed: Vec<String> = selectors(list).iter().map(debug).collect();
        let mut wrong: Vec<String> = Vec::new();
        for rule in rules(name, text) {
            let selector = format!("{:?}", rule.selector);
            let found = recorded.iter().any(|path| matches(&rule, path));
            if found == listed.contains(&selector) {
                wrong.push(format!("matched: {found}, {}", names(&selector)));
            }
        }
        assert!(wrong.is_empty(), "{name}: {wrong:#?}");
    }
}

#[test]
fn the_places_that_moved_get_their_own_rules_only() {
    for (path, wanted) in MOVED {
        let path: Vec<&str> = path.split(" > ").collect();
        for ((name, text), list) in THEMES.into_iter().zip(wanted) {
            let mut hit: Vec<String> = rules(name, text)
                .iter()
                .filter(|rule| rule.target() == Target::Div && matches_last(rule, &path))
                .map(|rule| format!("{:?}", rule.selector))
                .collect();
            hit.sort();
            hit.dedup();
            let mut meant: Vec<String> = selectors(list)
                .iter()
                .filter(|rule| rule.target() == Target::Div)
                .map(debug)
                .collect();
            meant.sort();
            assert_eq!(hit, meant, "{name}: {path:?}");
        }
    }
}

/// The server's name over a banner ([`OVER_BANNER`]) is in `white`: the themes where that is dark
/// colour the name there, not its copies, and leave the name without a banner alone.
#[test]
fn the_name_over_a_banner_is_light_where_white_is_dark() {
    const TEXT: &str = "mana_gpui::components::text::Text > div";
    let row = "guild-header > div:nth-child(2) > div:nth-child(2)";
    let name = format!("{row} > div:nth-child(2) > {TEXT}");
    let copy =
        format!("{row} > div:nth-child(1) > guild-header-name-shadow > div:nth-child(1) > {TEXT}");
    let plain = format!("{row} > {TEXT}");
    assert!(OVER_BANNER.lines().any(|line| line == name));
    for (theme, text) in THEMES {
        let dark = text.lines().any(|line| line.starts_with("white = "));
        assert_eq!(dark, ["midnight", "system24"].contains(&theme), "{theme}");
        let rules = rules(theme, text);
        let hit = |path: &str| {
            let path: Vec<&str> = path.split(" > ").collect();
            rules.iter().any(|rule| {
                rule.target() == Target::Div
                    && rule
                        .props
                        .iter()
                        .any(|prop| matches!(prop, Prop::TextColor(_)))
                    && matches_last(rule, &path)
            })
        };
        assert_eq!(hit(&name), dark, "{theme}");
        assert!(!hit(&copy) && !hit(&plain), "{theme}");
    }
}

/// Writes `builtin_101989/element-paths.txt` from the recordings `PHOECORD_ELEMENT_IDS` names,
/// when `PHOECORD_REGEN_101989` is set: for each rule, the shortest recorded path it matches.
#[test]
fn regenerate_the_recorded_paths_when_asked() {
    let (Some(_), Some(files)) = (
        std::env::var_os("PHOECORD_REGEN_101989"),
        std::env::var_os("PHOECORD_ELEMENT_IDS"),
    ) else {
        return;
    };
    let mut all: Vec<Vec<String>> = Vec::new();
    for file in std::env::split_paths(&files) {
        let text = std::fs::read_to_string(file).expect("a recording");
        let dump: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(dump["build"].as_str(), Some("2.0.101989"));
        all.extend(
            dump["elements"]
                .as_array()
                .expect("elements")
                .iter()
                .filter_map(|e| Some(e["path"].as_array()?.iter().filter_map(|n| n.as_str())))
                .map(|p| p.map(str::to_owned).collect()),
        );
    }
    all.sort_by_key(|p: &Vec<String>| (p.len(), p.join(" > ")));
    let mut wanted: Vec<Rule> = Vec::new();
    for (name, text) in THEMES {
        wanted.extend(rules(name, text));
    }
    let mut kept: Vec<String> = wanted
        .iter()
        .filter_map(|rule| {
            all.iter().find(|path| {
                let path: Vec<&str> = path.iter().map(String::as_str).collect();
                matches(rule, &path)
            })
        })
        .map(|path| path.join(" > "))
        .chain(MOVED.map(|(path, _)| path.to_owned()))
        .collect();
    kept.sort();
    kept.dedup();
    let out = format!(
        "# Element paths recorded on Discord Phoenix Stable 2.0.101989 on Windows (phoecord theme\n\
         # elements dump, 2026-12-22) that the selectors of midnight, system24, clearvision and\n\
         # cyberpunk.toml match; see theme/builtin_101989.rs.\n{}\n",
        kept.join("\n")
    );
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/theme/builtin_101989/element-paths.txt"
    );
    std::fs::write(path, out).unwrap();
}
