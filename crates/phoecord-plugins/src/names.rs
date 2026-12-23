//! What a user is called, and how their name is coloured, on each server (task 2.3.13): the
//! model the name plugins fill and the loader's name surfaces read.
//!
//! [`Names`] keeps, from the gateway only, each user's `username` and `global_name`, each
//! member's server nickname and roles, each server's roles (colour and position) and its owner.
//! [`ShowMeYourName`](crate::show_me_your_name) and [`ForceOwnerCrown`](crate::force_owner_crown)
//! both feed [`shared_names`] while either is on, so it is filled once whichever are on. Role
//! colours are kept for RoleColorEverywhere (task 3.2.3, after v1.0). The model only reads; ShowMeYourName rewrites the
//! nicknames the client is sent, after it has read the payload. Each nickname it writes is kept
//! ([`Names::mark_ours`]) and never read back as the user's own, so the model keeps the real one
//! whichever plugin reads the payload after it.
//!
//! Bounded: at most [`USERS`] users and [`MEMBERS`] memberships; the oldest go first. A new
//! session (`READY`) starts over.

use crate::state::{Bounded, Members, dispatch_data, is_one_of};
use phoecord_core::Val;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// The most users kept.
pub const USERS: usize = 20_000;
/// The most (server, user) memberships kept.
pub const MEMBERS: usize = 40_000;

/// The most message authors kept.
pub const AUTHORS: usize = 5_000;

/// The dispatches [`Names::observe`] reads.
pub const EVENTS: &[&str] = &[
    "READY",
    "READY_SUPPLEMENTAL",
    "GUILD_CREATE",
    "GUILD_UPDATE",
    "GUILD_DELETE",
    "GUILD_ROLE_CREATE",
    "GUILD_ROLE_UPDATE",
    "GUILD_ROLE_DELETE",
    "GUILD_MEMBER_ADD",
    "GUILD_MEMBER_UPDATE",
    "GUILD_MEMBER_REMOVE",
    "GUILD_MEMBERS_CHUNK",
    "GUILD_MEMBER_LIST_UPDATE",
    "CHANNEL_CREATE",
    "CHANNEL_UPDATE",
    "CHANNEL_DELETE",
    "THREAD_CREATE",
    "THREAD_UPDATE",
    "THREAD_DELETE",
    "MESSAGE_CREATE",
    "MESSAGE_UPDATE",
    "TYPING_START",
    "VOICE_STATE_UPDATE",
    "PRESENCE_UPDATE",
    "RELATIONSHIP_ADD",
];

/// Where a name is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// A message's author, above the message.
    Chat,
    /// A row of a server's member list.
    MemberList,
    /// An `@mention` inside a message.
    Mention,
    /// The header of a direct message.
    DmHeader,
}

/// A user's own names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct User {
    pub username: String,
    /// The display name set on the account; `None` when there is none.
    pub global_name: Option<String>,
}

/// What a user is called in one place: their own names and, on a server, their nickname there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Who {
    pub user: User,
    pub nick: Option<String>,
}

impl Who {
    /// The name Discord shows: the nickname, else the display name, else the username.
    pub fn shown(&self) -> &str {
        self.nick
            .as_deref()
            .or(self.user.global_name.as_deref())
            .unwrap_or(&self.user.username)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Role {
    /// `0xRRGGBB`; `0` is no colour of its own.
    color: u32,
    position: i64,
    /// The hash of the role's own picture.
    icon: Option<String>,
    /// Whether it lets its members manage roles.
    manages: bool,
}

/// The permissions that let a member manage roles: Administrator and Manage Roles.
const MANAGE_ROLES: u64 = 1 << 3 | 1 << 28;

/// What a role's menu says of it ([`Names::role`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleFacts {
    pub guild: u64,
    /// `0xRRGGBB`; `0` is no colour of its own.
    pub color: u32,
    /// The hash of its own picture.
    pub icon: Option<String>,
    /// Whether the signed-in user may manage the server's roles.
    pub can_edit: bool,
    /// The signed-in user.
    pub me: Option<u64>,
}

#[derive(Debug, Default)]
struct Server {
    owner: Option<u64>,
    roles: HashMap<u64, Role>,
}

#[derive(Clone, Debug, Default)]
struct Member {
    nick: Option<String>,
    /// `None` until a member object with `roles` was seen.
    roles: Option<Vec<u64>>,
}

/// One thing a model knows, as the proxy tells it to a loader whose observer went in after the
/// `READY`s ([`Names::facts`], [`Names::learn`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fact {
    /// A signed-in account and the servers its newest `READY` named; `me`: the newest login.
    Account {
        id: u64,
        servers: Vec<u64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        me: bool,
    },
    Server {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<u64>,
        /// Id, colour and position of each role.
        roles: Vec<(u64, u32, i64)>,
        /// The picture's hash of each role that has one.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        icons: Vec<(u64, String)>,
        /// The roles that let their members manage roles.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        managers: Vec<u64>,
    },
    Member {
        server: u64,
        user: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nick: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        roles: Option<Vec<u64>>,
    },
    User {
        id: u64,
        username: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        global_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avatar: Option<String>,
    },
}

struct State {
    users: Bounded<u64, User>,
    /// Each user's avatar hash, for the typing line's avatars (TypingTweaks, 2.3.15).
    avatars: Bounded<u64, String>,
    members: Bounded<(u64, u64), Member>,
    /// Who wrote each message seen (id to server and author), for the message colouring
    /// (RoleColorEverywhere, P.57).
    authors: Bounded<u64, (Option<u64>, u64)>,
    servers: HashMap<u64, Server>,
    /// The servers each account's newest `READY` named (the account switcher connects several).
    accounts: HashMap<u64, HashSet<u64>>,
    /// The server of each channel seen in a server's object or a channel dispatch, to place the
    /// messages of a REST history (P.57).
    channels: HashMap<u64, u64>,
    /// The signed-in user (`READY`'s `user`): a server the REST list calls `owner: true` is theirs.
    me: Option<u64>,
    /// The nicknames ShowMeYourName wrote into the traffic, by [`ours`]: not the users' own.
    ours: Bounded<u64, ()>,
    /// The server of the voice channel each user is in (`VOICE_STATE_UPDATE`, a server's
    /// `voice_states`), for the channel list's voice users (RoleColorEverywhere's `voiceUsers`,
    /// P.97).
    voice: Bounded<u64, u64>,
}

impl Default for State {
    fn default() -> Self {
        State {
            users: Bounded::new(USERS),
            avatars: Bounded::new(USERS),
            members: Bounded::new(MEMBERS),
            authors: Bounded::new(AUTHORS),
            servers: HashMap::new(),
            accounts: HashMap::new(),
            channels: HashMap::new(),
            me: None,
            ours: Bounded::new(USERS),
            voice: Bounded::new(USERS),
        }
    }
}

impl State {
    fn user(&mut self, u: &Val) {
        let Some(id) = u.id_at(&["id"]) else { return };
        let Some(username) = u.str_at(&["username"]).filter(|s| !s.is_empty()) else {
            return;
        };
        let global_name = u
            .str_at(&["global_name"])
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        match u.str_at(&["avatar"]).filter(|h| plausible_hash(h)) {
            Some(hash) => self.avatars.insert(id, hash.to_string()),
            // `null`: the default avatar. A user object without the field says nothing.
            None if u.get("avatar").is_some() => {
                self.avatars.remove(&id);
            }
            None => {}
        }
        self.users.insert(
            id,
            User {
                username: username.to_string(),
                global_name,
            },
        );
    }

    fn member(&mut self, guild: u64, user: u64, m: &Val) {
        if let Some(u) = m.get("user") {
            self.user(u);
        }
        let entry = self.members.or_default((guild, user));
        if let Some(nick) = m.get("nick") {
            let nick = nick.as_str().filter(|s| !s.is_empty());
            // A nickname ShowMeYourName wrote says nothing new: keep the real one.
            if nick.is_none_or(|n| self.ours.get(&ours(n)).is_none()) {
                entry.nick = nick.map(str::to_string);
            }
        }
        if let Some(roles) = m.get("roles") {
            entry.roles = Some(roles.as_list().iter().filter_map(Val::snowflake).collect());
        }
    }

    fn role(&mut self, guild: u64, r: &Val) {
        let Some(id) = r.id_at(&["id"]) else { return };
        let color = r
            .at(&["colors", "primary_color"])
            .or_else(|| r.get("color"))
            .and_then(Val::as_i64)
            .and_then(|c| u32::try_from(c).ok())
            .unwrap_or(0);
        let position = r.get("position").and_then(Val::as_i64).unwrap_or(0);
        let icon = r
            .str_at(&["icon"])
            .filter(|h| plausible_hash(h))
            .map(str::to_string);
        // A string, as every permission mask Discord sends.
        let manages = r
            .str_at(&["permissions"])
            .and_then(|mask| mask.parse::<u64>().ok())
            .is_some_and(|mask| mask & MANAGE_ROLES != 0);
        self.servers.entry(guild).or_default().roles.insert(
            id,
            Role {
                color,
                position,
                icon,
                manages,
            },
        );
    }

    /// A server from `READY`, `GUILD_CREATE`, `GUILD_UPDATE` or a REST answer. The owner is
    /// `properties.owner_id` (the new object shape), `owner_id` (the old one and REST's), a
    /// `guild` wrapper around either, or, in `GET /users/@me/guilds`, `owner: true` (the signed-in
    /// user).
    fn server(&mut self, g: &Val) {
        if let Some(inner) = g.get("guild").filter(|inner| inner.get("id").is_some()) {
            return self.server(inner);
        }
        let Some(id) = g.id_at(&["id"]) else { return };
        let owner = g
            .id_at(&["properties", "owner_id"])
            .or_else(|| g.id_at(&["owner_id"]))
            .or_else(|| {
                (g.get("owner").and_then(Val::as_bool) == Some(true))
                    .then_some(self.me)
                    .flatten()
            });
        // First: `READY_SUPPLEMENTAL`'s servers have these, but neither an owner nor roles.
        for v in g.get("voice_states").map(Val::as_list).unwrap_or(&[]) {
            self.voice_state(Some(id), v);
        }
        // An unavailable server says nothing about itself.
        if owner.is_none() && g.get("roles").is_none() {
            return;
        }
        for key in ["channels", "threads"] {
            for c in g.get(key).map(Val::as_list).unwrap_or(&[]) {
                if let Some(channel) = c.id_at(&["id"]) {
                    self.channels.insert(channel, id);
                }
            }
        }
        let server = self.servers.entry(id).or_default();
        server.owner = owner.or(server.owner);
        if let Some(roles) = g.get("roles") {
            server.roles.clear();
            for r in roles.as_list() {
                self.role(id, r);
            }
        }
    }

    /// Learns the owner of `id` from a REST answer, creating the server's entry.
    fn owner_only(&mut self, id: u64, owner: u64) {
        self.servers.entry(id).or_default().owner = Some(owner);
    }

    fn forget_server(&mut self, id: u64) {
        self.servers.remove(&id);
        // A voice entry of this server stays: it finds no roles and colours nothing.
        self.members.retain(|&(guild, _)| guild != id);
        self.channels.retain(|_, guild| *guild != id);
    }

    /// A new `READY` of `account`: what was known of it goes. With no other account seen that is
    /// everything; else its own servers only, but for those another account has too.
    fn restart(&mut self, account: Option<u64>) {
        let several = account.filter(|a| self.accounts.keys().any(|k| k != a));
        let Some(account) = several else {
            *self = State::default();
            return;
        };
        let mut gone = self.accounts.remove(&account).unwrap_or_default();
        gone.retain(|id| !self.accounts.values().any(|held| held.contains(id)));
        for id in gone {
            self.forget_server(id);
        }
    }

    fn learn(&mut self, fact: &Fact) {
        match fact {
            Fact::Account { id, servers, me } => {
                self.accounts
                    .entry(*id)
                    .or_insert_with(|| servers.iter().copied().collect());
                if *me {
                    self.me.get_or_insert(*id);
                }
            }
            Fact::Server {
                id,
                owner,
                roles,
                icons,
                managers,
            } => {
                let server = self.servers.entry(*id).or_default();
                server.owner = server.owner.or(*owner);
                let icons: HashMap<_, _> = icons.iter().map(|(role, hash)| (*role, hash)).collect();
                for &(role, color, position) in roles {
                    server.roles.entry(role).or_insert_with(|| Role {
                        color,
                        position,
                        icon: icons
                            .get(&role)
                            .filter(|h| plausible_hash(h))
                            .map(|h| (*h).clone()),
                        manages: managers.contains(&role),
                    });
                }
            }
            Fact::Member {
                server,
                user,
                nick,
                roles,
            } => {
                let key = (*server, *user);
                // What the dispatches told is never pushed out by what is told here.
                if self.members.get(&key).is_none() && self.members.is_full() {
                    return;
                }
                let member = self.members.or_default(key);
                // With its roles known the member was read whole, its nickname too.
                if member.roles.is_none() {
                    member.roles.clone_from(roles);
                    if member.nick.is_none() {
                        member.nick.clone_from(nick);
                    }
                }
            }
            Fact::User {
                id,
                username,
                global_name,
                avatar,
            } => {
                if self.users.get(id).is_some() || self.users.is_full() {
                    return;
                }
                self.users.insert(
                    *id,
                    User {
                        username: username.clone(),
                        global_name: global_name.clone(),
                    },
                );
                if let Some(hash) = avatar.as_ref().filter(|h| plausible_hash(h)) {
                    self.avatars.insert(*id, hash.clone());
                }
            }
        }
    }

    /// One voice state: `user_id` is in a channel of `guild` (the state's own `guild_id` first),
    /// or left voice there when its `channel_id` is null: a server they joined since stays. A
    /// state of a call (no server) says nothing about servers.
    fn voice_state(&mut self, guild: Option<u64>, v: &Val) {
        let Some(user) = v.id_at(&["user_id"]) else {
            return;
        };
        let Some(guild) = v.id_at(&["guild_id"]).or(guild) else {
            return;
        };
        if v.id_at(&["channel_id"]).is_some() {
            self.voice.insert(user, guild);
        } else if self.voice.get(&user) == Some(&guild) {
            self.voice.remove(&user);
        }
    }

    fn observe(&mut self, name: &str, d: &Val) {
        if name == "READY" {
            let account = d.id_at(&["user", "id"]);
            self.restart(account);
            if let Some(account) = account {
                let guilds = d.get("guilds").map(Val::as_list).unwrap_or(&[]);
                let ids = guilds.iter().filter_map(|g| g.id_at(&["id"])).collect();
                self.accounts.insert(account, ids);
            }
            if let Some(u) = d.get("user") {
                self.user(u);
                self.me = u.id_at(&["id"]);
            }
            for u in d.get("users").map(Val::as_list).unwrap_or(&[]) {
                self.user(u);
            }
            for r in d.get("relationships").map(Val::as_list).unwrap_or(&[]) {
                if let Some(u) = r.get("user") {
                    self.user(u);
                }
            }
        }
        match name {
            "READY" | "READY_SUPPLEMENTAL" => {
                for g in d.get("guilds").map(Val::as_list).unwrap_or(&[]) {
                    self.server(g);
                }
            }
            "GUILD_CREATE" | "GUILD_UPDATE" => self.server(d),
            "GUILD_DELETE" => {
                // `unavailable` is an outage, not a leave: keep what is known.
                if d.get("unavailable").and_then(Val::as_bool) != Some(true)
                    && let Some(id) = d.id_at(&["id"])
                    // Where two accounts have it, one of them left: the other's stays.
                    && self.accounts.values().filter(|held| held.contains(&id)).count() < 2
                {
                    self.forget_server(id);
                }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_CREATE" | "THREAD_UPDATE" => {
                if let (Some(channel), Some(guild)) = (d.id_at(&["id"]), d.id_at(&["guild_id"])) {
                    self.channels.insert(channel, guild);
                }
            }
            "CHANNEL_DELETE" | "THREAD_DELETE" => {
                if let Some(channel) = d.id_at(&["id"]) {
                    self.channels.remove(&channel);
                }
            }
            "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" => {
                if let (Some(guild), Some(role)) = (d.id_at(&["guild_id"]), d.get("role")) {
                    self.role(guild, role);
                }
            }
            "GUILD_ROLE_DELETE" => {
                if let (Some(guild), Some(role)) = (d.id_at(&["guild_id"]), d.id_at(&["role_id"]))
                    && let Some(server) = self.servers.get_mut(&guild)
                {
                    server.roles.remove(&role);
                }
            }
            "GUILD_MEMBER_REMOVE" => {
                if let (Some(guild), Some(user)) =
                    (d.id_at(&["guild_id"]), d.id_at(&["user", "id"]))
                {
                    self.members.remove(&(guild, user));
                }
            }
            "MESSAGE_CREATE" | "MESSAGE_UPDATE" => {
                if let Some(u) = d.get("author") {
                    self.user(u);
                    if let (Some(message), Some(author)) = (d.id_at(&["id"]), u.id_at(&["id"])) {
                        self.authors
                            .insert(message, (d.id_at(&["guild_id"]), author));
                    }
                }
                // A mention in a server carries the member too.
                let guild = d.id_at(&["guild_id"]);
                for m in d.get("mentions").map(Val::as_list).unwrap_or(&[]) {
                    self.user(m);
                    if let (Some(guild), Some(user), Some(member)) =
                        (guild, m.id_at(&["id"]), m.get("member"))
                    {
                        self.member(guild, user, member);
                    }
                }
            }
            "VOICE_STATE_UPDATE" => self.voice_state(None, d),
            "PRESENCE_UPDATE" | "RELATIONSHIP_ADD" => {
                // A presence's user is often only an id; `user` learns nothing then.
                if let Some(u) = d.get("user") {
                    self.user(u);
                }
            }
            _ => {}
        }
        Members::each(name, d, |guild, user, m| self.member(guild, user, m));
    }
}

/// The settings of the name plugins, as each last read its own; `None` before it ran.
#[derive(Clone, Copy, Debug, Default)]
struct Options {
    show_me_your_name: Option<crate::show_me_your_name::Options>,
}

/// The names, nicknames, role colours and owners the gateway told, and the name plugins'
/// settings.
#[derive(Default)]
pub struct Names {
    state: Mutex<State>,
    options: Mutex<Options>,
}

impl Names {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn options(&self) -> MutexGuard<'_, Options> {
        self.options.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// ShowMeYourName's settings, as it last read them; `None` before it ran.
    pub fn show_me_your_name(&self) -> Option<crate::show_me_your_name::Options> {
        self.options().show_me_your_name
    }

    pub(crate) fn set_show_me_your_name(&self, options: crate::show_me_your_name::Options) {
        self.options().show_me_your_name = Some(options);
    }

    /// Reads one dispatch (`payload` as the gateway sent it, or its `d`).
    pub fn observe(&self, name: &str, payload: &Val) {
        if is_one_of(name, EVENTS) {
            self.lock().observe(name, dispatch_data(payload));
        }
    }

    /// Everything known of accounts, servers, members and users, for another process's model
    /// ([`Names::learn`]): the accounts first, so that a `READY` coming in between clears only its
    /// own account's servers there. Nicknames are the users' own, not ShowMeYourName's.
    pub fn facts(&self) -> Vec<Fact> {
        let state = self.lock();
        let accounts = state.accounts.iter().map(|(&id, servers)| Fact::Account {
            id,
            servers: servers.iter().copied().collect(),
            me: state.me == Some(id),
        });
        let servers = state.servers.iter().map(|(&id, server)| Fact::Server {
            id,
            owner: server.owner,
            roles: server
                .roles
                .iter()
                .map(|(&role, r)| (role, r.color, r.position))
                .collect(),
            icons: server
                .roles
                .iter()
                .filter_map(|(&role, r)| Some((role, r.icon.clone()?)))
                .collect(),
            managers: server
                .roles
                .iter()
                .filter(|(_, r)| r.manages)
                .map(|(&role, _)| role)
                .collect(),
        });
        let members = state
            .members
            .oldest_first()
            .map(|(&(server, user), m)| Fact::Member {
                server,
                user,
                nick: m.nick.clone(),
                roles: m.roles.clone(),
            });
        let users = state.users.oldest_first().map(|(&id, u)| Fact::User {
            id,
            username: u.username.clone(),
            global_name: u.global_name.clone(),
            avatar: state.avatars.get(&id).cloned(),
        });
        accounts
            .chain(servers)
            .chain(members)
            .chain(users)
            .collect()
    }

    /// Takes [`Names::facts`] of another process's model. It only fills gaps: what the dispatches
    /// told here stays.
    pub fn learn(&self, facts: &[Fact]) {
        let mut state = self.lock();
        for fact in facts {
            state.learn(fact);
        }
    }

    /// What `user` is called, on server `guild` (its nickname there) or anywhere (`None`).
    /// `None` when the user was never seen.
    pub fn who(&self, guild: Option<u64>, user: u64) -> Option<Who> {
        let state = self.lock();
        let own = state.users.get(&user)?.clone();
        let nick = guild
            .and_then(|g| state.members.get(&(g, user)))
            .and_then(|m| m.nick.clone());
        Some(Who { user: own, nick })
    }

    /// `user`'s avatar hash (`a_` first when animated); `None` for the default avatar or a user
    /// never seen.
    pub fn avatar(&self, user: u64) -> Option<String> {
        self.lock().avatars.get(&user).cloned()
    }

    /// Whether `user` has any of `roles` on `guild`; `false` while their roles are not known.
    pub fn has_any_role(&self, guild: u64, user: u64, roles: &[u64]) -> bool {
        let state = self.lock();
        let own = state.members.get(&(guild, user));
        own.and_then(|m| m.roles.as_ref())
            .is_some_and(|own| own.iter().any(|role| roles.contains(role)))
    }

    /// The colour of `user`'s highest role on `guild` that has one, as `0xRRGGBB`; `None` when
    /// none of their roles has a colour, or their roles are not known.
    pub fn role_color(&self, guild: u64, user: u64) -> Option<u32> {
        let state = self.lock();
        let roles = state.members.get(&(guild, user))?.roles.as_ref()?;
        let server = state.servers.get(&guild)?;
        roles
            .iter()
            .filter_map(|id| server.roles.get(id).map(|r| (r.position, *id, r.color)))
            .filter(|&(_, _, color)| color != 0)
            // Highest position first; equal positions: the lower id is higher, as Discord sorts.
            .max_by_key(|&(position, id, _)| (position, std::cmp::Reverse(id)))
            .map(|(_, _, color)| color)
    }

    /// The server of the voice channel `user` is in; `None` when they are in none, in a call, or
    /// were never seen in voice (P.97).
    pub fn voice_guild(&self, user: u64) -> Option<u64> {
        self.lock().voice.get(&user).copied()
    }

    /// The colour of role `role` on server `guild`, as `0xRRGGBB`; `None` for a role with no
    /// colour of its own or one never seen (P.57: the member list's role headers).
    pub fn role_color_of(&self, guild: u64, role: u64) -> Option<u32> {
        let state = self.lock();
        let color = state.servers.get(&guild)?.roles.get(&role)?.color;
        (color != 0).then_some(color)
    }

    /// The colour of role `role`, whichever server it belongs to, as `0xRRGGBB`; `None` for a role
    /// with no colour or one never seen. Role ids are snowflakes, unique across Discord, so no
    /// server is needed (P.57: the member list's headers carry a role's id, not its server).
    pub fn role_color_anywhere(&self, role: u64) -> Option<u32> {
        let state = self.lock();
        state
            .servers
            .values()
            .find_map(|server| server.roles.get(&role))
            .map(|r| r.color)
            .filter(|&color| color != 0)
    }

    /// What a menu on role `role` needs to know, whichever server it belongs to; `None` for a role
    /// never seen (BetterRoleContext). `shown` picks the accounts on screen from the signed-in
    /// ones; it is asked only with several, and an empty answer is the newest login's.
    pub fn role(
        &self,
        role: u64,
        shown: impl FnOnce(&BTreeSet<u64>) -> Vec<u64>,
    ) -> Option<RoleFacts> {
        let known: BTreeSet<u64> = self.lock().accounts.keys().copied().collect();
        let on_screen = (known.len() > 1)
            .then(|| shown(&known))
            .and_then(|accounts| accounts.first().copied());
        let state = self.lock();
        let me = on_screen.or(state.me);
        let (&guild, server) = state
            .servers
            .iter()
            .find(|(_, server)| server.roles.contains_key(&role))?;
        let own = &server.roles[&role];
        let can_edit = me.is_some_and(|me| {
            let manages = |id: &u64| server.roles.get(id).is_some_and(|r| r.manages);
            // The server's id is its `@everyone` role.
            server.owner == Some(me)
                || manages(&guild)
                || state
                    .members
                    .get(&(guild, me))
                    .and_then(|m| m.roles.as_ref())
                    .is_some_and(|roles| roles.iter().any(manages))
        });
        Some(RoleFacts {
            guild,
            color: own.color,
            icon: own.icon.clone(),
            can_edit,
            me,
        })
    }

    /// What the model knows of role `role`, for a log line: `"colour"`, `"known, no colour"`, or
    /// `"unknown (N servers, M roles)"` when no server has it (P.57 diagnosis).
    pub fn role_state(&self, role: u64) -> String {
        let state = self.lock();
        match state.servers.values().find_map(|s| s.roles.get(&role)) {
            Some(r) if r.color != 0 => "colour".to_string(),
            Some(_) => "known, no colour".to_string(),
            None => format!(
                "unknown ({} servers, {} roles)",
                state.servers.len(),
                state.servers.values().map(|s| s.roles.len()).sum::<usize>()
            ),
        }
    }

    /// The server and author of message `message`, as `MESSAGE_CREATE` or `MESSAGE_UPDATE` said
    /// (the server is `None` in a DM); `None` for a message never seen.
    pub fn author_of(&self, message: u64) -> Option<(Option<u64>, u64)> {
        self.lock().authors.get(&message).copied()
    }

    /// The colours of all of `user`'s roles on `guild` that have one, as `(role id, 0xRRGGBB)`,
    /// highest role first (BetterRoleDot, P.58); empty when none has a colour or their roles are
    /// not known.
    pub fn role_colors(&self, guild: u64, user: u64) -> Vec<(u64, u32)> {
        let state = self.lock();
        let (Some(roles), Some(server)) = (
            state
                .members
                .get(&(guild, user))
                .and_then(|m| m.roles.as_ref()),
            state.servers.get(&guild),
        ) else {
            return Vec::new();
        };
        let mut found: Vec<(i64, u64, u32)> = roles
            .iter()
            .filter_map(|id| server.roles.get(id).map(|r| (r.position, *id, r.color)))
            .filter(|&(_, _, color)| color != 0)
            .collect();
        // Highest position first; equal positions: the lower id is higher, as Discord sorts.
        found.sort_by_key(|&(position, id, _)| (std::cmp::Reverse(position), id));
        found
            .into_iter()
            .map(|(_, id, color)| (id, color))
            .collect()
    }

    /// Keeps `nick` as one ShowMeYourName wrote into the traffic, so it is never read back as a
    /// user's own nickname.
    pub(crate) fn mark_ours(&self, nick: &str) {
        self.lock().ours.insert(ours(nick), ());
    }

    /// `user`'s own nickname on `guild` (`Some(None)`: none); `None` when that membership is not
    /// known.
    pub(crate) fn real_nick(&self, guild: u64, user: u64) -> Option<Option<String>> {
        self.lock()
            .members
            .get(&(guild, user))
            .map(|m| m.nick.clone())
    }

    /// Whether `nick` is one ShowMeYourName wrote.
    pub(crate) fn is_ours(&self, nick: &str) -> bool {
        self.lock().ours.get(&ours(nick)).is_some()
    }

    /// Records `owner` as the owner of `guild`, as told by something other than a gateway event
    /// the model reads (the proxy's answer to the loader, which cannot read REST answers).
    pub fn set_owner(&self, guild: u64, owner: u64) {
        self.lock().owner_only(guild, owner);
    }

    /// Whether `user` owns server `guild`; `false` when the owner is not known.
    pub fn is_owner(&self, guild: u64, user: u64) -> bool {
        self.owner(guild) == Some(user)
    }

    /// Who owns server `guild`, when the gateway (or a REST answer) has said so.
    pub fn owner(&self, guild: u64) -> Option<u64> {
        self.lock().servers.get(&guild).and_then(|s| s.owner)
    }

    /// Why [`Names::owner`] is `None` for `guild`, for `loader.log`: whether the server was seen
    /// at all.
    pub fn owner_missing(&self, guild: u64) -> &'static str {
        match self.lock().servers.get(&guild) {
            None => "the server was never in READY or a GUILD_CREATE the model read",
            Some(_) => "the server was seen, but its object has no owner_id",
        }
    }

    /// Whether [`Names::observe_rest`] reads this REST answer: a server (`GET /guilds/{id}`), the
    /// signed-in user's servers (`GET /users/@me/guilds`) or a channel's message history
    /// (`GET /channels/{id}/messages`, for the authors).
    pub fn reads_rest(method: &str, route: &str) -> bool {
        method == "GET"
            && (guild_route(route).is_some()
                || is_my_guilds(route)
                || history_channel(route).is_some())
    }

    /// Reads a REST answer for [`Names::reads_rest`]: the last resort for a server whose owner the
    /// gateway never told.
    pub fn observe_rest(&self, method: &str, route: &str, body: &Val) {
        if method != "GET" {
            return;
        }
        let mut state = self.lock();
        if let Some(id) = guild_route(route) {
            if let Some(owner) = body.id_at(&["owner_id"]) {
                state.owner_only(id, owner);
            }
        } else if let Some(channel) = history_channel(route) {
            let guild = state.channels.get(&channel).copied();
            for m in body.as_list() {
                if let (Some(id), Some(author)) = (m.id_at(&["id"]), m.id_at(&["author", "id"])) {
                    state.authors.insert(id, (guild, author));
                }
            }
        } else if is_my_guilds(route) {
            for g in body.as_list() {
                let (Some(id), Some(me)) = (g.id_at(&["id"]), state.me) else {
                    continue;
                };
                if let Some(owner) = g.id_at(&["owner_id"]) {
                    state.owner_only(id, owner);
                } else if g.get("owner").and_then(Val::as_bool) == Some(true) {
                    state.owner_only(id, me);
                }
            }
        }
    }
}

/// `/guilds/{id}` (a query is already cut off): the server's id.
fn guild_route(route: &str) -> Option<u64> {
    route
        .split('?')
        .next()?
        .trim_end_matches('/')
        .strip_prefix("/guilds/")?
        .parse()
        .ok()
}

/// `/channels/{id}/messages` (a query is already cut off): the channel's id.
fn history_channel(route: &str) -> Option<u64> {
    let path = route.split('?').next()?.trim_matches('/');
    let mut parts = path.split('/');
    if parts.next()? != "channels" {
        return None;
    }
    let id = parts.next()?.parse().ok()?;
    (parts.next()? == "messages" && parts.next().is_none()).then_some(id)
}

fn is_my_guilds(route: &str) -> bool {
    route
        .split('?')
        .next()
        .is_some_and(|r| r.trim_end_matches('/') == "/users/@me/guilds")
}

/// The key a nickname ShowMeYourName wrote is kept by.
fn ours(nick: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    nick.hash(&mut h);
    h.finish()
}

/// An avatar hash as Discord writes one: 32 hex digits, `a_` first when animated. Anything else
/// is never put into a CDN address.
pub(crate) fn plausible_hash(hash: &str) -> bool {
    let hex = hash.strip_prefix("a_").unwrap_or(hash);
    hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The model the built-in name plugins fill, which the loader's name surfaces read.
pub fn shared_names() -> Arc<Names> {
    static SHARED: OnceLock<Arc<Names>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::j;

    #[test]
    fn a_roles_facts_are_its_colour_its_picture_and_whether_you_may_edit_it() {
        const HASH: &str = "0123456789abcdef0123456789abcdef";
        let ready = |mine: &str, owner: &str| {
            j(&format!(
                r#"{{"user":{{"id":"7","username":"me"}},"guilds":[{{"id":"10","owner_id":"{owner}",
                   "roles":[{{"id":"10","color":0,"permissions":"1024"}},
                            {{"id":"1","color":255,"icon":"{HASH}","permissions":"0"}},
                            {{"id":"2","color":0,"icon":"../x","permissions":"268435456"}}],
                   "members":[{{"user":{{"id":"7","username":"me"}},"roles":[{mine}]}}]}}]}}"#
            ))
        };
        let names = Names::default();
        names.observe("READY", &ready("\"1\"", "8"));
        let facts = names.role(1, |_| Vec::new()).unwrap();
        assert_eq!((facts.guild, facts.color), (10, 255));
        assert_eq!(facts.icon.as_deref(), Some(HASH));
        assert!(!facts.can_edit);
        assert_eq!(
            names.role(2, |_| Vec::new()).unwrap().icon,
            None,
            "not a hash"
        );
        assert_eq!(names.role(3, |_| Vec::new()), None);
        // A role with Manage Roles, or the server's owner.
        names.observe("READY", &ready("\"1\",\"2\"", "8"));
        assert!(names.role(1, |_| Vec::new()).unwrap().can_edit);
        names.observe("READY", &ready("", "7"));
        assert!(names.role(1, |_| Vec::new()).unwrap().can_edit);
        // Another process's model is told the same.
        names.observe("READY", &ready("\"2\"", "8"));
        let late = Names::default();
        let told = serde_json::to_string(&names.facts()).unwrap();
        late.learn(&serde_json::from_str::<Vec<Fact>>(&told).unwrap());
        assert_eq!(late.role(1, |_| Vec::new()), names.role(1, |_| Vec::new()));
        assert!(late.role(1, |_| Vec::new()).unwrap().can_edit);
    }

    #[test]
    fn with_several_accounts_the_one_on_screen_may_edit_a_role_or_not() {
        let names = Names::default();
        let ready = |me: u64, guilds: &str| {
            j(&format!(
                r#"{{"user":{{"id":"{me}"}},"guilds":[{guilds}]}}"#
            ))
        };
        let server = r#"{"id":"10","owner_id":"7","roles":[{"id":"1","permissions":"0"}]}"#;
        names.observe("READY", &ready(7, server));
        names.observe("READY", &ready(8, server));
        let of = |shown: Vec<u64>| {
            let facts = names.role(1, |known| {
                assert_eq!(known.iter().copied().collect::<Vec<_>>(), [7, 8]);
                shown
            });
            facts.map(|f| (f.me, f.can_edit)).unwrap()
        };
        assert_eq!(
            of(vec![7]),
            (Some(7), true),
            "the owner, not the last to log in"
        );
        assert_eq!(of(vec![8]), (Some(8), false));
        assert_eq!(
            of(vec![]),
            (Some(8), false),
            "nobody knows: the newest login"
        );
    }

    const G: u64 = 100_000_000_000_000_001;
    const ALICE: u64 = 200_000_000_000_000_001;
    const BOB: u64 = 200_000_000_000_000_002;

    fn ready() -> Val {
        j(&format!(
            r#"{{"user":{{"id":"{ALICE}","username":"alice","global_name":"Alice"}},
               "guilds":[{{"id":"{G}","properties":{{"owner_id":"{BOB}"}},
                 "roles":[{{"id":"{G}","color":0,"position":0}},
                          {{"id":"301","color":16711680,"position":2}},
                          {{"id":"302","colors":{{"primary_color":255}},"position":5}},
                          {{"id":"303","color":0,"position":9}}],
                 "members":[{{"user":{{"id":"{BOB}","username":"bob","global_name":null}},
                              "nick":"Bobby","roles":["301","302","303"]}}]}}]}}"#
        ))
    }

    /// A `READY` of `user`, with each server's id, owned by that user, one coloured role with the
    /// server's id plus one and `user` holding it.
    fn ready_of(user: u64, servers: &[u64]) -> Val {
        let servers: Vec<String> = servers
            .iter()
            .map(|g| {
                format!(
                    r#"{{"id":"{g}","owner_id":"{user}","channels":[{{"id":"{channel}"}}],
                    "roles":[{{"id":"{role}","color":255,"position":1}}],
                    "members":[{{"user":{{"id":"{user}","username":"u"}},"roles":["{role}"]}}]}}"#,
                    role = g + 1,
                    channel = g + 2,
                )
            })
            .collect();
        j(&format!(
            r#"{{"user":{{"id":"{user}","username":"u"}},"guilds":[{}]}}"#,
            servers.join(",")
        ))
    }

    #[test]
    fn channels_that_are_gone_are_forgotten() {
        let names = Names::default();
        names.observe("READY", &ready());
        let known = || names.lock().channels.len();
        let before = known();
        for id in 1000..1100 {
            let d = j(&format!(r#"{{"id":"{id}","guild_id":"{G}","type":11}}"#));
            names.observe("THREAD_CREATE", &d);
            assert_eq!(known(), before + 1);
            names.observe("THREAD_DELETE", &d);
        }
        for id in 2000..2100 {
            names.observe(
                "GUILD_CREATE",
                &j(&format!(
                    r#"{{"id":"{id}","owner_id":"1","roles":[],"channels":[{{"id":"1{id}"}}]}}"#
                )),
            );
            names.observe("GUILD_DELETE", &j(&format!(r#"{{"id":"{id}"}}"#)));
        }
        assert_eq!(known(), before);
    }

    #[test]
    fn a_second_accounts_ready_keeps_the_first_accounts_servers() {
        let names = Names::default();
        names.observe("READY", &ready_of(ALICE, &[10, 20]));
        names.observe("READY", &ready_of(BOB, &[30]));
        assert_eq!(names.role_color_anywhere(11), Some(255));
        assert_eq!(names.role_color_anywhere(31), Some(255));
        assert_eq!(names.role_color(10, ALICE), Some(255));
        assert_eq!(names.owner(10), Some(ALICE));
        assert_eq!(names.owner(30), Some(BOB));
    }

    #[test]
    fn a_model_that_missed_both_readys_learns_both_accounts_from_another() {
        let told = Names::default();
        told.observe("READY", &ready());
        told.observe("READY", &ready_of(BOB, &[30]));
        let late = Names::default();
        late.learn(&told.facts());
        assert_eq!(late.who(Some(G), BOB).unwrap().shown(), "Bobby");
        assert_eq!(late.role_color(G, BOB), Some(0x0000ff));
        assert_eq!(late.owner(G), Some(BOB));
        assert_eq!(late.role_color_anywhere(31), Some(255));
        assert_eq!(late.owner(30), Some(BOB));
        assert_eq!(late.who(None, ALICE).unwrap().shown(), "Alice");
        // The accounts came too: one's new login leaves the other's servers.
        late.observe("READY", &ready_of(BOB, &[40]));
        assert_eq!(late.role_color(G, BOB), Some(0x0000ff));
        assert_eq!(late.owner(30), None);
        assert_eq!(late.owner(40), Some(BOB));
    }

    #[test]
    fn learning_fills_gaps_only() {
        let told = Names::default();
        told.observe("READY", &ready());
        let names = Names::default();
        names.observe(
            "GUILD_MEMBER_UPDATE",
            &j(&format!(
                r#"{{"guild_id":"{G}","user":{{"id":"{BOB}","username":"new"}},"nick":null,"roles":["301"]}}"#
            )),
        );
        names.observe(
            "GUILD_ROLE_UPDATE",
            &j(&format!(
                r#"{{"guild_id":"{G}","role":{{"id":"301","color":65280,"position":2}}}}"#
            )),
        );
        names.learn(&told.facts());
        assert_eq!(names.who(Some(G), BOB).unwrap().shown(), "new");
        assert_eq!(names.role_color(G, BOB), Some(0x00ff00));
        // The rest of the server came from the other model.
        assert_eq!(names.role_color_of(G, 302), Some(0x0000ff));
        assert_eq!(names.owner(G), Some(BOB));
    }

    #[test]
    fn a_new_ready_of_an_account_drops_that_accounts_old_servers_only() {
        let names = Names::default();
        names.observe("READY", &ready_of(ALICE, &[10, 20]));
        names.observe("READY", &ready_of(BOB, &[20, 30]));
        names.observe("READY", &ready_of(ALICE, &[40]));
        assert_eq!(names.owner(10), None);
        assert_eq!(names.role_color(10, ALICE), None);
        assert_eq!(names.role_color_anywhere(11), None);
        // 20 is the other account's too: it stays.
        assert_eq!(names.role_color_anywhere(21), Some(255));
        assert_eq!(names.role_color_anywhere(31), Some(255));
        assert_eq!(names.role_color_anywhere(41), Some(255));
    }

    #[test]
    fn a_server_both_accounts_have_outlives_one_of_them_leaving_it() {
        let names = Names::default();
        names.observe("READY", &ready_of(ALICE, &[20]));
        names.observe("READY", &ready_of(BOB, &[20, 30]));
        names.observe("GUILD_DELETE", &j(r#"{"id":"20"}"#));
        assert_eq!(names.role_color_anywhere(21), Some(255));
        names.observe("GUILD_DELETE", &j(r#"{"id":"30"}"#));
        assert_eq!(names.role_color_anywhere(31), None);
    }

    #[test]
    fn one_accounts_new_ready_starts_over() {
        let names = Names::default();
        names.observe("READY", &ready_of(ALICE, &[10]));
        names.observe(
            "GUILD_CREATE",
            &j(r#"{"id":"50","owner_id":"1","roles":[]}"#),
        );
        names.observe("READY", &ready_of(ALICE, &[20]));
        assert_eq!(names.owner(10), None);
        assert_eq!(names.owner(50), None);
        assert_eq!(names.owner(20), Some(ALICE));
    }

    #[test]
    fn a_history_gives_the_authors_on_the_channels_server() {
        let names = Names::default();
        names.observe(
            "GUILD_CREATE",
            &j(&format!(
                r#"{{"id":"{G}","roles":[],"channels":[{{"id":"777"}}]}}"#
            )),
        );
        names.observe(
            "CHANNEL_CREATE",
            &j(&format!(r#"{{"id":"778","guild_id":"{G}"}}"#)),
        );
        assert!(Names::reads_rest("GET", "/channels/777/messages?limit=50"));
        assert!(!Names::reads_rest("GET", "/channels/777/messages/5"));
        assert!(!Names::reads_rest("POST", "/channels/777/messages"));
        let body = j(&format!(r#"[{{"id":"900","author":{{"id":"{BOB}"}}}}]"#));
        names.observe_rest("GET", "/channels/777/messages?limit=50", &body);
        names.observe_rest("GET", "/channels/778/messages", &body);
        assert_eq!(names.author_of(900), Some((Some(G), BOB)));
        // A channel never seen (a DM): no server.
        let dm = j(&format!(r#"[{{"id":"901","author":{{"id":"{BOB}"}}}}]"#));
        names.observe_rest("GET", "/channels/5/messages", &dm);
        assert_eq!(names.author_of(901), Some((None, BOB)));
    }

    #[test]
    fn every_coloured_role_comes_highest_first() {
        let names = Names::default();
        names.observe("READY", &ready());
        // 303 has no colour; 302 (blue) is above 301 (red).
        assert_eq!(
            names.role_colors(G, BOB),
            vec![(302, 0x0000ff), (301, 0xff0000)]
        );
        assert!(names.role_colors(G, ALICE).is_empty(), "roles not known");
        assert!(names.role_colors(G + 1, BOB).is_empty(), "server not known");
    }

    #[test]
    fn ready_gives_names_nicknames_the_highest_coloured_role_and_the_owner() {
        let names = Names::default();
        names.observe("READY", &ready());

        let bob = names.who(Some(G), BOB).unwrap();
        assert_eq!(bob.user.username, "bob");
        assert_eq!(bob.user.global_name, None);
        assert_eq!(bob.nick.as_deref(), Some("Bobby"));
        assert_eq!(bob.shown(), "Bobby");
        assert_eq!(names.who(None, BOB).unwrap().shown(), "bob");
        assert_eq!(names.who(None, ALICE).unwrap().shown(), "Alice");

        // 303 is higher but has no colour; 302 (blue) is above 301 (red).
        assert_eq!(names.role_color(G, BOB), Some(0x0000ff));
        assert_eq!(names.role_color(G, ALICE), None, "roles not known");
        assert!(names.is_owner(G, BOB));
        assert!(!names.is_owner(G, ALICE));
    }

    #[test]
    fn member_and_role_updates_apply_and_a_left_server_is_forgotten() {
        let names = Names::default();
        names.observe("READY", &ready());
        names.observe(
            "GUILD_MEMBER_UPDATE",
            &j(&format!(
                r#"{{"guild_id":"{G}","user":{{"id":"{BOB}","username":"bob"}},"nick":null,"roles":["301"]}}"#
            )),
        );
        assert_eq!(names.who(Some(G), BOB).unwrap().nick, None);
        assert_eq!(names.role_color(G, BOB), Some(0xff0000));

        names.observe(
            "GUILD_ROLE_UPDATE",
            &j(&format!(
                r#"{{"guild_id":"{G}","role":{{"id":"301","color":65280,"position":2}}}}"#
            )),
        );
        assert_eq!(names.role_color(G, BOB), Some(0x00ff00));
        names.observe(
            "GUILD_ROLE_DELETE",
            &j(&format!(r#"{{"guild_id":"{G}","role_id":"301"}}"#)),
        );
        assert_eq!(names.role_color(G, BOB), None);

        names.observe(
            "GUILD_DELETE",
            &j(&format!(r#"{{"id":"{G}","unavailable":true}}"#)),
        );
        assert!(names.is_owner(G, BOB), "an outage keeps the server");
        names.observe("GUILD_DELETE", &j(&format!(r#"{{"id":"{G}"}}"#)));
        assert!(!names.is_owner(G, BOB));
        assert_eq!(names.who(Some(G), BOB).unwrap().nick, None);
    }

    #[test]
    fn a_mention_in_a_server_message_teaches_the_member() {
        let names = Names::default();
        names.observe(
            "MESSAGE_CREATE",
            &j(&format!(
                r#"{{"guild_id":"{G}","author":{{"id":"{ALICE}","username":"alice"}},
                   "mentions":[{{"id":"{BOB}","username":"bob","member":{{"nick":"B","roles":[]}}}}]}}"#
            )),
        );
        assert_eq!(names.who(Some(G), ALICE).unwrap().shown(), "alice");
        assert_eq!(names.who(Some(G), BOB).unwrap().shown(), "B");
    }

    #[test]
    fn an_avatar_hash_is_kept_only_when_it_looks_like_one() {
        let names = Names::default();
        let hash = "0123456789abcdef0123456789abcdef";
        let user = |avatar: &str| {
            j(&format!(
                r#"{{"guild_id":"{G}","author":{{"id":"{ALICE}","username":"alice","avatar":{avatar}}}}}"#
            ))
        };
        names.observe("MESSAGE_CREATE", &user(&format!(r#""a_{hash}""#)));
        assert_eq!(names.avatar(ALICE), Some(format!("a_{hash}")));
        names.observe("MESSAGE_CREATE", &user(r#""../../evil""#));
        assert_eq!(names.avatar(ALICE), None, "not a hash: dropped, never kept");
        names.observe("MESSAGE_CREATE", &user(&format!(r#""{hash}""#)));
        names.observe("MESSAGE_CREATE", &user("null"));
        assert_eq!(names.avatar(ALICE), None, "null is the default avatar");
        assert_eq!(names.avatar(BOB), None);
    }

    #[test]
    fn the_supplemental_readys_voice_states_are_learned() {
        let names = Names::default();
        names.observe("READY", &ready());
        names.observe(
            "READY_SUPPLEMENTAL",
            &j(&format!(
                r#"{{"guilds":[{{"id":"{G}","voice_states":[
                    {{"user_id":"{BOB}","channel_id":"77"}}]}}]}}"#
            )),
        );
        assert_eq!(names.voice_guild(BOB), Some(G));
        assert_eq!(names.owner(G), Some(BOB), "the rest of the server stays");
    }

    #[test]
    fn leaving_a_server_forgets_that_servers_voice_only() {
        let names = Names::default();
        let state = |guild: &str, channel: &str| {
            names.observe(
                "VOICE_STATE_UPDATE",
                &j(&format!(
                    r#"{{"user_id":"{BOB}","guild_id":{guild},"channel_id":{channel}}}"#
                )),
            );
            names.voice_guild(BOB)
        };
        assert_eq!(state("\"10\"", "\"77\""), Some(10));
        assert_eq!(state("\"20\"", "null"), Some(10), "another server's leave");
        assert_eq!(state("null", "\"78\""), Some(10), "a call");
        assert_eq!(state("\"20\"", "\"79\""), Some(20), "moved");
        assert_eq!(
            state("\"10\"", "null"),
            Some(20),
            "the old one's late leave"
        );
        assert_eq!(state("\"20\"", "null"), None);
    }

    #[test]
    fn a_new_session_starts_over() {
        let names = Names::default();
        names.observe("READY", &ready());
        names.observe(
            "READY",
            &j(&format!(
                r#"{{"user":{{"id":"{ALICE}","username":"alice"}}}}"#
            )),
        );
        assert!(names.who(None, BOB).is_none());
        assert!(!names.is_owner(G, BOB));
    }

    #[test]
    fn every_name_plugin_asks_for_the_gateway_and_its_events() {
        use phoecord_core::{EventKind, Plugin};
        let model = Arc::new(Names::default());
        let plugins: [Box<dyn Plugin>; 2] = [
            Box::new(crate::show_me_your_name::ShowMeYourName::with_model(
                model.clone(),
            )),
            Box::new(crate::force_owner_crown::ForceOwnerCrown::with_model(model)),
        ];
        for p in &plugins {
            assert!(
                p.wants_gateway(),
                "{}: else the model stays empty",
                p.manifest().id
            );
            for name in EVENTS {
                assert!(p.wants(&EventKind::Dispatch { name }));
            }
        }
    }
}
