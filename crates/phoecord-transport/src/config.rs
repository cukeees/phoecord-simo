//! `config.toml`: listen address, which hosts to intercept and one free table per plugin.
//! Reloaded live by [`crate::Proxy::spawn_reloader`].

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The host SpotifyTweaks' Free Listen Along reads the profile from.
const SPOTIFY_API: &str = "api.spotify.com";

/// Plugins that are on until the user switches them off. Everything else is off by default.
pub const DEFAULT_ON: &[&str] = &["no_track"];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Where the local proxy listens. Keep it on 127.0.0.1.
    pub listen: String,
    /// Hosts whose HTTPS traffic PhoeCord opens up (`*.` and `-*` wildcards allowed). Everything else
    /// is tunnelled through untouched, e.g. the CDN, media and voice.
    pub intercept: Vec<String>,
    /// Send every outgoing connection through this proxy (`socks5://host:port` or `http://host:port`),
    /// for VPN and zapret users. Direct when unset; applies to new connections without a restart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    /// UI language (`en`, `ru`); the OS language when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Discord clients installed outside the default folders, picked in the installer window.
    /// `launch`, `setup` and the window look in them next to the default places.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clients: Vec<PathBuf>,
    /// The plugins [`Config::turn_all_off`] turned off and [`Config::turn_back_on`] turns on
    /// again; empty (and not written) otherwise. A plugin switched by hand leaves it
    /// ([`Config::set_enabled`]). While it holds any, no plugin is on by default.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub plugins_off: Vec<String>,
    /// `[phoenix]`: how `phoecord launch --channel phoenix` runs Desktop Phoenix (2.2.8).
    pub phoenix: Phoenix,
    /// `[bypass]`: reaching Discord on networks that block it (`docs/BYPASS.md`). Off by default.
    #[serde(skip_serializing_if = "is_default")]
    pub bypass: phoecord_bypass::Settings,
    /// One table per plugin id; `enabled` is a key inside it, the rest are the plugin's own settings.
    pub plugins: BTreeMap<String, toml::Table>,
    /// Anything else in the file is kept as it is when the config is saved.
    #[serde(flatten)]
    pub extra: toml::Table,
}

fn is_default(s: &phoecord_bypass::Settings) -> bool {
    *s == Default::default()
}

impl Default for Config {
    fn default() -> Self {
        let mut plugins = BTreeMap::new();
        for id in DEFAULT_ON {
            let mut t = toml::Table::new();
            t.insert("enabled".into(), true.into());
            plugins.insert((*id).to_string(), t);
        }
        Config {
            listen: "127.0.0.1:18463".into(),
            intercept: vec![
                "discord.com".into(),
                "canary.discord.com".into(),
                "ptb.discord.com".into(),
                "discordapp.com".into(),
                "gateway.discord.gg".into(),
                "gateway-*.discord.gg".into(),
            ],
            language: None,
            upstream: None,
            clients: Vec::new(),
            plugins_off: Vec::new(),
            phoenix: Phoenix::default(),
            bypass: Default::default(),
            plugins,
            extra: toml::Table::new(),
        }
    }
}

/// Whether `s` is an `upstream` the proxy takes: `socks5://host:port`, `socks5h://host:port` or
/// `http://host:port`, without credentials or a path (the rules of the proxy's own parser, which
/// a test in `phoecord-proxy` holds this to).
pub fn upstream_is_valid(s: &str) -> bool {
    let Some((scheme, rest)) = s.trim().split_once("://") else {
        return false;
    };
    let addr = rest.trim_end_matches('/');
    if addr.contains(['@', '/']) {
        return false;
    }
    let Some((host, port)) = addr.rsplit_once(':') else {
        return false;
    };
    !host.is_empty()
        && port.parse::<u16>().is_ok()
        && ["socks5", "socks5h", "http"]
            .iter()
            .any(|k| scheme.eq_ignore_ascii_case(k))
}

/// `[phoenix]` in `config.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Phoenix {
    /// Which transport a Phoenix launch uses; `phoecord launch --transport` overrides it.
    pub transport: PhoenixTransport,
    /// Other DLLs `phoecord launch` loads into Phoenix after PhoeCord's loader, in this order (for
    /// example another mod the user runs alongside, such as another mod's `phoenix.dll`).
    /// `phoecord launch --also-inject` replaces the list for one launch. Empty by default.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub also_inject: Vec<PathBuf>,
    /// Ask the gateway for a full `READY` (every guild with its channels, roles and emojis) by
    /// emptying the guild versions a client sends in `IDENTIFY` (`crate::full_ready`). Phoenix
    /// otherwise gets every guild partial. On by default (owner's ruling, 2026-11-26); `false`
    /// gives a smaller `READY` that plugins cannot read guilds from.
    pub full_ready: bool,
    /// Make `ClientAccessGate`'s reader always answer "no gate" (task 2.4.26;
    /// `hooks::access_gate`, live-verified against real Phoenix 0.1.0.2498, 2026-12-05). On by
    /// default, like `full_ready`. The owner lifted `docs/phase-2/AGENTS.md`'s "no access-gate
    /// bypass" rule for this task specifically (ledger, 2026-12-05).
    pub access_gate: bool,
    /// Gate-only (2.4.30): start Phoenix with the access gate's bypass (its message alerts
    /// included, #1096) and no other hook, no plugins and no proxy. `auto` (the default) does so on a Discord build PhoeCord has no
    /// signature table for, where its other hooks would stay off or miss; `on` always, `off` never.
    /// `phoecord launch --gate-only` and `--full` override it for one launch.
    pub gate_only: GateOnly,
    /// Which Phoenix build `phoecord launch --channel phoenix` starts (2.4.30): `None` (the
    /// default) or `latest` follows `release` (2.4.31; `latest` downloads a newer build before
    /// starting), `installed` is the installed one, a version one of the builds kept beside it
    /// (`…\DiscordPhoenix\phoecord-builds\<version>`). `--build` overrides it for one launch. A
    /// version no longer there starts the installed build.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// The Phoenix release `phoecord launch --channel phoenix` follows when `build` is unset
    /// (2.4.31). `phoecord launch --release` overrides it for one launch.
    pub release: PhoenixRelease,
    /// Let builds kept beside the installed one share its data folders (2.4.30). Off by
    /// default: each kept build runs with `LIBDISCORD_DATA_DIR` = `<build>\data\local` and
    /// `LIBDISCORD_ROAMING_DIR` = `<build>\data\roaming` and signs in once there, because a 2.0.x
    /// build moves the installed 0.1.0.2498's account files on its first start (live,
    /// 2026-12-09). Written only when on, so a config the app saves never turns sharing on, and
    /// the `separate_data = false` that builds before this one wrote is ignored.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub share_data: bool,
    /// Turn off Discord's build expiry: a Phoenix build stops working 14 days after its build
    /// stamp ("Build expired", with a nag 7 days before). On, the loader writes "not expiring"
    /// over the build-expiry state, so a build that Discord has stopped serving still runs. Off by
    /// default; written only when on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_expiry: bool,
}

/// `[phoenix] release`: the Phoenix releases PhoeCord supports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PhoenixRelease {
    #[default]
    Stable,
    Canary,
}

impl PhoenixRelease {
    pub fn name(self) -> &'static str {
        match self {
            PhoenixRelease::Stable => "stable",
            PhoenixRelease::Canary => "canary",
        }
    }
}

/// `[phoenix] gate_only`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GateOnly {
    #[default]
    Auto,
    On,
    Off,
}

impl Default for Phoenix {
    fn default() -> Self {
        Phoenix {
            transport: PhoenixTransport::default(),
            also_inject: Vec::new(),
            full_ready: true,
            access_gate: true,
            gate_only: GateOnly::Auto,
            build: None,
            release: PhoenixRelease::Stable,
            share_data: false,
            no_expiry: false,
        }
    }
}

/// `[phoenix] transport` (rulings, 2026-11-26): `auto` picks per launch from the cached signature
/// check; `proxy` and `in-process` force one, for debugging.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PhoenixTransport {
    #[default]
    Auto,
    Proxy,
    InProcess,
}

impl PhoenixTransport {
    pub fn name(self) -> &'static str {
        match self {
            PhoenixTransport::Auto => "auto",
            PhoenixTransport::Proxy => "proxy",
            PhoenixTransport::InProcess => "in-process",
        }
    }
}

impl Config {
    /// The transport of a Phoenix launch: `asked` (the command line), else the config's. With the
    /// bypass on, `auto` means the proxy: an in-process launch has none, and the bypass is there.
    pub fn launch_transport(&self, asked: Option<PhoenixTransport>) -> PhoenixTransport {
        match asked.unwrap_or(self.phoenix.transport) {
            PhoenixTransport::Auto if self.bypass.may_go_light() => PhoenixTransport::Proxy,
            transport => transport,
        }
    }
}

pub struct Paths {
    pub config: PathBuf,
    pub data: PathBuf,
}

impl Paths {
    /// `PHOECORD_CONFIG` / `PHOECORD_DATA`, else the portable folders (`portable.txt` beside the
    /// executable, `phoecord_core::portable`), else the OS config and data directories. A variable
    /// that is set always wins, so a portable run can still be pointed elsewhere.
    pub fn resolve() -> Paths {
        Paths::resolve_with(
            std::env::var_os("PHOECORD_CONFIG"),
            std::env::var_os("PHOECORD_DATA"),
            phoecord_core::portable::current(),
        )
    }

    /// [`Paths::resolve`] with its inputs given: the two variables and the portable root.
    pub fn resolve_with(
        config_var: Option<std::ffi::OsString>,
        data_var: Option<std::ffi::OsString>,
        portable: Option<&phoecord_core::portable::Portable>,
    ) -> Paths {
        let config = config_var.map(PathBuf::from).unwrap_or_else(|| {
            portable.map(|p| p.config_file()).unwrap_or_else(|| {
                dirs::config_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("phoecord")
                    .join("config.toml")
            })
        });
        let data = data_var.map(PathBuf::from).unwrap_or_else(|| {
            portable.map(|p| p.phoecord_data()).unwrap_or_else(|| {
                dirs::data_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("phoecord")
            })
        });
        Paths { config, data }
    }

    /// `data/plugins/<id>/`
    pub fn plugin_dir(&self, id: &str) -> PathBuf {
        self.data.join("plugins").join(id)
    }
}

impl Config {
    /// Load the config, writing the defaults first if there is none.
    pub fn load_or_init(path: &Path) -> Result<Config> {
        if !path.exists() {
            let c = Config::default();
            c.save(path)?;
            return Ok(c);
        }
        Config::load(path)
    }

    pub fn load(path: &Path) -> Result<Config> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let config: Config =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        let mut config = config;
        config.drop_stale_aliases();
        config.warn_archived();
        Ok(config)
    }

    /// Says once for each archived plugin the file switches on that it stays off (the config is
    /// read again every second).
    fn warn_archived(&self) {
        static SAID: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
        for &(id, why) in phoecord_core::archived::ARCHIVED {
            let on = self
                .plugins
                .get(id)
                .and_then(|t| t.get("enabled"))
                .and_then(|v| v.as_bool());
            let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
            if on == Some(true) && !said.contains(&id) {
                said.push(id);
                tracing::warn!("{id} is archived and stays off: {why}");
            }
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let body = toml::to_string_pretty(self)?;
        let text = format!(
            "# PhoeCord config. Changes apply live (no restart), except `listen`.\n\
             # Plugins: `phoecord plugins`; switch with `phoecord enable NAME` / `phoecord disable NAME`.\n\n{body}"
        );
        phoecord_core::atomic::write(path, text.as_bytes())?;
        Ok(())
    }

    /// Whether a plugin runs: its `enabled` key, else the default (only [`DEFAULT_ON`] are on, and
    /// none while all plugins are turned off, so an update that adds one does not start it).
    /// An archived plugin ([`phoecord_core::archived`]) never runs.
    pub fn is_enabled(&self, id: &str) -> bool {
        if phoecord_core::archived::reason(id).is_some() {
            return false;
        }
        self.plugins
            .get(id)
            .and_then(|t| t.get("enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| self.plugins_off.is_empty() && DEFAULT_ON.contains(&id))
    }

    /// Switches one plugin, as the user chose it: turning all back on leaves it alone from then on.
    pub fn set_enabled(&mut self, id: &str, on: bool) -> Result<()> {
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            bail!("invalid plugin id {id:?}");
        }
        self.plugins
            .entry(id.to_string())
            .or_default()
            .insert("enabled".into(), on.into());
        self.plugins_off.retain(|off| off != id);
        Ok(())
    }

    /// Turns off every plugin of `ids` that is on and remembers which they were; their settings
    /// stay. Done again while some are remembered, it adds the ones turned on since.
    pub fn turn_all_off<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) -> Result<()> {
        // Which are on is read before the first is remembered: that changes the defaults.
        let on: Vec<&str> = ids.into_iter().filter(|id| self.is_enabled(id)).collect();
        for id in on {
            self.set_enabled(id, false)?;
            self.plugins_off.push(id.to_string());
        }
        Ok(())
    }

    /// The plugins [`Config::turn_back_on`] would turn on: the remembered ones still off. One
    /// whose section is gone (a removed package) or that the file switched on itself is not.
    pub fn turned_off(&self) -> impl Iterator<Item = &str> {
        self.plugins_off
            .iter()
            .map(String::as_str)
            .filter(|id| self.plugins.contains_key(*id) && !self.is_enabled(id))
    }

    /// Turns the plugins on again that [`Config::turn_all_off`] turned off, and forgets them.
    pub fn turn_back_on(&mut self) -> Result<()> {
        let ids: Vec<String> = self.turned_off().map(str::to_string).collect();
        for id in ids {
            self.set_enabled(&id, true)?;
        }
        self.plugins_off.clear();
        Ok(())
    }

    /// Sets one of plugin `id`'s own settings, `key` = `value`, as its settings tab would.
    /// `enabled` is not a setting: [`Config::set_enabled`] switches a plugin.
    pub fn set_plugin_setting(&mut self, id: &str, key: &str, value: toml::Value) -> Result<()> {
        let plain =
            |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !plain(id) {
            bail!("invalid plugin id {id:?}");
        }
        if !plain(key) || key == "enabled" {
            bail!("invalid setting key {key:?}");
        }
        insert_setting(self.plugins.entry(id.to_string()).or_default(), key, value);
        Ok(())
    }

    /// In every plugin table, drops a key whose other spelling (camelCase against snake_case,
    /// `ignore_self` against `ignoreSelf`) is there too, keeping the camelCase one: the in-Discord
    /// settings page writes that spelling, the snake_case one is an older file's. A table with
    /// both would otherwise be read by whichever spelling a plugin asks for first.
    pub fn drop_stale_aliases(&mut self) {
        for table in self.plugins.values_mut() {
            let stale: Vec<String> = table
                .keys()
                .filter(|k| {
                    !k.chars().any(|c| c.is_ascii_uppercase())
                        && table.keys().any(|o| {
                            o != *k
                                && o.chars().any(|c| c.is_ascii_uppercase())
                                && same_setting(o, k)
                        })
                })
                .cloned()
                .collect();
            for key in stale {
                table.remove(&key);
            }
        }
    }

    pub fn intercepts(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        self.intercept.iter().any(|p| host_matches(p, &host))
            || (host == SPOTIFY_API && self.free_listen_along())
    }

    /// Whether SpotifyTweaks' `freeListenAlong` is on, which needs `api.spotify.com` opened up.
    fn free_listen_along(&self) -> bool {
        self.is_enabled("spotify_tweaks")
            && self.plugins.get("spotify_tweaks").is_some_and(|t| {
                ["freeListenAlong", "free_listen_along"]
                    .iter()
                    .any(|k| t.get(*k).and_then(|v| v.as_bool()) == Some(true))
            })
    }
}

/// A setting value as TOML; `None` for shapes a setting never has (a map, `null`, a float that
/// is not finite, an integer past `i64`).
/// `camelCase` as `snake_case` (`ignoreSelf` is `ignore_self`); a name without capitals is itself.
pub fn snake_of(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 2);
    for c in key.chars() {
        if c.is_ascii_uppercase() {
            if !out.is_empty() && !out.ends_with('_') {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether two setting keys are one setting in two spellings.
pub fn same_setting(a: &str, b: &str) -> bool {
    snake_of(a) == snake_of(b)
}

/// Takes out of a plugin's table every other spelling of `key`, which a write of `key` replaces.
pub fn remove_aliases(table: &mut toml::Table, key: &str) {
    let others: Vec<String> = table
        .keys()
        .filter(|k| k.as_str() != key && same_setting(k, key))
        .cloned()
        .collect();
    for other in others {
        table.remove(&other);
    }
}

/// Writes setting `key` into a plugin's table and drops its other spelling there.
pub fn insert_setting(table: &mut toml::Table, key: &str, value: toml::Value) {
    remove_aliases(table, key);
    table.insert(key.to_string(), value);
}

pub fn toml_of(v: &phoecord_core::Val) -> Option<toml::Value> {
    use phoecord_core::Val;
    Some(match v {
        Val::Bool(b) => toml::Value::Boolean(*b),
        Val::Int(i) => toml::Value::Integer(*i),
        Val::Big(i) => toml::Value::Integer(i64::try_from(*i).ok()?),
        Val::Float(f) if f.is_finite() => toml::Value::Float(*f),
        Val::Str(s) => toml::Value::String(s.clone()),
        Val::List(items) => toml::Value::Array(items.iter().map(toml_of).collect::<Option<_>>()?),
        _ => return None,
    })
}

/// `discord.com`, `*.discord.com` (subdomains only) or `gateway-*.discord.gg` (one label wildcard).
pub fn host_matches(pattern: &str, host: &str) -> bool {
    let p = pattern.to_ascii_lowercase();
    if let Some(suffix) = p.strip_prefix("*.") {
        return host.ends_with(&format!(".{suffix}"));
    }
    if let Some((pre, post)) = p.split_once('*') {
        return host.len() > pre.len() + post.len()
            && host.starts_with(pre)
            && host.ends_with(post)
            && !host[pre.len()..host.len() - post.len()].contains('.');
    }
    p == host
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bypass_needs_the_proxy() {
        use PhoenixTransport::{Auto, InProcess, Proxy};
        let mut cfg = Config::default();
        assert_eq!(cfg.launch_transport(None), Auto);
        cfg.bypass.mode = phoecord_bypass::Mode::Light;
        assert_eq!(cfg.launch_transport(None), Proxy);
        assert_eq!(cfg.launch_transport(Some(Auto)), Proxy);
        assert_eq!(cfg.launch_transport(Some(InProcess)), InProcess);
        cfg.phoenix.transport = InProcess;
        assert_eq!(cfg.launch_transport(None), InProcess);
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("phoecord-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn portable_paths_come_from_the_root() {
        let p = phoecord_core::portable::Portable::at("R");
        let paths = Paths::resolve_with(None, None, Some(&p));
        assert_eq!(paths.config, p.config_file());
        assert_eq!(paths.data, p.phoecord_data());
        assert_eq!(paths.config.parent(), Some(paths.data.as_path()));
    }

    #[test]
    fn an_explicit_variable_wins_over_portable() {
        let p = phoecord_core::portable::Portable::at("R");
        let paths = Paths::resolve_with(Some("X/c.toml".into()), None, Some(&p));
        assert_eq!(paths.config, Path::new("X/c.toml"));
        assert_eq!(paths.data, p.phoecord_data());
        let paths = Paths::resolve_with(None, Some("X/d".into()), Some(&p));
        assert_eq!(paths.config, p.config_file());
        assert_eq!(paths.data, Path::new("X/d"));
    }

    #[test]
    fn without_portable_the_os_folders_are_used() {
        let paths = Paths::resolve_with(None, None, None);
        assert!(paths.config.ends_with("phoecord/config.toml"));
        assert!(paths.data.ends_with("phoecord"));
        let paths = Paths::resolve_with(Some("a".into()), Some("b".into()), None);
        assert_eq!(paths.config, Path::new("a"));
        assert_eq!(paths.data, Path::new("b"));
    }

    #[test]
    fn an_archived_plugin_never_runs() {
        // The list is empty now; whatever is added to it later stays off.
        for (id, _) in phoecord_core::archived::ARCHIVED {
            let mut config = Config::default();
            config.set_enabled(id, true).unwrap();
            assert!(!config.is_enabled(id), "{id}");
        }
    }

    #[test]
    fn host_patterns() {
        assert!(host_matches("discord.com", "discord.com"));
        assert!(!host_matches("discord.com", "cdn.discord.com"));
        assert!(host_matches("*.discord.com", "canary.discord.com"));
        assert!(!host_matches("*.discord.com", "discord.com"));
        assert!(host_matches(
            "gateway-*.discord.gg",
            "gateway-us-east1-c.discord.gg"
        ));
        assert!(!host_matches(
            "gateway-*.discord.gg",
            "gateway-x.evil.discord.gg"
        ));
        let mut c = Config::default();
        assert!(c.intercepts("Gateway.Discord.gg."));
        assert!(!c.intercepts("cdn.discordapp.com"));
        assert!(!c.intercepts("media.discordapp.net"));
        assert!(!c.intercepts("api.spotify.com"));
        c.set_enabled("spotify_tweaks", true).unwrap();
        assert!(!c.intercepts("api.spotify.com"));
        c.set_plugin_setting("spotify_tweaks", "freeListenAlong", true.into())
            .unwrap();
        assert!(c.intercepts("API.Spotify.com."));
    }

    #[test]
    fn upstreams_are_host_and_port_with_a_known_scheme() {
        for ok in [
            "socks5://127.0.0.1:1080",
            "SOCKS5H://[::1]:1080",
            " http://proxy.local:8080/ ",
        ] {
            assert!(upstream_is_valid(ok), "{ok:?}");
        }
        for bad in [
            "",
            "127.0.0.1:1080",
            "ftp://h:1",
            "socks5://h",
            "socks5://:1",
            "socks5://h:x",
            "socks5://h:70000",
            "http://u:p@h:1",
            "http://h:1/path",
        ] {
            assert!(!upstream_is_valid(bad), "{bad:?}");
        }
    }

    #[test]
    fn defaults_and_toggles_roundtrip() {
        let mut c = Config::default();
        assert!(c.is_enabled("no_track"));
        assert!(!c.is_enabled("message_logger"));
        c.set_enabled("message_logger", true).unwrap();
        assert!(c.set_enabled("../x", true).is_err());
        let text = toml::to_string_pretty(&c).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert!(back.is_enabled("message_logger") && back.is_enabled("no_track"));
        // A config that leaves things out gets the defaults.
        let sparse: Config = toml::from_str("[plugins.unindent]\nenabled = true\n").unwrap();
        assert!(sparse.is_enabled("no_track") && sparse.is_enabled("unindent"));
        assert_eq!(sparse.listen, Config::default().listen);
        // An explicit `enabled = false` beats the default.
        let off: Config = toml::from_str("[plugins.no_track]\nenabled = false\n").unwrap();
        assert!(!off.is_enabled("no_track"));
    }

    const IDS: [&str; 4] = ["no_track", "unindent", "translate", "fake_nitro"];

    fn on(c: &Config) -> Vec<&'static str> {
        IDS.into_iter().filter(|id| c.is_enabled(id)).collect()
    }

    /// `c` as the next start reads it.
    fn restarted(c: &Config) -> Config {
        toml::from_str(&toml::to_string_pretty(c).unwrap()).unwrap()
    }

    #[test]
    fn all_plugins_go_off_and_the_same_ones_come_back_after_a_restart() {
        // NoTrack is on by default only: nothing in the file says so.
        let mut c: Config = toml::from_str(
            "[plugins.unindent]\nenabled = true\nwidth = 3\n[plugins.translate]\nenabled = false\n[plugins.toolbox]\nenabled = true\n",
        )
        .unwrap();
        c.turn_all_off(IDS).unwrap();
        let mut c = restarted(&c);
        assert!(on(&c).is_empty());
        assert_eq!(c.plugins["no_track"]["enabled"].as_bool(), Some(false));
        assert_eq!(c.plugins["unindent"]["width"].as_integer(), Some(3));
        assert!(c.is_enabled("toolbox"), "a section that is no plugin");
        assert_eq!(c.turned_off().collect::<Vec<_>>(), ["no_track", "unindent"]);
        c.turn_back_on().unwrap();
        assert_eq!(on(&c), ["no_track", "unindent"]);
        assert_eq!(c.plugins["unindent"]["width"].as_integer(), Some(3));
        assert!(
            !toml::to_string_pretty(&c).unwrap().contains("plugins_off"),
            "nothing left in the file"
        );
    }

    #[test]
    fn turning_back_on_leaves_what_was_switched_by_hand() {
        let mut c = Config::default();
        c.set_enabled("unindent", true).unwrap();
        c.turn_all_off(IDS).unwrap();
        // On and off again: off is what the user wants now.
        c.set_enabled("unindent", true).unwrap();
        c.set_enabled("unindent", false).unwrap();
        c.set_enabled("translate", true).unwrap();
        c.turn_back_on().unwrap();
        assert_eq!(on(&c), ["no_track", "translate"]);
    }

    #[test]
    fn all_off_twice_remembers_both_rounds() {
        let mut c = Config::default();
        c.turn_all_off(IDS).unwrap();
        c.turn_all_off(IDS).unwrap();
        c.set_enabled("translate", true).unwrap();
        c.turn_all_off(IDS).unwrap();
        assert!(on(&c).is_empty());
        c.turn_back_on().unwrap();
        assert_eq!(on(&c), ["no_track", "translate"]);
    }

    #[test]
    fn a_default_plugin_of_an_update_stays_off_and_a_removed_package_away() {
        let mut c: Config = toml::from_str("[plugins.my_wasm]\nenabled = true\n").unwrap();
        // NoTrack stands for a plugin only the next version has.
        c.plugins.remove("no_track");
        c.turn_all_off(["my_wasm"]).unwrap();
        assert!(!c.is_enabled("no_track"));
        c.plugins.remove("my_wasm");
        assert_eq!(c.turned_off().count(), 0);
        c.turn_back_on().unwrap();
        assert!(!c.plugins.contains_key("my_wasm"));
        assert!(c.is_enabled("no_track"), "its own default again");
    }

    #[test]
    fn a_removed_plugin_section_still_loads_and_is_kept() {
        // QuickDelete was removed: a config that still names it loads, nothing reads it.
        let c: Config = toml::from_str(
            "[plugins.quick_delete]\nenabled = true\nshowSuccessToast = true\n[plugins.unindent]\nenabled = true\n",
        )
        .unwrap();
        assert!(c.is_enabled("unindent"));
        assert!(c.plugins.contains_key("quick_delete"));
    }

    #[test]
    fn save_keeps_unknown_sections_and_plugin_settings() {
        let dir = temp("cfg-keep");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "future = 7\nlanguage = \"ru\"\n[plugins.fake_nitro]\nemoji_size = 64\n[other]\nx = 1\n",
        )
        .unwrap();
        let mut c = Config::load_or_init(&path).unwrap();
        assert_eq!(c.language.as_deref(), Some("ru"));
        c.set_enabled("fake_nitro", true).unwrap();
        c.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("future = 7"), "{text}");
        assert!(text.contains("[other]"), "{text}");
        assert!(text.contains("emoji_size = 64"), "{text}");
        let back = Config::load(&path).unwrap();
        assert!(back.is_enabled("fake_nitro"));
        assert_eq!(
            back.plugins["fake_nitro"]["emoji_size"].as_integer(),
            Some(64)
        );
    }

    #[test]
    fn writing_a_setting_drops_its_other_spelling() {
        let mut c: Config = toml::from_str(
            "[plugins.message_logger]\nenabled = true\nignore_self = false\nkeepCount = 3\nkeep_count = 4\nother = 1\n",
        )
        .unwrap();
        c.set_plugin_setting("message_logger", "ignoreSelf", true.into())
            .unwrap();
        let t = &c.plugins["message_logger"];
        assert_eq!(t["ignoreSelf"].as_bool(), Some(true));
        assert!(!t.contains_key("ignore_self"));
        // The snake_case spelling written over a camelCase one replaces it too.
        c.set_plugin_setting("message_logger", "keep_count", 9.into())
            .unwrap();
        let t = &c.plugins["message_logger"];
        assert_eq!(t["keep_count"].as_integer(), Some(9));
        assert!(!t.contains_key("keepCount"));
        // Other keys and other plugins are left alone.
        assert_eq!(t["other"].as_integer(), Some(1));
        assert_eq!(t["enabled"].as_bool(), Some(true));
    }

    #[test]
    fn loading_keeps_the_camel_case_key_when_both_spellings_are_there() {
        let dir = temp("cfg-alias");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[plugins.message_logger]\nignoreSelf = true\nignore_self = false\nlone_key = 1\n[plugins.x]\nsnake_only = 2\n",
        )
        .unwrap();
        let c = Config::load(&path).unwrap();
        let t = &c.plugins["message_logger"];
        assert_eq!(t["ignoreSelf"].as_bool(), Some(true));
        assert!(!t.contains_key("ignore_self"));
        // Without a camelCase twin a snake_case key stays.
        assert_eq!(t["lone_key"].as_integer(), Some(1));
        assert_eq!(c.plugins["x"]["snake_only"].as_integer(), Some(2));
    }

    #[test]
    fn the_phoenix_transport_is_auto_unless_set() {
        let c = Config::default();
        assert_eq!(c.phoenix.transport, PhoenixTransport::Auto);
        // Written out, so the key is there to edit.
        let text = toml::to_string_pretty(&c).unwrap();
        assert!(text.contains("[phoenix]\ntransport = \"auto\""), "{text}");
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.phoenix, c.phoenix);
        for (value, want) in [
            ("proxy", PhoenixTransport::Proxy),
            ("in-process", PhoenixTransport::InProcess),
        ] {
            let c: Config =
                toml::from_str(&format!("[phoenix]\ntransport = \"{value}\"\n")).unwrap();
            assert_eq!(c.phoenix.transport, want);
            assert_eq!(want.name(), value);
        }
        let c: Config =
            toml::from_str("[phoenix]\nalso_inject = ['C:\\OtherMod\\phoenix.dll']\n").unwrap();
        assert_eq!(
            c.phoenix.also_inject,
            [PathBuf::from("C:\\OtherMod\\phoenix.dll")]
        );
        assert_eq!(c.phoenix.transport, PhoenixTransport::Auto);
        assert!(c.phoenix.full_ready, "on unless set");
        assert!(c.phoenix.access_gate, "on unless set");
        assert!(!c.phoenix.share_data, "off unless set");
        // What builds before 2.4.30's fix wrote is ignored, and an off switch is never written.
        let old: Config = toml::from_str(
            "[phoenix]
separate_data = false
",
        )
        .unwrap();
        assert!(!old.phoenix.share_data);
        assert!(!toml::to_string(&old).unwrap().contains("share_data"));
        let on: Config = toml::from_str(
            "[phoenix]
share_data = true
",
        )
        .unwrap();
        assert!(toml::to_string(&on).unwrap().contains("share_data = true"));
        assert_eq!(c.phoenix.gate_only, GateOnly::Auto);
        assert_eq!(c.phoenix.build, None);
        let off: Config = toml::from_str(
            "[phoenix]
full_ready = false
access_gate = false
",
        )
        .unwrap();
        assert!(!off.phoenix.full_ready);
        assert!(!off.phoenix.access_gate);
        // An old config without the table, or an empty one, is `auto`.
        let old: Config = toml::from_str("listen = \"127.0.0.1:1\"\n[phoenix]\n").unwrap();
        assert_eq!(old.phoenix.transport, PhoenixTransport::Auto);
        assert!(toml::from_str::<Config>("[phoenix]\ntransport = \"fast\"\n").is_err());
    }

    #[test]
    fn broken_file_is_an_error_and_missing_file_gets_defaults() {
        let dir = temp("cfg-broken");
        let path = dir.join("config.toml");
        let c = Config::load_or_init(&path).unwrap();
        assert!(path.exists() && c.is_enabled("no_track"));
        std::fs::write(&path, "listen = [").unwrap();
        assert!(Config::load(&path).is_err());
    }
}
