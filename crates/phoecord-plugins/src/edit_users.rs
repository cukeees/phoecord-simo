//! EditUsers: your own name, name colour, avatar and banner for any user, seen only by you (Vencord: EditUsers).
//!
//! Adapted from Vencord `src/plugins/editUsers/` (GPL-3.0-or-later, Copyright (c) 2024 Vendicated
//! and contributors; author Ven). A user's right-click menu has "Edit User", which opens a window
//! with what is set for them, "Save" and "Reset". What is set is kept in the plugin's settings
//! (`users`, [`Edit`]), as Vencord does, at most [`MAX_USERS`] people.
//!
//! **Name.** As ShowMeYourName does (task 2.3.13), the plugin rewrites the traffic, not the
//! drawing: in every member object the client is sent, over the gateway and REST, the nickname
//! becomes the name you gave, so Phoenix draws it in chat, mentions, replies and the member list.
//! It runs after every other plugin, so they all read the real nickname. With `preferServerNicks`
//! a member's own nickname on a server wins, as in Vencord. Direct messages carry no member object
//! and keep the name Discord shows: for friends the client has its own private "Add Friend
//! Nickname", which this plugin does not double.
//!
//! **Colour.** The loader's message header hook, the one IrcColors uses, draws the author's name in
//! it ([`Model::color`]), before IrcColors' own. A role's colour stays unless `overrideRoleColor` is
//! on, as in Vencord. Read when the client starts, so the colour needs a client restart after the
//! plugin is switched on; Windows x64 on Discord 2.0.x. The member list is not coloured.
//!
//! **Avatar and banner.** An `https` address each, loaded by the client itself (so that site sees
//! your IP address). The loader's picture URL hook (task 2.3.8, `hooks/cdn.rs`) puts it in place of
//! the address the client builds ([`PictureOverrides::set_edited`]). A server's own avatar or banner
//! is another picture: its hash is taken out of what the client is given, unless
//! `keepServerAvatar` / `keepServerBanner` is on, as in Vencord. A user with no banner gets USRBG's
//! stand-in hash in their profile, only while the hook's banner detour is in. Windows x64, and the
//! hook too is put in when the client starts.
//!
//! **Never sent back.** What you set must not leave this PC:
//!
//! * `PATCH /guilds/{guild}/members/{user}` (and `@me`), which the client fills with the nickname it
//!   was given: a `nick` that is a name you gave that user is put back to the real one, or dropped
//!   when that is not known. `PATCH /users/@me` loses a `global_name` that is one, too;
//! * a message sent or edited, a new thread and a command's options: `@name you gave` (a copied
//!   mention) becomes `@real name`. The name without an `@` cannot be told from your own words and
//!   goes out as you wrote it;
//! * the member search the client sends over the gateway (op 8) for a name you gave asks for the
//!   user's real one;
//! * names you changed or took away are still remembered for all of these ([`KV_OLD`]), since the
//!   client may show them until it is told the member again.
//!
//! Your own accounts only get a colour, never a name or a picture: their profile is what the client
//! saves, and its avatar editor may load the picture it shows.
//!
//! needs: Vencord's pronouns, tags, shop cosmetics, banner colour, `disableNicks`, the default avatar
//! switch and pictures from a file (the client loads `https` addresses only).

use crate::names::{Names, shared_names};
use crate::picture_overrides::{Picture, PictureOverrides, shared_pictures, usable};
use crate::show_me_your_name::{RestKind, query_guild, rest_members_mut, rest_shape};
use crate::state::{Bounded, Members, Shared, dispatch_data_mut, is_one_of};
use phoecord_core::{
    ButtonTone, CloseReason, Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal,
    ModalButton, ModalItem, Plugin, TIMER_EVENT, UiEvent, Val, Verdict,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

pub const PLUGIN_ID: &str = "edit_users";
/// The setting the edits are kept in: a list of [`Edit`]s as JSON text.
pub const SETTING: &str = "users";
/// The most users edited.
pub const MAX_USERS: usize = 500;
/// The longest name, in characters.
pub const MAX_NAME: usize = 64;
/// The store's key of the names changed or taken away, oldest first: `id name`.
pub const KV_OLD: &str = "old_names";
const MAX_OLD: usize = 500;
/// The members whose real nickname is kept.
const MAX_REAL: usize = 10_000;

const MENU: &str = "edit";
const WINDOW: &str = "edit";
/// Asks Discord for the member again, after the event that saved (`refresh:guild:user`).
const REFRESH: &str = "refresh:";
const REFRESH_MS: u64 = 100;
const REQUEST_GUILD_MEMBERS: i64 = 8;

/// What is set for one user.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Edit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The user's own nickname on a server wins over `name`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub prefer_server_nicks: bool,
    /// The colour of the name, `rrggbb`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// `color` goes over a role's colour too.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub override_role_color: bool,
    /// `https` addresses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    /// The user's own avatar on a server wins over `avatar`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep_server_avatar: bool,
    /// The user's own banner on a server wins over `banner`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep_server_banner: bool,
}

impl Edit {
    /// Whether nothing is set (switches alone change nothing).
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.color.is_none()
            && self.avatar.is_none()
            && self.banner.is_none()
    }

    /// What of it applies to one of your own accounts.
    fn for_myself(&self) -> Edit {
        Edit {
            color: self.color.clone(),
            override_role_color: self.override_role_color,
            ..Edit::default()
        }
    }

    /// Without what no window would have accepted (the config is a file anyone can write).
    fn checked(mut self) -> Edit {
        self.name = self.name.and_then(|n| clean_name(&n));
        self.color = self.color.and_then(|c| clean_color(&c));
        self.avatar = self.avatar.and_then(|u| clean_url(&u));
        self.banner = self.banner.and_then(|u| clean_url(&u));
        self
    }
}

#[derive(Serialize, Deserialize)]
struct Line {
    id: String,
    #[serde(flatten)]
    edit: Edit,
}

pub type Edits = HashMap<u64, Edit>;

/// The edits in the setting's value; a line that does not read is left out.
pub fn parse(value: Option<&Val>) -> Edits {
    value
        .map(Val::as_list)
        .unwrap_or(&[])
        .iter()
        .filter_map(|line| {
            let line: Line = serde_json::from_str(line.as_str()?).ok()?;
            let edit = line.edit.checked();
            Some((line.id.parse().ok()?, edit)).filter(|(_, e)| !e.is_empty())
        })
        .take(MAX_USERS)
        .collect()
}

/// The setting's value for `edits`, in the order of the ids.
fn to_val(edits: &Edits) -> Val {
    let mut ids: Vec<&u64> = edits.keys().collect();
    ids.sort_unstable();
    Val::List(
        ids.into_iter()
            .filter_map(|id| {
                let line = Line {
                    id: id.to_string(),
                    edit: edits[id].clone(),
                };
                serde_json::to_string(&line).ok().map(Val::Str)
            })
            .collect(),
    )
}

/// One line of at most [`MAX_NAME`] characters; `None` when nothing is left.
fn clean_name(text: &str) -> Option<String> {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect();
    let name: String = words.join(" ").chars().take(MAX_NAME).collect();
    let name = name.trim_end().to_string();
    (!name.is_empty()).then_some(name)
}

/// `#rrggbb` or `#rgb`, with or without the `#`, as `rrggbb`.
fn clean_color(text: &str) -> Option<String> {
    let hex = text.trim();
    let hex = hex.strip_prefix('#').unwrap_or(hex).to_ascii_lowercase();
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        6 => Some(hex),
        3 => Some(hex.chars().flat_map(|c| [c, c]).collect()),
        _ => None,
    }
}

/// An address the picture hook takes.
fn clean_url(text: &str) -> Option<String> {
    let url = text.trim();
    usable(url).then(|| url.to_string())
}

/// A checked colour as `0xRRGGBB`.
fn rgb(color: &str) -> Option<u32> {
    u32::from_str_radix(color, 16).ok()
}

/// The edits the plugin last read in this process, for the loader's hooks.
#[derive(Default)]
pub struct Model {
    edits: RwLock<Arc<Edits>>,
    /// The plugin has read them, knowing your accounts.
    read: AtomicBool,
    /// Where the picture URL hook looks.
    pictures: Arc<PictureOverrides>,
}

impl Model {
    pub fn edits(&self) -> Arc<Edits> {
        self.edits
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The colour of `user`'s name as `0xRRGGBB`, and whether it goes over a role's.
    pub fn color(&self, user: u64) -> Option<(u32, bool)> {
        let edits = self.edits();
        let edit = edits.get(&user)?;
        Some((rgb(edit.color.as_deref()?)?, edit.override_role_color))
    }

    /// The setting's value as the loader finds it at start, until the plugin itself has run.
    pub fn start_with(&self, value: Option<&Val>) {
        if !self.read.load(Ordering::Acquire) {
            self.set(parse(value), &[]);
            self.read.store(false, Ordering::Release);
        }
    }

    /// Takes `edits`, leaving `own` accounts what may be changed about them.
    pub fn set(&self, mut edits: Edits, own: &[u64]) {
        for id in own {
            if let Some(edit) = edits.get_mut(id) {
                *edit = edit.for_myself();
            }
        }
        edits.retain(|_, e| !e.is_empty());
        self.read.store(true, Ordering::Release);
        self.pictures.set_edited(
            edits
                .iter()
                .filter(|(_, e)| e.avatar.is_some() || e.banner.is_some())
                .map(|(id, e)| (*id, (e.avatar.clone(), e.banner.clone())))
                .collect(),
        );
        *self.edits.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(edits);
    }
}

/// The model of this process.
pub fn shared_edits() -> Arc<Model> {
    static SHARED: OnceLock<Arc<Model>> = OnceLock::new();
    SHARED
        .get_or_init(|| {
            Arc::new(Model {
                pictures: shared_pictures(),
                ..Model::default()
            })
        })
        .clone()
}

/// A user's own names, for the text that must not carry the given one.
#[derive(Clone, Debug)]
struct Own {
    username: String,
    global_name: Option<String>,
}

/// The open window.
#[derive(Debug, Default)]
struct Draft {
    user: u64,
    guild: Option<u64>,
    /// One of your accounts: only the colour is offered.
    own: bool,
    edit: Edit,
    /// What was typed since the window was last drawn, by field.
    typed: Vec<(String, String)>,
    /// The key of what was wrong with it.
    problem: Option<&'static str>,
}

struct State {
    /// The setting as last read, and your accounts then: what the model was made from.
    read: Option<(Option<Val>, Vec<u64>)>,
    /// Every edit, your own accounts' too: what is written back and what never leaves.
    all: Edits,
    /// What was written: the setting before it, and the new value. The host gives the old one
    /// back until the config is applied.
    written: Option<(Option<Val>, Val)>,
    /// Names changed or taken away; `None` until read from the store.
    old: Option<Vec<(u64, String)>>,
    /// The real nickname of each member given a name (`None`: they have none).
    real: Bounded<(u64, u64), Option<String>>,
    own: Bounded<u64, Own>,
    draft: Option<Draft>,
    told: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            read: None,
            all: Edits::new(),
            written: None,
            old: None,
            real: Bounded::new(MAX_REAL),
            own: Bounded::new(MAX_USERS),
            draft: None,
            told: false,
        }
    }
}

impl State {
    /// Reads the setting again when it changed.
    fn sync(&mut self, host: &dyn Host, model: &Model) {
        let mut value = host.setting(SETTING);
        if let Some((before, after)) = &self.written {
            if value == *before {
                value = Some(after.clone());
            } else {
                self.written = None;
            }
        }
        let mine = host.self_ids();
        let same = self
            .read
            .as_ref()
            .is_some_and(|(v, ids)| *v == value && *ids == mine);
        if !same {
            self.all = parse(value.as_ref());
            model.set(self.all.clone(), &mine);
            self.read = Some((value, mine));
        }
        if self.old.is_none() {
            let old = host.kv_get(KV_OLD);
            self.old = Some(
                old.as_ref()
                    .map(Val::as_list)
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|l| l.as_str()?.split_once(' '))
                    .filter_map(|(id, name)| Some((id.parse().ok()?, name.to_string())))
                    .collect(),
            );
        }
    }

    /// Every name given to anyone, now or before.
    fn given(&self) -> impl Iterator<Item = (u64, &str)> {
        let now = self
            .all
            .iter()
            .filter_map(|(id, e)| Some((*id, e.name.as_deref()?)));
        let old = self.old.iter().flatten().map(|(id, n)| (*id, n.as_str()));
        now.chain(old)
    }

    fn gave(&self, user: u64, name: &str) -> bool {
        self.given().any(|(id, n)| id == user && n == name)
    }

    /// What `user` is really called on `guild`, as far as is known.
    fn really(&self, guild: Option<u64>, user: u64) -> Option<&str> {
        let nick = guild
            .and_then(|g| self.real.get(&(g, user)))
            .and_then(|n| n.as_deref());
        nick.or_else(|| {
            let own = self.own.get(&user)?;
            Some(own.global_name.as_deref().unwrap_or(&own.username))
        })
    }

    /// `text` with every `@given name` as `@real name`; `None` when there is none.
    fn scrubbed(&self, guild: Option<u64>, text: &str) -> Option<String> {
        if !text.contains('@') {
            return None;
        }
        let mut given: Vec<(u64, &str)> = self
            .given()
            .filter(|(_, n)| !matches!(*n, "everyone" | "here"))
            .collect();
        // The longest first: "@Ann Lee" is not "@Ann" and " Lee".
        given.sort_by_key(|(id, n)| (std::cmp::Reverse(n.len()), *id));
        let mut out = String::new();
        let mut rest = text;
        let mut changed = false;
        while let Some(at) = rest.find('@') {
            let (before, after) = (&rest[..=at], &rest[at + 1..]);
            out.push_str(before);
            rest = after;
            let found = given.iter().find(|(_, name)| {
                after.strip_prefix(name).is_some_and(|tail| {
                    !tail.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                })
            });
            if let Some((user, name)) = found {
                out.push_str(self.really(guild, *user).unwrap_or("user"));
                rest = &after[name.len()..];
                changed = true;
            }
        }
        out.push_str(rest);
        changed.then_some(out)
    }

    /// [`State::scrubbed`] on every text in `v` but the attachments' (their names are the files').
    fn scrub(&self, guild: Option<u64>, v: &mut Val) -> bool {
        match v {
            Val::Str(s) => match self.scrubbed(guild, s) {
                Some(clean) => {
                    *s = clean;
                    true
                }
                None => false,
            },
            Val::List(l) => {
                let mut changed = false;
                for item in l {
                    changed |= self.scrub(guild, item);
                }
                changed
            }
            Val::Map(m) => {
                let mut changed = false;
                for (key, item) in m {
                    if key.as_str() != Some("attachments") {
                        changed |= self.scrub(guild, item);
                    }
                }
                changed
            }
            _ => false,
        }
    }

    /// Takes the name out of a member `PATCH`: the real nickname, or no `nick` at all.
    fn unwrite(&self, guild: u64, user: u64, body: &mut Val) -> bool {
        if !body
            .str_at(&["nick"])
            .is_some_and(|nick| self.gave(user, nick))
        {
            return false;
        }
        match self.real.get(&(guild, user)) {
            Some(real) => body.set("nick", real.clone().map_or(Val::Null, Val::Str)),
            None => {
                body.remove("nick");
            }
        }
        true
    }

    /// Applies the edits to one member object of server `guild`. Whether it changed.
    fn member(
        &mut self,
        edits: &Edits,
        pictures: bool,
        names: &Names,
        guild: Option<u64>,
        owner: Option<&Val>,
        member: &mut Val,
    ) -> bool {
        let user = member.get("user").or(owner);
        let Some(id) = user
            .and_then(|u| u.id_at(&["id"]))
            .or_else(|| member.id_at(&["user_id"]))
        else {
            return false;
        };
        let Some(edit) = edits.get(&id) else {
            return false;
        };
        if let Some(username) = user
            .and_then(|u| u.str_at(&["username"]))
            .filter(|s| !s.is_empty())
        {
            let own = Own {
                username: username.to_string(),
                global_name: user
                    .and_then(|u| u.str_at(&["global_name"]))
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            };
            self.own.insert(id, own);
        }
        let mut changed = self.name(edit, names, guild, id, member);
        // The server's own picture gives way to the user's, which the hook swaps.
        for (key, gone) in [
            ("avatar", edit.avatar.is_some() && !edit.keep_server_avatar),
            ("banner", edit.banner.is_some() && !edit.keep_server_banner),
        ] {
            if pictures && gone && member.str_at(&[key]).is_some() {
                member.set(key, Val::Null);
                changed = true;
            }
        }
        changed
    }

    fn name(
        &mut self,
        edit: &Edit,
        names: &Names,
        guild: Option<u64>,
        id: u64,
        member: &mut Val,
    ) -> bool {
        let Some(name) = &edit.name else {
            return false;
        };
        let nick = member.str_at(&["nick"]).filter(|s| !s.is_empty());
        // A payload seen twice is written already.
        if nick == Some(name.as_str()) {
            names.mark_ours(name);
            return false;
        }
        let real = match nick {
            // ShowMeYourName's line, not a nickname.
            Some(line) if names.is_ours(line) => {
                guild.and_then(|g| names.real_nick(g, id)).flatten()
            }
            nick => nick.map(str::to_string),
        };
        let keep = edit.prefer_server_nicks && real.is_some();
        if let Some(guild) = guild {
            self.real.insert((guild, id), real);
        }
        if keep {
            return false;
        }
        // No model of real names takes it for one, should it read this payload later.
        names.mark_ours(name);
        member.set("nick", Val::Str(name.clone()));
        true
    }
}

/// What a request may carry a given name in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    /// A member's nickname (`None`: your own, `@me`).
    Member { guild: u64, user: Option<u64> },
    /// Your account's display name.
    Account,
    /// Text others will read, in this channel.
    Text { channel: Option<u64> },
}

fn request(method: &str, route: &str) -> Option<Request> {
    let path = route.split('?').next().unwrap_or(route);
    let seg: Vec<&str> = path.trim_matches('/').split('/').collect();
    let id = |s: &str| s.parse::<u64>().ok();
    match (method, seg.as_slice()) {
        ("PATCH", ["guilds", g, "members", "@me"]) => Some(Request::Member {
            guild: id(g)?,
            user: None,
        }),
        ("PATCH", ["guilds", g, "members", u]) => Some(Request::Member {
            guild: id(g)?,
            user: Some(id(u)?),
        }),
        ("PATCH", ["users", "@me"]) => Some(Request::Account),
        ("POST", ["channels", c, "messages" | "threads"])
        | ("PATCH", ["channels", c, "messages", _])
        | ("POST", ["channels", c, "messages", _, "threads"])
        | ("PATCH", ["channels", c]) => Some(Request::Text { channel: id(c) }),
        ("POST", ["interactions"]) => Some(Request::Text { channel: None }),
        _ => None,
    }
}

/// Where a REST answer has member objects: ShowMeYourName's routes and a moderator's own edit.
fn answer(method: &str, route: &str) -> Option<(RestKind, Option<u64>)> {
    if let Some(Request::Member { guild, .. }) = request(method, route) {
        return Some((RestKind::Member, Some(guild)));
    }
    rest_shape(method, route).map(|s| (s.kind, s.guild))
}

/// The channel of `/channels/{id}/...`.
fn route_channel(route: &str) -> Option<u64> {
    let mut seg = route.trim_matches('/').split('/');
    (seg.next()? == "channels")
        .then(|| seg.next()?.parse().ok())
        .flatten()
}

pub struct EditUsers {
    manifest: Manifest,
    names: Arc<Names>,
    model: Arc<Model>,
    state: Shared<State>,
    /// In the loader behind a proxy that already rewrote the traffic: only the model is kept.
    observing: bool,
    /// The loader has the picture URL hook on this system.
    pictures: bool,
}

impl EditUsers {
    pub fn new() -> EditUsers {
        EditUsers::with(shared_names(), shared_edits())
    }

    /// The plugin as the loader's observer runs it behind a proxy (task 2.4.28).
    pub fn observer() -> EditUsers {
        EditUsers {
            observing: true,
            ..EditUsers::new()
        }
    }

    pub fn with(names: Arc<Names>, model: Arc<Model>) -> EditUsers {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "EditUsers",
            env!("CARGO_PKG_VERSION"),
            "Give any user your own name, colour, avatar and banner, seen only by you",
        );
        m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
        m.authors = vec!["Ven".into()];
        m.vencord = Some("EditUsers".into());
        m.menu = vec![
            MenuEntry::new(MENU, "menu-edit-user")
                .in_menu(MenuKind::User)
                .with_icon("Pencil"),
        ];
        EditUsers {
            manifest: m,
            names,
            model,
            state: Shared::default(),
            observing: false,
            pictures: cfg!(all(windows, target_arch = "x86_64")),
        }
    }

    /// The banner in the answer to `GET /users/{id}/profile`: a hash to swap where there is none,
    /// and no server's own. Whether it changed.
    fn profile_banner(&self, edits: &Edits, body: &mut Val) -> bool {
        let Some(edit) = body
            .id_at(&["user", "id"])
            .and_then(|id| edits.get(&id))
            .filter(|e| e.banner.is_some())
        else {
            return false;
        };
        if !self.pictures || !self.model.pictures.hooked(Picture::Banner) {
            return false;
        }
        let has = |part: &str| {
            body.str_at(&[part, "banner"])
                .is_some_and(|h| !h.is_empty())
        };
        let (own, server) = (
            has("user") || has("user_profile"),
            has("guild_member_profile"),
        );
        let mut changed = false;
        if !own {
            for part in ["user", "user_profile"] {
                if let Some(obj @ Val::Map(_)) = body.get_mut(part) {
                    obj.set("banner", Val::Str(crate::usrbg::STAND_IN.into()));
                    changed = true;
                }
            }
        }
        if server
            && !edit.keep_server_banner
            && let Some(profile) = body.get_mut("guild_member_profile")
        {
            profile.set("banner", Val::Null);
            changed = true;
        }
        changed
    }

    fn on_request(&self, host: &dyn Host, request: Request, body: &mut Val) -> bool {
        let mut st = self.state.lock();
        st.sync(host, &self.model);
        match request {
            Request::Member { guild, user } => user
                .or_else(|| host.self_id())
                .is_some_and(|user| st.unwrite(guild, user, body)),
            Request::Account => {
                let ours = body
                    .str_at(&["global_name"])
                    .is_some_and(|name| host.self_ids().into_iter().any(|id| st.gave(id, name)));
                ours && body.remove("global_name")
            }
            Request::Text { channel } => {
                let channel = channel.or_else(|| body.id_at(&["channel_id"]));
                let guild = channel.and_then(|c| host.channel_guild(c));
                st.scrub(guild, body)
            }
        }
    }

    /// The gateway's member search for a given name asks for the real one.
    fn on_search(&self, host: &dyn Host, payload: &mut Val) -> bool {
        let mut st = self.state.lock();
        st.sync(host, &self.model);
        let Some(d) = payload.get_mut("d") else {
            return false;
        };
        let Some(query) = d.str_at(&["query"]).filter(|q| !q.is_empty()) else {
            return false;
        };
        let query = query.to_lowercase();
        let Some(user) = st
            .given()
            .find(|(_, n)| n.to_lowercase() == query)
            .map(|(id, _)| id)
        else {
            return false;
        };
        let real = st
            .own
            .get(&user)
            .map_or_else(|| user.to_string(), |own| own.username.clone());
        d.set("query", Val::Str(real));
        true
    }

    fn open(&self, host: &mut dyn Host, user: u64, guild: Option<u64>) {
        let mut st = self.state.lock();
        st.sync(host, &self.model);
        st.draft = Some(Draft {
            user,
            guild,
            own: host.self_ids().contains(&user),
            edit: st.all.get(&user).cloned().unwrap_or_default(),
            ..Draft::default()
        });
        draw(host, &mut st);
    }

    fn on_action(&self, host: &mut dyn Host, action: &str) {
        let mut st = self.state.lock();
        st.sync(host, &self.model);
        let Some(draft) = &mut st.draft else {
            return;
        };
        if action == "cancel" {
            st.draft = None;
            return host.close_modal(WINDOW);
        }
        if action != "reset" {
            draft.take_typed();
        }
        match action {
            "save" if draft.problem.is_none() => self.save(host, &mut st, false),
            "reset" => self.save(host, &mut st, true),
            other => {
                draft.click(other);
                draw(host, &mut st);
            }
        }
    }

    fn save(&self, host: &mut dyn Host, st: &mut State, reset: bool) {
        let Some(draft) = st.draft.take() else {
            return;
        };
        host.close_modal(WINDOW);
        let edit = if reset { Edit::default() } else { draft.edit };
        let mut all = st.all.clone();
        let before = all.remove(&draft.user).unwrap_or_default();
        if before == edit {
            return;
        }
        let notice = |host: &mut dyn Host, key: &str| {
            let (title, body) = (host.t("menu-edit-user", &[]), host.t(key, &[]));
            host.notify(&title, &body);
        };
        if !edit.is_empty() {
            if all.len() >= MAX_USERS {
                return notice(host, "notice-too-many");
            }
            all.insert(draft.user, edit.clone());
        }
        let value = to_val(&all);
        let config = host.setting(SETTING);
        if let Err(e) = host.set_setting(SETTING, value.clone()) {
            host.log(&format!("edit users: not saved ({e})"));
            return notice(host, "notice-not-saved");
        }
        st.written = Some((config, value));
        if let Some(name) = before.name.filter(|n| edit.name.as_ref() != Some(n)) {
            let old = st.old.get_or_insert_default();
            old.retain(|(id, n)| (*id, n) != (draft.user, &name));
            old.push((draft.user, name));
            let extra = old.len().saturating_sub(MAX_OLD);
            old.drain(..extra);
            let lines = old.iter().map(|(id, n)| Val::Str(format!("{id} {n}")));
            let lines = Val::List(lines.collect());
            host.kv_set(KV_OLD, lines);
        }
        st.sync(host, &self.model);
        host.log(&format!(
            "edit users: {} ({} edited in all)",
            if edit.is_empty() { "reset" } else { "saved" },
            st.all.len()
        ));
        // Discord answers with the member as it is, which is then given the name (or not).
        if let Some(guild) = draft.guild {
            let tag = format!("{REFRESH}{guild}:{}", draft.user);
            if let Err(e) = host.schedule_as_event(REFRESH_MS, &tag) {
                host.log(&format!("edit users: shown with the next message ({e})"));
            }
        }
    }
}

impl Draft {
    /// Puts what was typed into the edit; the first thing that is not right is told.
    fn take_typed(&mut self) -> bool {
        self.problem = None;
        let typed = std::mem::take(&mut self.typed);
        let any = !typed.is_empty();
        for (field, text) in typed.iter().filter(|(_, text)| !text.trim().is_empty()) {
            let (slot, clean, problem) = match field.as_str() {
                "name" => (&mut self.edit.name, clean_name(text), "window-bad-name"),
                "color" => (&mut self.edit.color, clean_color(text), "window-bad-color"),
                "avatar" => (&mut self.edit.avatar, clean_url(text), "window-bad-picture"),
                "banner" => (&mut self.edit.banner, clean_url(text), "window-bad-picture"),
                _ => continue,
            };
            match clean {
                Some(clean) => *slot = Some(clean),
                None => self.problem = self.problem.or(Some(problem)),
            }
        }
        any
    }

    /// A click on a line of the window.
    fn click(&mut self, action: &str) {
        match action {
            "remove-name" => self.edit.name = None,
            "prefer-nicks" => self.edit.prefer_server_nicks ^= true,
            "remove-color" => self.edit.color = None,
            "over-role" => self.edit.override_role_color ^= true,
            "remove-avatar" => self.edit.avatar = None,
            "keep-avatar" => self.edit.keep_server_avatar ^= true,
            "remove-banner" => self.edit.banner = None,
            "keep-banner" => self.edit.keep_server_banner ^= true,
            _ => {}
        }
    }
}

/// Opens the window of the draft, or draws it again.
fn draw(host: &mut dyn Host, st: &mut State) {
    let Some(draft) = &st.draft else {
        return;
    };
    let edit = &draft.edit;
    let mut modal = Modal::new(WINDOW, host.t("menu-edit-user", &[]))
        .with(ModalItem::Muted(host.t("window-only-you", &[])));
    if let Some(real) = st.really(draft.guild, draft.user) {
        modal = modal.text(real);
    }
    if let Some(problem) = draft.problem {
        modal = modal.with(ModalItem::Alert(host.t(problem, &[])));
    }
    let line = |action: &str, label: String, selected: bool| ModalItem::Entry {
        action: action.into(),
        label,
        color: None,
        icon: None,
        selected,
    };
    let switch = |action: &str, label: String, on: bool| {
        line(
            action,
            format!("{} {label}", if on { "☑" } else { "☐" }),
            on,
        )
    };
    if draft.own {
        modal = modal.with(ModalItem::Muted(host.t("window-own", &[])));
    } else {
        if let Some(name) = &edit.name {
            modal = modal
                .text(host.t("window-name-now", &[("name", name)]))
                .with(line(
                    "remove-name",
                    host.t("window-remove-name", &[]),
                    false,
                ));
        }
        modal = modal
            .field("name", host.t("window-name", &[]))
            .with(ModalItem::Muted(host.t("window-name-where", &[])))
            .with(switch(
                "prefer-nicks",
                host.t("window-prefer-nicks", &[]),
                edit.prefer_server_nicks,
            ));
    }
    if let Some(color) = &edit.color {
        let label = host.t("window-remove-color", &[("color", &format!("#{color}"))]);
        modal = modal.with(ModalItem::Entry {
            action: "remove-color".into(),
            label,
            color: rgb(color),
            icon: None,
            selected: false,
        });
    }
    modal = modal
        .field("color", host.t("window-color", &[]))
        .with(switch(
            "over-role",
            host.t("window-over-role", &[]),
            edit.override_role_color,
        ));
    if !draft.own {
        modal = modal.with(ModalItem::Muted(host.t("window-pictures", &[])));
        for (kind, url, keep, size) in [
            ("avatar", &edit.avatar, edit.keep_server_avatar, (80, 80)),
            ("banner", &edit.banner, edit.keep_server_banner, (240, 85)),
        ] {
            if let Some(url) = url {
                let label = host.t(&format!("window-remove-{kind}"), &[]);
                modal = modal.image(url.as_str(), size.0, size.1).with(line(
                    &format!("remove-{kind}"),
                    label,
                    false,
                ));
            }
            modal = modal
                .field(kind, host.t(&format!("window-{kind}"), &[]))
                .with(switch(
                    &format!("keep-{kind}"),
                    host.t(&format!("window-keep-{kind}"), &[]),
                    keep,
                ));
        }
    }
    let modal = modal
        .button(
            ModalButton::new("save", host.t("window-save", &[]))
                .tone(ButtonTone::Primary)
                .keep_open(),
        )
        .button(
            ModalButton::new("reset", host.t("window-reset", &[]))
                .tone(ButtonTone::Danger)
                .keep_open(),
        )
        .button(ModalButton::new("cancel", host.t("window-cancel", &[])));
    if let Err(e) = host.open_modal(modal) {
        st.draft = None;
        let (title, body) = (
            host.t("menu-edit-user", &[]),
            host.t("notice-no-window", &[]),
        );
        host.log(&format!("edit users: no window ({e})"));
        host.notify(&title, &body);
    }
}

impl Default for EditUsers {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for EditUsers {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } if self.observing => is_one_of(name, crate::names::EVENTS),
            EventKind::Dispatch { name } => {
                *name == TIMER_EVENT || is_one_of(name, crate::names::EVENTS)
            }
            _ if self.observing => false,
            EventKind::RestRequest { method, route } => request(method, route).is_some(),
            EventKind::RestResponse { method, route } => answer(method, route).is_some(),
            EventKind::Send { op } => *op == REQUEST_GUILD_MEMBERS,
            EventKind::Ui { name } => matches!(
                *name,
                "user_menu_action" | "modal_field" | "modal_action" | "modal_closed"
            ),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let changed = match event {
            Event::Dispatch {
                name: TIMER_EVENT,
                payload,
                ..
            } => {
                let tag = payload
                    .str_at(&["d", "tag"])
                    .or_else(|| payload.str_at(&["tag"]));
                if let Some((guild, user)) = tag
                    .and_then(|t| t.strip_prefix(REFRESH))
                    .and_then(|t| t.split_once(':'))
                {
                    let mut d = Val::map();
                    d.set("guild_id", Val::Str(guild.into()));
                    d.set("user_ids", Val::List(vec![Val::Str(user.into())]));
                    d.set("presences", Val::Bool(false));
                    host.emit_send(REQUEST_GUILD_MEMBERS, d);
                }
                false
            }
            Event::Dispatch { name, payload, .. } => {
                let mut st = self.state.lock();
                st.sync(host, &self.model);
                let edits = self.model.edits();
                if self.observing || edits.is_empty() {
                    return Verdict::Pass;
                }
                let mut changed = false;
                Members::each_mut(name, dispatch_data_mut(payload), |guild, owner, member| {
                    changed |= st.member(
                        &edits,
                        self.pictures,
                        &self.names,
                        Some(guild),
                        owner,
                        member,
                    );
                });
                if changed && !std::mem::replace(&mut st.told, true) {
                    host.log("edit users: first member shown as edited");
                }
                changed
            }
            Event::RestResponse {
                method,
                route,
                status: 200,
                body,
            } => {
                let Some((kind, guild)) = answer(method, route) else {
                    return Verdict::Pass;
                };
                let guild = guild
                    .or_else(|| host.request_query().and_then(|q| query_guild(&q)))
                    .or_else(|| host.channel_guild(route_channel(route)?));
                let mut st = self.state.lock();
                st.sync(host, &self.model);
                let edits = self.model.edits();
                if edits.is_empty() {
                    return Verdict::Pass;
                }
                let mut changed = false;
                rest_members_mut(kind, body, &mut |owner, member| {
                    changed |= st.member(&edits, self.pictures, &self.names, guild, owner, member);
                });
                if kind == RestKind::Profile {
                    changed |= self.profile_banner(&edits, body);
                }
                changed
            }
            Event::RestRequest {
                method,
                route,
                body: Some(body),
            } => request(method, route).is_some_and(|r| self.on_request(host, r, body)),
            Event::Send {
                op: REQUEST_GUILD_MEMBERS,
                payload,
            } => self.on_search(host, payload),
            Event::Ui(ui) => {
                match ui {
                    UiEvent::UserMenuAction {
                        entry: MENU,
                        user_id,
                        guild_id,
                        ..
                    } => self.open(host, user_id, guild_id),
                    UiEvent::ModalField {
                        modal: WINDOW,
                        field,
                        value,
                    } => {
                        if let Some(draft) = &mut self.state.lock().draft {
                            draft.typed.retain(|(f, _)| f != field);
                            draft.typed.push((field.into(), value.into()));
                        }
                    }
                    UiEvent::ModalAction {
                        modal: WINDOW,
                        action,
                    } => self.on_action(host, action),
                    // Drawn again after a click on a line: what was typed until then comes now.
                    UiEvent::ModalClosed {
                        modal: WINDOW,
                        reason: CloseReason::Replaced,
                    } => {
                        let mut st = self.state.lock();
                        if st.draft.as_mut().is_some_and(Draft::take_typed) {
                            draw(host, &mut st);
                        }
                    }
                    UiEvent::ModalClosed { modal: WINDOW, .. } => self.state.lock().draft = None,
                    _ => {}
                }
                false
            }
            _ => false,
        };
        if changed {
            Verdict::Changed
        } else {
            Verdict::Pass
        }
    }
}

#[cfg(test)]
mod tests;
