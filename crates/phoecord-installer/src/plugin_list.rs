//! `phoecord-plugins.toml`: the plugin list to share or carry to another install (the reference mod has the
//! same idea as `another mod's plugin list`). It holds which plugins are on and the settings the user
//! changed, nothing else: no `listen`/`upstream`/paths/CA, no tokens, no `[phoenix]`, no theme
//! files. Third-party (WASM) plugins appear by id and settings only, never their binaries.
//!
//! ```toml
//! phoecord_plugins = 1
//!
//! [plugins.no_track]
//! enabled = true
//!
//! [plugins.message_logger]
//! enabled = true
//! editStyle = "above"
//! ```
//!
//! [`export`] writes it from a config, [`plan`] reads a file against what this install knows and
//! says what would change (unknown plugins and unfit settings are skipped and counted), and
//! [`apply`] writes the plan into a config. The caller asks the user between `plan` and `apply`.

use anyhow::{Context, Result, bail};
use phoecord_core::plugin::{SettingKind, SettingSpec};
use phoecord_proxy::config::{Config, same_setting, toml_of};
use std::collections::BTreeMap;

/// The name exports suggest.
pub const FILE_NAME: &str = "phoecord-plugins.toml";
/// The format version this build writes and reads.
pub const VERSION: i64 = 1;
/// More than any real list needs; a bigger file is refused before parsing.
const MAX_BYTES: usize = 1 << 20;
/// The longest text value taken from a file.
const MAX_TEXT: usize = 4096;
/// Setting keys that look like credentials are never written to a list, nor read from one.
const SECRET_WORDS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "auth",
    "cookie",
    "webhook",
    "apikey",
    "api_key",
    "credential",
    "session",
    "bearer",
    "private",
];

/// A plugin this install has (built in or an installed package) and the settings it declares.
pub struct KnownPlugin {
    pub id: String,
    pub settings: Vec<SettingSpec>,
}

/// One setting a plan would write.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingChange {
    pub key: String,
    pub old: Option<toml::Value>,
    pub new: toml::Value,
}

/// What a plan would change for one plugin.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginChange {
    pub id: String,
    /// `(now, in the file)` when the switch differs.
    pub enabled: Option<(bool, bool)>,
    pub settings: Vec<SettingChange>,
}

/// What importing a file would do.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Plan {
    pub changes: Vec<PluginChange>,
    /// Plugin ids in the file this install does not have (a package to install first, or an
    /// archived or invalid id).
    pub unknown: Vec<String>,
    /// Settings in the file that are not taken (undeclared, a secret, or a value of the wrong kind).
    pub skipped: usize,
    /// Plugins and settings that already match: left alone.
    pub unchanged: usize,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }
}

fn plain(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn secretish(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    SECRET_WORDS.iter().any(|w| k.contains(w))
}

/// The declared setting a key of the file or config stands for (either spelling), unless it
/// looks secret.
fn spec_for<'a>(known: &'a KnownPlugin, key: &str) -> Option<&'a SettingSpec> {
    if key == "enabled" || secretish(key) {
        return None;
    }
    known
        .settings
        .iter()
        .find(|s| s.key == key)
        .or_else(|| known.settings.iter().find(|s| same_setting(&s.key, key)))
        .filter(|s| !secretish(&s.key))
}

/// `value` as setting `spec` takes it, `None` for the wrong kind.
fn fit(spec: &SettingSpec, value: &toml::Value) -> Option<toml::Value> {
    use toml::Value as V;
    match (spec.kind, value) {
        (SettingKind::Bool, V::Boolean(_)) => Some(value.clone()),
        (SettingKind::Number, V::Integer(_)) => Some(value.clone()),
        (SettingKind::Number, V::Float(f)) if f.is_finite() => Some(value.clone()),
        (SettingKind::Text, V::String(s)) if s.chars().count() <= MAX_TEXT => Some(value.clone()),
        (SettingKind::Choice, v @ (V::String(_) | V::Integer(_) | V::Float(_))) => spec
            .options
            .iter()
            .filter_map(toml_of)
            .any(|o| &o == v)
            .then(|| v.clone()),
        (SettingKind::List, V::Array(items))
            if items.len() <= 1000
                && items
                    .iter()
                    .all(|i| matches!(i, V::String(s) if s.chars().count() <= MAX_TEXT)) =>
        {
            Some(value.clone())
        }
        _ => None,
    }
}

/// The plugins and settings of `cfg` as a list file. Only plugins this install knows, and in
/// them only declared, non-secret settings of the right kind.
pub fn export(cfg: &Config, known: &[KnownPlugin]) -> String {
    let mut plugins = toml::Table::new();
    for k in known {
        if !plain(&k.id) || phoecord_core::archived::reason(&k.id).is_some() {
            continue;
        }
        let enabled = cfg.is_enabled(&k.id);
        let table = cfg.plugins.get(&k.id);
        if !enabled && table.is_none() {
            continue;
        }
        let mut out = toml::Table::new();
        out.insert("enabled".into(), enabled.into());
        if let Some(table) = table {
            for (key, value) in table {
                let Some(spec) = spec_for(k, key) else {
                    continue;
                };
                let Some(value) = fit(spec, value) else {
                    continue;
                };
                // The exact spelling wins when the table has both.
                if key == &spec.key || !out.contains_key(&spec.key) {
                    out.insert(spec.key.clone(), value);
                }
            }
        }
        plugins.insert(k.id.clone(), toml::Value::Table(out));
    }
    let mut root = toml::Table::new();
    root.insert("phoecord_plugins".into(), VERSION.into());
    root.insert("plugins".into(), toml::Value::Table(plugins));
    format!(
        "# PhoeCord plugin list: which plugins are on and their settings. Import it on the Plugins\n\
         # page of the settings window or with `phoecord plugins import <file>`.\n\n{}",
        toml::to_string_pretty(&root).unwrap_or_default()
    )
}

/// Reads a list file and works out what it would change in `cfg`, without changing anything.
pub fn plan(text: &str, cfg: &Config, known: &[KnownPlugin]) -> Result<Plan> {
    if text.len() > MAX_BYTES {
        bail!("the file is over 1 MiB, not a plugin list");
    }
    let root: toml::Table = toml::from_str(text).context("not a PhoeCord plugin list")?;
    let version = root
        .get("phoecord_plugins")
        .and_then(|v| v.as_integer())
        .context("not a PhoeCord plugin list (no phoecord_plugins version)")?;
    if version > VERSION {
        bail!("the list is format {version}, update PhoeCord to import it");
    }
    let mut plan = Plan::default();
    let Some(plugins) = root.get("plugins").and_then(|v| v.as_table()) else {
        return Ok(plan);
    };
    let by_id: BTreeMap<&str, &KnownPlugin> = known.iter().map(|k| (k.id.as_str(), k)).collect();
    for (id, entry) in plugins {
        let (Some(k), Some(entry)) = (by_id.get(id.as_str()), entry.as_table()) else {
            plan.unknown.push(id.chars().take(64).collect());
            continue;
        };
        if phoecord_core::archived::reason(id).is_some() {
            plan.unknown.push(id.clone());
            continue;
        }
        let mut change = PluginChange {
            id: id.clone(),
            enabled: None,
            settings: Vec::new(),
        };
        if let Some(want) = entry.get("enabled").and_then(|v| v.as_bool()) {
            let now = cfg.is_enabled(id);
            if now != want {
                change.enabled = Some((now, want));
            } else {
                plan.unchanged += 1;
            }
        }
        for (key, value) in entry {
            if key == "enabled" {
                continue;
            }
            let Some(spec) = spec_for(k, key) else {
                plan.skipped += 1;
                continue;
            };
            let Some(new) = fit(spec, value) else {
                plan.skipped += 1;
                continue;
            };
            let old = cfg.plugins.get(id).and_then(|t| {
                t.get(&spec.key).or_else(|| {
                    t.iter()
                        .find(|(o, _)| same_setting(o, &spec.key))
                        .map(|(_, v)| v)
                })
            });
            if old == Some(&new) {
                plan.unchanged += 1;
            } else {
                change.settings.push(SettingChange {
                    key: spec.key.clone(),
                    old: old.cloned(),
                    new,
                });
            }
        }
        if change.enabled.is_some() || !change.settings.is_empty() {
            plan.changes.push(change);
        }
    }
    Ok(plan)
}

/// Writes a plan's switches and settings into `cfg` (the caller saves it); the rest of the config
/// stays as it is.
pub fn apply(cfg: &mut Config, plan: &Plan) -> Result<()> {
    for c in &plan.changes {
        if let Some((_, on)) = c.enabled {
            cfg.set_enabled(&c.id, on)?;
        }
        for s in &c.settings {
            cfg.set_plugin_setting(&c.id, &s.key, s.new.clone())?;
        }
    }
    Ok(())
}

/// The plugins of `manifests` (built in, or installed packages) as [`KnownPlugin`]s.
pub fn known_of<'a>(
    manifests: impl IntoIterator<Item = &'a phoecord_core::plugin::Manifest>,
) -> Vec<KnownPlugin> {
    manifests
        .into_iter()
        .map(|m| KnownPlugin {
            id: m.id.clone(),
            settings: m.settings.clone(),
        })
        .collect()
}

/// Translates a message key with its variables.
pub type Translate<'a> = dyn Fn(&str, &[(&str, &str)]) -> String + 'a;

/// What a plan says, one line per item, for the user to read before confirming. `t(key, vars)`
/// translates a `plist-*` message (the same keys in the window and the terminal).
pub fn describe(plan: &Plan, t: &Translate<'_>) -> Vec<String> {
    let mut out = Vec::new();
    for c in &plan.changes {
        match c.enabled {
            Some((_, true)) => out.push(t("plist-line-on", &[("id", &c.id)])),
            Some((_, false)) => out.push(t("plist-line-off", &[("id", &c.id)])),
            None => {}
        }
        for s in &c.settings {
            let old = s
                .old
                .as_ref()
                .map_or_else(|| t("plist-default", &[]), |v| v.to_string());
            out.push(t(
                "plist-line-setting",
                &[
                    ("id", &c.id),
                    ("key", &s.key),
                    ("old", &old),
                    ("new", &s.new.to_string()),
                ],
            ));
        }
    }
    if !plan.unknown.is_empty() {
        out.push(t(
            "plist-unknown",
            &[
                ("count", &plan.unknown.len().to_string()),
                ("names", &plan.unknown.join(", ")),
            ],
        ));
    }
    if plan.skipped > 0 {
        out.push(t("plist-skipped", &[("count", &plan.skipped.to_string())]));
    }
    if plan.is_empty() {
        out.push(t("plist-nothing", &[]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_core::Val;

    fn spec(key: &str, kind: SettingKind, options: Vec<Val>) -> SettingSpec {
        let mut s = SettingSpec::new(key, kind, Val::Bool(false), "");
        s.options = options;
        s
    }

    fn known() -> Vec<KnownPlugin> {
        vec![
            KnownPlugin {
                id: "message_logger".into(),
                settings: vec![
                    spec(
                        "editStyle",
                        SettingKind::Choice,
                        vec![Val::Str("below".into()), Val::Str("above".into())],
                    ),
                    spec("limit", SettingKind::Number, vec![]),
                    spec("apiToken", SettingKind::Text, vec![]),
                    spec("ignored", SettingKind::List, vec![]),
                ],
            },
            KnownPlugin {
                id: "no_track".into(),
                settings: vec![],
            },
            KnownPlugin {
                id: "my_wasm".into(),
                settings: vec![spec("loud", SettingKind::Bool, vec![])],
            },
        ]
    }

    fn config(toml_text: &str) -> Config {
        toml::from_str(toml_text).unwrap()
    }

    #[test]
    fn export_keeps_only_plugins_and_declared_plain_settings() {
        let cfg = config(
            r#"
            listen = "127.0.0.1:1"
            upstream = "socks5://10.0.0.1:1080"
            [update]
            auto = true
            [plugins.message_logger]
            enabled = true
            editStyle = "above"
            limit = 5
            apiToken = "secret-value"
            undeclared = "x"
            ignored = ["1", "2"]
            [plugins.my_wasm]
            enabled = false
            loud = true
            [plugins.not_installed]
            enabled = true
            "#,
        );
        let text = export(&cfg, &known());
        for gone in [
            "listen",
            "upstream",
            "socks5",
            "auto",
            "secret-value",
            "apiToken",
            "undeclared",
            "not_installed",
            "10.0.0.1",
        ] {
            assert!(!text.contains(gone), "{gone} leaked:\n{text}");
        }
        let root: toml::Table = toml::from_str(&text).unwrap();
        assert_eq!(root["phoecord_plugins"].as_integer(), Some(VERSION));
        let ml = &root["plugins"]["message_logger"];
        assert_eq!(ml["editStyle"].as_str(), Some("above"));
        assert_eq!(ml["limit"].as_integer(), Some(5));
        assert_eq!(ml["ignored"].as_array().unwrap().len(), 2);
        assert_eq!(root["plugins"]["my_wasm"]["loud"].as_bool(), Some(true));
        assert_eq!(root["plugins"]["my_wasm"]["enabled"].as_bool(), Some(false));
        // no_track is on by default, so it is listed even without a table.
        assert_eq!(root["plugins"]["no_track"]["enabled"].as_bool(), Some(true));
    }

    #[test]
    fn round_trip_into_a_fresh_config_keeps_the_rest() {
        let src = config(
            r#"
            [plugins.message_logger]
            enabled = true
            editStyle = "above"
            limit = 2.5
            [plugins.my_wasm]
            enabled = true
            loud = true
            "#,
        );
        let text = export(&src, &known());
        let mut dst = config(
            r#"
            upstream = "http://127.0.0.1:8080"
            [plugins.message_logger]
            editStyle = "below"
            "#,
        );
        let p = plan(&text, &dst, &known()).unwrap();
        assert!(p.unknown.is_empty());
        assert_eq!(p.skipped, 0);
        apply(&mut dst, &p).unwrap();
        assert!(dst.is_enabled("message_logger"));
        assert!(dst.is_enabled("my_wasm"));
        assert_eq!(dst.upstream.as_deref(), Some("http://127.0.0.1:8080"));
        let t = &dst.plugins["message_logger"];
        assert_eq!(t["editStyle"].as_str(), Some("above"));
        assert_eq!(t["limit"].as_float(), Some(2.5));
        // The same file again changes nothing.
        let again = plan(&text, &dst, &known()).unwrap();
        assert!(again.is_empty());
    }

    #[test]
    fn import_skips_unknown_plugins_secrets_and_wrong_values() {
        let file = r#"
            phoecord_plugins = 1
            [plugins.ghost]
            enabled = true
            [plugins.message_logger]
            enabled = true
            editStyle = "sideways"
            limit = "many"
            apiToken = "x"
            nope = 1
            [plugins.no_track]
            enabled = false
        "#;
        let cfg = config("");
        let p = plan(file, &cfg, &known()).unwrap();
        assert_eq!(p.unknown, ["ghost"]);
        assert_eq!(p.skipped, 4);
        let ml = p.changes.iter().find(|c| c.id == "message_logger").unwrap();
        assert_eq!(ml.enabled, Some((false, true)));
        assert!(ml.settings.is_empty());
        let nt = p.changes.iter().find(|c| c.id == "no_track").unwrap();
        assert_eq!(nt.enabled, Some((true, false)));
    }

    #[test]
    fn bad_files_are_refused() {
        let cfg = config("");
        assert!(plan("not toml [", &cfg, &known()).is_err());
        assert!(plan("[plugins.no_track]\nenabled = true", &cfg, &known()).is_err());
        assert!(plan("phoecord_plugins = 99", &cfg, &known()).is_err());
        assert!(plan(&" ".repeat(MAX_BYTES + 1), &cfg, &known()).is_err());
    }
}
