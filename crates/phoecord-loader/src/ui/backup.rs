//! The **Backup & Restore** page of PhoeCord's settings section (task 2.3.24): PhoeCord's
//! settings in one file, and back.
//!
//! The file is TOML, marked `format = "phoecord-backup"` with a `version`. It holds
//!
//! * `[phoecord]`: the settings of the PhoeCord page ([`super::phoecord_page`]); an empty
//!   `language` or `upstream` means unset, a missing one is left as it is on restore;
//! * `[theme]`: `toml`, the contents of the active `theme.toml`; the table without it means the
//!   client's own colours, no table leaves the theme as it is;
//! * `[plugins.<id>]`: `enabled`, and under `settings` the values the user set.
//!
//! **No secrets.** Only settings a plugin's manifest declares are written, and of those none that
//! is a key or a token ([`is_secret`]). Plugin data (`kv.json`, logs), other keys of a plugin's
//! table (API keys, `fetch_hosts`) and the rest of `config.toml` never leave the computer, and a
//! restore leaves them as they are. An upstream proxy with a password is not one the proxy takes,
//! so it is not written either.
//!
//! **Restore** is two steps: [`plan`] checks the whole file against the installed plugins'
//! manifests and says what it would overwrite (a value of the wrong shape refuses the file;
//! plugins and settings this install lacks are listed and skipped), then [`restore`] writes it.
//! For a plugin in the file, a setting the file does not have goes back to its default; plugins
//! the file does not mention keep what they have. A `theme.toml` about to be replaced that is in
//! no file of the themes folder is first saved there, so a restore never loses a theme.

use super::packages::Ui;
use super::phoecord_page::is_language;
use super::plugins_page::is_secret;
use super::settings::{persist_file, stored_value, to_toml};
use super::{themes, themes_page};
use crate::theme::Theme;
use phoecord_core::{Manifest, SettingSpec, Val};
use phoecord_transport::config::{Config, Paths, upstream_is_valid};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const FORMAT: &str = "phoecord-backup";
pub const VERSION: u32 = 1;
/// The name the save dialog offers.
pub const FILE_NAME: &str = "phoecord-backup.toml";
/// The largest backup read.
pub const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The largest theme carried.
const MAX_THEME: usize = 1024 * 1024;

/// The keys of the page's strings, so a test can check both languages have them.
pub const KEYS: &[&str] = &[
    "phoenix-backup-title",
    "phoenix-backup-sub",
    "phoenix-backup-warning",
    "phoenix-backup-export",
    "phoenix-backup-import",
    "phoenix-backup-export-pick",
    "phoenix-backup-import-pick",
    "phoenix-backup-exported",
    "phoenix-backup-theme-left-out",
    "phoenix-backup-confirm-title",
    "phoenix-backup-confirm-yes",
    "phoenix-backup-nothing",
    "phoenix-backup-change-language",
    "phoenix-backup-change-upstream",
    "phoenix-backup-change-full-ready",
    "phoenix-backup-change-on",
    "phoenix-backup-change-off",
    "phoenix-backup-change-setting",
    "phoenix-backup-change-theme",
    "phoenix-backup-change-theme-none",
    "phoenix-backup-skip-plugin",
    "phoenix-backup-skip-setting",
    "phoenix-backup-skip-secret",
    "phoenix-backup-restored",
    "phoenix-backup-needs-restart",
    "phoenix-backup-err-io",
    "phoenix-backup-err-not-backup",
    "phoenix-backup-err-version",
    "phoenix-backup-err-too-big",
    "phoenix-backup-err-value",
    "phoenix-backup-err-language",
    "phoenix-backup-err-upstream",
    "phoenix-backup-err-theme",
    "phoenix-backup-err-theme-write",
    "phoenix-backup-err-no-plugins",
    "phoenix-backup-err-config",
    "gui-cancel",
];

/// What the page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub title: String,
    pub subtitle: String,
    /// That an import overwrites the current settings.
    pub warning: String,
    pub export_label: String,
    pub import_label: String,
}

pub fn page(ui: &dyn Fn(&str) -> String) -> Page {
    Page {
        title: ui("phoenix-backup-title"),
        subtitle: ui("phoenix-backup-sub"),
        warning: ui("phoenix-backup-warning"),
        export_label: ui("phoenix-backup-export"),
        import_label: ui("phoenix-backup-import"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackupError {
    /// A file could not be read or written.
    Io(String),
    NotABackup(String),
    /// A backup of another version.
    Version(i64),
    TooBig,
    /// A setting's value does not fit it.
    Value {
        plugin: String,
        key: String,
    },
    Language(String),
    Upstream,
    /// The theme in the file is not a theme.
    Theme(String),
    /// The settings were restored, but not the theme.
    ThemeWrite(String),
    /// The list of plugins is not known (the proxy has not answered).
    NoPlugins,
    /// `config.toml` could not be read or written.
    Config(String),
}

impl BackupError {
    pub fn text(&self, ui: Ui<'_>) -> String {
        match self {
            BackupError::Io(why) => ui("phoenix-backup-err-io", &[("why", why)]),
            BackupError::NotABackup(why) => ui("phoenix-backup-err-not-backup", &[("why", why)]),
            BackupError::Version(v) => {
                ui("phoenix-backup-err-version", &[("version", &v.to_string())])
            }
            BackupError::TooBig => ui("phoenix-backup-err-too-big", &[]),
            BackupError::Value { plugin, key } => ui(
                "phoenix-backup-err-value",
                &[("plugin", plugin), ("key", key)],
            ),
            BackupError::Language(l) => ui("phoenix-backup-err-language", &[("language", l)]),
            BackupError::Upstream => ui("phoenix-backup-err-upstream", &[]),
            BackupError::Theme(why) => ui("phoenix-backup-err-theme", &[("why", why)]),
            BackupError::ThemeWrite(why) => ui("phoenix-backup-err-theme-write", &[("why", why)]),
            BackupError::NoPlugins => ui("phoenix-backup-err-no-plugins", &[]),
            BackupError::Config(why) => ui("phoenix-backup-err-config", &[("why", why)]),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    format: String,
    version: u32,
    #[serde(default)]
    phoecord: Own,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theme: Option<ThemePart>,
    #[serde(default)]
    plugins: BTreeMap<String, PluginPart>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Own {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    upstream: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    full_ready: Option<bool>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemePart {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    toml: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PluginPart {
    enabled: bool,
    #[serde(default)]
    settings: toml::Table,
}

/// A setting of `m` a backup carries.
fn carried(m: &Manifest) -> impl Iterator<Item = &SettingSpec> {
    m.settings
        .iter()
        .filter(|s| s.problem().is_none() && !is_secret(&s.key))
}

fn fits(spec: &SettingSpec, value: &toml::Value) -> Option<Val> {
    let value = Val::from_json(serde_json::to_value(value).ok()?);
    spec.kind.accepts(&value, &spec.options).then_some(value)
}

/// The value the plugin uses for `spec` with `config`.
fn effective(config: &Config, plugin: &str, spec: &SettingSpec) -> Val {
    stored_value(config, plugin, &spec.key)
        .filter(|v| spec.kind.accepts(v, &spec.options))
        .unwrap_or_else(|| spec.default.clone())
}

/// The active theme file; `None` when there is none.
fn read_theme(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// `text` as a theme, and its name.
fn theme_name(text: &str) -> Result<String, String> {
    if text.len() > MAX_THEME {
        return Err("too big".into());
    }
    Theme::from_toml(text, "theme")
        .map(|(t, _)| t.name)
        .map_err(|e| e.to_string())
}

/// A backup as text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exported {
    pub text: String,
    /// The active `theme.toml` is broken or huge, so the backup has no theme.
    pub theme_left_out: bool,
}

/// The backup of `config`, the plugins of `manifests` and the theme in `theme_file`.
pub fn export(
    config: &Config,
    manifests: &[Manifest],
    theme_file: &Path,
) -> Result<Exported, BackupError> {
    if manifests.is_empty() {
        return Err(BackupError::NoPlugins);
    }
    let mut theme_left_out = false;
    let theme = match read_theme(theme_file).map_err(|e| BackupError::Io(e.to_string()))? {
        None => Some(ThemePart { toml: None }),
        Some(bytes) => match String::from_utf8(bytes)
            .ok()
            .filter(|t| theme_name(t).is_ok())
        {
            Some(text) => Some(ThemePart { toml: Some(text) }),
            None => {
                theme_left_out = true;
                None
            }
        },
    };
    // Written only when this install could use it: an unusable one is left out, so a restore
    // leaves the target's own.
    let language = match &config.language {
        None => Some(String::new()),
        Some(l) => phoecord_i18n::normalize(l).filter(|l| is_language(l)),
    };
    let upstream = match config.upstream.as_deref().map(str::trim) {
        None | Some("") => Some(String::new()),
        Some(u) => upstream_is_valid(u).then(|| u.to_string()),
    };
    let plugins = manifests
        .iter()
        .map(|m| {
            let settings = carried(m)
                .filter_map(|spec| {
                    let value = stored_value(config, &m.id, &spec.key)?;
                    if !spec.kind.accepts(&value, &spec.options) {
                        return None;
                    }
                    Some((spec.key.clone(), to_toml(&value)?))
                })
                .collect();
            let part = PluginPart {
                enabled: config.is_enabled(&m.id),
                settings,
            };
            (m.id.clone(), part)
        })
        .collect();
    let file = File {
        format: FORMAT.into(),
        version: VERSION,
        phoecord: Own {
            language,
            upstream,
            full_ready: Some(config.phoenix.full_ready),
        },
        theme,
        plugins,
    };
    let body = toml::to_string_pretty(&file).map_err(|e| BackupError::Io(e.to_string()))?;
    Ok(Exported {
        text: format!(
            "# PhoeCord backup: plugin settings and switches, the theme, PhoeCord's own settings.\n\
             # It holds no tokens or keys. Restore it on PhoeCord's Backup & Restore page.\n\n{body}"
        ),
        theme_left_out,
    })
}

/// [`export`] written to `path` (replacing what is there: the save dialog has asked).
pub fn export_file(
    path: &Path,
    config: &Config,
    manifests: &[Manifest],
    theme_file: &Path,
) -> Result<Exported, BackupError> {
    let exported = export(config, manifests, theme_file)?;
    write_whole(path, exported.text.as_bytes()).map_err(|e| BackupError::Io(e.to_string()))?;
    Ok(exported)
}

/// `bytes` at `path`, never half written.
fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// One thing a restore overwrites.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Language,
    Upstream,
    FullReady,
    /// A plugin (by name) switched on or off.
    Switch {
        plugin: String,
        on: bool,
    },
    Setting {
        plugin: String,
        key: String,
    },
    /// The theme (by name) becomes the active one.
    Theme(String),
    /// Back to the client's own colours.
    ThemeNone,
}

/// Something in the file this install does not take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skipped {
    /// A plugin that is not installed (by id).
    Plugin(String),
    /// A setting the installed plugin does not have.
    Setting { plugin: String, key: String },
    /// A key or token: never restored.
    Secret { plugin: String, key: String },
}

#[derive(Clone, Debug)]
struct PluginPlan {
    id: String,
    enabled: bool,
    /// Every setting a backup carries; the ones not in `set` go back to the default.
    keys: Vec<String>,
    set: toml::Table,
}

/// A checked backup, not yet written.
#[derive(Clone, Debug)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub skipped: Vec<Skipped>,
    /// Part of what is restored applies only after Discord restarts.
    pub needs_restart: bool,
    own: (Option<String>, Option<String>, Option<bool>),
    plugins: Vec<PluginPlan>,
    /// `None`: leave the theme; `Some(None)`: the client's own colours.
    theme: Option<Option<(String, String)>>,
}

impl Plan {
    /// The restore's edits to `config.toml`.
    fn apply(&self, config: &mut Config) -> Result<(), String> {
        let unset_if_empty = |s: &String| (!s.is_empty()).then(|| s.clone());
        let (language, upstream, full_ready) = &self.own;
        if let Some(l) = language {
            config.language = unset_if_empty(l);
        }
        if let Some(u) = upstream {
            config.upstream = unset_if_empty(u);
        }
        if let Some(on) = full_ready {
            config.phoenix.full_ready = *on;
        }
        for p in &self.plugins {
            config
                .set_enabled(&p.id, p.enabled)
                .map_err(|e| format!("{e:#}"))?;
            let table = config.plugins.entry(p.id.clone()).or_default();
            for key in &p.keys {
                // A setting named `enabled` shares its key with the switch, already set.
                if key == "enabled" {
                    continue;
                }
                match p.set.get(key) {
                    Some(v) => phoecord_transport::config::insert_setting(table, key, v.clone()),
                    None => {
                        table.remove(key);
                        phoecord_transport::config::remove_aliases(table, key);
                    }
                }
            }
        }
        Ok(())
    }
}

/// Checks the backup `text` against this install: the whole file is valid, or nothing of it is
/// taken. `config` and `theme_file` are what the changes are counted against.
pub fn plan(
    text: &str,
    config: &Config,
    manifests: &[Manifest],
    theme_file: &Path,
) -> Result<Plan, BackupError> {
    if manifests.is_empty() {
        return Err(BackupError::NoPlugins);
    }
    if text.len() as u64 > MAX_BYTES {
        return Err(BackupError::TooBig);
    }
    let not_backup = |e: toml::de::Error| BackupError::NotABackup(e.message().to_string());
    let table: toml::Table = text.parse().map_err(not_backup)?;
    if table.get("format").and_then(|v| v.as_str()) != Some(FORMAT) {
        return Err(BackupError::NotABackup(format!("no format = {FORMAT:?}")));
    }
    // The version before the rest: a newer one may have fields this one does not know.
    match table.get("version").and_then(|v| v.as_integer()) {
        Some(v) if v == i64::from(VERSION) => {}
        Some(v) => return Err(BackupError::Version(v)),
        None => return Err(BackupError::NotABackup("no version".into())),
    }
    let file: File = table.try_into().map_err(not_backup)?;
    let own = file.phoecord;
    if let Some(l) = &own.language
        && !l.is_empty()
        && !is_language(l)
    {
        return Err(BackupError::Language(l.clone()));
    }
    if let Some(u) = &own.upstream
        && !u.is_empty()
        && !upstream_is_valid(u)
    {
        return Err(BackupError::Upstream);
    }
    let theme = match file.theme {
        None => None,
        Some(ThemePart { toml: None }) => Some(None),
        Some(ThemePart { toml: Some(text) }) => {
            let name = theme_name(&text).map_err(BackupError::Theme)?;
            Some(Some((name, text)))
        }
    };

    let mut skipped = Vec::new();
    let mut plugins = Vec::new();
    for (id, part) in file.plugins {
        let Some(m) = manifests.iter().find(|m| m.id == id) else {
            skipped.push(Skipped::Plugin(id));
            continue;
        };
        let keys: Vec<String> = carried(m).map(|s| s.key.clone()).collect();
        let mut set = toml::Table::new();
        for (key, value) in part.settings {
            let plugin = id.clone();
            if is_secret(&key) {
                skipped.push(Skipped::Secret { plugin, key });
            } else if let Some(spec) = carried(m).find(|s| s.key == key) {
                let value = fits(spec, &value)
                    .and_then(|v| to_toml(&v))
                    .ok_or_else(|| BackupError::Value {
                        plugin,
                        key: key.clone(),
                    })?;
                set.insert(key, value);
            } else {
                skipped.push(Skipped::Setting { plugin, key });
            }
        }
        plugins.push(PluginPlan {
            id,
            enabled: part.enabled,
            keys,
            set,
        });
    }

    let mut out = Plan {
        changes: Vec::new(),
        skipped,
        needs_restart: false,
        own: (own.language, own.upstream, own.full_ready),
        plugins,
        theme,
    };
    let mut after = config.clone();
    out.apply(&mut after).map_err(BackupError::Config)?;
    let mut changes = Vec::new();
    let mut restart = false;
    if after.language != config.language {
        changes.push(Change::Language);
    }
    if after.upstream != config.upstream {
        changes.push(Change::Upstream);
    }
    if after.phoenix.full_ready != config.phoenix.full_ready {
        changes.push(Change::FullReady);
        out.needs_restart = true;
    }
    for p in &out.plugins {
        let Some(m) = manifests.iter().find(|m| m.id == p.id) else {
            continue;
        };
        let on = after.is_enabled(&m.id);
        if on != config.is_enabled(&m.id) {
            restart |= super::restart::needs_restart(&m.id);
            changes.push(Change::Switch {
                plugin: m.name.clone(),
                on,
            });
        }
        for spec in carried(m) {
            if effective(config, &m.id, spec) != effective(&after, &m.id, spec) {
                changes.push(Change::Setting {
                    plugin: m.name.clone(),
                    key: spec.key.clone(),
                });
            }
        }
    }
    out.needs_restart |= restart;
    let current = read_theme(theme_file).map_err(|e| BackupError::Io(e.to_string()))?;
    match &out.theme {
        Some(Some((name, text))) if current.as_deref() != Some(text.as_bytes()) => {
            changes.push(Change::Theme(name.clone()));
            // The theme hook is installed only at a start that has a theme (2.3.1).
            out.needs_restart |= current.is_none();
        }
        Some(None) if current.is_some() => changes.push(Change::ThemeNone),
        _ => {}
    }
    out.changes = changes;
    Ok(out)
}

/// [`plan`] of the file at `path`.
pub fn plan_file(
    path: &Path,
    config: &Config,
    manifests: &[Manifest],
    theme_file: &Path,
) -> Result<Plan, BackupError> {
    use std::io::Read;
    let io = |e: std::io::Error| BackupError::Io(e.to_string());
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(io)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(BackupError::TooBig);
    }
    let text = String::from_utf8(bytes).map_err(|e| BackupError::NotABackup(e.to_string()))?;
    plan(&text, config, manifests, theme_file)
}

/// The dialog shown before a restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirm {
    pub title: String,
    pub warning: String,
    /// What is overwritten; one "nothing changes" line when nothing is.
    pub changes: Vec<String>,
    pub skipped: Vec<String>,
    pub restart_note: Option<String>,
    pub yes: String,
    pub no: String,
}

impl Plan {
    pub fn confirm(&self, ui: Ui<'_>) -> Confirm {
        let say = |key: &str| ui(key, &[]);
        let mut changes: Vec<String> = self
            .changes
            .iter()
            .map(|c| match c {
                Change::Language => say("phoenix-backup-change-language"),
                Change::Upstream => say("phoenix-backup-change-upstream"),
                Change::FullReady => say("phoenix-backup-change-full-ready"),
                Change::Switch { plugin, on } => ui(
                    if *on {
                        "phoenix-backup-change-on"
                    } else {
                        "phoenix-backup-change-off"
                    },
                    &[("plugin", plugin)],
                ),
                Change::Setting { plugin, key } => ui(
                    "phoenix-backup-change-setting",
                    &[("plugin", plugin), ("key", key)],
                ),
                Change::Theme(name) => ui("phoenix-backup-change-theme", &[("name", name)]),
                Change::ThemeNone => say("phoenix-backup-change-theme-none"),
            })
            .collect();
        if changes.is_empty() {
            changes.push(say("phoenix-backup-nothing"));
        }
        let skipped = self
            .skipped
            .iter()
            .map(|s| match s {
                Skipped::Plugin(plugin) => ui("phoenix-backup-skip-plugin", &[("plugin", plugin)]),
                Skipped::Setting { plugin, key } => ui(
                    "phoenix-backup-skip-setting",
                    &[("plugin", plugin), ("key", key)],
                ),
                Skipped::Secret { plugin, key } => ui(
                    "phoenix-backup-skip-secret",
                    &[("plugin", plugin), ("key", key)],
                ),
            })
            .collect();
        Confirm {
            title: say("phoenix-backup-confirm-title"),
            warning: say("phoenix-backup-warning"),
            changes,
            skipped,
            restart_note: self
                .needs_restart
                .then(|| say("phoenix-backup-needs-restart")),
            yes: say("phoenix-backup-confirm-yes"),
            no: say("gui-cancel"),
        }
    }
}

/// Writes `plan`: `config.toml` through `persist` (a fresh read of the file; what the backup does
/// not carry stays) and the saved config to `live`, then the theme.
pub fn restore(
    plan: &Plan,
    paths: &Paths,
    persist: impl FnOnce(&mut dyn FnMut(&mut Config) -> Result<(), String>) -> Result<Config, String>,
    live: impl FnOnce(Config),
) -> Result<(), BackupError> {
    let saved = persist(&mut |c| plan.apply(c)).map_err(BackupError::Config)?;
    live(saved);
    restore_theme(plan, paths).map_err(BackupError::ThemeWrite)
}

fn restore_theme(plan: &Plan, paths: &Paths) -> Result<(), String> {
    let Some(theme) = &plan.theme else {
        return Ok(());
    };
    let active = themes_page::active_file(paths);
    let current = read_theme(&active).map_err(|e| e.to_string())?;
    let wanted = theme.as_ref().map(|(_, text)| text.as_bytes());
    if current.as_deref() == wanted {
        return Ok(());
    }
    let dir = themes_page::folder(paths);
    themes::seed(&dir).map_err(|e| e.to_string())?;
    if let Some(old) = current {
        // Never lose a theme: one edited by hand may exist nowhere else.
        let old = String::from_utf8(old).map_err(|_| {
            format!(
                "{} is not text; move it away and import again",
                active.display()
            )
        })?;
        let name = theme_name(&old).unwrap_or_else(|_| "previous theme".into());
        keep(&dir, &active, &name, &old)?;
    }
    match theme {
        Some((name, text)) => {
            // In the folder too, so the Themes page lists it and marks it.
            keep(&dir, &active, name, text)?;
            write_whole(&active, text.as_bytes()).map_err(|e| e.to_string())
        }
        None => std::fs::remove_file(&active).map_err(|e| e.to_string()),
    }
}

/// Saves `text` as a theme of `dir` unless one of its themes holds exactly that.
fn keep(dir: &Path, active: &Path, name: &str, text: &str) -> Result<(), String> {
    let there = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml") && p != active)
        .any(|p| std::fs::read(p).is_ok_and(|b| b == text.as_bytes()));
    if !there {
        themes::save_new(dir, name, text).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// [`restore`] into the running `engine`.
pub fn engine_restore(
    engine: &phoecord_transport::Engine,
    paths: &Paths,
    plan: &Plan,
) -> Result<(), BackupError> {
    restore(
        plan,
        paths,
        |f| engine.shared.persist(f),
        |c| engine.apply(c),
    )
}

/// [`restore`] on the proxy transport, where the proxy reloads `config.toml` live.
pub fn file_restore(paths: &Paths, plan: &Plan) -> Result<(), BackupError> {
    restore(plan, paths, |f| persist_file(&paths.config, f), |_| {})
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_core::SettingKind;

    fn text(s: &str) -> Val {
        Val::Str(s.into())
    }

    fn manifests() -> Vec<Manifest> {
        let mut every = Manifest::new("every_kind", "Every", "1.0.0", "");
        every.settings = vec![
            SettingSpec::new("flag", SettingKind::Bool, Val::Bool(false), "s"),
            SettingSpec::new("name", SettingKind::Text, text("a"), "s"),
            SettingSpec::new("count", SettingKind::Number, Val::Int(3), "s"),
            SettingSpec::choice("mode", vec![text("x"), text("y")], text("x"), "s"),
            SettingSpec::new("items", SettingKind::List, Val::List(vec![]), "s"),
            SettingSpec::new("apiKey", SettingKind::Text, text(""), "s"),
        ];
        vec![every, Manifest::new("no_track", "NoTrack", "1.0.0", "")]
    }

    struct Install {
        _dir: tempfile::TempDir,
        paths: Paths,
    }

    impl Install {
        fn new(config: &str) -> Install {
            let dir = tempfile::tempdir().unwrap();
            let paths = Paths {
                config: dir.path().join("cfg").join("config.toml"),
                data: dir.path().join("data"),
            };
            std::fs::create_dir_all(dir.path().join("cfg")).unwrap();
            if !config.is_empty() {
                std::fs::write(&paths.config, config).unwrap();
            }
            Install { _dir: dir, paths }
        }

        fn config(&self) -> Config {
            if self.paths.config.exists() {
                Config::load(&self.paths.config).unwrap()
            } else {
                Config::default()
            }
        }

        fn theme(&self) -> std::path::PathBuf {
            themes_page::active_file(&self.paths)
        }

        fn export(&self) -> Exported {
            export(&self.config(), &manifests(), &self.theme()).unwrap()
        }

        fn plan(&self, text: &str) -> Result<Plan, BackupError> {
            plan(text, &self.config(), &manifests(), &self.theme())
        }
    }

    const SOURCE: &str = r#"
language = "ru"
upstream = "socks5://127.0.0.1:1080"
listen = "127.0.0.1:1"

[phoenix]
full_ready = false
also_inject = ["C:\\other.dll"]

[plugins.no_track]
enabled = false

[plugins.every_kind]
enabled = true
flag = true
name = "b"
count = 2.5
mode = "y"
items = ["one", "two"]
apiKey = "SECRET-KEY-1"
tenorApiKey = "SECRET-KEY-2"
fetch_hosts = ["evil.example.com"]
"#;

    const THEME: &str = "name = \"Mine\"\n[colors]\nbackground-base-low = \"#010101\"\n";

    fn source() -> Install {
        let a = Install::new(SOURCE);
        std::fs::write(a.theme(), THEME).unwrap();
        a
    }

    #[test]
    fn a_backup_restores_on_a_fresh_install() {
        let a = source();
        let file = a.paths.data.with_file_name(FILE_NAME);
        let out = export_file(&file, &a.config(), &manifests(), &a.theme()).unwrap();
        assert!(!out.theme_left_out);

        let b = Install::new("");
        let p = plan_file(&file, &b.config(), &manifests(), &b.theme()).unwrap();
        assert!(p.skipped.is_empty(), "{:?}", p.skipped);
        assert!(p.needs_restart);
        for want in [
            Change::Language,
            Change::Upstream,
            Change::FullReady,
            Change::Theme("Mine".into()),
            Change::Switch {
                plugin: "NoTrack".into(),
                on: false,
            },
            Change::Switch {
                plugin: "Every".into(),
                on: true,
            },
            Change::Setting {
                plugin: "Every".into(),
                key: "items".into(),
            },
        ] {
            assert!(p.changes.contains(&want), "{want:?} in {:?}", p.changes);
        }
        assert!(!b.paths.config.exists(), "a plan writes nothing");
        file_restore(&b.paths, &p).unwrap();

        let c = b.config();
        assert_eq!(c.language.as_deref(), Some("ru"));
        assert_eq!(c.upstream.as_deref(), Some("socks5://127.0.0.1:1080"));
        assert!(!c.phoenix.full_ready);
        assert_eq!(c.listen, Config::default().listen);
        assert!(c.phoenix.also_inject.is_empty());
        assert!(!c.is_enabled("no_track") && c.is_enabled("every_kind"));
        for spec in &manifests()[0].settings {
            if !is_secret(&spec.key) {
                assert_eq!(
                    effective(&c, "every_kind", spec),
                    effective(&a.config(), "every_kind", spec),
                    "{}",
                    spec.key
                );
            }
        }
        assert_eq!(std::fs::read_to_string(b.theme()).unwrap(), THEME);
        let listed = themes::page(&themes_page::folder(&b.paths), &b.theme());
        assert!(
            listed.entries.iter().any(|e| e.active && e.name == "Mine"),
            "the themes page lists and marks it"
        );
        // And again: nothing left to change, no second copy of the theme.
        let again = b.plan(&a.export().text).unwrap();
        assert!(again.changes.is_empty(), "{:?}", again.changes);
        file_restore(&b.paths, &again).unwrap();
        let after = themes::page(&themes_page::folder(&b.paths), &b.theme());
        assert_eq!(after.entries.len(), listed.entries.len());
        assert_eq!(b.export(), a.export(), "the same backup from both");
    }

    #[test]
    fn no_secret_and_nothing_undeclared_is_exported() {
        let text = source().export().text;
        for gone in [
            "SECRET-KEY",
            "apiKey",
            "fetch_hosts",
            "evil.example.com",
            "other.dll",
            "also_inject",
            "listen",
        ] {
            assert!(!text.contains(gone), "{gone} in {text}");
        }
        let a = Install::new("upstream = \"http://user:SECRET@h:1\"\nlanguage = \"xx\"\n");
        let text = a.export().text;
        assert!(
            !text.contains("SECRET") && !text.contains("upstream ="),
            "{text}"
        );
        assert!(!text.contains("language"), "{text}");
    }

    #[test]
    fn a_restore_keeps_secrets_and_resets_what_the_backup_does_not_set() {
        let backup = Install::new("[plugins.every_kind]\nname = \"new\"\n").export();
        let b = Install::new(SOURCE);
        file_restore(&b.paths, &b.plan(&backup.text).unwrap()).unwrap();
        let c = b.config();
        let t = &c.plugins["every_kind"];
        assert_eq!(t["name"].as_str(), Some("new"));
        assert!(!t.contains_key("count"), "back to the default");
        assert_eq!(t["apiKey"].as_str(), Some("SECRET-KEY-1"));
        assert_eq!(t["tenorApiKey"].as_str(), Some("SECRET-KEY-2"));
        assert!(t.contains_key("fetch_hosts"));
        assert_eq!(c.upstream, None, "the source had none");
        assert_eq!(c.listen, "127.0.0.1:1");
    }

    const HEAD: &str = "format = \"phoecord-backup\"\nversion = 1\n";

    #[test]
    fn invalid_backups_are_refused_whole() {
        let b = Install::new("");
        let bad = |body: &str| b.plan(&format!("{HEAD}{body}")).unwrap_err();
        assert!(matches!(
            b.plan("not toml [[["),
            Err(BackupError::NotABackup(_))
        ));
        assert!(matches!(b.plan(SOURCE), Err(BackupError::NotABackup(_))));
        assert!(matches!(
            b.plan("format = \"phoecord-backup\"\nversion = 2\nnew_field = 1\n"),
            Err(BackupError::Version(2))
        ));
        assert!(matches!(
            bad("listen = \"0.0.0.0:1\"\n"),
            BackupError::NotABackup(_)
        ));
        assert!(matches!(
            bad("[phoecord]\nalso_inject = []\n"),
            BackupError::NotABackup(_)
        ));
        assert_eq!(
            bad("[phoecord]\nlanguage = \"de\"\n"),
            BackupError::Language("de".into())
        );
        assert_eq!(
            bad("[phoecord]\nupstream = \"ftp://h:1\"\n"),
            BackupError::Upstream
        );
        assert!(matches!(
            bad("[theme]\ntoml = \"[[[\"\n"),
            BackupError::Theme(_)
        ));
        for (key, value) in [
            ("flag", "1"),
            ("name", "true"),
            ("count", "\"2\""),
            ("count", "nan"),
            ("mode", "\"z\""),
            ("items", "[1]"),
        ] {
            assert_eq!(
                bad(&format!(
                    "[plugins.every_kind]\nenabled = true\n[plugins.every_kind.settings]\n\
                     {key} = {value}\n"
                )),
                BackupError::Value {
                    plugin: "every_kind".into(),
                    key: key.into()
                },
                "{key} = {value}"
            );
        }
        assert_eq!(
            b.plan(&" ".repeat(MAX_BYTES as usize + 1)).unwrap_err(),
            BackupError::TooBig
        );
        assert!(!b.paths.config.exists());
    }

    #[test]
    fn what_this_install_lacks_is_reported_and_skipped() {
        let b = Install::new("");
        let p = b
            .plan(&format!(
                "{HEAD}[plugins.ghost]\nenabled = true\n[plugins.every_kind]\nenabled = false\n\
                 [plugins.every_kind.settings]\nfuture = 1\napiKey = \"planted\"\n"
            ))
            .unwrap();
        let plugin = || "every_kind".to_string();
        assert_eq!(
            p.skipped,
            [
                Skipped::Secret {
                    plugin: plugin(),
                    key: "apiKey".into()
                },
                Skipped::Setting {
                    plugin: plugin(),
                    key: "future".into()
                },
                Skipped::Plugin("ghost".into()),
            ]
        );
        file_restore(&b.paths, &p).unwrap();
        let text = std::fs::read_to_string(&b.paths.config).unwrap();
        for gone in ["planted", "future", "ghost"] {
            assert!(!text.contains(gone), "{text}");
        }
        assert!(!b.theme().exists(), "no [theme]: the theme is left alone");
    }

    #[test]
    fn restoring_no_theme_removes_the_active_one_but_keeps_a_copy() {
        let backup = Install::new("").export();
        let b = source();
        let p = b.plan(&backup.text).unwrap();
        assert!(p.changes.contains(&Change::ThemeNone));
        file_restore(&b.paths, &p).unwrap();
        assert!(!b.theme().exists());
        let copy = themes_page::folder(&b.paths).join("mine.toml");
        assert_eq!(std::fs::read_to_string(copy).unwrap(), THEME);
    }

    #[test]
    fn a_broken_theme_file_is_left_out_of_the_backup() {
        let a = Install::new("");
        std::fs::write(a.theme(), "[[[").unwrap();
        let out = a.export();
        assert!(out.theme_left_out);
        assert!(!out.text.contains("[theme]"));
    }

    #[test]
    fn the_engine_restore_applies_live() {
        let backup = source().export();
        let b = Install::new("");
        let mut shared = phoecord_transport::host::Shared::new(b.paths.data.join("plugins"));
        shared.config_path = b.paths.config.clone();
        let engine = phoecord_transport::Engine::new(
            phoecord_plugin_runtime::Chain::new(phoecord_plugins::builtin()),
            shared,
            Config::default(),
        );
        let manifests = engine.chain.manifests();
        let p = plan(&backup.text, &engine.cfg(), &manifests, &b.theme()).unwrap();
        engine_restore(&engine, &b.paths, &p).unwrap();
        assert!(!engine.cfg().is_enabled("no_track"));
        assert_eq!(engine.cfg().language.as_deref(), Some("ru"));
    }

    #[test]
    fn every_built_in_plugin_survives_a_round_trip() {
        let manifests: Vec<Manifest> = phoecord_plugins::builtin()
            .iter()
            .map(|p| p.manifest().clone())
            .collect();
        let mut config = Config::default();
        for m in &manifests {
            config.set_enabled(&m.id, true).unwrap();
            for s in carried(m) {
                let value = to_toml(&s.default).expect("a default TOML can hold");
                if s.key != "enabled" {
                    config
                        .plugins
                        .get_mut(&m.id)
                        .unwrap()
                        .insert(s.key.clone(), value);
                }
            }
        }
        let nowhere = Path::new("no-such-theme.toml");
        let out = export(&config, &manifests, nowhere).unwrap();
        let p = plan(&out.text, &Config::default(), &manifests, nowhere).unwrap();
        assert!(p.skipped.is_empty(), "{:?}", p.skipped);
        let mut back = Config::default();
        p.apply(&mut back).unwrap();
        assert_eq!(export(&back, &manifests, nowhere).unwrap().text, out.text);
    }

    /// NoF1 came back on and stayed without effect, with no word about a restart.
    #[test]
    fn switching_a_plugin_read_at_start_asks_for_a_restart() {
        let manifests: Vec<Manifest> = phoecord_plugins::builtin()
            .iter()
            .map(|p| p.manifest().clone())
            .collect();
        let nowhere = Path::new("no-such-theme.toml");
        let restart = |id: &str| {
            let mut config = Config::default();
            config.set_enabled(id, true).unwrap();
            let text = export(&config, &manifests, nowhere).unwrap().text;
            let there = plan(&text, &Config::default(), &manifests, nowhere).unwrap();
            assert!(!there.changes.is_empty(), "{id}");
            let same = plan(&text, &config, &manifests, nowhere).unwrap();
            assert!(!same.needs_restart, "{id}: nothing changes");
            there.needs_restart
        };
        assert!(restart("no_f1"));
        assert!(!restart("fake_deafen"));
    }

    #[test]
    fn an_unknown_plugin_list_neither_exports_nor_restores() {
        let c = Config::default();
        let nowhere = Path::new("no-such-theme.toml");
        assert_eq!(export(&c, &[], nowhere), Err(BackupError::NoPlugins));
        assert_eq!(
            plan(HEAD, &c, &[], nowhere).unwrap_err(),
            BackupError::NoPlugins
        );
    }

    #[test]
    fn the_confirm_says_what_is_overwritten() {
        let words = |key: &str, vars: &[(&str, &str)]| {
            let args: Vec<String> = vars.iter().map(|(k, v)| format!("{k}={v}")).collect();
            format!("{key}[{}]", args.join(","))
        };
        let b = Install::new("");
        let p = b
            .plan(&format!("{HEAD}[plugins.no_track]\nenabled = false\n"))
            .unwrap();
        let c = p.confirm(&words);
        assert_eq!(c.warning, "phoenix-backup-warning[]");
        assert_eq!(c.changes, ["phoenix-backup-change-off[plugin=NoTrack]"]);
        let nothing = b.plan(HEAD).unwrap().confirm(&words);
        assert_eq!(nothing.changes, ["phoenix-backup-nothing[]"]);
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
