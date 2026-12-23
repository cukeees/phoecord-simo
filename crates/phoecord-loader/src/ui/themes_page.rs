//! The **Themes** page of PhoeCord's settings section (task 2.3.24) as plain data, over 2.3.22's
//! [`super::themes`]: the local themes with the active one marked (a click is
//! [`themes::select`]), and three actions: open the themes folder, load the shipped themes that
//! are missing, import a Vencord CSS theme. No online themes.

use super::system::System;
use super::theme_schedule;
use super::themes::{self, ThemeError};
use phoecord_transport::config::Paths;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// The largest CSS theme read; Vencord themes are far smaller.
pub const MAX_CSS: u64 = 4 * 1024 * 1024;

/// The keys of the page's strings, so a test can check both languages have them.
pub const KEYS: &[&str] = &[
    "phoenix-themes-title",
    "phoenix-themes-sub",
    "phoenix-themes-active",
    "phoenix-themes-open-folder",
    "phoenix-themes-load-missing",
    "phoenix-themes-import",
    "phoenix-themes-import-pick",
    "phoenix-themes-err-too-big",
    "phoenix-themes-none",
    "phoenix-themes-note",
    "phoenix-themes-conflict",
    "phoenix-themes-schedule-title",
    "phoenix-themes-schedule-hint",
    "phoenix-themes-schedule-off",
    "phoenix-themes-schedule-time",
    "phoenix-themes-schedule-system",
    "phoenix-themes-schedule-day",
    "phoenix-themes-schedule-night",
    "phoenix-themes-schedule-day-from",
    "phoenix-themes-schedule-night-from",
    "phoenix-themes-schedule-now",
];

/// `<data>/themes`.
pub fn folder(paths: &Paths) -> PathBuf {
    paths.data.join("themes")
}

/// `theme.toml` beside `config.toml`, the file the theme hook follows.
pub fn active_file(paths: &Paths) -> PathBuf {
    crate::theme::user_theme_path(&paths.config)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    OpenFolder,
    LoadMissing,
    /// Asks for a `.css` file ([`super::file_dialog`]), then [`import_file`].
    ImportCss,
}

impl Action {
    pub const ALL: [Action; 3] = [Action::OpenFolder, Action::LoadMissing, Action::ImportCss];

    fn key(self) -> &'static str {
        match self {
            Action::OpenFolder => "phoenix-themes-open-folder",
            Action::LoadMissing => "phoenix-themes-load-missing",
            Action::ImportCss => "phoenix-themes-import",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub title: String,
    pub subtitle: String,
    pub actions: Vec<(Action, String)>,
    /// What marks the active entry.
    pub active_label: String,
    pub entries: Vec<themes::Entry>,
    pub empty: Option<String>,
    /// Under the list: PhoeCord themes need Discord's Dark or Light.
    pub note: String,
    /// Discord's colour theme paints over the active PhoeCord theme ([`super::theme_hint`]).
    pub conflict: Option<String>,
    /// The theme by the time of day.
    pub schedule: theme_schedule::View,
}

/// [`themes::seed`] the first time this run shows the folder `dir`, and again when it is gone:
/// the page is laid out on the draw thread every second, and the seeding reads every shipped font.
fn seed_once(dir: &Path) {
    static SEEDED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    let mut seeded = SEEDED.lock().unwrap_or_else(PoisonError::into_inner);
    if seeded.contains(dir) && dir.exists() {
        return;
    }
    if themes::seed(dir).is_ok() {
        seeded.insert(dir.to_path_buf());
    }
}

/// The page. The first time, when there is no themes folder, the shipped themes are written into
/// it ([`themes::seed`]); a failure there only leaves the list empty.
pub fn page(paths: &Paths, ui: &dyn Fn(&str) -> String, conflict: bool) -> Page {
    let dir = folder(paths);
    seed_once(&dir);
    let active = active_file(paths);
    let mut entries = themes::page(&dir, &active).entries;
    let schedule = theme_schedule::View::read(&paths.config, &dir);
    schedule.mark(&mut entries);
    Page {
        title: ui("phoenix-themes-title"),
        subtitle: ui("phoenix-themes-sub"),
        actions: Action::ALL.map(|a| (a, ui(a.key()))).to_vec(),
        active_label: ui("phoenix-themes-active"),
        empty: entries.is_empty().then(|| ui("phoenix-themes-none")),
        note: ui("phoenix-themes-note"),
        conflict: conflict.then(|| ui("phoenix-themes-conflict")),
        entries,
        schedule,
    }
}

/// Shows the themes folder, made when missing (with the shipped themes in it).
pub fn open_folder(paths: &Paths, system: &dyn System) -> Result<(), String> {
    let dir = folder(paths);
    themes::seed(&dir).map_err(|e| e.to_string())?;
    system.open(dir.as_os_str())
}

/// What an import saved, and what of the CSS did not carry over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Imported {
    pub id: String,
    /// CSS variables PhoeCord has no colour for.
    pub unsupported: Vec<String>,
    /// Known variables whose value is not a colour PhoeCord reads.
    pub bad: Vec<String>,
}

#[derive(Debug)]
pub enum ImportError {
    TooBig,
    Theme(ThemeError),
}

impl ImportError {
    pub fn text(&self, ui: &dyn Fn(&str) -> String) -> String {
        match self {
            ImportError::TooBig => ui("phoenix-themes-err-too-big"),
            ImportError::Theme(e) => e.to_string(),
        }
    }
}

/// The theme's name: the `@name` of a Vencord / BetterDiscord header, else the file's name.
fn css_name(css: &str, path: &Path) -> String {
    let from_header = css.lines().take(40).find_map(|l| {
        let rest = l.trim_start().trim_start_matches(['*', '/', ' ']);
        let name = rest.strip_prefix("@name")?;
        let name = name.strip_prefix([' ', '\t'])?.trim();
        (!name.is_empty()).then(|| name.chars().take(80).collect::<String>())
    });
    from_header.unwrap_or_else(|| {
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
        // `Name.theme.css` is how Vencord and BetterDiscord themes are named.
        let stem = stem.unwrap_or_else(|| "theme".into());
        stem.strip_suffix(".theme").unwrap_or(&stem).to_string()
    })
}

/// The Vencord CSS theme at `path`, saved as a new theme of the folder.
pub fn import_file(paths: &Paths, path: &Path) -> Result<Imported, ImportError> {
    use std::io::Read;
    let io = |e: std::io::Error| ImportError::Theme(ThemeError::Io(e));
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(io)?
        .take(MAX_CSS + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > MAX_CSS {
        return Err(ImportError::TooBig);
    }
    let css = String::from_utf8_lossy(&bytes);
    let dir = folder(paths);
    // Before the import makes the folder, so a first run still gets the shipped themes.
    themes::seed(&dir).map_err(ImportError::Theme)?;
    let (id, unsupported, bad) =
        themes::import(&dir, &css, &css_name(&css, path)).map_err(ImportError::Theme)?;
    Ok(Imported {
        id,
        unsupported,
        bad,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::system::fake::Fake;

    fn ui(key: &str) -> String {
        format!("<{key}>")
    }

    fn fixture() -> (tempfile::TempDir, Paths) {
        let t = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: t.path().join("cfg").join("config.toml"),
            data: t.path().join("data"),
        };
        std::fs::create_dir_all(t.path().join("cfg")).unwrap();
        (t, paths)
    }

    /// Every layout of the page read the shipped fonts (megabytes) on the draw thread. A font
    /// changed after the first one shows whether they are read again.
    #[test]
    fn the_folder_is_seeded_once_and_again_when_it_is_gone() {
        let (_t, paths) = fixture();
        let dir = folder(&paths);
        seed_once(&dir);
        let font = dir.join(themes::SHIPPED_FILES[0].0);
        std::fs::write(&font, "changed").unwrap();
        seed_once(&dir);
        assert_eq!(std::fs::read(&font).unwrap(), b"changed");
        std::fs::remove_dir_all(&dir).unwrap();
        seed_once(&dir);
        assert_eq!(std::fs::read(&font).unwrap(), themes::SHIPPED_FILES[0].1);
    }

    #[test]
    fn a_fresh_install_lists_the_shipped_themes_and_a_click_marks_one() {
        let (_t, paths) = fixture();
        let p = page(&paths, &ui, false);
        assert_eq!(p.entries.len(), themes::SHIPPED.len());
        assert!(p.empty.is_none());
        assert_eq!(p.actions.len(), 3);
        themes::select(&folder(&paths), "light", &active_file(&paths)).unwrap();
        let p = page(&paths, &ui, false);
        let active: Vec<&str> = p
            .entries
            .iter()
            .filter(|e| e.active)
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(active, ["light"]);
    }

    #[test]
    fn a_deleted_shipped_theme_comes_back_only_on_request() {
        let (_t, paths) = fixture();
        page(&paths, &ui, false);
        std::fs::remove_file(folder(&paths).join("light.toml")).unwrap();
        assert_eq!(
            page(&paths, &ui, false).entries.len(),
            themes::SHIPPED.len() - 1
        );
        assert_eq!(themes::load_missing(&folder(&paths)).unwrap(), ["light"]);
    }

    #[test]
    fn open_folder_shows_the_themes_folder() {
        let (_t, paths) = fixture();
        let system = Fake::default();
        open_folder(&paths, &system).unwrap();
        assert!(folder(&paths).join("default.toml").is_file());
        assert_eq!(
            *system.opened.borrow(),
            [folder(&paths).to_string_lossy().into_owned()]
        );
    }

    #[test]
    fn a_css_file_is_imported_under_its_header_name_or_file_name() {
        let (t, paths) = fixture();
        let css = "/**\n * @name Night Sky\n */\n:root { --background-primary: #202225; }\n";
        let file = t.path().join("whatever.css");
        std::fs::write(&file, css).unwrap();
        assert_eq!(import_file(&paths, &file).unwrap().id, "night-sky");
        let file = t.path().join("Dusk.theme.css");
        std::fs::write(&file, ":root { --background-primary: #111111; }").unwrap();
        assert_eq!(import_file(&paths, &file).unwrap().id, "dusk");
        assert_eq!(
            page(&paths, &ui, false).entries.len(),
            themes::SHIPPED.len() + 2
        );
    }

    #[test]
    fn a_css_file_with_nothing_usable_or_too_big_is_refused() {
        let (t, paths) = fixture();
        let file = t.path().join("a.css");
        std::fs::write(&file, ".x { color: red; }").unwrap();
        assert!(matches!(
            import_file(&paths, &file),
            Err(ImportError::Theme(ThemeError::NothingImported))
        ));
        std::fs::write(&file, vec![b' '; MAX_CSS as usize + 1]).unwrap();
        assert!(matches!(
            import_file(&paths, &file),
            Err(ImportError::TooBig)
        ));
    }

    #[test]
    fn the_page_always_carries_the_note_and_the_conflict_only_when_asked() {
        let (_t, paths) = fixture();
        let calm = page(&paths, &ui, false);
        assert_eq!(calm.note, "<phoenix-themes-note>");
        assert_eq!(calm.conflict, None);
        let clash = page(&paths, &ui, true);
        assert_eq!(clash.conflict.as_deref(), Some("<phoenix-themes-conflict>"));
    }

    #[test]
    fn every_string_of_the_page_is_in_every_language() {
        for lang in ["en", "ru", "pl", "es", "tr"] {
            let tr = phoecord_i18n::Localizer::new(lang);
            for key in KEYS {
                assert!(tr.try_t(key).is_some(), "{lang}: {key} missing");
            }
        }
    }
}
