//! PermissionsViewer: what a user, a channel or a server's roles are allowed to do (Vencord:
//! PermissionsViewer).
//!
//! Adapted from Vencord `src/plugins/permissionsViewer/` (`index.tsx`, `utils.ts`,
//! `components/UserPermissions.tsx`, `components/RolesAndUsersPermissions.tsx`; GPL-3.0-or-later,
//! Copyright (c) 2023 Vendicated and contributors; authors Nuckyz, Ven), and from the permission
//! rules Discord documents. Servers, roles, channels and their overwrites come from `READY` and the
//! guild, role, channel and thread events; a member's roles from every member object the client
//! receives (member events and lists, messages, voice states, typing) and from the answer to
//! `GET /users/{id}/profile`. Traffic is never changed.
//!
//! # For a UI (task 2.4.9)
//!
//! [`Permissions`] answers the plugin's three views and one question:
//!
//! * [`Permissions::user`]: the popout ("Granted by": each permission the member has, with the
//!   role that gives it) and the roles behind it, which are also the modal's list;
//! * [`Permissions::roles`]: a server's roles, each with every permission allowed or denied;
//! * [`Permissions::channel`]: a channel's overwrites, each with what it allows and denies;
//! * [`Permissions::effective`]: what a member can actually do in a server or a channel, by
//!   Discord's rules (owner, administrator, overwrites). A timeout is not counted.
//!
//! A permission is its bit number; [`permission_id`] names it. The built-in plugin fills
//! [`shared_permissions`], and only while it is on. A member whose roles nothing has told is
//! unknown (`None`), never "no roles". At most 20 000 members are kept, yours always.
//!
//! Setting (`[plugins.permissions_viewer]`): `permissionsSortOrder` (`0` the highest role that
//! gives a permission is named, `1` the lowest), as in Vencord.
//!
//! # Windows (tasks 2.4.10, 2.4.16, P.1)
//!
//! Where the host draws modals, Vencord's menu entries open the views as one window, Vencord's
//! `RolesAndUsersPermissions` modal: "Permissions" in a user's menu, "Server Permissions" in a
//! server's, "Channel Permissions" in a channel's. The title is "<name> Permissions" with a ✕ in
//! the corner. The left pane lists the holders with a dot of their colour (and a role's icon): a
//! user's roles from the highest then `@everyone`, a server's roles, a channel's role overwrites,
//! then member overwrites, then `@everyone`. Clicking one picks it ([`holders_window`] is drawn
//! again with it marked). The right pane has the picked one's permissions, one line each: a box
//! with ✓ (allowed, green), ✕ (denied, red) or empty (passes through), Discord's name for the
//! permission ([`permission_label`]) and an ⓘ that says what the permission is for while the
//! pointer is on it ([`permission_description`]). A role says allowed or denied about every
//! permission; a channel overwrite lists only those it sets. The profile's roles button
//! (2.4.16) runs the user menu entry. Elsewhere, or for what is not known yet, a notification
//! says so.
//!
//! Not in Vencord's modal and not here: the role and member context menus, and Vencord's
//! request for the members named by a channel's overwrites (the plugin sends nothing). The
//! "granted by" popout and the sort switch of earlier versions are gone from the window; the
//! `permissionsSortOrder` setting still decides which role [`UserPermissions::granted`] names.
//! The permissions come in the order Discord lists them, without group headings, as in Vencord.

use crate::state::{Bounded, Members, Users, dispatch_data, is_one_of, patch_text};
use phoecord_core::route::query_pairs;
use phoecord_core::{
    ButtonTone, Event, EventKind, Host, MAX_ROWS, Manifest, MenuEntry, MenuKind, Modal,
    ModalButton, ModalItem, Plugin, UiEvent, Val, Verdict,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

pub const PLUGIN_ID: &str = "permissions_viewer";
const EVENTS: &[&str] = &[
    "READY",
    "READY_SUPPLEMENTAL",
    "GUILD_CREATE",
    "GUILD_UPDATE",
    "GUILD_DELETE",
    "GUILD_ROLE_CREATE",
    "GUILD_ROLE_UPDATE",
    "GUILD_ROLE_DELETE",
    "CHANNEL_CREATE",
    "CHANNEL_UPDATE",
    "CHANNEL_DELETE",
    "THREAD_CREATE",
    "THREAD_UPDATE",
    "THREAD_DELETE",
    "THREAD_LIST_SYNC",
    "GUILD_MEMBER_ADD",
    "GUILD_MEMBER_UPDATE",
    "GUILD_MEMBER_REMOVE",
    "GUILD_MEMBERS_CHUNK",
    "GUILD_MEMBER_LIST_UPDATE",
    "MESSAGE_CREATE",
    "TYPING_START",
    "VOICE_STATE_UPDATE",
];
const MEMBERS: usize = 20_000;

/// Discord's permission bits and their names.
const NAMES: &[(u8, &str)] = &[
    (0, "CREATE_INSTANT_INVITE"),
    (1, "KICK_MEMBERS"),
    (2, "BAN_MEMBERS"),
    (3, "ADMINISTRATOR"),
    (4, "MANAGE_CHANNELS"),
    (5, "MANAGE_GUILD"),
    (6, "ADD_REACTIONS"),
    (7, "VIEW_AUDIT_LOG"),
    (8, "PRIORITY_SPEAKER"),
    (9, "STREAM"),
    (10, "VIEW_CHANNEL"),
    (11, "SEND_MESSAGES"),
    (12, "SEND_TTS_MESSAGES"),
    (13, "MANAGE_MESSAGES"),
    (14, "EMBED_LINKS"),
    (15, "ATTACH_FILES"),
    (16, "READ_MESSAGE_HISTORY"),
    (17, "MENTION_EVERYONE"),
    (18, "USE_EXTERNAL_EMOJIS"),
    (19, "VIEW_GUILD_INSIGHTS"),
    (20, "CONNECT"),
    (21, "SPEAK"),
    (22, "MUTE_MEMBERS"),
    (23, "DEAFEN_MEMBERS"),
    (24, "MOVE_MEMBERS"),
    (25, "USE_VAD"),
    (26, "CHANGE_NICKNAME"),
    (27, "MANAGE_NICKNAMES"),
    (28, "MANAGE_ROLES"),
    (29, "MANAGE_WEBHOOKS"),
    (30, "MANAGE_GUILD_EXPRESSIONS"),
    (31, "USE_APPLICATION_COMMANDS"),
    (32, "REQUEST_TO_SPEAK"),
    (33, "MANAGE_EVENTS"),
    (34, "MANAGE_THREADS"),
    (35, "CREATE_PUBLIC_THREADS"),
    (36, "CREATE_PRIVATE_THREADS"),
    (37, "USE_EXTERNAL_STICKERS"),
    (38, "SEND_MESSAGES_IN_THREADS"),
    (39, "USE_EMBEDDED_ACTIVITIES"),
    (40, "MODERATE_MEMBERS"),
    (41, "VIEW_CREATOR_MONETIZATION_ANALYTICS"),
    (42, "USE_SOUNDBOARD"),
    (43, "CREATE_GUILD_EXPRESSIONS"),
    (44, "CREATE_EVENTS"),
    (45, "USE_EXTERNAL_SOUNDS"),
    (46, "SEND_VOICE_MESSAGES"),
    (48, "SET_VOICE_CHANNEL_STATUS"),
    (49, "SEND_POLLS"),
    (50, "USE_EXTERNAL_APPS"),
    (51, "PIN_MESSAGES"),
    (52, "BYPASS_SLOWMODE"),
    (53, "MANAGE_OFFICIAL_MESSAGES"),
];

/// The named permissions in the order Discord lists them, which Vencord's window keeps.
const ORDER: &[u8] = &[
    0, 1, 2, 3, 4, 5, 26, 27, 28, 29, 30, 43, 7, 10, 19, 41, 40, 39, 50, 11, 12, 13, 14, 15, 16,
    17, 18, 6, 31, 34, 35, 36, 37, 38, 46, 49, 51, 52, 53, 20, 21, 22, 23, 24, 25, 8, 9, 42, 45,
    48, 32, 33, 44,
];

const ADMINISTRATOR: u64 = 1 << 3;
/// Discord's `SEND_MESSAGES` and `MANAGE_MESSAGES` bits.
pub const SEND_MESSAGES: u8 = 11;
pub const MANAGE_MESSAGES: u8 = 13;
const VIEW_CHANNEL: u64 = 1 << 10;
/// Channel types of threads, which take their parent's overwrites.
const THREAD_TYPES: [i64; 3] = [10, 11, 12];

/// Discord's name of a permission bit, `None` for one newer than this table.
pub fn permission_id(bit: u8) -> Option<&'static str> {
    NAMES
        .iter()
        .find(|(known, _)| *known == bit)
        .map(|(_, name)| *name)
}

/// The bits of the named permissions, lowest first.
pub fn known_bits() -> impl Iterator<Item = u8> {
    NAMES.iter().map(|(bit, _)| *bit)
}

/// The set bits of `mask`, lowest first.
fn bits_of(mask: u64) -> impl Iterator<Item = u8> {
    (0..64u8).filter(move |bit| mask & (1 << bit) != 0)
}

/// A permission set: a decimal string on the API, a number in ETF.
fn mask(v: Option<&Val>) -> u64 {
    v.and_then(Val::snowflake).unwrap_or(0)
}

/// Whether the highest or the lowest role that gives a permission is the one named.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortOrder {
    #[default]
    HighestRole,
    LowestRole,
}

impl SortOrder {
    /// The other order.
    pub fn flipped(self) -> SortOrder {
        match self {
            SortOrder::HighestRole => SortOrder::LowestRole,
            SortOrder::LowestRole => SortOrder::HighestRole,
        }
    }

    /// The value of `permissionsSortOrder`.
    pub fn value(self) -> i64 {
        match self {
            SortOrder::HighestRole => 0,
            SortOrder::LowestRole => 1,
        }
    }

    pub fn read(host: &dyn Host) -> SortOrder {
        match host
            .setting("permissionsSortOrder")
            .and_then(|v| v.as_i64())
        {
            Some(1) => SortOrder::LowestRole,
            _ => SortOrder::HighestRole,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HolderKind {
    /// The server's owner, who has everything.
    Owner,
    Role,
    /// A member's own overwrite in a channel.
    Member,
}

/// What a holder says about one permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Allowed,
    Denied,
}

/// One entry of the modal's list: a role, the owner or a member, with what it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holder {
    pub kind: HolderKind,
    /// The role's or user's id; the owner's is the user's.
    pub id: u64,
    /// `None` when not known (a member never seen); the owner has none.
    pub name: Option<String>,
    /// `0xRRGGBB`, `0` for no colour of its own.
    pub color: u32,
    /// By bit, lowest first. A role says allowed or denied about every named permission; an
    /// overwrite only about those it changes.
    pub permissions: Vec<(u8, Access)>,
}

/// One "granted by" chip of a member's popout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Granted {
    pub bit: u8,
    /// The index in [`UserPermissions::holders`] of who gives it.
    pub by: usize,
}

/// A member's permissions in a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserPermissions {
    /// The server's owner: the popout says so above the permissions.
    pub owner: bool,
    /// The owner (if it is them), then their roles with `@everyone`, highest first.
    pub holders: Vec<Holder>,
    /// Each permission some role of theirs has, once, in the order the popout shows them: by the
    /// position of the role named, highest first.
    pub granted: Vec<Granted>,
    /// Which role each permission names (`permissionsSortOrder`).
    pub sort: SortOrder,
}

#[derive(Clone, Debug, Default)]
struct Role {
    name: String,
    color: u32,
    position: i64,
    permissions: u64,
    /// The hash of the role's own picture.
    icon: Option<String>,
    /// The role's Unicode emoji, when it has one instead of a picture.
    emoji: Option<String>,
}

/// A role's icon, as Vencord's role list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoleIcon {
    /// A Unicode emoji, drawn as text.
    Emoji(String),
    /// The `https` link of the role's own picture ([`role_icon_url`]).
    Image(String),
}

/// The side of a role icon in the windows, in pixels (Vencord: 20).
pub const ROLE_ICON_SIDE: u32 = 20;

/// The CDN link of a role's own picture, at twice [`ROLE_ICON_SIDE`] for sharp edges.
pub fn role_icon_url(role: u64, hash: &str) -> String {
    format!(
        "https://cdn.discordapp.com/role-icons/{role}/{hash}.webp?size={}&quality=lossless",
        ROLE_ICON_SIDE * 2
    )
}

/// A role icon hash as Discord sends it: hex, with an `a_` prefix when animated.
fn is_hash(hash: &str) -> bool {
    let hex = hash.strip_prefix("a_").unwrap_or(hash);
    !hex.is_empty() && hex.len() <= 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Clone, Copy, Debug)]
struct Overwrite {
    id: u64,
    member: bool,
    allow: u64,
    deny: u64,
}

#[derive(Clone, Debug, Default)]
struct Channel {
    guild: u64,
    kind: i64,
    parent: Option<u64>,
    name: Option<String>,
    overwrites: Vec<Overwrite>,
}

#[derive(Default)]
struct Guild {
    owner: Option<u64>,
    roles: HashMap<u64, Role>,
}

struct State {
    sort: SortOrder,
    /// The order the window's switch wrote, until the setting reads it back.
    written: Option<SortOrder>,
    me: Option<u64>,
    guilds: HashMap<u64, Guild>,
    channels: HashMap<u64, Channel>,
    /// A member's role ids, without `@everyone`.
    members: Bounded<(u64, u64), Vec<u64>>,
    /// Yours, by server and account: never pushed out by other members.
    mine: HashMap<(u64, u64), Vec<u64>>,
    /// The servers of each of your accounts (the client may hold several).
    accounts: HashMap<u64, HashSet<u64>>,
    nicks: Bounded<(u64, u64), String>,
    users: Users,
}

impl Default for State {
    fn default() -> Self {
        State {
            sort: SortOrder::default(),
            written: None,
            me: None,
            guilds: HashMap::new(),
            channels: HashMap::new(),
            members: Bounded::new(MEMBERS),
            mine: HashMap::new(),
            accounts: HashMap::new(),
            nicks: Bounded::new(MEMBERS),
            users: Users::default(),
        }
    }
}

impl State {
    fn role(&mut self, guild: u64, r: &Val) {
        let Some(id) = r.id_at(&["id"]) else { return };
        let role = Role {
            name: r.str_at(&["name"]).unwrap_or_default().to_string(),
            color: r
                .at(&["colors", "primary_color"])
                .or_else(|| r.get("color"))
                .and_then(Val::as_i64)
                .and_then(|c| u32::try_from(c).ok())
                .unwrap_or(0),
            position: r.get("position").and_then(Val::as_i64).unwrap_or(0),
            permissions: mask(r.get("permissions")),
            icon: r
                .str_at(&["icon"])
                .filter(|h| is_hash(h))
                .map(str::to_string),
            emoji: r
                .str_at(&["unicode_emoji"])
                .filter(|e| !e.is_empty() && e.chars().count() <= 16)
                .map(str::to_string),
        };
        self.guilds.entry(guild).or_default().roles.insert(id, role);
    }

    /// A whole channel or thread, or an update of one.
    fn channel(&mut self, guild: u64, c: &Val) {
        let Some(id) = c.id_at(&["id"]) else { return };
        let channel = self.channels.entry(id).or_default();
        channel.guild = guild;
        if let Some(kind) = c.get("type").and_then(Val::as_i64) {
            channel.kind = kind;
        }
        if c.get("parent_id").is_some() {
            channel.parent = c.id_at(&["parent_id"]);
        }
        patch_text(&mut channel.name, c, "name");
        if let Some(list) = c.get("permission_overwrites") {
            channel.overwrites = list
                .as_list()
                .iter()
                .filter_map(|o| {
                    // 0 or "role", 1 or "member".
                    let kind = o.get("type")?;
                    Some(Overwrite {
                        id: o.id_at(&["id"])?,
                        member: kind.as_i64() == Some(1) || kind.as_str() == Some("member"),
                        allow: mask(o.get("allow")),
                        deny: mask(o.get("deny")),
                    })
                })
                .collect();
        }
    }

    /// A server from `READY`, `GUILD_CREATE` or `GUILD_UPDATE`.
    fn guild(&mut self, g: &Val) {
        let Some(id) = g.id_at(&["id"]) else { return };
        let owner = g
            .id_at(&["properties", "owner_id"])
            .or_else(|| g.id_at(&["owner_id"]));
        // An unavailable server says nothing about itself.
        if owner.is_none() && g.get("roles").is_none() {
            return;
        }
        let guild = self.guilds.entry(id).or_default();
        guild.owner = owner.or(guild.owner);
        if let Some(roles) = g.get("roles") {
            guild.roles.clear();
            for r in roles.as_list() {
                self.role(id, r);
            }
        }
        for list in ["channels", "threads"] {
            for c in g.get(list).map(Val::as_list).unwrap_or(&[]) {
                self.channel(id, c);
            }
        }
    }

    fn forget_guild(&mut self, id: u64) {
        self.guilds.remove(&id);
        self.channels.retain(|_, c| c.guild != id);
        self.members.retain(|&(guild, _)| guild != id);
        self.nicks.retain(|&(guild, _)| guild != id);
        self.mine.retain(|&(guild, _), _| guild != id);
    }

    fn is_mine(&self, user: u64) -> bool {
        self.me == Some(user) || self.accounts.contains_key(&user)
    }

    /// `account` no longer has the server: forgotten unless another of your accounts has it.
    fn leave(&mut self, account: Option<u64>, guild: u64) {
        if let Some(account) = account {
            self.mine.remove(&(guild, account));
            if let Some(theirs) = self.accounts.get_mut(&account) {
                theirs.remove(&guild);
            }
        }
        if !self.accounts.values().any(|g| g.contains(&guild)) {
            self.forget_guild(guild);
        }
    }

    /// A member object; one without `roles` says nothing about them.
    fn member(&mut self, guild: u64, user: u64, m: &Val) {
        if let Some(u) = m.get("user") {
            self.users.learn(u);
        }
        if let Some(nick) = m.get("nick") {
            if let Some(nick) = nick.as_str() {
                self.nicks.insert((guild, user), nick.to_string());
            } else {
                self.nicks.remove(&(guild, user));
            }
        }
        let Some(roles) = m.get("roles") else { return };
        let roles: Vec<u64> = roles.as_list().iter().filter_map(Val::snowflake).collect();
        if self.is_mine(user) {
            self.mine.insert((guild, user), roles);
        } else {
            self.members.insert((guild, user), roles);
        }
    }

    fn observe(&mut self, name: &str, d: &Val, me: Option<u64>) {
        if name == "READY" {
            // A new session: what the account's old one said no longer holds. Another account's
            // servers stay (each has a connection of its own).
            let account = d.id_at(&["user", "id"]);
            let old = account.and_then(|a| self.accounts.remove(&a));
            if self.accounts.is_empty() {
                *self = State {
                    sort: self.sort,
                    ..State::default()
                };
            }
            for guild in old.unwrap_or_default() {
                self.leave(account, guild);
            }
            if let Some(account) = account {
                self.accounts.insert(account, HashSet::new());
            }
            self.me = account;
        }
        self.me = me.or(self.me);
        let joined: Vec<u64> = match name {
            "READY" => {
                let guilds = d.get("guilds").map(Val::as_list).unwrap_or(&[]);
                guilds.iter().filter_map(|g| g.id_at(&["id"])).collect()
            }
            "GUILD_CREATE" => d.id_at(&["id"]).into_iter().collect(),
            _ => Vec::new(),
        };
        if let Some(guilds) = self.me.and_then(|me| self.accounts.get_mut(&me)) {
            guilds.extend(joined);
        }
        self.users.observe(name, d);
        let list = |key| d.get(key).map(Val::as_list).unwrap_or(&[]);
        let guild_id = d.id_at(&["guild_id"]);
        match name {
            "READY" => {
                for g in list("guilds") {
                    self.guild(g);
                }
            }
            "GUILD_CREATE" | "GUILD_UPDATE" => self.guild(d),
            "GUILD_DELETE" => {
                // `unavailable: true` is an outage, not a leave.
                if d.get("unavailable").and_then(Val::as_bool) != Some(true)
                    && let Some(id) = d.id_at(&["id"])
                {
                    self.leave(self.me, id);
                }
            }
            "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" => {
                if let (Some(guild), Some(role)) = (guild_id, d.get("role")) {
                    self.role(guild, role);
                }
            }
            "GUILD_ROLE_DELETE" => {
                if let (Some(guild), Some(role)) = (guild_id, d.id_at(&["role_id"]))
                    && let Some(guild) = self.guilds.get_mut(&guild)
                {
                    guild.roles.remove(&role);
                }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_CREATE" | "THREAD_UPDATE" => {
                if let Some(guild) = guild_id {
                    self.channel(guild, d);
                }
            }
            "CHANNEL_DELETE" | "THREAD_DELETE" => {
                if let Some(id) = d.id_at(&["id"]) {
                    self.channels.remove(&id);
                }
            }
            "THREAD_LIST_SYNC" => {
                if let Some(guild) = guild_id {
                    for c in list("threads") {
                        self.channel(guild, c);
                    }
                }
            }
            "GUILD_MEMBER_REMOVE" => {
                if let (Some(guild), Some(user)) = (guild_id, d.id_at(&["user", "id"])) {
                    self.members.remove(&(guild, user));
                    self.nicks.remove(&(guild, user));
                }
            }
            "MESSAGE_CREATE" => {
                for m in list("mentions") {
                    self.users.learn(m);
                }
            }
            _ => {}
        }
        Members::each(name, d, |guild, user, m| self.member(guild, user, m));
    }

    fn member_roles(&self, guild: u64, user: u64) -> Option<&Vec<u64>> {
        if self.is_mine(user) {
            self.mine.get(&(guild, user))
        } else {
            self.members.get(&(guild, user))
        }
    }

    /// The server's roles among `wanted`, highest first; equal positions go by id, as Discord
    /// orders them.
    /// The order the setting says, or the one the switch wrote until the setting says it too.
    fn read_sort(&mut self, setting: SortOrder) {
        if self.written == Some(setting) {
            self.written = None;
        }
        self.sort = self.written.unwrap_or(setting);
    }

    fn sorted_roles(&self, guild: u64, wanted: impl Fn(u64) -> bool) -> Vec<(u64, &Role)> {
        let mut roles: Vec<(u64, &Role)> = self
            .guilds
            .get(&guild)
            .into_iter()
            .flat_map(|g| g.roles.iter())
            .map(|(&id, role)| (id, role))
            .filter(|&(id, _)| wanted(id))
            .collect();
        roles.sort_by_key(|&(id, role)| (std::cmp::Reverse(role.position), id));
        roles
    }

    fn user_name(&self, guild: u64, user: u64) -> Option<String> {
        self.nicks
            .get(&(guild, user))
            .map(String::as_str)
            .or_else(|| self.users.name(user))
            .map(str::to_string)
    }
}

fn role_holder(id: u64, role: &Role) -> Holder {
    Holder {
        kind: HolderKind::Role,
        id,
        name: Some(role.name.clone()),
        color: role.color,
        permissions: known_bits()
            .map(|bit| {
                let verdict = if role.permissions & (1 << bit) != 0 {
                    Access::Allowed
                } else {
                    Access::Denied
                };
                (bit, verdict)
            })
            .collect(),
    }
}

/// Servers, roles, channels and members' roles: the model a UI reads.
#[derive(Default)]
pub struct Permissions(Mutex<State>);

impl Permissions {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A member's popout, in the order the `permissionsSortOrder` setting asks for; `None` when
    /// the server or the member's roles are not known.
    pub fn user(&self, guild: u64, user: u64) -> Option<UserPermissions> {
        let state = self.lock();
        let owner = state.guilds.get(&guild)?.owner == Some(user);
        let theirs = state.member_roles(guild, user)?;
        // The server's id is its `@everyone` role.
        let roles = state.sorted_roles(guild, |id| id == guild || theirs.contains(&id));
        let first = usize::from(owner);
        let mut holders = Vec::with_capacity(roles.len() + first);
        if owner {
            holders.push(Holder {
                kind: HolderKind::Owner,
                id: user,
                name: None,
                color: 0,
                permissions: known_bits().map(|b| (b, Access::Allowed)).collect(),
            });
        }
        holders.extend(roles.iter().map(|&(id, role)| role_holder(id, role)));
        let mut search: Vec<usize> = (0..roles.len()).collect();
        if state.sort == SortOrder::LowestRole {
            search.reverse();
        }
        let every = roles
            .iter()
            .fold(0, |all, (_, role)| all | role.permissions);
        let mut granted: Vec<Granted> = bits_of(every)
            .filter_map(|bit| {
                let by = search
                    .iter()
                    .find(|&&i| roles[i].1.permissions & (1 << bit) != 0)?;
                Some(Granted {
                    bit,
                    by: by + first,
                })
            })
            .collect();
        // Highest role first whatever was asked, as Vencord does.
        granted.sort_by_key(|g| g.by);
        Some(UserPermissions {
            owner,
            holders,
            granted,
            sort: state.sort,
        })
    }

    /// A role's icon: its own picture before its emoji, as the client shows it; `None` when it
    /// has neither or is not known.
    pub fn role_icon(&self, guild: u64, role: u64) -> Option<RoleIcon> {
        let state = self.lock();
        let role_of = state.guilds.get(&guild)?.roles.get(&role)?;
        if let Some(hash) = &role_of.icon {
            return Some(RoleIcon::Image(role_icon_url(role, hash)));
        }
        role_of.emoji.clone().map(RoleIcon::Emoji)
    }

    /// A member's name in a server: their nickname, else their user name; `None` when neither
    /// was heard.
    pub fn member_name(&self, guild: u64, user: u64) -> Option<String> {
        self.lock().user_name(guild, user)
    }

    /// A member's nickname in a server; `None` when they have none or it was not heard.
    pub fn nickname(&self, guild: u64, user: u64) -> Option<String> {
        self.lock().nicks.get(&(guild, user)).cloned()
    }

    /// A user's own name, whatever they are called in a server; `None` when it was not heard.
    pub fn username(&self, user: u64) -> Option<String> {
        self.lock().users.username(user).map(str::to_owned)
    }

    /// A server's roles, highest first.
    pub fn roles(&self, guild: u64) -> Vec<Holder> {
        let state = self.lock();
        state
            .sorted_roles(guild, |_| true)
            .into_iter()
            .map(|(id, role)| role_holder(id, role))
            .collect()
    }

    /// A channel's name; `None` when it is not known.
    pub fn channel_name(&self, channel: u64) -> Option<String> {
        self.lock().channels.get(&channel)?.name.clone()
    }

    /// A channel's overwrites: roles highest first, then members.
    pub fn channel(&self, channel: u64) -> Vec<Holder> {
        let state = self.lock();
        let Some(c) = state.channels.get(&channel) else {
            return Vec::new();
        };
        let role = |id| state.guilds.get(&c.guild).and_then(|g| g.roles.get(&id));
        let mut overwrites: Vec<&Overwrite> = c.overwrites.iter().collect();
        overwrites.sort_by_key(|o| {
            let position = (!o.member).then(|| role(o.id).map_or(0, |r| r.position));
            (o.member, std::cmp::Reverse(position), o.id)
        });
        overwrites
            .into_iter()
            .map(|o| {
                let (kind, name, color) = if o.member {
                    (HolderKind::Member, state.user_name(c.guild, o.id), 0)
                } else {
                    let r = role(o.id);
                    (
                        HolderKind::Role,
                        r.map(|r| r.name.clone()),
                        r.map_or(0, |r| r.color),
                    )
                };
                Holder {
                    kind,
                    id: o.id,
                    name,
                    color,
                    permissions: bits_of(o.allow | o.deny)
                        .map(|bit| {
                            let verdict = if o.allow & (1 << bit) != 0 {
                                Access::Allowed
                            } else {
                                Access::Denied
                            };
                            (bit, verdict)
                        })
                        .collect(),
                }
            })
            .collect()
    }

    /// Whether the dispatch `name` is one the model learns from ([`Permissions::observe_dispatch`]).
    pub fn learns_from(name: &str) -> bool {
        is_one_of(name, EVENTS)
    }

    /// Lets the model learn from a gateway dispatch, for a plugin that needs
    /// [`Permissions::effective`] while PermissionsViewer is off (MessageClickActions, task
    /// 2.4.18). Events the model does not learn from are ignored. Feeding what PermissionsViewer
    /// feeds too is harmless: every event only restates what it carries.
    pub fn observe_dispatch(&self, name: &str, payload: &Val, me: Option<u64>) {
        if Permissions::learns_from(name) {
            self.lock().observe(name, dispatch_data(payload), me);
        }
    }

    /// Whether `user` has permission `bit` in `channel` of `guild` (see
    /// [`Permissions::effective`]); `None` when that is not known.
    pub fn can(&self, guild: u64, user: u64, channel: u64, bit: u8) -> Option<bool> {
        self.effective(guild, user, Some(channel))
            .map(|mask| mask & (1u64 << bit) != 0)
    }

    /// What `user` can do in the server, or in `channel` of it, as a bit mask. `None` when the
    /// server, the member's roles or the channel are not known.
    pub fn effective(&self, guild: u64, user: u64, channel: Option<u64>) -> Option<u64> {
        let state = self.lock();
        let g = state.guilds.get(&guild)?;
        let everything = known_bits().fold(0, |all, bit| all | 1u64 << bit);
        if g.owner == Some(user) {
            return Some(everything);
        }
        let theirs = state.member_roles(guild, user)?;
        let mut allowed = std::iter::once(&guild)
            .chain(theirs)
            .filter_map(|id| g.roles.get(id))
            .fold(0, |all, role| all | role.permissions);
        if allowed & ADMINISTRATOR != 0 {
            return Some(everything);
        }
        let Some(channel) = channel else {
            return Some(allowed);
        };
        let mut c = state.channels.get(&channel)?;
        if THREAD_TYPES.contains(&c.kind) {
            c = state.channels.get(&c.parent?)?;
        }
        if c.guild != guild {
            return None;
        }
        // `@everyone`'s overwrite, then all their roles' together, then their own.
        let apply = |allowed: &mut u64, (deny, allow): (u64, u64)| {
            *allowed = (*allowed & !deny) | allow;
        };
        let sum = |wanted: &dyn Fn(&Overwrite) -> bool| {
            c.overwrites
                .iter()
                .filter(|o| wanted(o))
                .fold((0, 0), |(deny, allow), o| (deny | o.deny, allow | o.allow))
        };
        apply(&mut allowed, sum(&|o| !o.member && o.id == guild));
        apply(
            &mut allowed,
            sum(&|o| !o.member && o.id != guild && theirs.contains(&o.id)),
        );
        apply(&mut allowed, sum(&|o| o.member && o.id == user));
        // Without seeing the channel nothing can be done in it.
        Some(if allowed & VIEW_CHANNEL == 0 {
            0
        } else {
            allowed
        })
    }
}

/// The model the built-in plugin fills, which a UI hook in the same process reads.
pub fn shared_permissions() -> Arc<Permissions> {
    static SHARED: OnceLock<Arc<Permissions>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// `GET /users/{id}/profile`.
fn profile_user(method: &str, route: &str) -> Option<u64> {
    (method == "GET")
        .then(|| {
            route
                .trim_end_matches('/')
                .strip_prefix("/users/")?
                .strip_suffix("/profile")?
                .parse()
                .ok()
        })
        .flatten()
}

/// The user menu entry, which the profile's roles button runs too (2.4.16).
pub const MENU_USER: &str = "user_permissions";
const MENU_SERVER: &str = "server_permissions";
const MENU_CHANNEL: &str = "channel_permissions";
/// The windows' modal id: one window at a time, a new one replaces it.
const WINDOW: &str = "permissions";
const WINDOW_CLOSE: &str = "close";

/// A permission's readable name: `MANAGE_MESSAGES` is "Manage Messages".
pub fn permission_name(bit: u8) -> String {
    let Some(id) = permission_id(bit) else {
        return format!("#{bit}");
    };
    id.split('_')
        .map(|word| {
            let mut chars = word.chars();
            let first = chars.next().map(|c| c.to_ascii_uppercase());
            first
                .into_iter()
                .chain(chars.map(|c| c.to_ascii_lowercase()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `text` with the key's translation, or `fallback` where the host has none.
fn translated(host: &dyn Host, key: &str, fallback: String) -> String {
    let text = host.t(key, &[]);
    if text == key { fallback } else { text }
}

/// The part of a message key a permission is named by: `MANAGE_MESSAGES` is `manage-messages`.
fn permission_key(bit: u8) -> Option<String> {
    permission_id(bit).map(|id| id.to_ascii_lowercase().replace('_', "-"))
}

/// A permission as Discord's own screens name it, in the user's language
/// (`perm-name-manage-messages`); [`permission_name`] where there is no string.
pub fn permission_label(host: &dyn Host, bit: u8) -> String {
    match permission_key(bit) {
        Some(key) => translated(host, &format!("perm-name-{key}"), permission_name(bit)),
        None => permission_name(bit),
    }
}

/// What a permission lets a member do, as Discord explains it behind its ⓘ; empty when there is
/// no text for the bit.
pub fn permission_description(host: &dyn Host, bit: u8) -> String {
    match permission_key(bit) {
        Some(key) => translated(host, &format!("perm-desc-{key}"), String::new()),
        None => String::new(),
    }
}

/// A holder's role icon, for the windows that show them.
pub type IconOf<'a> = &'a dyn Fn(&Holder) -> Option<RoleIcon>;

fn holder_name(host: &dyn Host, holder: &Holder) -> String {
    match (&holder.kind, &holder.name) {
        (HolderKind::Owner, _) => host.t("window-owner", &[]),
        (_, Some(name)) => name.clone(),
        (_, None) => host.t("window-unknown", &[("id", &holder.id.to_string())]),
    }
}

/// A holder's name with its role's emoji before it, and its role's picture, if any.
fn holder_label(host: &dyn Host, holder: &Holder, icon_of: IconOf<'_>) -> (String, Option<String>) {
    let name = holder_name(host, holder);
    if holder.kind != HolderKind::Role {
        return (name, None);
    }
    match icon_of(holder) {
        Some(RoleIcon::Emoji(emoji)) => (format!("{emoji} {name}"), None),
        Some(RoleIcon::Image(url)) => (name, Some(url)),
        None => (name, None),
    }
}

/// The dot of a holder without a colour of its own, as Vencord draws it.
const NO_COLOR: u32 = 0xC7C8CE;
/// The modal action of a click on the n-th line of the left pane: `pick:N`.
const PICK: &str = "pick:";
/// The modal action of a permission's ⓘ: `info:BIT`. A click on it does nothing, as in Vencord:
/// the pointer on it is enough.
const INFO: &str = "info:";

/// What a window is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// A member's roles in a server.
    User { guild: u64, user: u64 },
    /// A server's roles.
    Server { guild: u64 },
    /// A channel's overwrites; `guild` is `None` for a channel that is not in a server.
    Channel { channel: u64, guild: Option<u64> },
}

impl Target {
    fn guild(self) -> Option<u64> {
        match self {
            Target::User { guild, .. } | Target::Server { guild } => Some(guild),
            Target::Channel { guild, .. } => guild,
        }
    }
}

/// The open window: what it is about and which line of the left pane is picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    target: Target,
    selected: usize,
}

/// A channel's overwrites in Vencord's order: the roles (highest first), the members, then
/// `@everyone` (the role with the server's id).
fn channel_order(holders: Vec<Holder>, guild: Option<u64>) -> Vec<Holder> {
    let is_everyone = |h: &Holder| h.kind == HolderKind::Role && Some(h.id) == guild;
    let (everyone, rest): (Vec<Holder>, Vec<Holder>) = holders.into_iter().partition(is_everyone);
    let (roles, members): (Vec<Holder>, Vec<Holder>) =
        rest.into_iter().partition(|h| h.kind == HolderKind::Role);
    roles.into_iter().chain(members).chain(everyone).collect()
}

/// The window of `holders`: Vencord's two panes. At the left each holder (a dot of its colour, its
/// icon, its name), the `selected` one marked; at the right what that one says about each
/// permission, with an ⓘ that shows what the permission is for. A ✕ in the corner closes it.
pub fn holders_window(
    host: &dyn Host,
    title: &str,
    holders: &[Holder],
    selected: usize,
    icon_of: IconOf<'_>,
) -> Modal {
    let close =
        ModalButton::new(WINDOW_CLOSE, host.t("window-close", &[])).tone(ButtonTone::Corner);
    let mut modal = Modal::new(WINDOW, title.to_string()).button(close);
    let selected = selected.min(holders.len().saturating_sub(1));
    for (n, holder) in holders.iter().take(MAX_ROWS).enumerate() {
        let (label, icon) = holder_label(host, holder, icon_of);
        let color = match holder.color {
            0 => NO_COLOR,
            color => color,
        };
        modal = modal.with_side(ModalItem::Entry {
            action: format!("{PICK}{n}"),
            label,
            color: Some(color),
            icon,
            selected: n == selected,
        });
    }
    let Some(holder) = holders.get(selected) else {
        return modal.with(ModalItem::Muted(host.t("window-no-overwrites", &[])));
    };
    let mut permissions = holder.permissions.clone();
    let place = |bit: u8| ORDER.iter().position(|b| *b == bit).unwrap_or(ORDER.len());
    permissions.sort_by_key(|(bit, _)| (place(*bit), *bit));
    for &(bit, access) in permissions.iter().take(MAX_ROWS) {
        let note = Some(permission_description(host, bit)).filter(|text| !text.is_empty());
        modal = modal.with(ModalItem::Flag {
            label: permission_label(host, bit),
            state: Some(access == Access::Allowed),
            info: Some(format!("{INFO}{bit}")),
            note,
        });
    }
    modal
}

pub struct PermissionsViewer {
    manifest: Manifest,
    model: Arc<Permissions>,
    /// The open window, for what its clicks do.
    window: Mutex<Option<Window>>,
}

impl PermissionsViewer {
    pub fn new() -> PermissionsViewer {
        PermissionsViewer::with_model(Arc::default())
    }

    /// The plugin, keeping what it learns in `model`.
    pub fn with_model(model: Arc<Permissions>) -> PermissionsViewer {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "PermissionsViewer",
            env!("CARGO_PKG_VERSION"),
            "What users, channels and roles are allowed to do",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("PermissionsViewer".into());
        m.menu = vec![
            // Under "Roles", without an icon, as Vencord's.
            MenuEntry::new(MENU_USER, "menu-view-permissions").in_menu(MenuKind::User),
            MenuEntry::new(MENU_SERVER, "menu-view-permissions")
                .with_icon("ShieldLock")
                .in_menu(MenuKind::Server),
            MenuEntry::new(MENU_CHANNEL, "menu-view-permissions")
                .with_icon("ShieldLock")
                .in_menu(MenuKind::Channel),
        ];
        PermissionsViewer {
            manifest: m,
            model,
            window: Mutex::new(None),
        }
    }

    fn window_state(&self) -> MutexGuard<'_, Option<Window>> {
        self.window.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A role's icon in `guild`, for the windows.
    fn icon_in(&self, guild: Option<u64>) -> impl Fn(&Holder) -> Option<RoleIcon> + '_ {
        move |holder: &Holder| guild.and_then(|g| self.model.role_icon(g, holder.id))
    }

    /// The window's title and its left pane's holders, read from the model now; `None` when the
    /// model does not know the target yet.
    fn contents(&self, host: &dyn Host, target: Target) -> Option<(String, Vec<Holder>)> {
        let named = |name: Option<String>| match name {
            Some(name) => host.t("window-member-roles", &[("name", &name)]),
            None => String::new(),
        };
        match target {
            Target::User { guild, user } => {
                let found = self.model.user(guild, user)?;
                // As Vencord's: the nickname, else the account's name (not the display name).
                let name = self
                    .model
                    .nickname(guild, user)
                    .or_else(|| self.model.username(user))
                    .or_else(|| self.model.member_name(guild, user))
                    .unwrap_or_else(|| host.t("window-unknown", &[("id", &user.to_string())]));
                Some((named(Some(name)), found.holders))
            }
            Target::Server { guild } => Some(self.model.roles(guild))
                .filter(|roles| !roles.is_empty())
                .map(|roles| (host.t("menu-server-permissions", &[]), roles)),
            Target::Channel { channel, guild } => {
                let title = match self.model.channel_name(channel) {
                    Some(name) => named(Some(name)),
                    None => host.t("menu-channel-permissions", &[]),
                };
                let holders = channel_order(self.model.channel(channel), guild);
                Some((title, holders))
            }
        }
    }

    /// Opens (or draws again) the window `window`. `Ok(false)` when the model does not know what
    /// it is about; `Err` when the host cannot draw it.
    fn show(&self, host: &mut dyn Host, window: Window) -> Result<bool, String> {
        let Some((title, holders)) = self.contents(host, window.target) else {
            return Ok(false);
        };
        let icons = self.icon_in(window.target.guild());
        let modal = holders_window(host, &title, &holders, window.selected, &icons);
        host.open_modal(modal)?;
        Ok(true)
    }

    /// A click inside the window: a line of the left pane picks it.
    fn window_clicked(&self, host: &mut dyn Host, action: &str) {
        let Some(mut window) = *self.window_state() else {
            return;
        };
        let Some(n) = action.strip_prefix(PICK).and_then(|n| n.parse().ok()) else {
            return;
        };
        window.selected = n;
        match self.show(host, window) {
            Ok(true) => *self.window_state() = Some(window),
            Ok(false) => {}
            Err(e) => host.log(&format!("permissions_viewer: no window ({e})")),
        }
    }

    /// A menu entry: its window, or a notification of why there is none.
    fn clicked(&self, host: &mut dyn Host, event: &UiEvent<'_>) {
        let target = match *event {
            UiEvent::UserMenuAction {
                entry: MENU_USER,
                user_id,
                guild_id: Some(guild),
                ..
            } => Target::User {
                guild,
                user: user_id,
            },
            UiEvent::UserMenuAction {
                entry: MENU_USER, ..
            } => {
                let body = host.t("perm-no-server", &[]);
                return host.notify("PermissionsViewer", &body);
            }
            UiEvent::ServerMenuAction {
                entry: MENU_SERVER,
                guild_id,
            } => Target::Server { guild: guild_id },
            UiEvent::ChannelMenuAction {
                entry: MENU_CHANNEL,
                channel_id,
                guild_id,
            } => Target::Channel {
                channel: channel_id,
                guild: guild_id,
            },
            _ => return,
        };
        let window = Window {
            target,
            selected: 0,
        };
        match self.show(host, window) {
            Ok(true) => *self.window_state() = Some(window),
            Ok(false) => {
                let body = host.t("perm-not-known", &[]);
                host.notify("PermissionsViewer", &body);
            }
            Err(e) => {
                host.log(&format!("permissions_viewer: no window ({e})"));
                let body = host.t("perm-no-window", &[]);
                host.notify("PermissionsViewer", &body);
            }
        }
    }
}

impl Default for PermissionsViewer {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for PermissionsViewer {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => is_one_of(name, EVENTS),
            EventKind::RestResponse { method, route } => profile_user(method, route).is_some(),
            EventKind::Ui { name } => matches!(
                *name,
                "user_menu_action"
                    | "server_menu_action"
                    | "channel_menu_action"
                    | "modal_action"
                    | "modal_closed"
            ),
            _ => false,
        }
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } if is_one_of(name, EVENTS) => {
                let (sort, me) = (SortOrder::read(host), host.self_id());
                let mut state = self.model.lock();
                state.read_sort(sort);
                state.observe(name, dispatch_data(payload), me);
            }
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                body,
            } => {
                let Some(user) = profile_user(method, route) else {
                    return Verdict::Pass;
                };
                let guild = host
                    .request_query()
                    .and_then(|query| {
                        query_pairs(&query)
                            .into_iter()
                            .find(|(key, _)| key == "guild_id")?
                            .1
                            .parse()
                            .ok()
                    })
                    .or_else(|| body.id_at(&["guild_member_profile", "guild_id"]));
                if let (Some(guild), Some(member)) = (guild, body.get("guild_member")) {
                    let mut state = self.model.lock();
                    state.read_sort(SortOrder::read(host));
                    state.me = host.self_id().or(state.me);
                    state.member(guild, user, member);
                    if let Some(u) = body.get("user") {
                        state.users.learn(u);
                    }
                }
            }
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => self.window_clicked(host, action),
            Event::Ui(UiEvent::ModalClosed {
                modal: WINDOW,
                reason,
            }) => {
                // A window replaced by the next one is not the user closing it.
                if reason != phoecord_core::CloseReason::Replaced {
                    *self.window_state() = None;
                }
            }
            Event::Ui(ui) => self.clicked(host, &ui),
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, j};
    use phoecord_plugin_runtime::{Chain, Outcome};
    use std::sync::Arc;

    const SEND: u8 = 11;
    const VIEW: u8 = 10;
    const KICK: u8 = 1;
    const BAN: u8 = 2;

    /// The strings of a permission set.
    fn set(bits: &[u8]) -> String {
        bits.iter().fold(0u64, |m, b| m | 1 << b).to_string()
    }

    fn setup() -> (Arc<Permissions>, Chain, Cfg) {
        let model = Arc::new(Permissions::default());
        let chain = Chain::new(vec![Box::new(PermissionsViewer::with_model(model.clone()))]);
        (model, chain, Cfg::default())
    }

    /// The client may hold two accounts, each with a connection (and a `READY`) of its own.
    #[test]
    fn a_second_accounts_ready_keeps_the_firsts_servers_and_roles() {
        let model = Permissions::default();
        let see = |me: u64, name: &str, d: &str| {
            let payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
            model.observe_dispatch(name, &payload, Some(me));
        };
        let guild = |id: u64| {
            format!(
                r#"{{"id":"{id}","properties":{{"owner_id":"9"}},"channels":[{{"id":"{id}0","type":0}}],
                "roles":[{{"id":"{id}","permissions":"{}"}},{{"id":"{id}1","permissions":"{}"}}]}}"#,
                set(&[VIEW]),
                set(&[KICK]),
            )
        };
        let ready = |me: u64, guilds: &str, role: &str| {
            let members = format!(r#"[[{{"user_id":"{me}","roles":[{role}]}}]]"#);
            let d = format!(
                r#"{{"user":{{"id":"{me}"}},"guilds":[{guilds}],"merged_members":{members}}}"#
            );
            see(me, "READY", &d);
        };
        let can = |guild: u64, user: u64| model.can(guild, user, guild * 10, KICK);
        // Both are in server 5, where only the first has the role; the second is also in 6.
        ready(1, &guild(5), r#""51""#);
        ready(2, &format!("{},{}", guild(5), guild(6)), "");
        assert_eq!(can(5, 1), Some(true));
        assert_eq!(can(5, 2), Some(false));
        // Whichever connection spoke last.
        see(
            1,
            "GUILD_MEMBER_UPDATE",
            r#"{"guild_id":"5","user":{"id":"77"},"roles":[]}"#,
        );
        assert_eq!((can(5, 1), can(5, 2)), (Some(true), Some(false)));
        // The second leaves the shared server, then starts a session without 6.
        see(2, "GUILD_DELETE", r#"{"id":"5"}"#);
        assert_eq!((can(5, 1), can(5, 2)), (Some(true), None));
        ready(2, "", "");
        assert_eq!(model.effective(6, 9, None), None, "6 is nobody's now");
        assert_eq!(can(5, 1), Some(true));
    }

    fn feed(chain: &Chain, h: &mut Cfg, name: &str, json: &str) {
        let mut d = j(json);
        let out = chain.dispatch(h, name, &mut d, &mut Vec::new());
        assert_eq!(out, Outcome::Untouched, "{name}");
    }

    /// Server 1, owned by 100. Roles: @everyone (view, send), Mod 20 at position 2 (kick, ban),
    /// Helper 30 at position 1 (kick). Member 5 has both roles; 6 has none.
    fn server(chain: &Chain, h: &mut Cfg) {
        let ready = format!(
            r#"{{"user":{{"id":"9"}},"guilds":[{{"id":"1","properties":{{"owner_id":"100"}},
            "roles":[
              {{"id":"1","name":"@everyone","position":0,"permissions":"{}"}},
              {{"id":"30","name":"Helper","position":1,"color":255,"permissions":"{}"}},
              {{"id":"20","name":"Mod","position":2,"color":16711680,"permissions":"{}"}}],
            "channels":[
              {{"id":"50","type":0,"name":"general","permission_overwrites":[
                 {{"id":"6","type":1,"allow":"{}","deny":"0"}},
                 {{"id":"30","type":0,"allow":"0","deny":"{}"}},
                 {{"id":"1","type":0,"allow":"0","deny":"{}"}},
                 {{"id":"20","type":0,"allow":"{}","deny":"0"}}]}}],
            "threads":[{{"id":"60","type":11,"parent_id":"50"}}]}}],
            "merged_members":[[{{"user_id":"9","roles":["30"]}}]]}}"#,
            set(&[VIEW, SEND]),
            set(&[KICK]),
            set(&[KICK, BAN]),
            set(&[SEND]),
            set(&[BAN]),
            set(&[SEND]),
            set(&[SEND]),
        );
        feed(chain, h, "READY", &ready);
        feed(
            chain,
            h,
            "GUILD_MEMBERS_CHUNK",
            r#"{"guild_id":"1","members":[
            {"user":{"id":"5","username":"ann"},"roles":["30","20"]},
            {"user":{"id":"6","username":"bob"},"nick":"Bobby","roles":[]},
            {"user":{"id":"100","username":"boss"},"roles":[]}]}"#,
        );
    }

    fn named(popout: &UserPermissions) -> Vec<(u8, Option<&str>)> {
        popout
            .granted
            .iter()
            .map(|g| (g.bit, popout.holders[g.by].name.as_deref()))
            .collect()
    }

    fn click(model: &Arc<Permissions>, modals: bool, event: UiEvent<'_>) -> crate::testutil::Rec {
        let plugin = PermissionsViewer::with_model(model.clone());
        assert!(plugin.wants(&EventKind::Ui { name: event.name() }));
        let mut h = crate::testutil::Rec {
            draws_modals: modals,
            ..Default::default()
        };
        assert_eq!(plugin.on_event(&mut h, Event::Ui(event)), Verdict::Pass);
        h
    }

    fn user(user_id: u64, guild_id: Option<u64>) -> UiEvent<'static> {
        UiEvent::UserMenuAction {
            entry: MENU_USER,
            user_id,
            guild_id,
            channel_id: None,
        }
    }

    fn channel(channel_id: u64) -> UiEvent<'static> {
        UiEvent::ChannelMenuAction {
            entry: MENU_CHANNEL,
            channel_id,
            guild_id: Some(1),
        }
    }

    const SEND_NAME: &str = "Send Messages and Create Posts";
    const SEND_WHAT: &str = "Allows members to send messages in text channels.";

    /// The entries of the left pane: label, colour, whether picked.
    fn left(modal: &Modal) -> Vec<(String, Option<u32>, bool)> {
        modal
            .side
            .iter()
            .map(|item| match item {
                ModalItem::Entry {
                    label,
                    color,
                    selected,
                    ..
                } => (label.clone(), *color, *selected),
                other => panic!("not an entry: {other:?}"),
            })
            .collect()
    }

    /// The lines of the right pane: label, state, the description shown.
    fn right(modal: &Modal) -> Vec<(String, Option<bool>, Option<String>)> {
        modal
            .body
            .iter()
            .filter_map(|item| match item {
                ModalItem::Flag {
                    label, state, note, ..
                } => Some((label.clone(), *state, note.clone())),
                _ => None,
            })
            .collect()
    }

    /// Plays the plugin and the user: the window the entry opens, then each click.
    fn session(open: UiEvent<'_>, clicks: &[&str]) -> Vec<Modal> {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        let plugin = PermissionsViewer::with_model(model);
        let mut host = crate::testutil::Rec {
            draws_modals: true,
            ..Default::default()
        };
        plugin.on_event(&mut host, Event::Ui(open));
        for action in clicks {
            let event = UiEvent::ModalAction {
                modal: WINDOW,
                action,
            };
            assert!(plugin.wants(&EventKind::Ui { name: event.name() }));
            plugin.on_event(&mut host, Event::Ui(event));
        }
        assert!(host.notes.is_empty(), "{:?}", host.notes);
        for modal in &host.modals {
            assert_eq!(modal.check(), Ok(()));
        }
        host.modals
    }

    #[test]
    fn a_channels_window_lists_roles_then_members_then_everyone_and_what_each_sets() {
        let modals = session(channel(50), &[]);
        let window = &modals[0];
        assert_eq!(window.title, "general Permissions");
        assert_eq!(window.id, WINDOW);
        // A corner ✕ and nothing in the foot.
        assert_eq!(window.buttons.len(), 1);
        assert_eq!(window.buttons[0].tone, ButtonTone::Corner);
        assert_eq!(window.buttons[0].id, WINDOW_CLOSE);
        assert_eq!(
            left(window),
            [
                ("Mod".to_string(), Some(0xff0000), true),
                ("Helper".to_string(), Some(0xff), false),
                ("Bobby".to_string(), Some(NO_COLOR), false),
                ("@everyone".to_string(), Some(NO_COLOR), false),
            ]
        );
        // Mod's overwrite sets one permission: it allows Send Messages.
        assert_eq!(
            right(window),
            [(
                SEND_NAME.to_string(),
                Some(true),
                Some(SEND_WHAT.to_string())
            )]
        );
        let actions = window.item_actions();
        assert_eq!(actions, ["pick:0", "pick:1", "pick:2", "pick:3", "info:11"]);
    }

    #[test]
    fn picking_an_entry_shows_what_it_sets_with_the_descriptions() {
        let modals = session(channel(50), &["pick:1", "pick:3"]);
        // Helper denies Ban Members; nothing else.
        let helper = right(&modals[1]);
        assert_eq!(helper.len(), 1);
        assert_eq!(
            (helper[0].0.as_str(), helper[0].1),
            ("Ban Members", Some(false))
        );
        let note = helper[0].2.as_deref().unwrap();
        assert!(note.contains("ban"), "{note}");
        assert!(left(&modals[1])[1].2 && !left(&modals[1])[0].2);
        // @everyone denies Send Messages.
        assert_eq!(
            right(&modals[2]),
            [(
                SEND_NAME.to_string(),
                Some(false),
                Some(SEND_WHAT.to_string())
            )]
        );
        // A click on an icon, or one that means nothing, draws nothing.
        assert_eq!(
            session(channel(50), &["info:11", "pick:x", "nonsense"]).len(),
            1
        );
    }

    #[test]
    fn the_lines_come_in_discords_order_and_every_permission_has_its_place() {
        let mut order = ORDER.to_vec();
        order.sort_unstable();
        assert_eq!(order, known_bits().collect::<Vec<_>>());
        let window = &session(user(5, Some(1)), &[])[0];
        let names: Vec<String> = right(window).into_iter().map(|l| l.0).collect();
        assert_eq!(
            names[..8],
            [
                "Create Invite",
                "Kick, Approve and Reject Members",
                "Ban Members",
                "Administrator",
                "Manage Channels",
                "Manage Server",
                "Change Nickname",
                "Manage Nicknames",
            ]
        );
        assert_eq!(names.last().unwrap(), "Create Events");
    }

    #[test]
    fn a_users_window_lists_their_roles_from_the_highest_then_everyone() {
        let modals = session(user(5, Some(1)), &[]);
        let window = &modals[0];
        assert_eq!(window.title, "ann Permissions");
        let names: Vec<String> = left(window).into_iter().map(|l| l.0).collect();
        assert_eq!(names, ["Mod", "Helper", "@everyone"]);
        // The nickname, as Vencord's title has it, not the account's name ("bob").
        assert_eq!(session(user(6, Some(1)), &[])[0].title, "Bobby Permissions");
        // Mod: every named permission, allowed or not, one line each.
        let lines = right(window);
        assert_eq!(lines.len(), known_bits().count());
        let state = |name: &str| lines.iter().find(|l| l.0 == name).unwrap().1;
        assert_eq!(state("Kick, Approve and Reject Members"), Some(true));
        assert_eq!(state(SEND_NAME), Some(false));
        let everyone = session(user(5, Some(1)), &["pick:2"]);
        let state = |name: &str| {
            right(&everyone[1])
                .into_iter()
                .find(|l| l.0 == name)
                .unwrap()
                .1
        };
        assert_eq!(state(SEND_NAME), Some(true));
        assert_eq!(state("Kick, Approve and Reject Members"), Some(false));
        // The owner comes first, with everything.
        let boss = session(user(100, Some(1)), &[]);
        assert!(right(&boss[0]).iter().all(|l| l.1 == Some(true)));
        assert_eq!(left(&boss[0])[0].0, "@owner");
    }

    #[test]
    fn a_servers_window_lists_its_roles() {
        let modals = session(
            UiEvent::ServerMenuAction {
                entry: MENU_SERVER,
                guild_id: 1,
            },
            &[],
        );
        assert_eq!(modals[0].title, "Server Permissions");
        let names: Vec<String> = left(&modals[0]).into_iter().map(|l| l.0).collect();
        assert_eq!(names, ["Mod", "Helper", "@everyone"]);
    }

    #[test]
    fn a_channel_without_overwrites_says_so_and_an_unknown_one_is_titled_by_the_menu() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        feed(
            &chain,
            &mut h,
            "CHANNEL_CREATE",
            r#"{"id":"51","guild_id":"1","type":0,"name":"plain","permission_overwrites":[]}"#,
        );
        let opened = click(&model, true, channel(51));
        assert_eq!(opened.modals[0].title, "plain Permissions");
        assert!(opened.modals[0].side.is_empty());
        assert!(matches!(opened.modals[0].body[0], ModalItem::Muted(_)));
        let unknown = click(&model, true, channel(99));
        assert_eq!(unknown.modals[0].title, "Channel Permissions");
    }

    #[test]
    fn the_windows_are_in_the_users_language_with_descriptions() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        let plugin = PermissionsViewer::with_model(model);
        let mut host = crate::testutil::Rec {
            draws_modals: true,
            lang: "ru",
            ..Default::default()
        };
        plugin.on_event(&mut host, Event::Ui(channel(50)));
        let shown = right(&host.modals[0]);
        assert_eq!(shown[0].0, "Отправлять сообщения");
        assert!(shown[0].2.as_deref().unwrap().contains("сообщения"));
    }

    #[test]
    fn every_permission_has_a_name_and_a_description_in_both_languages() {
        for lang in ["", "ru"] {
            let host = crate::testutil::Rec {
                lang: if lang.is_empty() { "" } else { "ru" },
                ..Default::default()
            };
            for bit in known_bits() {
                let name = permission_label(&host, bit);
                assert!(!name.starts_with("perm-"), "{lang} {bit}: {name}");
                assert!(
                    !permission_description(&host, bit).is_empty(),
                    "{lang} {bit}"
                );
            }
        }
        let host = Cfg::default();
        assert_eq!(permission_label(&host, 10), "View Channels");
        assert_eq!(permission_label(&host, 63), "#63");
        assert_eq!(permission_description(&host, 63), "");
        assert_eq!(permission_name(3), "Administrator");
        assert_eq!(permission_name(63), "#63");
    }

    #[test]
    fn a_roles_icon_shows_as_the_entrys_picture_or_its_emoji() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        icons(&chain, &mut h);
        let plugin = PermissionsViewer::with_model(model);
        let mut host = crate::testutil::Rec {
            draws_modals: true,
            ..Default::default()
        };
        plugin.on_event(&mut host, Event::Ui(user(5, Some(1))));
        let side = &host.modals[0].side;
        assert!(matches!(
            &side[0],
            ModalItem::Entry { label, icon: Some(url), .. }
                if label == "Mod" && url.starts_with("https://cdn.discordapp.com/role-icons/20/")
        ));
        assert!(matches!(
            &side[1],
            ModalItem::Entry { label, icon: None, .. } if label == "🛡 Helper"
        ));
        assert_eq!(host.modals[0].check(), Ok(()));
    }

    #[test]
    fn closing_the_window_forgets_it_and_a_late_click_does_nothing() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        let plugin = PermissionsViewer::with_model(model);
        let mut host = crate::testutil::Rec {
            draws_modals: true,
            ..Default::default()
        };
        plugin.on_event(&mut host, Event::Ui(channel(50)));
        let pick = UiEvent::ModalAction {
            modal: WINDOW,
            action: "pick:1",
        };
        // The window replacing itself on a pick is not the user closing it.
        let replaced = UiEvent::ModalClosed {
            modal: WINDOW,
            reason: phoecord_core::CloseReason::Replaced,
        };
        plugin.on_event(&mut host, Event::Ui(replaced));
        plugin.on_event(&mut host, Event::Ui(pick));
        assert_eq!(host.modals.len(), 2);
        let closed = UiEvent::ModalClosed {
            modal: WINDOW,
            reason: phoecord_core::CloseReason::Button,
        };
        plugin.on_event(&mut host, Event::Ui(closed));
        plugin.on_event(&mut host, Event::Ui(pick));
        assert_eq!(host.modals.len(), 2);
    }

    /// Mod gets a picture and Helper an emoji.
    fn icons(chain: &Chain, h: &mut Cfg) {
        let role = |id: &str, name: &str, position: u8, bits: &[u8], icon: &str| {
            format!(
                r#"{{"guild_id":"1","role":{{"id":"{id}","name":"{name}","position":{position},"permissions":"{}",{icon}}}}}"#,
                set(bits)
            )
        };
        let mod_role = role("20", "Mod", 2, &[KICK, BAN], r#""icon":"a_0f9e""#);
        let helper = role("30", "Helper", 1, &[KICK], r#""unicode_emoji":"🛡""#);
        feed(chain, h, "GUILD_ROLE_UPDATE", &mod_role);
        feed(chain, h, "GUILD_ROLE_UPDATE", &helper);
    }

    #[test]
    fn a_roles_icon_is_its_picture_else_its_emoji() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        assert_eq!(model.role_icon(1, 20), None);
        icons(&chain, &mut h);
        assert_eq!(
            model.role_icon(1, 20),
            Some(RoleIcon::Image(
                "https://cdn.discordapp.com/role-icons/20/a_0f9e.webp?size=40&quality=lossless"
                    .into()
            ))
        );
        assert_eq!(model.role_icon(1, 30), Some(RoleIcon::Emoji("🛡".into())));
        assert_eq!(model.role_icon(1, 99), None);
        assert_eq!(model.role_icon(2, 20), None);
        // A hash that is not one is not put in a link.
        feed(
            &chain,
            &mut h,
            "GUILD_ROLE_UPDATE",
            r#"{"guild_id":"1","role":{"id":"20","name":"Mod","icon":"../x?y"}}"#,
        );
        assert_eq!(model.role_icon(1, 20), None);
        assert_eq!(model.member_name(1, 6).as_deref(), Some("Bobby"));
        assert_eq!(model.member_name(1, 5).as_deref(), Some("ann"));
        assert_eq!(model.member_name(1, 77), None);
    }

    #[test]
    fn what_is_not_known_or_not_drawable_is_told_in_a_notification() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        let user = |user_id, guild_id| UiEvent::UserMenuAction {
            entry: MENU_USER,
            user_id,
            guild_id,
            channel_id: None,
        };
        let stranger = click(&model, true, user(77, Some(1)));
        let no_server = click(&model, true, user(5, None));
        let no_modals = click(&model, false, user(5, Some(1)));
        for (h, key) in [
            (stranger, "perm-not-known"),
            (no_server, "perm-no-server"),
            (no_modals, "perm-no-window"),
        ] {
            assert!(h.modals.is_empty());
            assert_eq!(h.notes[0].1, crate::testutil::tr("", key, &[]), "{key}");
        }
    }

    #[test]
    fn the_popout_names_the_highest_role_that_gives_each_permission() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        let popout = model.user(1, 5).unwrap();
        assert!(!popout.owner);
        assert_eq!(
            popout.holders.iter().map(|r| r.id).collect::<Vec<_>>(),
            [20, 30, 1]
        );
        assert_eq!(
            named(&popout),
            [
                (KICK, Some("Mod")),
                (BAN, Some("Mod")),
                (VIEW, Some("@everyone")),
                (SEND, Some("@everyone")),
            ]
        );
        assert_eq!(popout.holders[0].color, 0xff0000);
    }

    #[test]
    fn the_lowest_role_order_changes_who_is_named_not_the_order_shown() {
        let (model, chain, mut h) = setup();
        h.settings
            .insert("permissionsSortOrder".into(), Val::Int(1));
        server(&chain, &mut h);
        assert_eq!(
            named(&model.user(1, 5).unwrap()),
            [
                (BAN, Some("Mod")),
                (KICK, Some("Helper")),
                (VIEW, Some("@everyone")),
                (SEND, Some("@everyone")),
            ]
        );
    }

    #[test]
    fn the_owner_is_listed_first_and_marked() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        let popout = model.user(1, 100).unwrap();
        assert!(popout.owner);
        assert_eq!(popout.holders[0].kind, HolderKind::Owner);
        assert!(
            popout.holders[0]
                .permissions
                .iter()
                .all(|(_, v)| *v == Access::Allowed)
        );
        // The chips name roles: the owner's own come from @everyone here.
        assert_eq!(
            named(&popout),
            [(VIEW, Some("@everyone")), (SEND, Some("@everyone"))]
        );
    }

    #[test]
    fn an_unknown_member_is_unknown_not_roleless() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        assert_eq!(model.user(1, 7), None);
        assert_eq!(model.effective(1, 7, None), None);
        assert_eq!(model.user(2, 5), None, "an unknown server");
        feed(
            &chain,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"guild_id":"1","author":{"id":"7"},"member":{"roles":["20"]}}"#,
        );
        assert_eq!(model.user(1, 7).unwrap().holders.len(), 2);
        feed(
            &chain,
            &mut h,
            "GUILD_MEMBER_REMOVE",
            r#"{"guild_id":"1","user":{"id":"7"}}"#,
        );
        assert_eq!(model.user(1, 7), None);
    }

    #[test]
    fn a_role_says_allowed_or_denied_about_every_named_permission() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        let roles = model.roles(1);
        assert_eq!(
            roles.iter().map(|r| r.name.as_deref()).collect::<Vec<_>>(),
            [Some("Mod"), Some("Helper"), Some("@everyone")]
        );
        assert_eq!(roles[0].permissions.len(), known_bits().count());
        assert!(roles[0].permissions.contains(&(KICK, Access::Allowed)));
        assert!(roles[0].permissions.contains(&(VIEW, Access::Denied)));
    }

    #[test]
    fn a_channels_overwrites_are_roles_highest_first_then_members() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        let overwrites = model.channel(50);
        assert_eq!(
            overwrites
                .iter()
                .map(|o| (o.kind, o.id, o.name.as_deref()))
                .collect::<Vec<_>>(),
            [
                (HolderKind::Role, 20, Some("Mod")),
                (HolderKind::Role, 30, Some("Helper")),
                (HolderKind::Role, 1, Some("@everyone")),
                (HolderKind::Member, 6, Some("Bobby")),
            ]
        );
        assert_eq!(overwrites[1].permissions, [(BAN, Access::Denied)]);
        assert_eq!(overwrites[0].permissions, [(SEND, Access::Allowed)]);
        assert!(model.channel(51).is_empty());
    }

    #[test]
    fn effective_permissions_follow_discords_order_of_overwrites() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        let mask = |bits: &[u8]| Some(bits.iter().fold(0u64, |m, b| m | 1 << b));
        assert_eq!(model.effective(1, 5, None), mask(&[KICK, BAN, VIEW, SEND]));
        // @everyone loses send; Helper loses ban and Mod gets send back (roles together).
        assert_eq!(model.effective(1, 5, Some(50)), mask(&[KICK, VIEW, SEND]));
        // 6 has no roles: send is denied for everyone, then allowed for them.
        assert_eq!(model.effective(1, 6, Some(50)), mask(&[VIEW, SEND]));
        // A thread takes its parent's overwrites.
        assert_eq!(model.effective(1, 6, Some(60)), mask(&[VIEW, SEND]));
        assert_eq!(model.effective(1, 6, Some(99)), None);
        // Your own roles came with READY.
        assert_eq!(model.effective(1, 9, None), mask(&[KICK, VIEW, SEND]));
    }

    #[test]
    fn owners_and_administrators_have_everything_and_hidden_channels_nothing() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        let everything = Some(known_bits().fold(0u64, |m, b| m | 1 << b));
        assert_eq!(model.effective(1, 100, Some(50)), everything);
        let deny_view = format!(
            r#"{{"id":"50","guild_id":"1","permission_overwrites":[{{"id":"1","type":0,"allow":"0","deny":"{}"}}]}}"#,
            set(&[VIEW])
        );
        feed(&chain, &mut h, "CHANNEL_UPDATE", &deny_view);
        assert_eq!(model.effective(1, 5, Some(50)), Some(0));
        let admin = format!(
            r#"{{"guild_id":"1","role":{{"id":"20","name":"Mod","position":2,"permissions":"{}"}}}}"#,
            set(&[3])
        );
        feed(&chain, &mut h, "GUILD_ROLE_UPDATE", &admin);
        assert_eq!(model.effective(1, 5, Some(50)), everything);
    }

    #[test]
    fn the_model_follows_roles_and_the_server_leaving() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        feed(
            &chain,
            &mut h,
            "GUILD_ROLE_DELETE",
            r#"{"guild_id":"1","role_id":"20"}"#,
        );
        assert_eq!(model.roles(1).len(), 2);
        feed(
            &chain,
            &mut h,
            "GUILD_UPDATE",
            r#"{"id":"1","owner_id":"5"}"#,
        );
        assert!(model.user(1, 5).unwrap().owner);
        feed(
            &chain,
            &mut h,
            "GUILD_DELETE",
            r#"{"id":"1","unavailable":true}"#,
        );
        assert_eq!(model.roles(1).len(), 2, "an outage is not a leave");
        feed(&chain, &mut h, "GUILD_DELETE", r#"{"id":"1"}"#);
        assert!(model.roles(1).is_empty() && model.channel(50).is_empty());
        assert_eq!(model.user(1, 9), None);
    }

    #[test]
    fn the_profile_answer_gives_the_members_roles_in_the_server_asked_for() {
        let (model, chain, mut h) = setup();
        server(&chain, &mut h);
        h.query = Some("guild_id=1".into());
        let mut body = j(r#"{"user":{"id":"8","username":"eve"},"guild_member":{"roles":["30"]}}"#);
        let out = chain.rest_response(&mut h, "GET", "/users/8/profile", 200, &mut body);
        assert_eq!(out, Outcome::Untouched);
        assert_eq!(model.user(1, 8).unwrap().holders.len(), 2);
    }

    #[test]
    fn every_named_permission_is_listed_once() {
        let mut bits: Vec<u8> = known_bits().collect();
        let n = bits.len();
        bits.dedup();
        assert_eq!(bits.len(), n);
        assert_eq!(permission_id(3), Some("ADMINISTRATOR"));
        assert_eq!(permission_id(63), None);
    }
}
