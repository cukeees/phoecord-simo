//! The **PhoeCord** page of PhoeCord's settings section (task 2.3.24) as plain data: quick
//! actions and PhoeCord's own settings from `config.toml`.
//!
//! Only settings that are safe to change from inside the client are here: the language, the
//! upstream proxy and `[phoenix] full_ready`. `listen` and `intercept` stay in the file (they
//! decide what the proxy opens up), and so do `[phoenix] also_inject` (DLLs loaded into the
//! client), `clients` (paths of this computer) and `[phoenix] transport` (for debugging).
//!
//! An [`Edit`] is checked and written the way the Plugins tab writes its edits
//! ([`super::settings`]): [`engine_commit`] in an in-process launch, [`file_commit`] on the proxy
//! transport. A [`QuickAction`] runs with [`run`].

use super::settings::persist_file;
use super::system::{RestartError, System};
use phoecord_transport::config::{Config, Paths, PhoenixTransport, upstream_is_valid};
use std::path::Path;

/// Where PhoeCord's source code is.
pub const SOURCE_URL: &str = env!("CARGO_PKG_REPOSITORY");

/// The community Discord (the README's invite), from the page's banner.
pub const COMMUNITY_URL: &str = "https://discord.gg/dV3pVd2aDY";

/// The languages PhoeCord has strings for, each named in itself.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("ru", "Русский"),
    ("pl", "Polski"),
    ("es", "Español"),
    ("tr", "Türkçe"),
];

/// The keys of the page's strings, so a test can check both languages have them.
pub const KEYS: &[&str] = &[
    "phoenix-pc-title",
    "phoenix-pc-sub",
    "phoenix-pc-actions",
    "phoenix-pc-open-folder",
    "phoenix-pc-restart",
    "phoenix-pc-source",
    "phoenix-pc-banner-title",
    "phoenix-pc-banner-body",
    "phoenix-pc-star",
    "phoenix-pc-community",
    "phoenix-pc-settings",
    "phoenix-pc-language",
    "phoenix-pc-language-system",
    "phoenix-pc-upstream",
    "phoenix-pc-upstream-hint",
    "phoenix-pc-full-ready",
    "phoenix-pc-full-ready-hint",
    "phoenix-pc-analytics",
    "phoenix-pc-analytics-hint",
    "phoenix-pc-updates",
    "phoenix-pc-updates-hint",
    "phoenix-pc-transport",
    "phoenix-pc-transport-hint",
    "phoenix-pc-transport-auto",
    "phoenix-pc-transport-proxy",
    "phoenix-pc-transport-in-process",
    "phoenix-pc-needs-restart",
    "phoenix-pc-err-language",
    "phoenix-pc-err-upstream",
    "phoenix-pc-err-open",
    "phoenix-pc-err-no-launcher",
    "phoenix-pc-err-restart",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuickAction {
    OpenSettingsFolder,
    RestartDiscord,
    SourceCode,
    /// The repository, from the banner's "Star on GitHub" (its own press: the tile is another).
    Star,
    /// The community Discord, from the banner only (not one of [`QuickAction::ALL`]'s tiles).
    Community,
}

impl QuickAction {
    pub const ALL: [QuickAction; 3] = [
        QuickAction::OpenSettingsFolder,
        QuickAction::RestartDiscord,
        QuickAction::SourceCode,
    ];

    fn key(self) -> &'static str {
        match self {
            QuickAction::OpenSettingsFolder => "phoenix-pc-open-folder",
            QuickAction::RestartDiscord => "phoenix-pc-restart",
            QuickAction::SourceCode => "phoenix-pc-source",
            QuickAction::Star => "phoenix-pc-star",
            QuickAction::Community => "phoenix-pc-community",
        }
    }
}

/// Why a quick action did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionError {
    Open(String),
    Restart(RestartError),
}

impl ActionError {
    pub fn text(&self, ui: &dyn Fn(&str) -> String) -> String {
        match self {
            ActionError::Open(why) => format!("{} ({why})", ui("phoenix-pc-err-open")),
            ActionError::Restart(RestartError::NoLauncher) => ui("phoenix-pc-err-no-launcher"),
            ActionError::Restart(RestartError::Failed(why)) => {
                format!("{} ({why})", ui("phoenix-pc-err-restart"))
            }
        }
    }
}

/// The folder that holds `config.toml` and `theme.toml`.
pub fn settings_folder(paths: &Paths) -> &Path {
    paths.config.parent().unwrap_or(&paths.data)
}

/// Does what `action` says.
pub fn run(action: QuickAction, paths: &Paths, system: &dyn System) -> Result<(), ActionError> {
    match action {
        QuickAction::OpenSettingsFolder => {
            let folder = settings_folder(paths);
            std::fs::create_dir_all(folder).map_err(|e| ActionError::Open(e.to_string()))?;
            system.open(folder.as_os_str()).map_err(ActionError::Open)
        }
        QuickAction::RestartDiscord => system.restart_client().map_err(ActionError::Restart),
        QuickAction::SourceCode | QuickAction::Star => {
            system.open(SOURCE_URL.as_ref()).map_err(ActionError::Open)
        }
        QuickAction::Community => system
            .open(COMMUNITY_URL.as_ref())
            .map_err(ActionError::Open),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Language,
    Upstream,
    FullReady,
    /// `[phoenix] no_expiry`.
    NoExpiry,
    /// NoTrack on or off: Vencord's "Block Discord Analytics".
    Analytics,
    /// `[update] auto`, as the installer window's switch.
    AutoUpdate,
    /// `[phoenix] transport`.
    Transport,
}

/// The transports the page offers, in its order, with their strings.
pub const TRANSPORTS: [(PhoenixTransport, &str); 3] = [
    (PhoenixTransport::Auto, "phoenix-pc-transport-auto"),
    (PhoenixTransport::Proxy, "phoenix-pc-transport-proxy"),
    (
        PhoenixTransport::InProcess,
        "phoenix-pc-transport-in-process",
    ),
];

/// Whether automatic updates are on: `[update] auto` in `config.toml`, on unless set off (the
/// installer's `update::auto_enabled`, read the same way).
pub fn auto_update(config: &Config) -> bool {
    config
        .extra
        .get("update")
        .and_then(|u| u.as_table())
        .and_then(|u| u.get("auto"))
        .and_then(|a| a.as_bool())
        .unwrap_or(true)
}

fn set_auto_update(config: &mut Config, on: bool) {
    let update = config
        .extra
        .entry("update")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if !update.is_table() {
        *update = toml::Value::Table(toml::Table::new());
    }
    if let Some(t) = update.as_table_mut() {
        t.insert("auto".into(), toml::Value::Boolean(on));
    }
}

/// How a setting is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Switch {
        on: bool,
    },
    /// `options` are `(value, label)`; the value `""` is the system's language.
    Choice {
        options: Vec<(String, String)>,
        selected: usize,
    },
    /// Empty means unset.
    Text {
        value: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub setting: Setting,
    pub label: String,
    pub hint: Option<String>,
    pub input: Input,
    /// "Applies after Discord restarts.", for a setting that does.
    pub restart_note: Option<String>,
    /// The file holds a value PhoeCord cannot use; saving any value repairs it.
    pub warning: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub title: String,
    pub subtitle: String,
    pub actions_title: String,
    pub actions: Vec<(QuickAction, String)>,
    pub settings_title: String,
    pub fields: Vec<Field>,
}

/// The page for `config`.
pub fn page(config: &Config, ui: &dyn Fn(&str) -> String) -> Page {
    let mut options = vec![(String::new(), ui("phoenix-pc-language-system"))];
    options.extend(
        LANGUAGES
            .iter()
            .map(|(v, name)| (v.to_string(), name.to_string())),
    );
    let (selected, bad_language) = match &config.language {
        None => (0, false),
        // `ru-RU` and the like read as their language, as the rest of PhoeCord reads them.
        Some(l) => match phoecord_i18n::normalize(l)
            .and_then(|l| options.iter().position(|(v, _)| *v == l))
        {
            Some(i) => (i, false),
            None => (0, true),
        },
    };
    let upstream = config.upstream.clone().unwrap_or_default();
    let bad_upstream = !upstream.trim().is_empty() && !upstream_is_valid(&upstream);
    let transport = TRANSPORTS
        .iter()
        .position(|(t, _)| *t == config.phoenix.transport)
        .unwrap_or(0);
    let fields = vec![
        Field {
            setting: Setting::Language,
            label: ui("phoenix-pc-language"),
            hint: None,
            input: Input::Choice { options, selected },
            restart_note: None,
            warning: bad_language.then(|| ui("phoenix-pc-err-language")),
        },
        Field {
            setting: Setting::Analytics,
            label: ui("phoenix-pc-analytics"),
            hint: Some(ui("phoenix-pc-analytics-hint")),
            input: Input::Switch {
                on: config.is_enabled("no_track"),
            },
            restart_note: None,
            warning: None,
        },
        Field {
            setting: Setting::AutoUpdate,
            label: ui("phoenix-pc-updates"),
            hint: Some(ui("phoenix-pc-updates-hint")),
            input: Input::Switch {
                on: auto_update(config),
            },
            restart_note: None,
            warning: None,
        },
        Field {
            setting: Setting::Transport,
            label: ui("phoenix-pc-transport"),
            hint: Some(ui("phoenix-pc-transport-hint")),
            input: Input::Choice {
                options: TRANSPORTS
                    .iter()
                    .map(|(t, key)| (t.name().to_string(), ui(key)))
                    .collect(),
                selected: transport,
            },
            restart_note: Some(ui("phoenix-pc-needs-restart")),
            warning: None,
        },
        Field {
            setting: Setting::Upstream,
            label: ui("phoenix-pc-upstream"),
            hint: Some(ui("phoenix-pc-upstream-hint")),
            input: Input::Text { value: upstream },
            restart_note: None,
            warning: bad_upstream.then(|| ui("phoenix-pc-err-upstream")),
        },
        Field {
            setting: Setting::FullReady,
            label: ui("phoenix-pc-full-ready"),
            hint: Some(ui("phoenix-pc-full-ready-hint")),
            input: Input::Switch {
                on: config.phoenix.full_ready,
            },
            restart_note: Some(ui("phoenix-pc-needs-restart")),
            warning: None,
        },
        Field {
            setting: Setting::NoExpiry,
            label: ui("phoenix-pc-no-expiry"),
            hint: Some(ui("phoenix-pc-no-expiry-hint")),
            input: Input::Switch {
                on: config.phoenix.no_expiry,
            },
            restart_note: Some(ui("phoenix-pc-needs-restart")),
            warning: None,
        },
    ];
    Page {
        title: ui("phoenix-pc-title"),
        subtitle: ui("phoenix-pc-sub"),
        actions_title: ui("phoenix-pc-actions"),
        actions: QuickAction::ALL.map(|a| (a, ui(a.key()))).to_vec(),
        settings_title: ui("phoenix-pc-settings"),
        fields,
    }
}

/// What the user set on the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// `None`: the system's language.
    Language(Option<String>),
    /// The text of the field; blank unsets it.
    Upstream(String),
    FullReady(bool),
    NoExpiry(bool),
    Analytics(bool),
    AutoUpdate(bool),
    Transport(PhoenixTransport),
    /// From the Themes page.
    ThemeSchedule(super::theme_schedule::Edit),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    Language,
    Upstream,
    /// `config.toml` could not be read or written.
    Config(String),
}

impl EditError {
    pub fn text(&self, ui: &dyn Fn(&str) -> String) -> String {
        match self {
            EditError::Language => ui("phoenix-pc-err-language"),
            EditError::Upstream => ui("phoenix-pc-err-upstream"),
            EditError::Config(e) => e.clone(),
        }
    }
}

/// Whether `lang` is one of [`LANGUAGES`].
pub fn is_language(lang: &str) -> bool {
    LANGUAGES.iter().any(|(v, _)| *v == lang)
}

/// Checks `edit` without writing it, for a field that shows the error while the user types.
pub fn validate(edit: &Edit) -> Result<(), EditError> {
    match edit {
        Edit::Language(Some(l)) if !is_language(l) => Err(EditError::Language),
        Edit::Upstream(s) if !s.trim().is_empty() && !upstream_is_valid(s) => {
            Err(EditError::Upstream)
        }
        _ => Ok(()),
    }
}

/// `edit` applied to `config`, only when it is valid.
pub fn apply(config: &mut Config, edit: &Edit) -> Result<(), EditError> {
    validate(edit)?;
    match edit {
        Edit::Language(l) => config.language = l.clone(),
        Edit::Upstream(s) => {
            let s = s.trim();
            config.upstream = (!s.is_empty()).then(|| s.to_string());
        }
        Edit::FullReady(on) => config.phoenix.full_ready = *on,
        Edit::NoExpiry(on) => config.phoenix.no_expiry = *on,
        Edit::Analytics(on) => config
            .set_enabled("no_track", *on)
            .map_err(|e| EditError::Config(format!("{e:#}")))?,
        Edit::AutoUpdate(on) => set_auto_update(config, *on),
        Edit::Transport(t) => config.phoenix.transport = *t,
        Edit::ThemeSchedule(edit) => super::theme_schedule::Schedule::apply(config, edit),
    }
    Ok(())
}

/// `edit` written to `config.toml` and applied to the running `engine`.
pub fn engine_commit(engine: &phoecord_transport::Engine, edit: &Edit) -> Result<(), EditError> {
    validate(edit)?;
    let saved = engine
        .shared
        .persist(|c| apply(c, edit).map_err(|e| format!("{e:?}")))
        .map_err(EditError::Config)?;
    engine.apply(saved);
    Ok(())
}

/// `edit` written to the `config.toml` at `path` on the proxy transport, where the proxy reloads
/// the file live. Returns the saved config, for the next page.
pub fn file_commit(path: &Path, edit: &Edit) -> Result<Config, EditError> {
    validate(edit)?;
    persist_file(path, |c| apply(c, edit).map_err(|e| format!("{e:?}"))).map_err(EditError::Config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::system::fake::Fake;

    fn ui(key: &str) -> String {
        format!("<{key}>")
    }

    fn field(p: &Page, s: Setting) -> &Field {
        p.fields.iter().find(|f| f.setting == s).unwrap()
    }

    #[test]
    fn the_page_shows_the_config() {
        let p = page(&Config::default(), &ui);
        assert_eq!(p.actions.len(), 3);
        assert!(matches!(
            &field(&p, Setting::Language).input,
            Input::Choice { options, selected: 0 } if options.len() == 1 + LANGUAGES.len() && options[0].0.is_empty()
        ));
        assert_eq!(
            field(&p, Setting::Upstream).input,
            Input::Text {
                value: String::new()
            }
        );
        assert_eq!(
            field(&p, Setting::FullReady).input,
            Input::Switch { on: true }
        );
        assert!(field(&p, Setting::FullReady).restart_note.is_some());
        assert!(p.fields.iter().all(|f| f.warning.is_none()));

        let mut c = Config {
            language: Some("ru-RU".into()),
            upstream: Some("nonsense".into()),
            ..Config::default()
        };
        let p = page(&c, &ui);
        assert!(matches!(
            field(&p, Setting::Language).input,
            Input::Choice { selected: 2, .. }
        ));
        assert!(field(&p, Setting::Upstream).warning.is_some());
        c.language = Some("xx".into());
        assert!(field(&page(&c, &ui), Setting::Language).warning.is_some());
    }

    #[test]
    fn edits_are_checked_and_written_to_config_toml() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("config.toml");
        std::fs::write(&path, "future = 1\n").unwrap();
        file_commit(&path, &Edit::Language(Some("ru".into()))).unwrap();
        file_commit(&path, &Edit::Upstream(" socks5://127.0.0.1:1080 ".into())).unwrap();
        let c = file_commit(&path, &Edit::FullReady(false)).unwrap();
        assert_eq!(c.language.as_deref(), Some("ru"));
        assert_eq!(c.upstream.as_deref(), Some("socks5://127.0.0.1:1080"));
        assert!(!Config::load(&path).unwrap().phoenix.full_ready);

        let before = std::fs::read_to_string(&path).unwrap();
        assert!(before.contains("future = 1"));
        assert_eq!(
            file_commit(&path, &Edit::Language(Some("de".into()))).err(),
            Some(EditError::Language)
        );
        assert_eq!(
            file_commit(&path, &Edit::Upstream("http://user:pw@h:1".into())).err(),
            Some(EditError::Upstream)
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);

        let c = file_commit(&path, &Edit::Upstream("  ".into())).unwrap();
        assert_eq!(c.upstream, None);
        let c = file_commit(&path, &Edit::Language(None)).unwrap();
        assert_eq!(c.language, None);
    }

    #[test]
    fn analytics_updates_and_the_transport_are_shown_and_set() {
        let mut config = Config::default();
        let p = page(&config, &ui);
        assert_eq!(
            field(&p, Setting::Analytics).input,
            Input::Switch { on: true }
        );
        assert_eq!(
            field(&p, Setting::AutoUpdate).input,
            Input::Switch { on: true }
        );
        assert!(matches!(
            &field(&p, Setting::Transport).input,
            Input::Choice { options, selected: 0 } if options.len() == 3 && options[1].0 == "proxy"
        ));
        apply(&mut config, &Edit::Analytics(false)).unwrap();
        apply(&mut config, &Edit::AutoUpdate(false)).unwrap();
        apply(&mut config, &Edit::Transport(PhoenixTransport::Proxy)).unwrap();
        assert!(!config.is_enabled("no_track"));
        assert!(!auto_update(&config));
        assert_eq!(config.phoenix.transport, PhoenixTransport::Proxy);
        let p = page(&config, &ui);
        assert_eq!(
            field(&p, Setting::Analytics).input,
            Input::Switch { on: false }
        );
        assert!(matches!(
            &field(&p, Setting::Transport).input,
            Input::Choice { selected: 1, .. }
        ));
        // `[update]` that is not a table is replaced, not an error.
        config
            .extra
            .insert("update".into(), toml::Value::Integer(1));
        apply(&mut config, &Edit::AutoUpdate(true)).unwrap();
        assert!(auto_update(&config));
    }

    #[test]
    fn the_engine_commit_applies_live() {
        let t = tempfile::tempdir().unwrap();
        let mut shared = phoecord_transport::host::Shared::new(t.path().join("plugins"));
        shared.config_path = t.path().join("config.toml");
        let engine = phoecord_transport::Engine::new(
            phoecord_plugin_runtime::Chain::new(phoecord_plugins::builtin()),
            shared,
            Config::default(),
        );
        engine_commit(&engine, &Edit::Language(Some("ru".into()))).unwrap();
        assert_eq!(engine.cfg().language.as_deref(), Some("ru"));
        assert_eq!(
            engine_commit(&engine, &Edit::Upstream("x".into())),
            Err(EditError::Upstream)
        );
    }

    #[test]
    fn quick_actions_open_the_folder_the_source_and_restart() {
        let t = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: t.path().join("cfg").join("config.toml"),
            data: t.path().join("data"),
        };
        let mut system = Fake::default();
        run(QuickAction::OpenSettingsFolder, &paths, &system).unwrap();
        run(QuickAction::SourceCode, &paths, &system).unwrap();
        run(QuickAction::RestartDiscord, &paths, &system).unwrap();
        let folder = t.path().join("cfg");
        assert!(folder.is_dir(), "made when missing");
        assert_eq!(
            *system.opened.borrow(),
            [
                folder.to_string_lossy().into_owned(),
                SOURCE_URL.to_string()
            ]
        );
        assert!(SOURCE_URL.starts_with("https://"));
        assert_eq!(*system.restarts.borrow(), 1);

        system.restart = Err(RestartError::NoLauncher);
        let e = run(QuickAction::RestartDiscord, &paths, &system).unwrap_err();
        assert_eq!(e.text(&ui), "<phoenix-pc-err-no-launcher>");
    }

    #[test]
    fn every_string_of_the_page_is_in_english_and_russian() {
        for lang in ["en", "ru"] {
            let tr = phoecord_i18n::Localizer::new(lang);
            for key in KEYS {
                assert!(tr.try_t(key).is_some(), "{lang}: {key} missing");
            }
        }
    }
}
