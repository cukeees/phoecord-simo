//! Find installed Discord clients (Stable / PTB / Canary) on Windows, macOS and Linux, and Desktop
//! Phoenix on Windows.
//!
//! All path logic lives in [`discover_in`], which takes the folders to look in as [`Roots`], so tests
//! run it over a fake directory tree on any OS. [`discover`] fills `Roots` from the real machine.
//! Nothing here writes anything.
//!
//! Phoenix is the native client. The default one is what ordinary Stable Discord installs when
//! the user turns on early access (User Settings → Phoenix → Switch to Phoenix, 2026-12-11):
//! `%LOCALAPPDATA%\Discord\phoenix-<version>\Discord.exe` next to the Electron `app-<version>`
//! folders, with its data in `%LOCALAPPDATA%\Discord\phoenix`. The newest such folder with a client
//! in it is the one found ([`early_access_in`]). Every other Phoenix, PhoeCord's own install in
//! `%LOCALAPPDATA%\DiscordPhoenix\app` included, is "installed somewhere else": the user's
//! `clients` in `config.toml` ([`discover_with`], [`clients_at`]); `crate::early_access`
//! moves an existing PhoeCord install there once. A Phoenix version comes from the executable's
//! own version resource ([`crate::pe_version`]).
//!
//! On Linux Discord's early-access Phoenix lives in the config folders:
//! `~/.config/discord/phoenix-<version>/` (also `discordptb`, `discordcanary`, `discorddevelopment`,
//! and under Flatpak `~/.var/app/com.discordapp.Discord/config/discord`), with a `Discord` shell
//! script and `bin/discord-phoenix`, the ELF the loader is preloaded into: that is the client's
//! `exe`. PhoeCord's own install ([`linux_phoenix_app_dir`]) is a listed `clients` folder, as on
//! Windows. On macOS it is `~/Library/Application Support/discord/phoenix-<version>/Discord.app`
//! (Canary: `discordcanary/phoenix-<version>/Discord Canary.app`; P.89, P.92): the client's `root`
//! is the `phoenix-<version>` folder, its `exe` the bundle's executable. Its data is not beside
//! it as on Windows (there is no `discord/phoenix`): Phoenix keeps it in
//! `~/Library/Application Support/libdiscord`, and Discord's handoff in `discord/install-state`
//! (checked on Stable 2.0.101321, 2026-12-13).

use crate::{Channel, pe_version};
use std::path::{Path, PathBuf};

/// How a client is packaged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Windows `%LOCALAPPDATA%\Discord*`, macOS `.app`, or a native Linux package found on `PATH`.
    Native,
    Flatpak,
    Snap,
}

impl Source {
    fn rank(self) -> u8 {
        match self {
            Source::Native => 0,
            Source::Flatpak => 1,
            Source::Snap => 2,
        }
    }
}

/// One installed client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Client {
    pub channel: Channel,
    pub source: Source,
    /// The folder the client lives in (`app-x.y.z`, the `.app` bundle, the package folder).
    pub root: PathBuf,
    /// The executable inside `root` (it may not exist for a Flatpak whose files are not exported).
    pub exe: PathBuf,
    pub version: Option<String>,
}

/// The folders discovery looks in. Every field may be empty.
#[derive(Clone, Debug, Default)]
pub struct Roots {
    /// Windows: `%LOCALAPPDATA%`, holding `Discord`, `DiscordPTB`, `DiscordCanary`, `DiscordPhoenix`.
    pub local_app_data: Option<PathBuf>,
    /// macOS: folders holding `Discord.app` and friends (`/Applications`, `~/Applications`).
    pub applications: Vec<PathBuf>,
    /// Linux: the directories of `PATH`.
    pub path_dirs: Vec<PathBuf>,
    /// Linux: Flatpak installation roots (`~/.local/share/flatpak`, `/var/lib/flatpak`).
    pub flatpak_roots: Vec<PathBuf>,
    /// Linux: Snap mount roots (`/snap`).
    pub snap_roots: Vec<PathBuf>,
    /// Linux: config folders holding `discord`, `discordptb`, `discordcanary` and
    /// `discorddevelopment` with Discord's `phoenix-<version>` builds (`~/.config`).
    pub config_dirs: Vec<PathBuf>,
    /// Linux: the same for Flatpak (`~/.var/app/com.discordapp.Discord/config`).
    pub flatpak_config_dirs: Vec<PathBuf>,
    /// macOS: folders holding Discord's channel folders (`discord`, …) with its
    /// `phoenix-<version>/Discord.app` builds (`~/Library/Application Support`, P.89).
    pub mac_support_dirs: Vec<PathBuf>,
    /// Portable mode: `<root>\phoenix\DiscordPhoenix\app`, PhoeCord Portable's own Phoenix. Found
    /// whatever `clients` in `config.toml` says (a copied folder or a deleted `data` has none).
    pub portable_phoenix_app: Option<PathBuf>,
}

impl Roots {
    /// The real machine's folders.
    pub fn system() -> Roots {
        let home = dirs::home_dir();
        let mut applications = vec![PathBuf::from("/Applications")];
        let mut flatpak_roots = vec![PathBuf::from("/var/lib/flatpak")];
        if let Some(h) = &home {
            applications.push(h.join("Applications"));
            flatpak_roots.insert(0, h.join(".local/share/flatpak"));
        }
        Roots {
            // Portable mode looks for Phoenix in `<root>\phoenix` only, never in the PC's folders.
            local_app_data: match phoecord_core::portable::current() {
                Some(p) => Some(p.phoenix_local()),
                None => dirs::data_local_dir(),
            },
            applications,
            path_dirs: std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default(),
            flatpak_roots,
            snap_roots: vec![PathBuf::from("/snap")],
            config_dirs: if cfg!(target_os = "linux") {
                dirs::config_dir().into_iter().collect()
            } else {
                Vec::new()
            },
            flatpak_config_dirs: match &home {
                Some(h) if cfg!(target_os = "linux") => vec![h.join(FLATPAK_CONFIG)],
                _ => Vec::new(),
            },
            mac_support_dirs: match &home {
                Some(h) if cfg!(target_os = "macos") => {
                    vec![h.join("Library/Application Support")]
                }
                _ => Vec::new(),
            },
            portable_phoenix_app: phoecord_core::portable::current()
                .map(|p| phoenix_app_dir(&p.phoenix_local())),
        }
    }
}

/// Every installed client on this machine.
pub fn discover() -> Vec<Client> {
    discover_in(&Roots::system())
}

/// Every client found under `roots`, in a stable order (channel, then source).
pub fn discover_in(roots: &Roots) -> Vec<Client> {
    let mut found = Vec::new();
    windows(roots, &mut found);
    phoenix(roots, &mut found);
    found.extend(roots.portable_phoenix_app.as_deref().and_then(phoenix_at));
    linux_phoenix(roots, &mut found);
    macos_phoenix(roots, &mut found);
    macos(roots, &mut found);
    linux_path(roots, &mut found);
    flatpak(roots, &mut found);
    snap(roots, &mut found);
    found.sort_by_key(order);
    found.dedup_by(|a, b| a.channel == b.channel && a.root == b.root);
    found
}

/// The order clients are listed in: by channel, then native before Flatpak and Snap, then the
/// early-access Phoenix before any other Phoenix (it is the default one, the first of its channel
/// that `launch --channel phoenix` picks), then by folder.
fn order(c: &Client) -> (&'static str, u8, bool, PathBuf) {
    (
        c.channel.name(),
        c.source.rank(),
        !is_early_access(c),
        c.root.clone(),
    )
}

/// Whether `client` is the Phoenix ordinary Stable Discord installs with early access
/// (`…\Discord\phoenix-<version>`).
#[must_use]
pub fn is_early_access(client: &Client) -> bool {
    client.channel == Channel::Phoenix
        && client
            .root
            .file_name()
            .is_some_and(|n| phoecord_loader::version::is_early_access_dir(&n.to_string_lossy()))
}

/// Every installed client: the default folders plus `extra`, folders the user picked for a client
/// installed somewhere else (`clients` in `config.toml`).
pub fn discover_with(extra: &[PathBuf]) -> Vec<Client> {
    merge(discover(), extra)
}

/// `found` plus the clients in `extra`, one per real folder: a junction or symlink to a folder
/// that is already listed (say `%LOCALAPPDATA%\DiscordCanary` pointing at another drive, which is
/// also in `clients`) does not add a second tile.
pub(crate) fn merge(found: Vec<Client>, extra: &[PathBuf]) -> Vec<Client> {
    let mut out: Vec<Client> = Vec::new();
    let picked = extra.iter().flat_map(|dir| clients_at(dir));
    for c in found.into_iter().chain(picked) {
        if !is_listed(&out, &c) {
            out.push(c);
        }
    }
    out.sort_by_key(order);
    out
}

/// Whether `listed` already holds `client`: the same channel in the same real folder, after
/// links and junctions are followed.
pub fn is_listed(listed: &[Client], client: &Client) -> bool {
    let real = real_path(&client.root);
    listed
        .iter()
        .any(|c| c.channel == client.channel && real_path(&c.root) == real)
}

/// The folder with every link and junction followed, or the path as written when it cannot be
/// resolved (it was removed, or access is denied).
fn real_path(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The clients in a folder the user picked, empty when it holds none. Accepted on every OS, so a
/// folder copied from another machine is still recognised:
/// - Windows: the `Discord` / `DiscordPTB` / `DiscordCanary` folder, one `app-x.y.z` inside it, or a
///   folder holding them; for Phoenix, `DiscordPhoenix`, its `app` folder, or a folder holding it;
/// - macOS: a `Discord*.app` bundle or a folder holding one; a Phoenix bundle (or a folder
///   holding one) is the Phoenix client, rooted in the folder that holds the bundle;
/// - Linux: the folder with the `discord` / `Discord` / `DiscordCanary` executable.
pub fn clients_at(dir: &Path) -> Vec<Client> {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // PhoeCord's Phoenix folder: `DiscordPhoenix/app`, or `DiscordPhoenix` itself.
    let parent_name = dir.parent().and_then(Path::file_name);
    if name == PHOENIX_APP
        && (parent_name == Some(PHOENIX_DIR.as_ref())
            || parent_name == Some(LINUX_PHOENIX_DIR.as_ref()))
    {
        return phoenix_at(dir).into_iter().collect();
    }
    if name == PHOENIX_DIR || name == LINUX_PHOENIX_DIR {
        return phoenix_at(&dir.join(PHOENIX_APP)).into_iter().collect();
    }
    // A channel's data folder (`~/Library/Application Support/discord`): its newest Phoenix.
    if LINUX_CONFIG_DIRS.contains(&name.as_str())
        && let Some(c) = early_access_in(dir)
    {
        return vec![c];
    }
    // One early-access build: `Discord/phoenix-x.y.z`.
    if phoecord_loader::version::is_early_access_dir(&name) {
        return phoenix_at(dir).into_iter().collect();
    }
    // macOS: a Phoenix app bundle itself, or a folder holding one (a copy of a
    // `phoenix-x.y.z`); the client's root is the folder that holds the bundle.
    if let Some(exe) = crate::discord_build::mac_phoenix_exe(dir) {
        return dir
            .parent()
            .map(|parent| mac_phoenix_client(parent, exe))
            .into_iter()
            .collect();
    }
    if let Some(exe) = crate::discord_build::mac_bundle_client(dir) {
        return vec![mac_phoenix_client(dir, exe)];
    }
    // One exact Windows build: `<channel folder>/app-x.y.z`.
    if let Some(version) = name.strip_prefix("app-") {
        let channel_dir = dir.parent().and_then(Path::file_name);
        let channel_dir = channel_dir.map(|n| n.to_string_lossy().into_owned());
        let Some((exe, channel)) = channel_dir.and_then(|d| windows_channel(&d)) else {
            return Vec::new();
        };
        if !dir.join(exe).is_file() {
            return Vec::new();
        }
        return vec![Client {
            channel,
            source: Source::Native,
            root: dir.to_path_buf(),
            exe: dir.join(exe),
            version: Some(version.to_string()),
        }];
    }
    // The folder holds the channel folders, the `.app` bundles or the Linux executable, or
    // PhoeCord's `DiscordPhoenix` (a whole `%LOCALAPPDATA%` picked, or a copy of it).
    let mut found = discover_in(&Roots {
        local_app_data: Some(dir.to_path_buf()),
        applications: vec![dir.to_path_buf()],
        path_dirs: vec![dir.to_path_buf()],
        config_dirs: vec![dir.to_path_buf()],
        ..Roots::default()
    });
    found.extend(phoenix_at(&phoenix_app_dir(dir)));
    found.extend(phoenix_at(&linux_phoenix_app_dir(dir)));
    // A Linux config folder of one channel (`~/.config/discord`) with Phoenix builds in it.
    found.extend(early_access_in(dir));
    // One folder may be reached twice (`Discord` and `discord` are one folder on Windows).
    let mut unique: Vec<Client> = Vec::new();
    for c in found {
        if !is_listed(&unique, &c) {
            unique.push(c);
        }
    }
    let mut found = unique;
    // The folder is a channel folder or a `.app` bundle itself: look from the folder above and
    // keep only what lives in it.
    if found.is_empty()
        && let Some(parent) = dir.parent()
    {
        found = discover_in(&Roots {
            local_app_data: Some(parent.to_path_buf()),
            applications: vec![parent.to_path_buf()],
            ..Roots::default()
        })
        .into_iter()
        .filter(|c| c.root.starts_with(dir))
        .collect();
    }
    found
}

/// The executable and channel of a Windows channel folder name.
fn windows_channel(dir: &str) -> Option<(&'static str, Channel)> {
    WINDOWS_CHANNELS
        .iter()
        .find(|(d, _, _)| *d == dir)
        .map(|(_, exe, ch)| (*exe, *ch))
}

const WINDOWS_CHANNELS: [(&str, &str, Channel); 3] = [
    ("Discord", "Discord.exe", Channel::Stable),
    ("DiscordPTB", "DiscordPTB.exe", Channel::Ptb),
    ("DiscordCanary", "DiscordCanary.exe", Channel::Canary),
];

/// `1.2.10` > `1.2.9`; anything that is not a number sorts lowest.
fn version_key(v: &str) -> Vec<u64> {
    v.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// The newest `app-x.y.z` folder (with the client's executable in it) inside a Windows channel
/// folder such as `%LOCALAPPDATA%\DiscordCanary`, and its version. `None` when the folder name is
/// not a known channel folder or holds no complete build.
pub fn newest_app_dir(channel_dir: &Path) -> Option<(String, PathBuf)> {
    let name = channel_dir.file_name()?.to_string_lossy().into_owned();
    let (exe, _) = windows_channel(&name)?;
    newest_build(channel_dir, exe)
}

fn newest_build(channel_dir: &Path, exe: &str) -> Option<(String, PathBuf)> {
    std::fs::read_dir(channel_dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ver = name.strip_prefix("app-")?.to_string();
            e.path().join(exe).is_file().then(|| (ver, e.path()))
        })
        .max_by_key(|(v, _)| version_key(v))
}

fn windows(roots: &Roots, out: &mut Vec<Client>) {
    let Some(local) = &roots.local_app_data else {
        return;
    };
    for (dir, exe, channel) in WINDOWS_CHANNELS {
        if let Some((version, root)) = newest_build(&local.join(dir), exe) {
            out.push(Client {
                channel,
                source: Source::Native,
                exe: root.join(exe),
                root,
                version: Some(version),
            });
        }
    }
}

/// PhoeCord's Phoenix folder in `%LOCALAPPDATA%` and the folder of the build inside it (no version
/// in its name: PhoeCord updates it in place).
const PHOENIX_DIR: &str = "DiscordPhoenix";
const PHOENIX_APP: &str = "app";

/// The Phoenix build in `app` (`…\DiscordPhoenix\app`), if its executable is there: `Discord.exe`,
/// or the name `discord-packaging.json` gives it (later packages ship `DiscordDevelopment.exe`;
/// `discord_build::client` picks). The version is read from the executable on every call (on
/// macOS from its bundle's `Info.plist`), so a build that was updated in place shows its new
/// number.
fn phoenix_at(app: &Path) -> Option<Client> {
    let exe = crate::discord_build::client(app)?;
    Some(Client {
        channel: Channel::Phoenix,
        source: Source::Native,
        root: app.to_path_buf(),
        version: pe_version::file_version(&exe)
            .or_else(|| crate::discord_build::mac_bundle_version(&exe))
            .or_else(|| linux_version(app)),
        exe,
    })
}

/// The macOS Phoenix whose bundle in `root` has the executable `exe`.
fn mac_phoenix_client(root: &Path, exe: PathBuf) -> Client {
    Client {
        channel: Channel::Phoenix,
        source: Source::Native,
        root: root.to_path_buf(),
        version: crate::discord_build::mac_bundle_version(&exe).or_else(|| linux_version(root)),
        exe,
    }
}

/// Where Flatpak Discord keeps its config, under the home folder.
const FLATPAK_CONFIG: &str = ".var/app/com.discordapp.Discord/config";
/// The folders under a Linux config folder that Discord's channels use.
const LINUX_CONFIG_DIRS: [&str; 4] = [
    "discord",
    "discordptb",
    "discordcanary",
    "discorddevelopment",
];

/// Discord's early-access Phoenix on Linux: the newest `phoenix-<version>` with a
/// `bin/discord-phoenix` in each channel's config folder.
fn linux_phoenix(roots: &Roots, out: &mut Vec<Client>) {
    for (bases, source) in [
        (&roots.config_dirs, Source::Native),
        (&roots.flatpak_config_dirs, Source::Flatpak),
    ] {
        for base in bases {
            for dir in LINUX_CONFIG_DIRS {
                out.extend(early_access_in(&base.join(dir)).map(|c| Client { source, ..c }));
            }
        }
    }
}

/// Discord's early-access Phoenix on macOS (P.89): the newest `phoenix-<version>` with a Phoenix
/// app bundle in each channel's folder under `~/Library/Application Support`. macOS may refuse to
/// list those folders to a program the user has not allowed to read other apps' data; then
/// nothing is found there, and `clients` in `config.toml` can name a copy instead.
fn macos_phoenix(roots: &Roots, out: &mut Vec<Client>) {
    for base in &roots.mac_support_dirs {
        for dir in LINUX_CONFIG_DIRS {
            out.extend(early_access_in(&base.join(dir)));
        }
    }
}

/// macOS: whether the system refuses to list a channel folder of Discord's data (`~/Library/
/// Application Support/discord`, where its early-access Phoenix lives) to this program. macOS
/// guards other apps' data, so without the user's permission Phoenix is simply not found; the
/// installer window then says how to allow it (Full Disk Access) instead of showing no Phoenix.
#[must_use]
pub fn mac_phoenix_blocked() -> bool {
    mac_phoenix_blocked_in(&Roots::system())
}

fn mac_phoenix_blocked_in(roots: &Roots) -> bool {
    roots.mac_support_dirs.iter().any(|base| {
        LINUX_CONFIG_DIRS.iter().any(|dir| {
            matches!(
                std::fs::read_dir(base.join(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied
            )
        })
    })
}

/// Where PhoeCord installs Phoenix itself on Linux, for a user whose Discord has no early access
/// (`~/.local/share/phoecord-phoenix/app`, with `bin/discord-phoenix` in it). Like the Windows
/// one it is a `clients` folder, not looked in by [`discover`].
#[must_use]
pub fn linux_phoenix_app_dir(data_local: &Path) -> PathBuf {
    data_local.join(LINUX_PHOENIX_DIR).join(PHOENIX_APP)
}

/// The folder [`linux_phoenix_app_dir`] puts the build in.
const LINUX_PHOENIX_DIR: &str = "phoecord-phoenix";

/// Where PhoeCord installs its own Phoenix on this OS: [`phoenix_app_dir`] on Windows,
/// [`linux_phoenix_app_dir`] elsewhere, both under `local_data` (`%LOCALAPPDATA%`,
/// `~/.local/share`).
#[must_use]
pub fn own_phoenix_dir(local_data: &Path) -> PathBuf {
    if cfg!(windows) {
        phoenix_app_dir(local_data)
    } else {
        linux_phoenix_app_dir(local_data)
    }
}

/// The icon of the Phoenix build `client`, when its package ships one: the first of a few known
/// places under its folder. `None`: a `.desktop` entry names the `discord` icon of the theme.
#[must_use]
pub fn linux_icon(client: &Client) -> Option<PathBuf> {
    const ICONS: [&str; 6] = [
        "share/icons/hicolor/512x512/apps/discord.png",
        "share/icons/hicolor/256x256/apps/discord.png",
        "share/pixmaps/discord.png",
        "share/discord.png",
        "resources/app.png",
        "discord.png",
    ];
    ICONS
        .iter()
        .map(|i| client.root.join(i))
        .find(|p| p.is_file())
}

/// The version of a Linux Phoenix build, which has no PE resource: the version in its folder's name
/// (`phoenix-2.0.101321`), else `discord-packaging.json`'s `version`.
fn linux_version(app: &Path) -> Option<String> {
    let name = app.file_name()?.to_string_lossy().into_owned();
    if phoecord_loader::version::is_early_access_dir(&name) {
        return Some(name["phoenix-".len()..].to_string());
    }
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(app.join("discord-packaging.json")).ok()?).ok()?;
    let v = json.get("version")?;
    let text = match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(a) => a
            .iter()
            .map(|n| n.as_u64().map(|n| n.to_string()))
            .collect::<Option<Vec<_>>>()?
            .join("."),
        _ => return None,
    };
    phoecord_loader::supported::parts(&text).map(|_| text)
}

fn phoenix(roots: &Roots, out: &mut Vec<Client>) {
    if let Some(local) = &roots.local_app_data {
        out.extend(early_access_in(&local.join(STABLE_DIR)));
    }
}

/// Ordinary Stable Discord's folder under `%LOCALAPPDATA%`.
const STABLE_DIR: &str = "Discord";
/// Discord's Phoenix data folder beside the `phoenix-<version>` builds.
const EARLY_ACCESS_DATA: &str = "phoenix";
/// Discord's launcher settings in its folder: which client its own shortcut starts.
const LAUNCHER_SETTINGS: &str = "launcher_settings.toml";

/// The newest `phoenix-<version>` folder in `discord_dir` (`%LOCALAPPDATA%\Discord`) with a client
/// in it: the Phoenix Discord's early access installed. Discord's updater adds a new folder for
/// each update, so the newest one is asked for on every call.
#[must_use]
pub fn early_access_in(discord_dir: &Path) -> Option<Client> {
    std::fs::read_dir(discord_dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !phoecord_loader::version::is_early_access_dir(&name) {
                return None;
            }
            let mut client = phoenix_at(&e.path())?;
            if client.version.is_none() {
                client.version = Some(name["phoenix-".len()..].to_string());
            }
            Some(client)
        })
        .max_by_key(|c| c.version.as_deref().map(version_key))
}

/// Where Discord's early access installs Phoenix: `%LOCALAPPDATA%\Discord`.
#[must_use]
pub fn early_access_dir(local_app_data: &Path) -> PathBuf {
    local_app_data.join(STABLE_DIR)
}

/// The data folder of the early-access Phoenix in `discord_dir` (`…\Discord\phoenix`).
#[must_use]
pub fn early_access_data(discord_dir: &Path) -> PathBuf {
    discord_dir.join(EARLY_ACCESS_DATA)
}

/// Which client Discord's own launcher starts from `discord_dir`, as `launcher_settings.toml`
/// says: `phoenix` or `app` (Electron). `None` when there is no such file or no such key.
#[must_use]
pub fn distribution(discord_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(discord_dir.join(LAUNCHER_SETTINGS)).ok()?;
    let table: toml::Table = text.parse().ok()?;
    Some(
        table
            .get("distribution")?
            .as_str()?
            .trim()
            .to_ascii_lowercase(),
    )
}

/// The early-access Phoenix that stands in for `client` (an Electron Stable install in
/// `…\Discord\app-x.y.z`) when Discord is switched to Phoenix (`distribution = "phoenix"` in
/// `launcher_settings.toml`): Discord's own shortcut starts Phoenix then, and so must PhoeCord.
/// `None` for anything else, `distribution = "app"` included.
#[must_use]
pub fn switched_to_phoenix(client: &Client) -> Option<Client> {
    if client.channel != Channel::Stable || client.source != Source::Native {
        return None;
    }
    let discord_dir = client.root.parent()?;
    if discord_dir.file_name()? != STABLE_DIR {
        return None;
    }
    (distribution(discord_dir).as_deref() == Some("phoenix"))
        .then(|| early_access_in(discord_dir))
        .flatten()
}

/// Where PhoeCord installs Phoenix itself for a user who has no early access
/// (`%LOCALAPPDATA%\DiscordPhoenix\app`). Not looked in by [`discover`]: it is one of the
/// user's `clients` (`crate::early_access::adopt_phoecord_install`).
#[must_use]
pub fn phoenix_app_dir(local_app_data: &Path) -> PathBuf {
    local_app_data.join(PHOENIX_DIR).join(PHOENIX_APP)
}

/// Whether `client` is a Phoenix PhoeCord installed (`…\DiscordPhoenix\app`, on Linux
/// `…/phoecord-phoenix/app`).
#[must_use]
pub fn is_phoecord_install(client: &Client) -> bool {
    client.channel == Channel::Phoenix
        && client.root.file_name() == Some(PHOENIX_APP.as_ref())
        && client
            .root
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == PHOENIX_DIR || n == LINUX_PHOENIX_DIR)
}

fn macos(roots: &Roots, out: &mut Vec<Client>) {
    for base in &roots.applications {
        for (app, channel) in [
            ("Discord", Channel::Stable),
            ("Discord PTB", Channel::Ptb),
            ("Discord Canary", Channel::Canary),
        ] {
            let root = base.join(format!("{app}.app"));
            let exe = root.join("Contents/MacOS").join(app);
            // Phoenix bundles carry the same names (`Discord.app`, `Discord Canary.app`): one
            // copied here is Phoenix, not the Electron client of that channel.
            if !exe.is_file() || crate::discord_build::mac_phoenix_exe(&root).is_some() {
                continue;
            }
            let version = std::fs::read_to_string(root.join("Contents/Info.plist"))
                .ok()
                .and_then(|t| plist_version(&t));
            out.push(Client {
                channel,
                source: Source::Native,
                root,
                exe,
                version,
            });
        }
    }
}

/// `CFBundleShortVersionString` from an XML `Info.plist`.
fn plist_version(text: &str) -> Option<String> {
    let after = text.split("<key>CFBundleShortVersionString</key>").nth(1)?;
    let start = after.find("<string>")? + "<string>".len();
    let end = after[start..].find("</string>")?;
    Some(after[start..start + end].trim().to_string())
}

/// `version` from the `resources/build_info.json` that Linux builds of Discord ship.
fn build_info_version(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("resources/build_info.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("version")?.as_str().map(str::to_string)
}

fn linux_path(roots: &Roots, out: &mut Vec<Client>) {
    for (names, channel) in [
        (&["discord", "Discord"][..], Channel::Stable),
        (&["discord-ptb", "DiscordPTB"][..], Channel::Ptb),
        (&["discord-canary", "DiscordCanary"][..], Channel::Canary),
    ] {
        for dir in &roots.path_dirs {
            let Some(found) = names.iter().map(|n| dir.join(n)).find(|p| p.is_file()) else {
                continue;
            };
            // `/usr/bin/discord` is usually a symlink into the package folder.
            let exe = std::fs::canonicalize(&found).unwrap_or(found);
            let root = exe.parent().map(Path::to_path_buf).unwrap_or_default();
            let version = build_info_version(&root);
            out.push(Client {
                channel,
                source: Source::Native,
                root,
                exe,
                version,
            });
            break;
        }
    }
}

fn flatpak(roots: &Roots, out: &mut Vec<Client>) {
    for base in &roots.flatpak_roots {
        for (id, channel) in [
            ("com.discordapp.Discord", Channel::Stable),
            ("com.discordapp.DiscordCanary", Channel::Canary),
        ] {
            let app = base.join("app").join(id);
            if !app.is_dir() {
                continue;
            }
            let files = app.join("current/active/files");
            // The bundled Discord sits in `discord` (Stable) or `discord-canary`.
            let root = ["discord", "discord-canary"]
                .iter()
                .map(|d| files.join(d))
                .find(|d| d.is_dir())
                .unwrap_or(files);
            let version = build_info_version(&root);
            let exe = root.join(if channel == Channel::Canary {
                "DiscordCanary"
            } else {
                "Discord"
            });
            out.push(Client {
                channel,
                source: Source::Flatpak,
                root,
                exe,
                version,
            });
        }
    }
}

fn snap(roots: &Roots, out: &mut Vec<Client>) {
    for base in &roots.snap_roots {
        let current = base.join("discord/current");
        if !current.is_dir() {
            continue;
        }
        let root = current.join("usr/share/discord");
        let version = build_info_version(&root).or_else(|| {
            let yaml = std::fs::read_to_string(current.join("meta/snap.yaml")).ok()?;
            yaml.lines()
                .find_map(|l| l.strip_prefix("version:"))
                .map(|v| v.trim().trim_matches(['\'', '"']).to_string())
        });
        out.push(Client {
            channel: Channel::Stable,
            source: Source::Snap,
            exe: root.join("Discord"),
            root,
            version,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn touch(p: &Path) {
        write(p, "");
    }

    #[test]
    fn portable_finds_its_own_phoenix_with_an_empty_config() {
        let t = tempfile::tempdir().unwrap();
        let local = t.path().join("phoenix");
        let exe = phoenix_exe(&local, Some((0, 1, 0, 2208)));
        let roots = Roots {
            local_app_data: Some(local.clone()),
            portable_phoenix_app: Some(phoenix_app_dir(&local)),
            ..Roots::default()
        };
        // `clients` is empty: only discovery itself can find it.
        let got = merge(discover_in(&roots), &[]);
        let p = got.iter().find(|c| c.channel == Channel::Phoenix).unwrap();
        assert_eq!(p.exe, exe);
        assert_eq!(p.root, phoenix_app_dir(&local));
        // Outside portable mode it is still not looked for.
        assert!(
            discover_in(&Roots {
                portable_phoenix_app: None,
                ..roots
            })
            .is_empty()
        );
    }

    #[test]
    fn windows_picks_newest_app_folder_per_channel() {
        let t = tempfile::tempdir().unwrap();
        let l = t.path();
        touch(&l.join("Discord/app-1.0.9/Discord.exe"));
        touch(&l.join("Discord/app-1.0.10/Discord.exe"));
        touch(&l.join("Discord/app-1.0.11/NotDiscord.exe")); // half-installed update: ignored
        touch(&l.join("DiscordCanary/app-1.0.500/DiscordCanary.exe"));
        touch(&l.join("DiscordPTB/Update.exe")); // no app folder: not usable
        let got = discover_in(&Roots {
            local_app_data: Some(l.to_path_buf()),
            ..Roots::default()
        });
        assert_eq!(got.len(), 2);
        let stable = got.iter().find(|c| c.channel == Channel::Stable).unwrap();
        assert_eq!(stable.version.as_deref(), Some("1.0.10"));
        assert!(
            stable
                .exe
                .ends_with(Path::new("app-1.0.10").join("Discord.exe"))
        );
        let canary = got.iter().find(|c| c.channel == Channel::Canary).unwrap();
        assert_eq!(canary.version.as_deref(), Some("1.0.500"));
    }

    #[test]
    fn macos_finds_the_newest_early_access_phoenix_bundle() {
        let t = tempfile::tempdir().unwrap();
        let support = t.path();
        let plist = |id: &str| {
            format!(
                "<dict><key>CFBundleExecutable</key><string>Discord</string>\n\
                 <key>CFBundleIdentifier</key><string>{id}</string></dict>"
            )
        };
        for ver in ["2.0.100825", "2.0.101321"] {
            let app = support.join(format!("discord/phoenix-{ver}/Discord.app/Contents"));
            touch(&app.join("MacOS/Discord"));
            write(&app.join("Info.plist"), &plist("com.hnc.Discord"));
        }
        // Electron Discord's own bundle carries the same id, and is not Phoenix.
        let electron = support.join("discordptb/phoenix-9.9.9/Discord.app/Contents");
        touch(&electron.join("MacOS/Discord"));
        touch(&electron.join("Frameworks/Electron Framework.framework/x"));
        write(&electron.join("Info.plist"), &plist("com.hnc.DiscordPTB"));
        let got = discover_in(&Roots {
            mac_support_dirs: vec![support.to_path_buf()],
            ..Roots::default()
        });
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].channel, Channel::Phoenix);
        assert_eq!(got[0].version.as_deref(), Some("2.0.101321"));
        assert!(got[0].root.ends_with("discord/phoenix-2.0.101321"));
        assert!(
            got[0]
                .exe
                .ends_with("phoenix-2.0.101321/Discord.app/Contents/MacOS/Discord")
        );
        assert!(is_early_access(&got[0]));
    }

    #[test]
    fn a_channel_data_folder_is_a_client_folder_on_macos() {
        let t = tempfile::tempdir().unwrap();
        let app = t
            .path()
            .join("discord/phoenix-2.0.101321/Discord.app/Contents");
        touch(&app.join("MacOS/Discord"));
        write(
            &app.join("Info.plist"),
            "<dict><key>CFBundleExecutable</key><string>Discord</string>\n\
             <key>CFBundleIdentifier</key><string>com.hnc.Discord</string></dict>",
        );
        let got = clients_at(&t.path().join("discord"));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].channel, Channel::Phoenix);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_macos_refuses_to_list_is_reported_as_blocked() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let roots = Roots {
            mac_support_dirs: vec![t.path().to_path_buf()],
            ..Roots::default()
        };
        assert!(!mac_phoenix_blocked_in(&roots), "no folder is not blocked");
        let dir = t.path().join("discord");
        std::fs::create_dir(&dir).unwrap();
        assert!(!mac_phoenix_blocked_in(&roots));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        // A superuser lists it anyway; then there is nothing to assert.
        let listed = std::fs::read_dir(&dir).is_ok();
        assert_eq!(mac_phoenix_blocked_in(&roots), !listed);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A macOS Phoenix bundle `<dir>/<name>.app` as Discord's package ships it: the executable
    /// is named like the bundle, the id is `com.hnc.<Discord|DiscordCanary>`.
    fn mac_phoenix(dir: &Path, name: &str, version: &str) -> PathBuf {
        let contents = dir.join(format!("{name}.app/Contents"));
        let id = format!("com.hnc.{}", name.replace(' ', ""));
        touch(&contents.join("MacOS").join(name));
        touch(&contents.join("Frameworks/Chromium Embedded Framework.framework/x"));
        write(
            &contents.join("Info.plist"),
            &format!(
                "<dict><key>CFBundleExecutable</key>\n<string>{name}</string>\n\
                 <key>CFBundleIdentifier</key>\n<string>{id}</string>\n\
                 <key>CFBundleShortVersionString</key>\n<string>{version}</string>\n\
                 <key>CFBundleVersion</key>\n<string>{version}</string></dict>"
            ),
        );
        contents.join("MacOS").join(name)
    }

    #[test]
    fn macos_finds_early_access_canary_in_its_own_folder() {
        let t = tempfile::tempdir().unwrap();
        let support = t.path();
        // As Discord Canary installs it: `discordcanary/phoenix-<v>/Discord Canary.app`.
        let exe = mac_phoenix(
            &support.join("discordcanary/phoenix-2.0.101586"),
            "Discord Canary",
            "2.0.101586",
        );
        let got = discover_in(&Roots {
            mac_support_dirs: vec![support.to_path_buf()],
            ..Roots::default()
        });
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].channel, Channel::Phoenix);
        assert_eq!(got[0].exe, exe);
        assert_eq!(got[0].version.as_deref(), Some("2.0.101586"));
        assert!(is_early_access(&got[0]));
    }

    #[test]
    fn macos_a_phoenix_bundle_in_applications_is_not_electron() {
        let t = tempfile::tempdir().unwrap();
        mac_phoenix(t.path(), "Discord", "2.0.101321");
        let got = discover_in(&Roots {
            applications: vec![t.path().to_path_buf()],
            ..Roots::default()
        });
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn macos_a_picked_phoenix_copy_is_phoenix() {
        let t = tempfile::tempdir().unwrap();
        // A copy of Phoenix made in Finder, in a folder without the version in its name.
        let copy = t.path().join("phoenix-re");
        let exe = mac_phoenix(&copy, "Discord", "2.0.101321");
        for dir in [copy.clone(), copy.join("Discord.app")] {
            let got = clients_at(&dir);
            assert_eq!(got.len(), 1, "{dir:?}: {got:?}");
            assert_eq!(got[0].channel, Channel::Phoenix);
            assert_eq!(got[0].root, copy);
            assert_eq!(got[0].exe, exe);
            assert_eq!(got[0].version.as_deref(), Some("2.0.101321"));
        }
        // Discord's own channel folder, picked: its newest build.
        let discord = t.path().join("discord");
        mac_phoenix(&discord.join("phoenix-2.0.101321"), "Discord", "2.0.101321");
        let got = clients_at(&discord);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].root.ends_with("discord/phoenix-2.0.101321"));
    }

    #[test]
    fn macos_clients_at_takes_a_standalone_phoenix_bundle_or_its_folder() {
        let t = tempfile::tempdir().unwrap();
        // A Phoenix copy the user keeps outside Discord's own folders (P.89): a folder that holds
        // `Discord.app`, not a `phoenix-<version>` or `DiscordPhoenix` folder.
        let folder = t.path().join("phoenix-re");
        let contents = folder.join("Discord.app/Contents");
        touch(&contents.join("MacOS/Discord"));
        write(
            &contents.join("Info.plist"),
            "<dict><key>CFBundleExecutable</key><string>Discord</string>\n\
             <key>CFBundleIdentifier</key><string>com.hnc.Discord</string></dict>",
        );

        // The folder that holds the bundle.
        let by_folder = clients_at(&folder);
        assert_eq!(by_folder.len(), 1, "{by_folder:?}");
        assert_eq!(by_folder[0].channel, Channel::Phoenix);
        assert!(
            by_folder[0]
                .exe
                .ends_with("Discord.app/Contents/MacOS/Discord")
        );
        assert!(
            !is_early_access(&by_folder[0]),
            "a kept copy, not early access"
        );

        // The `.app` bundle itself.
        let by_bundle = clients_at(&folder.join("Discord.app"));
        assert_eq!(by_bundle.len(), 1, "{by_bundle:?}");
        assert_eq!(by_bundle[0].channel, Channel::Phoenix);
        assert_eq!(by_bundle[0].exe, by_folder[0].exe);
    }

    #[test]
    fn macos_reads_the_bundle_version() {
        let t = tempfile::tempdir().unwrap();
        let apps = t.path();
        touch(&apps.join("Discord.app/Contents/MacOS/Discord"));
        write(
            &apps.join("Discord.app/Contents/Info.plist"),
            "<dict><key>CFBundleName</key><string>Discord</string>\n<key>CFBundleShortVersionString</key>\n<string>0.0.320</string></dict>",
        );
        touch(&apps.join("Discord PTB.app/Contents/MacOS/Discord PTB")); // no plist: version unknown
        let got = discover_in(&Roots {
            applications: vec![apps.to_path_buf(), t.path().join("missing")],
            ..Roots::default()
        });
        assert_eq!(got.len(), 2);
        let stable = got.iter().find(|c| c.channel == Channel::Stable).unwrap();
        assert_eq!(stable.version.as_deref(), Some("0.0.320"));
        let ptb = got.iter().find(|c| c.channel == Channel::Ptb).unwrap();
        assert_eq!(ptb.version, None);
    }

    #[test]
    fn linux_path_flatpak_and_snap() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        // PATH: a plain binary in a package folder with build_info.json.
        touch(&r.join("bin/discord-canary"));
        write(
            &r.join("bin/resources/build_info.json"),
            r#"{"version":"0.0.999"}"#,
        );
        // Flatpak (user installation).
        let fp = r.join("flatpak/app/com.discordapp.Discord/current/active/files/discord");
        write(
            &fp.join("resources/build_info.json"),
            r#"{"version":"0.0.70"}"#,
        );
        // Snap: version only in snap.yaml.
        write(
            &r.join("snap/discord/current/meta/snap.yaml"),
            "name: discord\nversion: '0.0.65'\n",
        );
        let got = discover_in(&Roots {
            path_dirs: vec![r.join("nothing"), r.join("bin")],
            flatpak_roots: vec![r.join("flatpak")],
            snap_roots: vec![r.join("snap")],
            ..Roots::default()
        });
        let by = |s: Source| got.iter().find(|c| c.source == s).unwrap();
        assert_eq!(by(Source::Native).channel, Channel::Canary);
        assert_eq!(by(Source::Native).version.as_deref(), Some("0.0.999"));
        assert_eq!(by(Source::Flatpak).version.as_deref(), Some("0.0.70"));
        assert_eq!(by(Source::Snap).version.as_deref(), Some("0.0.65"));
        assert_eq!(got.len(), 3);
    }

    #[test]
    fn a_picked_folder_finds_its_client() {
        let t = tempfile::tempdir().unwrap();
        // Windows layout in a custom place.
        let win = t.path().join("Games/DiscordCanary");
        touch(&win.join("app-1.0.1355/DiscordCanary.exe"));
        touch(&win.join("app-1.0.1360/DiscordCanary.exe"));
        let c = clients_at(&win);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].channel, Channel::Canary);
        assert_eq!(c[0].version.as_deref(), Some("1.0.1360"));
        // Its parent folder, and one exact build.
        assert_eq!(clients_at(&t.path().join("Games")).len(), 1);
        let one = clients_at(&win.join("app-1.0.1355"));
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].version.as_deref(), Some("1.0.1355"));
        // A macOS bundle, picked directly.
        let app = t.path().join("Apps/Discord PTB.app");
        touch(&app.join("Contents/MacOS/Discord PTB"));
        let c = clients_at(&app);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].channel, Channel::Ptb);
        // A Linux folder with the executable.
        let lin = t.path().join("opt/discord");
        touch(&lin.join("Discord"));
        assert_eq!(clients_at(&lin)[0].channel, Channel::Stable);
        // Anything else holds no client.
        let empty = t.path().join("Documents");
        fs::create_dir_all(&empty).unwrap();
        assert!(clients_at(&empty).is_empty());
        assert!(clients_at(&t.path().join("missing")).is_empty());
    }

    #[test]
    fn a_linked_folder_is_listed_once() {
        let t = tempfile::tempdir().unwrap();
        // Join part by part: `mklink` below rejects a path with `/` in it.
        let real = t.path().join("D").join("DiscordCanary");
        touch(&real.join("app-1.0.1360/DiscordCanary.exe"));
        let local = t.path().join("Local");
        fs::create_dir_all(&local).unwrap();
        let link = local.join("DiscordCanary");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&real, &link)
            .or_else(|_| {
                // A symlink needs Developer Mode; a junction does not.
                std::process::Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(&link)
                    .arg(&real)
                    .status()
                    .and_then(|s| {
                        if s.success() {
                            Ok(())
                        } else {
                            Err(std::io::Error::other(format!("mklink /J failed: {s}")))
                        }
                    })
            })
            .unwrap();
        let found = discover_in(&Roots {
            local_app_data: Some(local.clone()),
            ..Roots::default()
        });
        assert_eq!(found.len(), 1);
        // The real folder is also in `clients`, written two ways: still one tile.
        let got = merge(found, &[real.clone(), link.clone()]);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(is_listed(&got, &clients_at(&real)[0]));
        // A different folder with the same channel is a second client.
        let other = t.path().join("E/DiscordCanary");
        touch(&other.join("app-1.0.1361/DiscordCanary.exe"));
        assert!(!is_listed(&got, &clients_at(&other)[0]));
        assert_eq!(merge(got, &[other]).len(), 2);
    }

    /// `<local>/DiscordPhoenix/app/Discord.exe`, a PE with `version` as its file version.
    fn phoenix_exe(local: &Path, version: Option<(u16, u16, u16, u16)>) -> PathBuf {
        let exe = local.join("DiscordPhoenix/app/Discord.exe");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, crate::pe_version::fake_pe(version)).unwrap();
        exe
    }

    fn roots(local: &Path) -> Roots {
        Roots {
            local_app_data: Some(local.to_path_buf()),
            ..Roots::default()
        }
    }

    /// PhoeCord's own Phoenix install under `local`, listed in `clients` as after the update.
    fn picked(local: &Path) -> Vec<Client> {
        merge(Vec::new(), &[phoenix_app_dir(local)])
    }

    /// `<discord>/phoenix-<version>/Discord.exe` as Discord's early access installs it.
    fn early(discord: &Path, version: &str, pe: Option<(u16, u16, u16, u16)>) -> PathBuf {
        let exe = discord.join(format!("phoenix-{version}/Discord.exe"));
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, crate::pe_version::fake_pe(pe)).unwrap();
        exe
    }

    #[test]
    fn the_default_phoenix_is_the_newest_early_access_build_of_ordinary_discord() {
        let t = tempfile::tempdir().unwrap();
        let discord = t.path().join("Discord");
        touch(&discord.join("app-1.0.9273/Discord.exe"));
        early(&discord, "2.0.1321", Some((2, 0, 1321, 0)));
        let newest = early(&discord, "2.0.1400", Some((2, 0, 1400, 0)));
        // Discord's data folder, a half-made build and a stray folder are not builds.
        touch(&discord.join("phoenix/device_prefs.json"));
        fs::create_dir_all(discord.join("phoenix-2.0.101500")).unwrap();
        touch(&discord.join("phoenix-old/Discord.exe"));
        // PhoeCord's own install is no longer looked for by default.
        phoenix_exe(t.path(), Some((0, 1, 0, 2208)));
        let got = discover_in(&roots(t.path()));
        assert_eq!(got.len(), 2, "{got:?}");
        let p = got.iter().find(|c| c.channel == Channel::Phoenix).unwrap();
        assert_eq!(p.exe, newest);
        assert_eq!(p.root, newest.parent().unwrap());
        assert_eq!(p.version.as_deref(), Some("2.0.1400.0"));
        assert!(is_early_access(p) && !is_phoecord_install(p));
        assert_eq!(early_access_data(&discord), discord.join("phoenix"));
        let s = got.iter().find(|c| c.channel == Channel::Stable).unwrap();
        assert_eq!(s.version.as_deref(), Some("1.0.9273"));
        // Without a version resource the folder's name says it.
        let t = tempfile::tempdir().unwrap();
        early(&t.path().join("Discord"), "2.0.7", None);
        let got = discover_in(&roots(t.path()));
        assert_eq!(got[0].version.as_deref(), Some("2.0.7"));
    }

    #[test]
    fn the_early_access_phoenix_comes_before_phoecords_install() {
        let t = tempfile::tempdir().unwrap();
        early(&t.path().join("Discord"), "2.0.101321", None);
        phoenix_exe(t.path(), Some((2, 0, 1081, 0)));
        let got = merge(discover_in(&roots(t.path())), &[phoenix_app_dir(t.path())]);
        assert_eq!(got.len(), 2);
        assert!(is_early_access(&got[0]), "{got:?}");
        assert!(is_phoecord_install(&got[1]));
        // A picked early-access folder, or ordinary Discord's folder, finds it too.
        let one = clients_at(&t.path().join("Discord/phoenix-2.0.101321"));
        assert_eq!(one.len(), 1);
        assert!(is_early_access(&one[0]));
        assert!(
            clients_at(&t.path().join("Discord"))
                .iter()
                .any(is_early_access)
        );
    }

    #[test]
    fn discords_launcher_settings_say_which_client_ordinary_discord_starts() {
        let t = tempfile::tempdir().unwrap();
        let discord = t.path().join("Discord");
        touch(&discord.join("app-1.0.9273/Discord.exe"));
        let stable = || {
            discover_in(&roots(t.path()))
                .into_iter()
                .find(|c| c.channel == Channel::Stable)
                .unwrap()
        };
        // No settings file, no early access: Electron as always.
        assert_eq!(distribution(&discord), None);
        assert_eq!(switched_to_phoenix(&stable()), None);
        let settings = discord.join("launcher_settings.toml");
        write(&settings, "distribution = \"phoenix\"\n");
        // Switched, but no Phoenix build there (yet): nothing to stand in.
        assert_eq!(switched_to_phoenix(&stable()), None);
        let exe = early(&discord, "2.0.101321", None);
        assert_eq!(distribution(&discord).as_deref(), Some("phoenix"));
        assert_eq!(switched_to_phoenix(&stable()).unwrap().exe, exe);
        // Switched back: Electron again.
        write(&settings, "distribution = \"app\"\n[other]\nx = 1\n");
        assert_eq!(distribution(&discord).as_deref(), Some("app"));
        assert_eq!(switched_to_phoenix(&stable()), None);
        // A broken file is no switch.
        write(&settings, "distribution = ");
        assert_eq!(switched_to_phoenix(&stable()), None);
    }

    #[test]
    fn phoecords_install_is_found_with_the_version_of_its_executable() {
        let t = tempfile::tempdir().unwrap();
        let exe = phoenix_exe(t.path(), Some((0, 1, 0, 2208)));
        let got = picked(t.path());
        assert_eq!(got.len(), 1);
        let p = &got[0];
        assert_eq!(p.version.as_deref(), Some("0.1.0.2208"));
        assert_eq!(p.source, Source::Native);
        assert_eq!(p.exe, exe);
        assert_eq!(p.root, exe.parent().unwrap());
        assert!(is_phoecord_install(p) && !is_early_access(p));
    }

    #[test]
    fn phoenix_updated_in_place_shows_its_new_version() {
        let t = tempfile::tempdir().unwrap();
        phoenix_exe(t.path(), Some((0, 1, 0, 2208)));
        assert_eq!(picked(t.path())[0].version.as_deref(), Some("0.1.0.2208"));
        // The same folder, the executable overwritten by the next build.
        phoenix_exe(t.path(), Some((0, 1, 0, 2300)));
        let got = picked(t.path());
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].version.as_deref(), Some("0.1.0.2300"));
    }

    #[test]
    fn phoenix_without_a_readable_version_is_still_found() {
        let t = tempfile::tempdir().unwrap();
        // A PE with no version resource, then something that is not a PE at all.
        phoenix_exe(t.path(), None);
        assert_eq!(picked(t.path())[0].version, None);
        touch(&t.path().join("DiscordPhoenix/app/Discord.exe"));
        let got = picked(t.path());
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].channel, Channel::Phoenix);
        assert_eq!(got[0].version, None);
    }

    #[test]
    fn phoenix_renamed_by_its_package_is_found() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path().join("DiscordPhoenix/app");
        fs::create_dir_all(&app).unwrap();
        let exe = app.join("DiscordDevelopment.exe");
        fs::write(&exe, crate::pe_version::fake_pe(Some((0, 1, 0, 2600)))).unwrap();
        fs::write(
            app.join("discord-packaging.json"),
            r#"{"runtime_executable": "DiscordDevelopment.exe"}"#,
        )
        .unwrap();
        let got = picked(t.path());
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].channel, Channel::Phoenix);
        assert_eq!(got[0].exe, exe);
        assert_eq!(got[0].version.as_deref(), Some("0.1.0.2600"));
        // Without the packaging file the renamed executable is still known by name.
        fs::remove_file(app.join("discord-packaging.json")).unwrap();
        assert_eq!(picked(t.path())[0].exe, exe);
    }

    #[test]
    fn a_phoenix_folder_without_its_executable_is_not_a_client() {
        let t = tempfile::tempdir().unwrap();
        // Data and logs of an uninstalled or half-installed Phoenix, and the wrong layout.
        touch(&t.path().join("DiscordPhoenix/logs/libdiscord.log"));
        touch(&t.path().join("DiscordPhoenix/app/DiscordPhoenixSetup.exe"));
        touch(&t.path().join("DiscordPhoenix/Discord.exe"));
        fs::create_dir_all(t.path().join("DiscordPhoenix/app/Discord.exe")).unwrap();
        assert!(discover_in(&roots(t.path())).is_empty());
        // PhoeCord's own install is not looked for outside `%LOCALAPPDATA%`.
        let p = t.path().to_path_buf();
        phoenix_exe(&p.join("elsewhere"), Some((0, 1, 0, 1)));
        let got = discover_in(&Roots {
            applications: vec![p.join("elsewhere")],
            path_dirs: vec![p.join("elsewhere")],
            flatpak_roots: vec![p.join("elsewhere")],
            snap_roots: vec![p.join("elsewhere")],
            ..Roots::default()
        });
        assert!(got.is_empty());
    }

    #[test]
    fn a_picked_phoenix_folder_finds_its_client() {
        let t = tempfile::tempdir().unwrap();
        let exe = phoenix_exe(&t.path().join("Games"), Some((0, 1, 0, 2208)));
        let app = exe.parent().unwrap();
        let phoenix = app.parent().unwrap();
        for dir in [app, phoenix, phoenix.parent().unwrap()] {
            let c = clients_at(dir);
            assert_eq!(c.len(), 1, "{}", dir.display());
            assert_eq!(c[0].channel, Channel::Phoenix);
            assert_eq!(c[0].exe, exe);
            assert_eq!(c[0].version.as_deref(), Some("0.1.0.2208"));
        }
        // An `app` folder that is not Phoenix's holds nothing.
        touch(&t.path().join("Other/app/Discord.exe"));
        assert!(clients_at(&t.path().join("Other/app")).is_empty());
    }

    #[test]
    fn empty_machine_finds_nothing() {
        assert!(discover_in(&Roots::default()).is_empty());
        let t = tempfile::tempdir().unwrap();
        let p = t.path().to_path_buf();
        let got = discover_in(&Roots {
            local_app_data: Some(p.clone()),
            applications: vec![p.clone()],
            path_dirs: vec![p.clone()],
            flatpak_roots: vec![p.clone()],
            snap_roots: vec![p.clone()],
            config_dirs: vec![p.clone()],
            flatpak_config_dirs: vec![p.clone()],
            mac_support_dirs: vec![p],
            portable_phoenix_app: None,
        });
        assert!(got.is_empty());
    }
}

#[cfg(test)]
mod linux_phoenix_tests {
    use super::*;

    fn build(config: &Path, channel_dir: &str, version: &str) -> PathBuf {
        let root = config.join(channel_dir).join(format!("phoenix-{version}"));
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/discord-phoenix"), b"\x7fELF").unwrap();
        std::fs::write(
            root.join("discord-packaging.json"),
            br#"{"platform":"linux"}"#,
        )
        .unwrap();
        root
    }

    fn found(config: &Path) -> Vec<Client> {
        discover_in(&Roots {
            config_dirs: vec![config.to_path_buf()],
            ..Roots::default()
        })
    }

    #[test]
    fn the_newest_phoenix_under_the_config_folder_is_found_with_its_binary() {
        let t = tempfile::tempdir().unwrap();
        build(t.path(), "discord", "2.0.101200");
        let newest = build(t.path(), "discord", "2.0.101321");
        let got = found(t.path());
        assert_eq!(got.len(), 1, "{got:?}");
        let c = &got[0];
        assert_eq!(c.channel, Channel::Phoenix);
        assert_eq!(c.source, Source::Native);
        assert_eq!(c.root, newest);
        assert_eq!(c.exe, newest.join("bin/discord-phoenix"));
        assert_eq!(c.version.as_deref(), Some("2.0.101321"));
        assert!(is_early_access(c) && !is_phoecord_install(c));
        // Discord's data folder beside the builds is not one.
        assert_eq!(
            early_access_data(&t.path().join("discord")),
            t.path().join("discord/phoenix")
        );
    }

    #[test]
    fn every_channels_config_folder_is_looked_in() {
        let t = tempfile::tempdir().unwrap();
        for dir in [
            "discord",
            "discordptb",
            "discordcanary",
            "discorddevelopment",
        ] {
            build(t.path(), dir, "2.0.101321");
        }
        build(t.path(), "discordother", "2.0.101321");
        let got = found(t.path());
        assert_eq!(got.len(), 4, "{got:?}");
        // The Stable one first: `launch --channel phoenix` takes the first.
        assert!(got[0].root.starts_with(t.path().join("discord")));
        assert!(got[0].root.ends_with("phoenix-2.0.101321"));
    }

    #[test]
    fn a_folder_without_the_binary_or_a_script_only_is_not_a_client() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("discord/phoenix-2.0.101321");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Discord"), b"#!/bin/sh\n").unwrap();
        assert!(found(t.path()).is_empty());
        std::fs::create_dir_all(t.path().join("discord/phoenix")).unwrap();
        assert!(found(t.path()).is_empty());
    }

    #[test]
    fn flatpaks_config_is_a_second_root() {
        let t = tempfile::tempdir().unwrap();
        let root = build(t.path(), "discord", "2.0.101321");
        let got = discover_in(&Roots {
            flatpak_config_dirs: vec![t.path().to_path_buf()],
            ..Roots::default()
        });
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].source, Source::Flatpak);
        assert_eq!(got[0].root, root);
    }

    #[test]
    fn phoecords_own_linux_install_is_a_picked_folder() {
        let t = tempfile::tempdir().unwrap();
        let app = linux_phoenix_app_dir(t.path());
        std::fs::create_dir_all(app.join("bin")).unwrap();
        std::fs::write(app.join("bin/discord-phoenix"), b"\x7fELF").unwrap();
        std::fs::write(
            app.join("discord-packaging.json"),
            br#"{"version":[2,0,101321]}"#,
        )
        .unwrap();
        for picked in [app.clone(), app.parent().unwrap().to_path_buf()] {
            let got = clients_at(&picked);
            assert_eq!(got.len(), 1, "{picked:?}: {got:?}");
            assert!(is_phoecord_install(&got[0]) && !is_early_access(&got[0]));
            assert_eq!(got[0].exe, app.join("bin/discord-phoenix"));
            assert_eq!(got[0].version.as_deref(), Some("2.0.101321"));
        }
        // The config folder and one channel's folder can be picked too.
        let config = t.path().join("cfg");
        build(&config, "discord", "2.0.101321");
        assert_eq!(clients_at(&config).len(), 1);
        assert_eq!(clients_at(&config.join("discord")).len(), 1);
        assert_eq!(
            clients_at(&config.join("discord/phoenix-2.0.101321")).len(),
            1
        );
    }

    #[test]
    fn phoecords_own_phoenix_goes_after_discords_and_the_icon_is_the_packages() {
        let t = tempfile::tempdir().unwrap();
        build(t.path(), "discord", "2.0.101321");
        let app = linux_phoenix_app_dir(&t.path().join("share"));
        std::fs::create_dir_all(app.join("bin")).unwrap();
        std::fs::write(app.join("bin/discord-phoenix"), b"\x7fELF").unwrap();
        let both = merge(found(t.path()), std::slice::from_ref(&app));
        assert_eq!(both.len(), 2);
        assert!(is_early_access(&both[0]) && is_phoecord_install(&both[1]));
        assert_eq!(linux_icon(&both[1]), None);
        std::fs::create_dir_all(app.join("share/pixmaps")).unwrap();
        std::fs::write(app.join("share/pixmaps/discord.png"), b"png").unwrap();
        assert_eq!(
            linux_icon(&both[1]),
            Some(app.join("share/pixmaps/discord.png"))
        );
        assert_eq!(
            own_phoenix_dir(Path::new("/x")),
            if cfg!(windows) {
                PathBuf::from("/x/DiscordPhoenix/app")
            } else {
                PathBuf::from("/x/phoecord-phoenix/app")
            }
        );
    }
}
