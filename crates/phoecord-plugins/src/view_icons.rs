//! ViewIcons: full-size links to avatars, banners and icons (Vencord: ViewIcons).
//!
//! Adapted from Vencord `src/plugins/viewIcons/index.tsx` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; authors Ven, TheKodeToad, Nuckyz, nyx), and from the CDN paths
//! Discord documents. Vencord asks the client's stores for a picture's link; here the picture
//! hashes are collected from what the client receives (`READY`, `READY_SUPPLEMENTAL`, guild,
//! channel, member, message and presence events, and the answers to `GET /users/{id}/profile`).
//! Traffic is never changed.
//!
//! # For a UI (task 2.4.9)
//!
//! [`Icons`] answers what a context menu or a click on a picture shows: [`Icons::user`],
//! [`Icons::server`] and [`Icons::group`] list the pictures there are, in menu order, each with
//! the link to show (the `format` and `imgSize` settings) and the full-size one. [`Image`] builds
//! a link from a hash for a caller that already has one. The built-in plugin fills
//! [`shared_icons`], and only while it is on. A picture nothing was heard about is not listed.
//!
//! Settings (`[plugins.view_icons]`): `format` (`webp`, `png`, `jpg`; still pictures only,
//! animated ones are always animated WebP), `imgSize` (`128` to `4096`, default `1024`).
//!
//! Menu entries (task 2.4.11): "View Avatar", and for who has one "View Server Avatar" and "View
//! Avatar Decoration", in a user's menu, "View Icon" and "View Banner" in a server's (the user's
//! banner entry is run by the profile alone, as Vencord has it in no user menu). A click opens the picture at full size
//! through the opener a UI in the same process registers ([`set_opener`]: the browser, as the
//! profile's buttons do); with none, or when the opener refuses, the link is shown as a
//! notification. A picture nothing was heard about yet gives a notification saying so.
//! On the proxy transport `phoecord launch` sets the openers (`phoecord-loader`, `shell`).
//!
//! Image window (task 2.4.10): where the host draws modals (an in-process launch on Phoenix) a
//! menu entry opens the picture in one, with "Open in Browser" (the full-size link, through the
//! opener) and "Close"; elsewhere it opens in the browser as above.
//!
//! Profile buttons (task 2.4.16): the profile's picture buttons run the user menu entries
//! ([`MENU_AVATAR`], [`MENU_SERVER_AVATAR`], [`MENU_BANNER`]), so a click opens the same image
//! window as Vencord's click on the picture does.
//!
//! The client's own avatar in a profile (task 2.4.16): the loader's `hooks::avatar` makes a
//! profile-sized avatar clickable and a click runs the same menu entries.
//!
//! Copy and save in the media viewer (P.1, from the reference mod `view-icons`): an avatar opened in the
//! client's media viewer has no copy and save, which an attachment has. While this plugin is on
//! (read when the client starts) the loader's `hooks::avatar_viewer` turns them on, on the
//! function that builds the viewer's start for an avatar.
//!
//! Not ported: a click on group DM icons (no hook is located for their element; the reference mod has
//! none).

use crate::state::{Bounded, Members, dispatch_data, is_one_of, patch_text};
use phoecord_core::route::query_pairs;
use phoecord_core::{
    ButtonTone, Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal, ModalButton,
    ModalItem, Plugin, UiEvent, Val, Verdict,
};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

pub const PLUGIN_ID: &str = "view_icons";
const EVENTS: &[&str] = &[
    "READY",
    "READY_SUPPLEMENTAL",
    "GUILD_CREATE",
    "GUILD_UPDATE",
    "GUILD_DELETE",
    "CHANNEL_CREATE",
    "CHANNEL_UPDATE",
    "CHANNEL_DELETE",
    "GUILD_MEMBER_ADD",
    "GUILD_MEMBER_UPDATE",
    "GUILD_MEMBERS_CHUNK",
    "GUILD_MEMBER_LIST_UPDATE",
    "MESSAGE_CREATE",
    "PRESENCE_UPDATE",
    "TYPING_START",
    "VOICE_STATE_UPDATE",
    "USER_UPDATE",
];
const CDN: &str = "https://cdn.discordapp.com";
/// The side of the full-size picture, the largest the CDN serves.
pub const FULL_SIZE: u32 = 4096;
/// The sizes the `imgSize` setting offers.
pub const SIZES: [u32; 6] = [128, 256, 512, 1024, 2048, 4096];
const DEFAULT_SIZE: u32 = 1024;
const USERS: usize = 20_000;
const SERVERS: usize = 1_000;
const GROUPS: usize = 1_000;
const GROUP_DM: i64 = 3;

/// The user menu entries, which the profile's picture buttons run too (2.4.16).
pub const MENU_AVATAR: &str = "view_avatar";
pub const MENU_SERVER_AVATAR: &str = "view_server_avatar";
pub const MENU_BANNER: &str = "view_banner";
pub const MENU_DECORATION: &str = "view_avatar_decoration";
const MENU_ICON: &str = "view_icon";
const MENU_SERVER_BANNER: &str = "view_server_banner";
/// The image window's modal id and its buttons.
const WINDOW: &str = "picture";
const WINDOW_OPEN: &str = "open";
const WINDOW_CLOSE: &str = "close";
/// How big the window shows a square picture, and a banner (Discord's 5:2).
const WINDOW_SQUARE: u32 = 512;
const WINDOW_BANNER: (u32, u32) = (600, 240);

/// Opens a link outside the client (the browser); `false` when it was not opened.
pub type Opener = fn(&str) -> bool;

static OPENER: OnceLock<Opener> = OnceLock::new();

/// How a UI in the same process opens the pictures the menu entries ask for. The first one set
/// stays.
pub fn set_opener(open: Opener) {
    let _ = OPENER.set(open);
}

/// The format of a still picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Webp,
    Png,
    Jpg,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Webp, Format::Png, Format::Jpg];

    pub fn id(self) -> &'static str {
        match self {
            Format::Webp => "webp",
            Format::Png => "png",
            Format::Jpg => "jpg",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub format: Format,
    /// The side of the picture shown, one of [`SIZES`].
    pub size: u32,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            format: Format::default(),
            size: DEFAULT_SIZE,
        }
    }
}

impl Options {
    /// The `format` and `imgSize` settings; a value Vencord does not offer keeps the default.
    pub fn read(host: &dyn Host) -> Options {
        let format = host
            .setting("format")
            .and_then(|v| Format::ALL.into_iter().find(|f| v.as_str() == Some(f.id())));
        let size = host.setting("imgSize").and_then(|v| {
            let n = v
                .as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))?;
            SIZES.into_iter().find(|&size| i64::from(size) == n)
        });
        Options {
            format: format.unwrap_or_default(),
            size: size.unwrap_or(DEFAULT_SIZE),
        }
    }
}

/// A picture on Discord's CDN, by what names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Image {
    Avatar {
        user: u64,
        hash: String,
    },
    /// The picture of a user who set none; `discriminator` is 0 for the new usernames.
    DefaultAvatar {
        user: u64,
        discriminator: u32,
    },
    MemberAvatar {
        guild: u64,
        user: u64,
        hash: String,
    },
    Decoration {
        asset: String,
    },
    Banner {
        user: u64,
        hash: String,
    },
    MemberBanner {
        guild: u64,
        user: u64,
        hash: String,
    },
    ServerIcon {
        guild: u64,
        hash: String,
    },
    ServerBanner {
        guild: u64,
        hash: String,
    },
    GroupIcon {
        channel: u64,
        hash: String,
    },
}

/// A picture's two links.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// What to show, at the chosen size.
    pub url: String,
    /// The same at [`FULL_SIZE`], for "open in browser".
    pub original: String,
}

/// Hashes come from the server and go into links the user may open: letters, digits and `_` only.
fn plain(hash: &str) -> bool {
    !hash.is_empty() && hash.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl Image {
    /// `None` for a hash that is not plain.
    pub fn picture(&self, options: Options) -> Option<Picture> {
        let (path, hash) = match self {
            Image::DefaultAvatar {
                user,
                discriminator,
            } => {
                let index = match discriminator {
                    0 => (user >> 22) % 6,
                    n => u64::from(n % 5),
                };
                let url = format!("{CDN}/embed/avatars/{index}.png");
                return Some(Picture {
                    original: url.clone(),
                    url,
                });
            }
            // An animated decoration is an animated PNG; another format would lose that.
            Image::Decoration { asset } => {
                let at = |size| {
                    format!(
                        "{CDN}/avatar-decoration-presets/{asset}.png?size={size}&passthrough=true"
                    )
                };
                return plain(asset).then(|| Picture {
                    url: at(options.size),
                    original: at(FULL_SIZE),
                });
            }
            Image::Avatar { user, hash } => (format!("avatars/{user}"), hash),
            Image::MemberAvatar { guild, user, hash } => {
                (format!("guilds/{guild}/users/{user}/avatars"), hash)
            }
            Image::Banner { user, hash } => (format!("banners/{user}"), hash),
            Image::MemberBanner { guild, user, hash } => {
                (format!("guilds/{guild}/users/{user}/banners"), hash)
            }
            Image::ServerIcon { guild, hash } => (format!("icons/{guild}"), hash),
            Image::ServerBanner { guild, hash } => (format!("banners/{guild}"), hash),
            Image::GroupIcon { channel, hash } => (format!("channel-icons/{channel}"), hash),
        };
        if !plain(hash) {
            return None;
        }
        // An `a_` hash is an animated picture.
        let (format, animated) = if hash.starts_with("a_") {
            (Format::Webp, "&animated=true")
        } else {
            (options.format, "")
        };
        let at = |size| {
            let ext = format.id();
            format!("{CDN}/{path}/{hash}.{ext}?size={size}{animated}")
        };
        Some(Picture {
            url: at(options.size),
            original: at(FULL_SIZE),
        })
    }
}

/// What a listed picture is; the UI names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Avatar,
    ServerAvatar,
    Decoration,
    Banner,
    ServerBanner,
    ServerIcon,
    GroupIcon,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub picture: Picture,
}

#[derive(Default)]
struct User {
    /// `None`: not heard of. `Some(None)`: they set none.
    avatar: Option<Option<String>>,
    discriminator: u32,
    banner: Option<String>,
    decoration: Option<String>,
}

#[derive(Default)]
struct Member {
    avatar: Option<String>,
    banner: Option<String>,
}

#[derive(Default)]
struct Server {
    icon: Option<String>,
    banner: Option<String>,
}

struct State {
    options: Options,
    users: Bounded<u64, User>,
    members: Bounded<(u64, u64), Member>,
    servers: Bounded<u64, Server>,
    groups: Bounded<u64, Option<String>>,
    /// Someone got or lost a server avatar or a decoration: the menu gate's sets changed.
    gate_changed: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            options: Options::default(),
            users: Bounded::new(USERS),
            members: Bounded::new(USERS),
            servers: Bounded::new(SERVERS),
            groups: Bounded::new(GROUPS),
            gate_changed: false,
        }
    }
}

impl State {
    /// A user object, whole or partial: a missing field says nothing, `null` removes.
    fn user(&mut self, u: &Val) {
        let Some(id) = u.id_at(&["id"]) else { return };
        let user = self.users.or_default(id);
        if let Some(hash) = u.get("avatar") {
            user.avatar = Some(hash.as_str().map(str::to_string));
        }
        if let Some(n) = u.str_at(&["discriminator"]).and_then(|d| d.parse().ok()) {
            user.discriminator = n;
        }
        patch_text(&mut user.banner, u, "banner");
        if let Some(data) = u.get("avatar_decoration_data") {
            let had = user.decoration.is_some();
            user.decoration = data.str_at(&["asset"]).map(str::to_string);
            self.gate_changed |= had != user.decoration.is_some();
        }
    }

    fn member(&mut self, guild: u64, user: u64, m: &Val) {
        if let Some(u) = m.get("user") {
            self.user(u);
        }
        let has = |key| m.get(key).is_some();
        if self.members.get(&(guild, user)).is_none() && !has("avatar") && !has("banner") {
            return;
        }
        let member = self.members.or_default((guild, user));
        let had = member.avatar.is_some();
        patch_text(&mut member.avatar, m, "avatar");
        self.gate_changed |= had != member.avatar.is_some();
        patch_text(&mut member.banner, m, "banner");
    }

    fn server(&mut self, g: &Val) {
        let Some(id) = g.id_at(&["id"]) else { return };
        // User accounts put these under `properties`.
        let fields = g.get("properties").unwrap_or(g);
        if fields.get("icon").is_none() && fields.get("banner").is_none() {
            return;
        }
        let server = self.servers.or_default(id);
        patch_text(&mut server.icon, fields, "icon");
        patch_text(&mut server.banner, fields, "banner");
    }

    fn channel(&mut self, c: &Val) {
        if c.get("type").and_then(Val::as_i64) != Some(GROUP_DM) {
            return;
        }
        let Some(id) = c.id_at(&["id"]) else { return };
        patch_text(self.groups.or_default(id), c, "icon");
        for u in c.get("recipients").map(Val::as_list).unwrap_or(&[]) {
            self.user(u);
        }
    }

    fn observe(&mut self, name: &str, d: &Val) {
        let list = |key| d.get(key).map(Val::as_list).unwrap_or(&[]);
        match name {
            "READY" => {
                if let Some(u) = d.get("user") {
                    self.user(u);
                }
                for u in list("users") {
                    self.user(u);
                }
                for g in list("guilds") {
                    self.server(g);
                }
                for c in list("private_channels") {
                    self.channel(c);
                }
            }
            "GUILD_CREATE" | "GUILD_UPDATE" => self.server(d),
            "GUILD_DELETE" => {
                // `unavailable: true` is an outage, not a leave.
                if d.get("unavailable").and_then(Val::as_bool) != Some(true)
                    && let Some(id) = d.id_at(&["id"])
                {
                    self.servers.remove(&id);
                    self.members.retain(|&(guild, _)| guild != id);
                }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => self.channel(d),
            "CHANNEL_DELETE" => {
                if let Some(id) = d.id_at(&["id"]) {
                    self.groups.remove(&id);
                }
            }
            "USER_UPDATE" => self.user(d),
            "PRESENCE_UPDATE" => {
                if let Some(u) = d.get("user") {
                    self.user(u);
                }
            }
            "MESSAGE_CREATE" => {
                if let Some(u) = d.get("author") {
                    self.user(u);
                }
                for u in list("mentions") {
                    self.user(u);
                }
            }
            _ => {}
        }
        Members::each(name, d, |guild, user, m| self.member(guild, user, m));
    }

    /// The answer to `GET /users/{id}/profile`; `guild` is the server it was asked for.
    fn profile(&mut self, body: &Val, guild: Option<u64>) {
        let Some(user) = body.id_at(&["user", "id"]) else {
            return;
        };
        if let Some(u) = body.get("user") {
            self.user(u);
        }
        let guild = guild.or_else(|| body.id_at(&["guild_member_profile", "guild_id"]));
        let Some(guild) = guild else { return };
        if let Some(m) = body.get("guild_member") {
            self.member(guild, user, m);
        }
        if let Some(banner) = body.str_at(&["guild_member_profile", "banner"]) {
            self.members.or_default((guild, user)).banner = Some(banner.to_string());
        }
    }

    fn entries(&self, images: impl IntoIterator<Item = (Kind, Option<Image>)>) -> Vec<Entry> {
        images
            .into_iter()
            .filter_map(|(kind, image)| {
                Some(Entry {
                    kind,
                    picture: image?.picture(self.options)?,
                })
            })
            .collect()
    }
}

/// The pictures the client has told about: the model a UI reads.
#[derive(Default)]
pub struct Icons(Mutex<State>);

impl Icons {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A user's pictures: avatar (the default one if they set none), server avatar, avatar
    /// decoration, banner, server banner. `guild` is the server the user is looked at in.
    pub fn user(&self, user: u64, guild: Option<u64>) -> Vec<Entry> {
        let state = self.lock();
        let known = state.users.get(&user);
        let member = guild.and_then(|g| Some((g, state.members.get(&(g, user))?)));
        let avatar = known.and_then(|u| {
            Some(match u.avatar.as_ref()? {
                Some(hash) => Image::Avatar {
                    user,
                    hash: hash.clone(),
                },
                None => Image::DefaultAvatar {
                    user,
                    discriminator: u.discriminator,
                },
            })
        });
        let server_avatar = member.and_then(|(guild, m)| {
            let hash = m.avatar.clone()?;
            Some(Image::MemberAvatar { guild, user, hash })
        });
        let decoration = known
            .and_then(|u| u.decoration.clone())
            .map(|asset| Image::Decoration { asset });
        let banner = known
            .and_then(|u| u.banner.clone())
            .map(|hash| Image::Banner { user, hash });
        let server_banner = member.and_then(|(guild, m)| {
            let hash = m.banner.clone()?;
            Some(Image::MemberBanner { guild, user, hash })
        });
        state.entries([
            (Kind::Avatar, avatar),
            (Kind::ServerAvatar, server_avatar),
            (Kind::Decoration, decoration),
            (Kind::Banner, banner),
            (Kind::ServerBanner, server_banner),
        ])
    }

    /// The members with a server avatar, as the menu gate has them ([`pair`](crate::menu_gate::pair)
    /// of the user and the server).
    pub fn server_avatars(&self) -> Vec<u64> {
        self.lock()
            .members
            .oldest_first()
            .filter(|(_, m)| m.avatar.is_some())
            .map(|(&(guild, user), _)| crate::menu_gate::pair(user, guild))
            .collect()
    }

    /// The users with an avatar decoration.
    pub fn decorated(&self) -> Vec<u64> {
        self.lock()
            .users
            .oldest_first()
            .filter(|(_, u)| u.decoration.is_some())
            .map(|(&id, _)| id)
            .collect()
    }

    /// Changes the model, and tells the menu gate when its sets changed with it.
    fn learn(&self, change: impl FnOnce(&mut State)) {
        let changed = {
            let mut state = self.lock();
            change(&mut state);
            std::mem::take(&mut state.gate_changed)
        };
        if changed {
            crate::menu_gate::changed();
        }
    }

    /// A server's icon and banner.
    pub fn server(&self, guild: u64) -> Vec<Entry> {
        let state = self.lock();
        let server = state.servers.get(&guild);
        let icon = server
            .and_then(|s| s.icon.clone())
            .map(|hash| Image::ServerIcon { guild, hash });
        let banner = server
            .and_then(|s| s.banner.clone())
            .map(|hash| Image::ServerBanner { guild, hash });
        state.entries([(Kind::ServerIcon, icon), (Kind::ServerBanner, banner)])
    }

    /// A group DM's icon, if it has one of its own.
    pub fn group(&self, channel: u64) -> Vec<Entry> {
        let state = self.lock();
        let icon = state
            .groups
            .get(&channel)
            .cloned()
            .flatten()
            .map(|hash| Image::GroupIcon { channel, hash });
        state.entries([(Kind::GroupIcon, icon)])
    }
}

/// The model the built-in plugin fills, which a UI hook in the same process reads.
pub fn shared_icons() -> Arc<Icons> {
    static SHARED: OnceLock<Arc<Icons>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// Opens a full-size link in the browser, or shows it.
fn open_original(host: &mut dyn Host, original: &str) {
    if !OPENER.get().is_some_and(|open| open(original)) {
        host.notify("ViewIcons", original);
    }
}

/// The image window of `picture` ([`WINDOW`]).
fn window(host: &dyn Host, kind: Kind, picture: &Picture) -> Modal {
    let title = match kind {
        Kind::ServerAvatar => "menu-view-server-avatar",
        Kind::Banner | Kind::ServerBanner => "menu-view-banner",
        Kind::ServerIcon | Kind::GroupIcon => "menu-view-icon",
        Kind::Avatar => "menu-view-avatar",
        Kind::Decoration => "menu-view-decoration",
    };
    let (width, height) = match kind {
        Kind::Banner | Kind::ServerBanner => WINDOW_BANNER,
        _ => (WINDOW_SQUARE, WINDOW_SQUARE),
    };
    Modal::new(WINDOW, host.t(title, &[]))
        .image(picture.url.clone(), width, height)
        // A client with no image element (Phoenix 0.1.0.2498) shows the link instead.
        .with(ModalItem::Muted(picture.original.clone()))
        .button(
            ModalButton::new(WINDOW_OPEN, host.t("window-open-browser", &[]))
                .tone(ButtonTone::Primary)
                .keep_open(),
        )
        .button(ModalButton::new(WINDOW_CLOSE, host.t("window-close", &[])))
}

/// Opens a menu entry's picture: in the image window where the host draws modals, else at full
/// size in the browser; or says why not. Returns the full-size link of an open window.
fn show(host: &mut dyn Host, kind: Kind, picture: Option<Picture>) -> Option<String> {
    match picture {
        Some(p) => {
            let modal = window(host, kind, &p);
            if host.open_modal(modal).is_ok() {
                return Some(p.original);
            }
            open_original(host, &p.original);
        }
        None => {
            let body = host.t("notice-not-known", &[]);
            host.notify("ViewIcons", &body);
        }
    }
    None
}

/// `GET /users/{id}/profile`.
fn is_profile(method: &str, route: &str) -> bool {
    method == "GET"
        && route
            .trim_end_matches('/')
            .strip_prefix("/users/")
            .and_then(|r| r.strip_suffix("/profile"))
            .is_some_and(|id| id.parse::<u64>().is_ok())
}

pub struct ViewIcons {
    manifest: Manifest,
    model: Arc<Icons>,
    /// The full-size link of the picture in the open image window.
    window: Mutex<Option<String>>,
}

impl ViewIcons {
    pub fn new() -> ViewIcons {
        ViewIcons::with_model(Arc::default())
    }

    /// The plugin, keeping what it learns in `model`.
    pub fn with_model(model: Arc<Icons>) -> ViewIcons {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ViewIcons",
            env!("CARGO_PKG_VERSION"),
            "Full-size links to avatars, banners and server icons",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("ViewIcons".into());
        m.menu = vec![
            MenuEntry::new(MENU_AVATAR, "menu-view-avatar")
                .with_icon("Image")
                .in_menu(MenuKind::User),
            MenuEntry::new(MENU_SERVER_AVATAR, "menu-view-server-avatar")
                .with_icon("Image")
                .in_menu(MenuKind::User),
            MenuEntry::new(MENU_DECORATION, "menu-view-decoration")
                .with_icon("Image")
                .in_menu(MenuKind::User),
            MenuEntry::new(MENU_BANNER, "menu-view-banner")
                .with_icon("Image")
                .in_menu(MenuKind::User),
            MenuEntry::new(MENU_ICON, "menu-view-icon")
                .with_icon("Image")
                .in_menu(MenuKind::Server),
            MenuEntry::new(MENU_SERVER_BANNER, "menu-view-banner")
                .with_icon("Image")
                .in_menu(MenuKind::Server),
        ];
        ViewIcons {
            manifest: m,
            model,
            window: Mutex::new(None),
        }
    }

    /// The picture a menu entry asks for, from what was heard so far.
    fn menu_picture(&self, event: &UiEvent<'_>) -> Option<(Kind, Option<Picture>)> {
        let (entries, kind) = match *event {
            UiEvent::UserMenuAction {
                entry,
                user_id,
                guild_id,
                ..
            } => {
                let kind = match entry {
                    MENU_AVATAR => Kind::Avatar,
                    MENU_SERVER_AVATAR => Kind::ServerAvatar,
                    MENU_DECORATION => Kind::Decoration,
                    MENU_BANNER => Kind::Banner,
                    _ => return None,
                };
                (self.model.user(user_id, guild_id), kind)
            }
            UiEvent::ServerMenuAction { entry, guild_id } => {
                let kind = match entry {
                    MENU_ICON => Kind::ServerIcon,
                    MENU_SERVER_BANNER => Kind::ServerBanner,
                    _ => return None,
                };
                (self.model.server(guild_id), kind)
            }
            _ => return None,
        };
        Some((
            kind,
            entries
                .into_iter()
                .find(|e| e.kind == kind)
                .map(|e| e.picture),
        ))
    }
}

impl Default for ViewIcons {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ViewIcons {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => is_one_of(name, EVENTS),
            EventKind::RestResponse { method, route } => is_profile(method, route),
            EventKind::Ui { name } => matches!(
                *name,
                "user_menu_action" | "server_menu_action" | "modal_action" | "modal_closed"
            ),
            _ => false,
        }
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } if is_one_of(name, EVENTS) => {
                let options = Options::read(host);
                self.model.learn(|state| {
                    state.options = options;
                    state.observe(name, dispatch_data(payload));
                });
            }
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                body,
            } if is_profile(method, route) => {
                let guild = host.request_query().and_then(|query| {
                    query_pairs(&query)
                        .into_iter()
                        .find(|(key, _)| key == "guild_id")?
                        .1
                        .parse()
                        .ok()
                });
                let options = Options::read(host);
                self.model.learn(|state| {
                    state.options = options;
                    state.profile(body, guild);
                });
            }
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => {
                let original = self
                    .window
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if let (WINDOW_OPEN, Some(original)) = (action, original) {
                    open_original(host, &original);
                }
            }
            Event::Ui(UiEvent::ModalClosed { modal: WINDOW, .. }) => {
                *self.window.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            Event::Ui(ui) => {
                if let Some((kind, picture)) = self.menu_picture(&ui) {
                    let open = show(host, kind, picture);
                    if open.is_some() {
                        *self.window.lock().unwrap_or_else(|e| e.into_inner()) = open;
                    }
                }
            }
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, j};
    use phoecord_core::Val;
    use phoecord_plugin_runtime::{Chain, Outcome};
    use std::sync::Arc;

    const CDN: &str = "https://cdn.discordapp.com";

    fn setup() -> (Arc<Icons>, Chain, Cfg) {
        let model = Arc::new(Icons::default());
        let chain = Chain::new(vec![Box::new(ViewIcons::with_model(model.clone()))]);
        (model, chain, Cfg::default())
    }

    fn feed(chain: &Chain, h: &mut Cfg, name: &str, json: &str) {
        let mut d = j(json);
        let out = chain.dispatch(h, name, &mut d, &mut Vec::new());
        assert_eq!(out, Outcome::Untouched, "{name}");
    }

    fn urls(entries: &[Entry]) -> Vec<(Kind, String)> {
        entries
            .iter()
            .map(|e| (e.kind, e.picture.url.replace(CDN, "")))
            .collect()
    }

    #[test]
    fn a_picture_is_shown_at_the_chosen_size_and_opened_in_full() {
        let picture = Image::Avatar {
            user: 1,
            hash: "ab".into(),
        }
        .picture(Options::default())
        .unwrap();
        assert_eq!(picture.url, format!("{CDN}/avatars/1/ab.webp?size=1024"));
        assert_eq!(
            picture.original,
            format!("{CDN}/avatars/1/ab.webp?size=4096")
        );
    }

    #[test]
    fn the_format_setting_applies_to_still_pictures_only() {
        let options = Options {
            format: Format::Png,
            size: 256,
        };
        let url = |hash: &str| {
            let image = Image::Banner {
                user: 1,
                hash: hash.into(),
            };
            image.picture(options).unwrap().url
        };
        assert_eq!(url("ab"), format!("{CDN}/banners/1/ab.png?size=256"));
        assert_eq!(
            url("a_ab"),
            format!("{CDN}/banners/1/a_ab.webp?size=256&animated=true")
        );
    }

    #[test]
    fn every_kind_of_picture_has_its_cdn_path() {
        let h = || "ab".to_string();
        let cases = [
            (
                Image::MemberAvatar {
                    guild: 2,
                    user: 1,
                    hash: h(),
                },
                "/guilds/2/users/1/avatars/ab",
            ),
            (
                Image::MemberBanner {
                    guild: 2,
                    user: 1,
                    hash: h(),
                },
                "/guilds/2/users/1/banners/ab",
            ),
            (
                Image::ServerIcon {
                    guild: 2,
                    hash: h(),
                },
                "/icons/2/ab",
            ),
            (
                Image::ServerBanner {
                    guild: 2,
                    hash: h(),
                },
                "/banners/2/ab",
            ),
            (
                Image::GroupIcon {
                    channel: 3,
                    hash: h(),
                },
                "/channel-icons/3/ab",
            ),
        ];
        for (image, path) in cases {
            let url = image.picture(Options::default()).unwrap().url;
            assert_eq!(url, format!("{CDN}{path}.webp?size=1024"));
        }
    }

    #[test]
    fn a_hash_that_is_not_plain_gives_no_link() {
        for hash in ["", "../x", "ab?size=1", "a b", "ab/cd"] {
            let image = Image::Avatar {
                user: 1,
                hash: hash.into(),
            };
            assert_eq!(image.picture(Options::default()), None, "{hash:?}");
        }
    }

    #[test]
    fn decorations_and_default_avatars_have_one_form() {
        let decoration = Image::Decoration {
            asset: "a_1f".into(),
        }
        .picture(Options {
            format: Format::Jpg,
            size: 128,
        })
        .unwrap();
        assert_eq!(
            decoration.url,
            format!("{CDN}/avatar-decoration-presets/a_1f.png?size=128&passthrough=true")
        );
        // The new usernames take the default from the id, the old ones from the discriminator.
        let new = Image::DefaultAvatar {
            user: 7 << 22,
            discriminator: 0,
        };
        assert_eq!(
            new.picture(Options::default()).unwrap().url,
            format!("{CDN}/embed/avatars/1.png")
        );
        let old = Image::DefaultAvatar {
            user: 7 << 22,
            discriminator: 1234,
        };
        assert_eq!(
            old.picture(Options::default()).unwrap().original,
            format!("{CDN}/embed/avatars/4.png")
        );
    }

    #[test]
    fn the_settings_choose_format_and_size_and_bad_values_keep_the_default() {
        let mut h = Cfg::default()
            .with("format", Val::Str("jpg".into()))
            .with("imgSize", Val::Str("512".into()));
        assert_eq!(
            Options::read(&h),
            Options {
                format: Format::Jpg,
                size: 512
            }
        );
        h = Cfg::default()
            .with("format", Val::Str("bmp".into()))
            .with("imgSize", Val::Int(100));
        assert_eq!(Options::read(&h), Options::default());
        assert_eq!(
            Options::read(&Cfg::default().with("imgSize", Val::Int(128))).size,
            128
        );
    }

    #[test]
    fn ready_gives_users_servers_and_group_dms() {
        let (model, chain, mut h) = setup();
        feed(
            &chain,
            &mut h,
            "READY",
            r#"{
            "user":{"id":"1","avatar":"me","avatar_decoration_data":{"asset":"deco"}},
            "users":[{"id":"2","avatar":null,"discriminator":"0"}],
            "guilds":[{"id":"10","properties":{"icon":"ico","banner":"ban"},
                       "members":[{"user":{"id":"2"},"avatar":"srv","banner":"srvban"}]},
                      {"id":"11","unavailable":true}],
            "merged_members":[[{"user_id":"1","avatar":"mine"}]],
            "private_channels":[{"id":"20","type":3,"icon":"grp"},{"id":"21","type":1}]}"#,
        );
        assert_eq!(
            urls(&model.user(1, Some(10))),
            [
                (Kind::Avatar, "/avatars/1/me.webp?size=1024".into()),
                (
                    Kind::ServerAvatar,
                    "/guilds/10/users/1/avatars/mine.webp?size=1024".into()
                ),
                (
                    Kind::Decoration,
                    "/avatar-decoration-presets/deco.png?size=1024&passthrough=true".into()
                ),
            ]
        );
        assert_eq!(
            urls(&model.user(2, Some(10))),
            [
                (Kind::Avatar, "/embed/avatars/0.png".into()),
                (
                    Kind::ServerAvatar,
                    "/guilds/10/users/2/avatars/srv.webp?size=1024".into()
                ),
                (
                    Kind::ServerBanner,
                    "/guilds/10/users/2/banners/srvban.webp?size=1024".into()
                ),
            ]
        );
        assert_eq!(
            urls(&model.user(2, None)).len(),
            1,
            "no server pictures outside a server"
        );
        assert_eq!(
            urls(&model.server(10)),
            [
                (Kind::ServerIcon, "/icons/10/ico.webp?size=1024".into()),
                (Kind::ServerBanner, "/banners/10/ban.webp?size=1024".into()),
            ]
        );
        assert_eq!(
            urls(&model.group(20)),
            [(
                Kind::GroupIcon,
                "/channel-icons/20/grp.webp?size=1024".into()
            )]
        );
        assert!(model.group(21).is_empty() && model.server(11).is_empty());
        assert!(model.user(99, None).is_empty(), "nothing known about them");
    }

    #[test]
    fn updates_change_only_what_they_carry() {
        let (model, chain, mut h) = setup();
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"10","icon":"ico","banner":"ban",
            "members":[{"user":{"id":"2","avatar":"old"},"avatar":"srv"}]}"#,
        );
        // A presence carries a partial user: a missing field says nothing, null removes.
        feed(&chain, &mut h, "PRESENCE_UPDATE", r#"{"user":{"id":"2"}}"#);
        assert_eq!(model.user(2, Some(10)).len(), 2);
        feed(
            &chain,
            &mut h,
            "USER_UPDATE",
            r#"{"id":"2","avatar":"new"}"#,
        );
        feed(
            &chain,
            &mut h,
            "GUILD_MEMBER_UPDATE",
            r#"{"guild_id":"10","user":{"id":"2"},"avatar":null}"#,
        );
        assert_eq!(
            urls(&model.user(2, Some(10))),
            [(Kind::Avatar, "/avatars/2/new.webp?size=1024".into())]
        );
        feed(
            &chain,
            &mut h,
            "GUILD_UPDATE",
            r#"{"id":"10","banner":null}"#,
        );
        assert_eq!(model.server(10).len(), 1);
        feed(
            &chain,
            &mut h,
            "GUILD_DELETE",
            r#"{"id":"10","unavailable":true}"#,
        );
        assert_eq!(model.server(10).len(), 1, "an outage is not a leave");
        feed(&chain, &mut h, "GUILD_DELETE", r#"{"id":"10"}"#);
        assert!(model.server(10).is_empty());
        feed(
            &chain,
            &mut h,
            "CHANNEL_CREATE",
            r#"{"id":"20","type":3,"icon":"grp"}"#,
        );
        assert_eq!(model.group(20).len(), 1);
        feed(&chain, &mut h, "CHANNEL_DELETE", r#"{"id":"20","type":3}"#);
        assert!(model.group(20).is_empty());
    }

    #[test]
    fn messages_member_lists_and_member_chunks_teach_users() {
        let (model, chain, mut h) = setup();
        feed(
            &chain,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"guild_id":"10","author":{"id":"2","avatar":"au"},
            "member":{"avatar":"srv"},"mentions":[{"id":"3","avatar":"me3"}]}"#,
        );
        feed(
            &chain,
            &mut h,
            "GUILD_MEMBERS_CHUNK",
            r#"{"guild_id":"10","members":[{"user":{"id":"4","avatar":"c"}}]}"#,
        );
        feed(
            &chain,
            &mut h,
            "GUILD_MEMBER_LIST_UPDATE",
            r#"{"guild_id":"10","ops":[
            {"op":"SYNC","items":[{"member":{"user":{"id":"5","avatar":"l"}}}]}]}"#,
        );
        assert_eq!(model.user(2, Some(10)).len(), 2);
        for user in [3, 4, 5] {
            assert_eq!(model.user(user, Some(10)).len(), 1, "user {user}");
        }
    }

    #[test]
    fn the_profile_answer_gives_banners_with_the_server_in_the_query() {
        let (model, chain, mut h) = setup();
        h.query = Some("guild_id=10&with_mutual_guilds=true".into());
        let mut body = j(r#"{"user":{"id":"2","avatar":"av","banner":"a_bn"},
            "guild_member":{"avatar":null,"banner":"gb"}}"#);
        let out = chain.rest_response(&mut h, "GET", "/users/2/profile", 200, &mut body);
        assert_eq!(out, Outcome::Untouched);
        assert_eq!(
            urls(&model.user(2, Some(10))),
            [
                (Kind::Avatar, "/avatars/2/av.webp?size=1024".into()),
                (
                    Kind::Banner,
                    "/banners/2/a_bn.webp?size=1024&animated=true".into()
                ),
                (
                    Kind::ServerBanner,
                    "/guilds/10/users/2/banners/gb.webp?size=1024".into()
                ),
            ]
        );
    }

    #[test]
    fn the_settings_apply_to_what_the_model_hands_out() {
        let (model, chain, mut h) = setup();
        h.settings.insert("format".into(), Val::Str("png".into()));
        feed(&chain, &mut h, "USER_UPDATE", r#"{"id":"2","avatar":"av"}"#);
        assert_eq!(
            urls(&model.user(2, None)),
            [(Kind::Avatar, "/avatars/2/av.png?size=1024".into())]
        );
    }

    static OPENED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    /// The browser of the tests: refuses a link with `refused` in it.
    fn opener(url: &str) -> bool {
        OPENED.lock().unwrap().push(url.into());
        !url.contains("refused")
    }

    fn click(model: &Arc<Icons>, event: UiEvent<'_>) -> crate::testutil::Rec {
        set_opener(opener);
        let plugin = ViewIcons::with_model(model.clone());
        assert!(plugin.wants(&EventKind::Ui { name: event.name() }));
        let mut h = crate::testutil::Rec::default();
        assert_eq!(plugin.on_event(&mut h, Event::Ui(event)), Verdict::Pass);
        h
    }

    #[test]
    fn the_menu_entries_go_in_the_user_and_server_menus() {
        let plugin = ViewIcons::new();
        let menus: Vec<(&str, MenuKind)> = plugin
            .manifest()
            .menu
            .iter()
            .map(|e| (e.id.as_str(), e.menu))
            .collect();
        assert_eq!(
            menus,
            [
                (MENU_AVATAR, MenuKind::User),
                (MENU_SERVER_AVATAR, MenuKind::User),
                (MENU_DECORATION, MenuKind::User),
                (MENU_BANNER, MenuKind::User),
                (MENU_ICON, MenuKind::Server),
                (MENU_SERVER_BANNER, MenuKind::Server),
            ]
        );
        assert!(!plugin.wants(&EventKind::Ui {
            name: "menu_action"
        }));
    }

    #[test]
    fn the_menu_gate_has_who_has_a_server_avatar_or_a_decoration() {
        let (model, chain, mut h) = setup();
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"10","members":[
                {"user":{"id":"2","avatar":"av","avatar_decoration_data":{"asset":"deco"}},"avatar":"srv"},
                {"user":{"id":"3","avatar":"av","avatar_decoration_data":null},"avatar":null}]}"#,
        );
        assert_eq!(model.server_avatars(), [crate::menu_gate::pair(2, 10)]);
        assert_eq!(model.decorated(), [2]);
        assert!(!model.lock().gate_changed, "told");
        // Both taken off again.
        feed(
            &chain,
            &mut h,
            "GUILD_MEMBER_UPDATE",
            r#"{"guild_id":"10","user":{"id":"2","avatar":"av","avatar_decoration_data":null},"avatar":null}"#,
        );
        assert!(model.server_avatars().is_empty());
        assert!(model.decorated().is_empty());
    }

    #[test]
    fn a_menu_entry_opens_the_picture_at_full_size() {
        let (model, chain, mut h) = setup();
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"10","icon":"ico","banner":"ban",
            "members":[{"user":{"id":"2","avatar":"av"},"avatar":"srv"}]}"#,
        );
        let user = |entry| UiEvent::UserMenuAction {
            entry,
            user_id: 2,
            guild_id: Some(10),
            channel_id: None,
        };
        let h = click(&model, user(MENU_AVATAR));
        let h2 = click(&model, user(MENU_SERVER_AVATAR));
        let h3 = click(
            &model,
            UiEvent::ServerMenuAction {
                entry: MENU_ICON,
                guild_id: 10,
            },
        );
        assert!(h.notes.is_empty() && h2.notes.is_empty() && h3.notes.is_empty());
        let opened = OPENED.lock().unwrap();
        for path in [
            "/avatars/2/av.webp?size=4096",
            "/guilds/10/users/2/avatars/srv.webp?size=4096",
            "/icons/10/ico.webp?size=4096",
        ] {
            assert!(
                opened
                    .iter()
                    .any(|u| u.starts_with(&format!("{CDN}{path}"))),
                "{path} in {opened:?}"
            );
        }
    }

    #[test]
    fn where_modals_are_drawn_a_menu_entry_opens_the_image_window() {
        let (model, chain, mut h) = setup();
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"11","icon":"ico","banner":"ban","members":[]}"#,
        );
        set_opener(opener);
        let plugin = ViewIcons::with_model(model.clone());
        let mut h = crate::testutil::Rec {
            draws_modals: true,
            ..Default::default()
        };
        let banner = UiEvent::ServerMenuAction {
            entry: MENU_SERVER_BANNER,
            guild_id: 11,
        };
        plugin.on_event(&mut h, Event::Ui(banner));
        assert!(h.notes.is_empty());
        for name in ["modal_action", "modal_closed"] {
            assert!(plugin.wants(&EventKind::Ui { name }), "{name}");
        }
        let modal = &h.modals[0];
        assert_eq!(modal.id, WINDOW);
        let phoecord_core::ModalItem::Image { url, width, height } = &modal.body[0] else {
            panic!("no picture: {modal:?}");
        };
        assert!(
            url.starts_with(&format!("{CDN}/banners/11/ban.webp?size=1024")),
            "{url}"
        );
        assert_eq!((*width, *height), WINDOW_BANNER);
        // The link is there as text, for a client that cannot draw the picture.
        assert!(matches!(&modal.body[1], phoecord_core::ModalItem::Muted(t)
            if t.starts_with(&format!("{CDN}/banners/11/ban.webp?size=4096"))));
        let ids: Vec<&str> = modal.buttons.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(ids, [WINDOW_OPEN, WINDOW_CLOSE]);
        // "Open in Browser" opens the full-size link (counted by its own guild: tests run at once).
        let full = format!("{CDN}/banners/11/ban.webp?size=4096");
        let count = || {
            OPENED
                .lock()
                .unwrap()
                .iter()
                .filter(|u| u.starts_with(&full))
                .count()
        };
        assert_eq!(count(), 0);
        let open = UiEvent::ModalAction {
            modal: WINDOW,
            action: WINDOW_OPEN,
        };
        plugin.on_event(&mut h, Event::Ui(open));
        assert_eq!(count(), 1);
        // After the window closed, the button of a stale one opens nothing.
        let closed = UiEvent::ModalClosed {
            modal: WINDOW,
            reason: phoecord_core::CloseReason::Escape,
        };
        plugin.on_event(&mut h, Event::Ui(closed));
        plugin.on_event(&mut h, Event::Ui(open));
        assert_eq!(count(), 1);
    }

    #[test]
    fn a_picture_not_seen_or_not_opened_is_told_in_a_notification() {
        let (model, chain, mut h) = setup();
        feed(
            &chain,
            &mut h,
            "USER_UPDATE",
            r#"{"id":"3","avatar":"refused"}"#,
        );
        let user = |entry, user_id| UiEvent::UserMenuAction {
            entry,
            user_id,
            guild_id: None,
            channel_id: None,
        };
        // Nothing heard of their banner.
        let h = click(&model, user(MENU_BANNER, 3));
        assert_eq!(h.notes.len(), 1);
        assert!(h.notes[0].1.contains("not been seen"), "{:?}", h.notes);
        // The browser refused: the link is shown instead.
        let h = click(&model, user(MENU_AVATAR, 3));
        assert_eq!(h.notes.len(), 1);
        assert!(
            h.notes[0]
                .1
                .starts_with(&format!("{CDN}/avatars/3/refused"))
        );
        // Another plugin's entry is not this one's.
        let h = click(&model, user("copy_id", 3));
        assert!(h.notes.is_empty());
    }
}
