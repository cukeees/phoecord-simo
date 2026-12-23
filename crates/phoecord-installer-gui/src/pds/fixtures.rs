//! The port against PDSTheme itself: the expected files in `tests/pds/expected/` were written
//! by PDSTheme's own Python (`scripts/pds_fixtures.py`) from the inputs in `tests/pds/inputs/`.
//! Paths inside the inputs are relative to the crate, the working folder of `cargo test`.

use super::cssgen::{build_css, derive, qt_color};
use super::model::{Project, Settings};
use super::presets::PRESETS;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pds")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Equal strings, or a panic naming the first line that differs.
fn assert_same(what: &str, got: &str, want: &str) {
    if got == want {
        return;
    }
    let (g, w): (Vec<_>, Vec<_>) = (got.lines().collect(), want.lines().collect());
    let line = g
        .iter()
        .zip(&w)
        .position(|(a, b)| a != b)
        .unwrap_or(g.len().min(w.len()));
    panic!(
        "{what}: differs from PDSTheme at line {}\n  port:      {:?}\n  PDSTheme:  {:?}\n  ({} vs {} lines)",
        line + 1,
        g.get(line),
        w.get(line),
        g.len(),
        w.len()
    );
}

/// The cases: every `inputs/<case>.pds.json`.
fn cases() -> Vec<(String, PathBuf)> {
    let mut out: Vec<_> = std::fs::read_dir(dir().join("inputs"))
        .expect("tests/pds/inputs")
        .map(|e| e.expect("dir entry").path())
        .filter_map(|p| {
            let name = p
                .file_name()?
                .to_str()?
                .strip_suffix(".pds.json")?
                .to_string();
            Some((name, p))
        })
        .collect();
    out.sort();
    assert!(out.len() >= 5, "the inputs are missing");
    out
}

fn expected(name: &str) -> String {
    read(&dir().join("expected").join(name))
}

fn ui_fixture() -> Value {
    serde_json::from_str(&expected("ui.json")).expect("ui.json")
}

fn assert_ui(case: &str, s: &Settings, ui: &Value) {
    let want = &ui[case];
    let derived = derive(s);
    let entries = derived.entries();
    assert_eq!(
        want.as_object().map(|o| o.len()),
        Some(entries.len()),
        "{case}: surfaces"
    );
    for (name, shade) in entries {
        assert_eq!(
            Some(qt_color(shade).as_str()),
            want[name].as_str(),
            "{case}: preview colour {name}"
        );
    }
}

#[test]
fn every_preset_gives_pdsthemes_css() {
    let ui = ui_fixture();
    for p in &PRESETS {
        let mut s = Settings::default();
        p.apply(&mut s);
        let case = format!("preset-{}", p.key);
        assert_same(&case, &build_css(&s), &expected(&format!("{case}.css")));
        assert_ui(&case, &s, &ui);
    }
}

#[test]
fn every_project_gives_pdsthemes_css() {
    let ui = ui_fixture();
    for (case, path) in cases() {
        let project = Project::from_json(&read(&path)).expect(&case);
        assert_same(
            &case,
            &build_css(&project.settings),
            &expected(&format!("{case}.css")),
        );
        assert_ui(&case, &project.settings, &ui);
    }
}

/// A file PDSTheme saved opens, saves back byte for byte and gives the same CSS again.
#[test]
fn pdstheme_saved_files_round_trip() {
    for (case, _) in cases() {
        let saved = expected(&format!("{case}.saved.pds.json"));
        let project = Project::from_json(&saved).expect(&case);
        let written = project.to_json();
        assert_same(&format!("{case} saved"), &written, &saved);
        let again = Project::from_json(&written).expect(&case);
        assert_eq!(again, project, "{case}: reopened");
        assert_same(
            &format!("{case} reopened"),
            &build_css(&again.settings),
            &expected(&format!("{case}.css")),
        );
    }
}

/// Saving an input writes what PDSTheme writes for the known settings, plus the unknown fields.
#[test]
fn saving_matches_pdstheme_and_keeps_unknown_fields() {
    for (case, path) in cases() {
        let input: Value = serde_json::from_str(&read(&path)).expect(&case);
        let project = Project::from_json(&read(&path)).expect(&case);
        let ours: Value = serde_json::from_str(&project.to_json()).expect(&case);
        let theirs: Value =
            serde_json::from_str(&expected(&format!("{case}.saved.pds.json"))).expect(&case);

        // Known settings: exactly PDSTheme's.
        for (key, want) in theirs["settings"].as_object().expect("settings") {
            assert_eq!(&ours["settings"][key], want, "{case}: {key}");
        }
        // Unknown ones: kept as they were, inside `settings` and at the top.
        let known = theirs["settings"].as_object().expect("settings");
        for (key, value) in input["settings"].as_object().expect("settings") {
            if !known.contains_key(key) {
                assert_eq!(&ours["settings"][key], value, "{case}: unknown {key} kept");
            }
        }
        for (key, value) in input.as_object().expect("top") {
            if !matches!(key.as_str(), "app" | "format" | "settings") {
                assert_eq!(&ours[key], value, "{case}: unknown top-level {key} kept");
            }
        }
        // With nothing unknown the file is PDSTheme's byte for byte.
        if project.unknown_settings().is_empty() && project.unknown_top().is_empty() {
            assert_same(
                &format!("{case} save"),
                &project.to_json(),
                &expected(&format!("{case}.saved.pds.json")),
            );
        }
    }
    let messy = Project::from_json(&read(&dir().join("inputs/messy-values.pds.json"))).unwrap();
    assert!(messy.unknown_settings().contains_key("futureSetting"));
    assert!(messy.unknown_top().contains_key("exportedBy"));
    let reopened = Project::from_json(&messy.to_json()).unwrap();
    assert_eq!(
        reopened, messy,
        "unknown fields survive a second round trip"
    );
}

#[test]
fn not_a_project_is_refused() {
    assert!(Project::from_json("not json").is_err());
    assert!(Project::from_json("[]").is_err());
    assert!(Project::from_json(r#"{"settings": 5}"#).is_err());
    assert!(Project::from_json(r#"{"app": "PDSTheme"}"#).is_err());
}
