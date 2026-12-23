//! Small gateway-state trackers shared by the data parts of UI plugins (stage 1.2.16 / 1.2.18).
//!
//! The Plugin API does not hand plugins the client's caches, so a plugin that needs to know
//! "which guilds and channels exist", "who sits in which voice channel" or "what a user is called"
//! keeps its own copy, fed from the dispatches it already sees. Each tracker here is opt-in: a
//! plugin embeds only the ones it needs, asks for the dispatches in [`Guilds::EVENTS`] and friends
//! from `Plugin::wants`, and calls `observe(name, payload)` from `on_event`. Trackers keep IDs,
//! names and counts only: no message content, no member lists.
//!
//! The trackers are plain structs; a plugin that shares one with its `/phoecord` command wraps it
//! in `Arc<Mutex<_>>` (see [`Shared`]).

use phoecord_core::Val;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};

/// A tracker shared between a plugin and its command. Never poisons the plugin: a panic in
/// another holder only loses that update.
pub struct Shared<T>(Arc<Mutex<T>>);

impl<T> Shared<T> {
    pub fn new(value: T) -> Shared<T> {
        Shared(Arc::new(Mutex::new(value)))
    }
    pub fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// [`Shared`] state that follows the gateway, and that the plugin's own timer holds while it asks
/// Discord. The gateway must not wait for that: a dispatch that finds the state held is kept, and
/// the next [`Fed::lock`] notes it first.
pub struct Fed<T> {
    state: Shared<T>,
    missed: Shared<Vec<(String, Val)>>,
    note: fn(&mut T, &str, &Val),
}

impl<T> Fed<T> {
    /// `note` puts a dispatch (its name and data) into the state.
    pub fn new(state: T, note: fn(&mut T, &str, &Val)) -> Fed<T> {
        Fed {
            state: Shared::new(state),
            missed: Shared::default(),
            note,
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, T> {
        let mut state = self.state.lock();
        self.catch_up(&mut state);
        state
    }

    /// Notes a dispatch, now or as soon as the state is free. Never waits.
    pub fn feed(&self, name: &str, d: &Val) {
        match self.state.0.try_lock() {
            Ok(mut state) => {
                self.catch_up(&mut state);
                (self.note)(&mut state, name, d);
            }
            Err(TryLockError::Poisoned(e)) => (self.note)(&mut e.into_inner(), name, d),
            Err(TryLockError::WouldBlock) => {
                self.missed.lock().push((name.to_string(), d.clone()));
            }
        }
    }

    fn catch_up(&self, state: &mut T) {
        let missed = std::mem::take(&mut *self.missed.lock());
        for (name, d) in &missed {
            (self.note)(state, name, d);
        }
    }
}

impl<T> Clone for Fed<T> {
    fn clone(&self) -> Self {
        Fed {
            state: self.state.clone(),
            missed: self.missed.clone(),
            note: self.note,
        }
    }
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Shared(self.0.clone())
    }
}

impl<T: Default> Default for Shared<T> {
    fn default() -> Self {
        Shared::new(T::default())
    }
}

/// `true` if `name` is one of `events`; for `Plugin::wants`.
pub fn is_one_of(name: &str, events: &[&str]) -> bool {
    events.contains(&name)
}

/// The event data of a dispatch or send payload. The proxy hands plugins the whole gateway frame
/// (`{"op":0,"t":..,"s":..,"d":{..}}`); the data is in `d`. A payload without `d` is taken as the
/// data itself, so callers that already pass a bare `d` keep working.
pub fn dispatch_data(payload: &Val) -> &Val {
    payload.get("d").unwrap_or(payload)
}

/// [`dispatch_data`] for rewriting: the `d` of the frame, or the payload itself without one.
pub fn dispatch_data_mut(payload: &mut Val) -> &mut Val {
    if payload.get("d").is_some() {
        payload.get_mut("d").expect("d checked above")
    } else {
        payload
    }
}

/// One guild channel as the trackers keep it.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub id: u64,
    pub guild_id: u64,
    pub name: String,
    /// Discord channel type (0 text, 2 voice, 4 category, 5 announcement, 13 stage, 15 forum…).
    pub kind: i64,
    pub parent_id: Option<u64>,
}

/// One guild as the trackers keep it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Guild {
    pub id: u64,
    pub name: String,
    /// `member_count` from `GUILD_CREATE` / `READY`, kept current by member add/remove.
    pub member_count: Option<i64>,
    pub channels: BTreeSet<u64>,
}

/// Guilds and their channels.
#[derive(Debug, Default)]
pub struct Guilds {
    guilds: HashMap<u64, Guild>,
    channels: HashMap<u64, Channel>,
}

impl Guilds {
    /// Dispatches [`Guilds::observe`] reads.
    pub const EVENTS: &'static [&'static str] = &[
        "READY",
        "GUILD_CREATE",
        "GUILD_UPDATE",
        "GUILD_DELETE",
        "CHANNEL_CREATE",
        "CHANNEL_UPDATE",
        "CHANNEL_DELETE",
        "GUILD_MEMBER_ADD",
        "GUILD_MEMBER_REMOVE",
    ];

    pub fn observe(&mut self, name: &str, d: &Val) {
        match name {
            "READY" => {
                for g in d.get("guilds").map(Val::as_list).unwrap_or(&[]) {
                    self.add_guild(g);
                }
            }
            "GUILD_CREATE" => self.add_guild(d),
            "GUILD_UPDATE" => {
                if let Some(id) = d.id_at(&["id"]) {
                    let g = self.guilds.entry(id).or_insert_with(|| Guild {
                        id,
                        ..Guild::default()
                    });
                    if let Some(n) = guild_name(d) {
                        g.name = n.to_string();
                    }
                    if let Some(c) = d.get("member_count").and_then(Val::as_i64) {
                        g.member_count = Some(c);
                    }
                }
            }
            "GUILD_DELETE" => {
                // `unavailable: true` is an outage, not a leave: keep what we know.
                if d.get("unavailable").and_then(Val::as_bool) == Some(true) {
                    return;
                }
                if let Some(g) = d.id_at(&["id"]).and_then(|id| self.guilds.remove(&id)) {
                    for c in g.channels {
                        self.channels.remove(&c);
                    }
                }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => {
                if let Some(gid) = d.id_at(&["guild_id"]) {
                    self.add_channel(gid, d);
                }
            }
            "CHANNEL_DELETE" => {
                if let Some(c) = d.id_at(&["id"]).and_then(|id| self.channels.remove(&id))
                    && let Some(g) = self.guilds.get_mut(&c.guild_id)
                {
                    g.channels.remove(&c.id);
                }
            }
            "GUILD_MEMBER_ADD" | "GUILD_MEMBER_REMOVE" => {
                let delta = if name == "GUILD_MEMBER_ADD" { 1 } else { -1 };
                if let Some(g) = d
                    .id_at(&["guild_id"])
                    .and_then(|id| self.guilds.get_mut(&id))
                    && let Some(c) = g.member_count.as_mut()
                {
                    *c = (*c + delta).max(0);
                }
            }
            _ => {}
        }
    }

    fn add_guild(&mut self, d: &Val) {
        let Some(id) = d.id_at(&["id"]) else { return };
        if d.get("unavailable").and_then(Val::as_bool) == Some(true) && guild_name(d).is_none() {
            return;
        }
        let g = self.guilds.entry(id).or_insert_with(|| Guild {
            id,
            ..Guild::default()
        });
        if let Some(n) = guild_name(d) {
            g.name = n.to_string();
        }
        if let Some(c) = d.get("member_count").and_then(Val::as_i64) {
            g.member_count = Some(c);
        }
        for list in ["channels", "threads"] {
            for c in d.get(list).map(Val::as_list).unwrap_or(&[]) {
                self.add_channel(id, c);
            }
        }
    }

    fn add_channel(&mut self, guild_id: u64, c: &Val) {
        let Some(id) = c.id_at(&["id"]) else { return };
        let ch = Channel {
            id,
            guild_id,
            name: c.str_at(&["name"]).unwrap_or_default().to_string(),
            kind: c.get("type").and_then(Val::as_i64).unwrap_or(0),
            parent_id: c.id_at(&["parent_id"]),
        };
        self.guilds
            .entry(guild_id)
            .or_insert_with(|| Guild {
                id: guild_id,
                ..Guild::default()
            })
            .channels
            .insert(id);
        self.channels.insert(id, ch);
    }

    pub fn guild(&self, id: u64) -> Option<&Guild> {
        self.guilds.get(&id)
    }
    pub fn channel(&self, id: u64) -> Option<&Channel> {
        self.channels.get(&id)
    }
    /// Every channel known, in no particular order.
    pub fn channels(&self) -> impl Iterator<Item = &Channel> {
        self.channels.values()
    }
    /// All guilds, sorted by name.
    pub fn guilds(&self) -> Vec<&Guild> {
        let mut v: Vec<_> = self.guilds.values().collect();
        v.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        v
    }
    /// A guild's channels, sorted by name.
    pub fn channels_of(&self, guild_id: u64) -> Vec<&Channel> {
        let mut v: Vec<_> = self
            .guild(guild_id)
            .map(|g| {
                g.channels
                    .iter()
                    .filter_map(|c| self.channels.get(c))
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        v
    }
}

/// The ids of the objects in `d[key]`.
fn listed(d: &Val, key: &str) -> BTreeSet<u64> {
    let list = d.get(key).map(Val::as_list).unwrap_or(&[]);
    list.iter().filter_map(|o| o.id_at(&["id"])).collect()
}

/// User accounts send `properties.name` in `READY`, bots and older payloads `name`.
fn guild_name(d: &Val) -> Option<&str> {
    d.str_at(&["properties", "name"])
        .or_else(|| d.str_at(&["name"]))
}

/// Who is in which voice channel.
#[derive(Debug, Default)]
pub struct VoiceStates {
    /// user id -> (guild id or 0 for DM calls, channel id)
    users: HashMap<u64, (u64, u64)>,
    /// Who of them is muted or deafened (by themselves or by the server).
    quiet: HashMap<u64, Quiet>,
}

/// How someone in voice is silenced; deafened is shown over muted, as the client does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quiet {
    Muted,
    Deafened,
}

/// A change [`VoiceStates::observe`] saw for one user.
#[derive(Clone, Debug, PartialEq)]
pub enum VoiceChange {
    Joined { user: u64, channel: u64 },
    Left { user: u64, channel: u64 },
    Moved { user: u64, from: u64, to: u64 },
}

impl VoiceStates {
    /// `READY_SUPPLEMENTAL` carries the servers' calls on current gateways, `PASSIVE_UPDATE_V2`
    /// the changes in servers that are not open (as the reference mod voice-indicator reads them).
    pub const EVENTS: &'static [&'static str] = &[
        "READY",
        "READY_SUPPLEMENTAL",
        "GUILD_CREATE",
        "GUILD_DELETE",
        "VOICE_STATE_UPDATE",
        "VOICE_STATE_UPDATE_BATCH",
        "PASSIVE_UPDATE_V2",
        "CALL_CREATE",
        "CALL_DELETE",
    ];

    /// Updates the table; returns the change for `VOICE_STATE_UPDATE`.
    pub fn observe(&mut self, name: &str, d: &Val) -> Option<VoiceChange> {
        let change = self.apply(name, d);
        // Muting is kept of people in voice only: everyone who leaves takes theirs along.
        if self.quiet.len() > self.users.len() {
            let users = &self.users;
            self.quiet.retain(|user, _| users.contains_key(user));
        }
        change
    }

    fn apply(&mut self, name: &str, d: &Val) -> Option<VoiceChange> {
        match name {
            "READY" => {
                // A call in one of this account's DMs is told anew (`CALL_CREATE`): one that ended
                // while the connection was away is not. The other account's DMs are not listed.
                let dms = listed(d, "private_channels");
                self.users
                    .retain(|_, &mut (guild, channel)| guild != 0 || !dms.contains(&channel));
                for g in d.get("guilds").map(Val::as_list).unwrap_or(&[]) {
                    self.load_guild(g);
                }
                None
            }
            // The calls of every server of this account as of login, so it replaces what a
            // reconnect missed there. The client's other account has servers of its own.
            "READY_SUPPLEMENTAL" => {
                let guilds = listed(d, "guilds");
                self.users
                    .retain(|_, &mut (guild, _)| !guilds.contains(&guild));
                for g in d.get("guilds").map(Val::as_list).unwrap_or(&[]) {
                    self.load_guild(g);
                }
                None
            }
            "GUILD_CREATE" => {
                self.load_guild(d);
                None
            }
            // An outage sends `unavailable`, and the calls go on.
            "GUILD_DELETE" => {
                if d.get("unavailable").and_then(Val::as_bool) != Some(true)
                    && let Some(gid) = d.id_at(&["id"])
                {
                    self.users.retain(|_, &mut (guild, _)| guild != gid);
                }
                None
            }
            "VOICE_STATE_UPDATE_BATCH" => {
                let guild = d.id_at(&["guild_id"]);
                for vs in d.get("voice_states").map(Val::as_list).unwrap_or(&[]) {
                    if let Some(guild) = vs.id_at(&["guild_id"]).or(guild) {
                        self.set(vs, guild);
                    }
                }
                None
            }
            "PASSIVE_UPDATE_V2" => {
                let guild = d.id_at(&["guild_id"])?;
                for vs in d
                    .get("updated_voice_states")
                    .map(Val::as_list)
                    .unwrap_or(&[])
                {
                    self.set(vs, guild);
                }
                for user in d
                    .get("removed_voice_states")
                    .map(Val::as_list)
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(Val::snowflake)
                {
                    if self.users.get(&user).is_some_and(|&(g, _)| g == guild) {
                        self.users.remove(&user);
                    }
                }
                None
            }
            "CALL_CREATE" => {
                for vs in d.get("voice_states").map(Val::as_list).unwrap_or(&[]) {
                    self.set(vs, 0);
                }
                None
            }
            "CALL_DELETE" => {
                if d.get("unavailable").and_then(Val::as_bool) != Some(true)
                    && let Some(channel) = d.id_at(&["channel_id"])
                {
                    self.users.retain(|_, &mut (_, c)| c != channel);
                }
                None
            }
            "VOICE_STATE_UPDATE" => {
                let user = d.id_at(&["user_id"])?;
                let guild = d.id_at(&["guild_id"]).unwrap_or(0);
                let before = self.users.get(&user).map(|&(_, c)| c);
                self.note_quiet(user, d);
                match d.id_at(&["channel_id"]) {
                    Some(to) => {
                        self.users.insert(user, (guild, to));
                        match before {
                            None => Some(VoiceChange::Joined { user, channel: to }),
                            Some(from) if from != to => Some(VoiceChange::Moved { user, from, to }),
                            Some(_) => None,
                        }
                    }
                    None => {
                        self.users.remove(&user);
                        self.quiet.remove(&user);
                        before.map(|channel| VoiceChange::Left { user, channel })
                    }
                }
            }
            _ => None,
        }
    }

    /// One voice state of `guild` (0: a DM call); without a channel the user left.
    fn set(&mut self, vs: &Val, guild: u64) {
        let Some(user) = vs.id_at(&["user_id"]) else {
            return;
        };
        self.note_quiet(user, vs);
        match vs.id_at(&["channel_id"]) {
            Some(channel) => {
                self.users.insert(user, (guild, channel));
            }
            None => {
                self.users.remove(&user);
                self.quiet.remove(&user);
            }
        }
    }

    fn load_guild(&mut self, g: &Val) {
        let Some(gid) = g.id_at(&["id"]) else { return };
        for vs in g.get("voice_states").map(Val::as_list).unwrap_or(&[]) {
            if let (Some(u), Some(c)) = (vs.id_at(&["user_id"]), vs.id_at(&["channel_id"])) {
                self.note_quiet(u, vs);
                self.users.insert(u, (gid, c));
            }
        }
    }

    fn note_quiet(&mut self, user: u64, vs: &Val) {
        let flag = |key: &str| vs.get(key).and_then(Val::as_bool) == Some(true);
        if flag("self_deaf") || flag("deaf") {
            self.quiet.insert(user, Quiet::Deafened);
        } else if flag("self_mute") || flag("mute") {
            self.quiet.insert(user, Quiet::Muted);
        } else {
            self.quiet.remove(&user);
        }
    }

    /// Whether someone in voice is muted or deafened.
    pub fn quiet_of(&self, user: u64) -> Option<Quiet> {
        self.users.get(&user)?;
        self.quiet.get(&user).copied()
    }

    /// The channel a user is in.
    pub fn channel_of(&self, user: u64) -> Option<u64> {
        self.users.get(&user).map(|&(_, c)| c)
    }
    /// Users in a channel, sorted.
    pub fn in_channel(&self, channel: u64) -> Vec<u64> {
        let mut v: Vec<_> = self
            .users
            .iter()
            .filter(|(_, (_, c))| *c == channel)
            .map(|(u, _)| *u)
            .collect();
        v.sort_unstable();
        v
    }
    /// Users in voice anywhere in a guild, sorted.
    pub fn in_guild(&self, guild: u64) -> Vec<u64> {
        let mut v: Vec<_> = self
            .users
            .iter()
            .filter(|(_, (g, _))| *g == guild)
            .map(|(u, _)| *u)
            .collect();
        v.sort_unstable();
        v
    }
}

/// User id -> name to show, learnt from whatever user objects pass by. Bounded.
#[derive(Debug)]
pub struct Users {
    names: HashMap<u64, String>,
    usernames: HashMap<u64, String>,
    order: VecDeque<u64>,
    cap: usize,
}

impl Default for Users {
    fn default() -> Self {
        Users::with_capacity(5000)
    }
}

impl Users {
    pub const EVENTS: &'static [&'static str] = &[
        "READY",
        "MESSAGE_CREATE",
        "GUILD_MEMBER_ADD",
        "GUILD_MEMBER_UPDATE",
        "PRESENCE_UPDATE",
        "TYPING_START",
        "VOICE_STATE_UPDATE",
        "RELATIONSHIP_ADD",
    ];

    pub fn with_capacity(cap: usize) -> Users {
        Users {
            names: HashMap::new(),
            usernames: HashMap::new(),
            order: VecDeque::new(),
            cap: cap.max(1),
        }
    }

    pub fn observe(&mut self, name: &str, d: &Val) {
        match name {
            "READY" => {
                if let Some(u) = d.get("user") {
                    self.learn(u);
                }
                for u in d.get("users").map(Val::as_list).unwrap_or(&[]) {
                    self.learn(u);
                }
                for r in d.get("relationships").map(Val::as_list).unwrap_or(&[]) {
                    if let Some(u) = r.get("user") {
                        self.learn(u);
                    }
                }
            }
            "MESSAGE_CREATE" => {
                if let Some(u) = d.get("author") {
                    self.learn(u);
                }
                for u in d.get("mentions").map(Val::as_list).unwrap_or(&[]) {
                    self.learn(u);
                }
            }
            "TYPING_START" | "VOICE_STATE_UPDATE" => {
                if let Some(u) = d.at(&["member", "user"]) {
                    self.learn(u);
                }
            }
            _ => {
                if let Some(u) = d.get("user") {
                    self.learn(u);
                }
            }
        }
    }

    /// Learn one user object (`id`, `global_name`, `username`).
    pub fn learn(&mut self, u: &Val) {
        let Some(id) = u.id_at(&["id"]) else { return };
        let username = u.str_at(&["username"]);
        let Some(name) = u
            .str_at(&["global_name"])
            .filter(|s| !s.is_empty())
            .or(username)
        else {
            return;
        };
        if let Some(username) = username {
            self.usernames.insert(id, username.to_string());
        }
        if self.names.insert(id, name.to_string()).is_none() {
            self.order.push_back(id);
            while self.order.len() > self.cap {
                if let Some(old) = self.order.pop_front() {
                    self.names.remove(&old);
                    self.usernames.remove(&old);
                }
            }
        }
    }

    /// The account's own name (`username`), whatever name it shows.
    pub fn username(&self, id: u64) -> Option<&str> {
        self.usernames.get(&id).map(String::as_str)
    }

    pub fn name(&self, id: u64) -> Option<&str> {
        self.names.get(&id).map(String::as_str)
    }
    /// The name, or `<@id>` (a mention the client renders) when unknown.
    pub fn display(&self, id: u64) -> String {
        self.name(id)
            .map(str::to_string)
            .unwrap_or_else(|| format!("<@{id}>"))
    }
}

/// A map that keeps at most `cap` entries; the one added longest ago goes first. For the models
/// a UI reads (task 2.4.9), which must not grow with the session.
#[derive(Debug)]
pub struct Bounded<K, V> {
    items: HashMap<K, (u64, V)>,
    order: BTreeMap<u64, K>,
    next: u64,
    cap: usize,
}

impl<K: Copy + Eq + std::hash::Hash, V> Bounded<K, V> {
    pub fn new(cap: usize) -> Bounded<K, V> {
        Bounded {
            items: HashMap::new(),
            order: BTreeMap::new(),
            next: 0,
            cap: cap.max(1),
        }
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        self.items.get(key).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.items.get_mut(key).map(|(_, v)| v)
    }

    /// Adds or replaces; a replaced entry keeps its age.
    pub fn insert(&mut self, key: K, value: V) {
        if let Some((_, slot)) = self.items.get_mut(&key) {
            *slot = value;
            return;
        }
        while self.items.len() >= self.cap {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            self.items.remove(&oldest);
        }
        self.next += 1;
        self.order.insert(self.next, key);
        self.items.insert(key, (self.next, value));
    }

    /// The entry of `key`, added with its default first when there is none.
    pub fn or_default(&mut self, key: K) -> &mut V
    where
        V: Default,
    {
        if !self.items.contains_key(&key) {
            self.insert(key, V::default());
        }
        &mut self.items.get_mut(&key).expect("added above").1
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let (age, value) = self.items.remove(key)?;
        self.order.remove(&age);
        Some(value)
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        let order = &mut self.order;
        self.items.retain(|key, (age, _)| {
            let kept = keep(key);
            if !kept {
                order.remove(age);
            }
            kept
        });
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.order.clear();
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.items.keys()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.items.iter().map(|(k, (_, v))| (k, v))
    }

    /// Every entry, the oldest first: the order they go in when the cap is reached.
    pub fn oldest_first(&self) -> impl Iterator<Item = (&K, &V)> {
        self.order
            .values()
            .filter_map(|k| self.items.get(k).map(|(_, v)| (k, v)))
    }

    pub fn is_full(&self) -> bool {
        self.items.len() >= self.cap
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// A field of a partial object: a missing one says nothing, `null` removes, text replaces.
pub fn patch_text(slot: &mut Option<String>, object: &Val, key: &str) {
    if let Some(value) = object.get(key) {
        *slot = value.as_str().map(str::to_string);
    }
}

/// The member objects the gateway sends, wherever they are. It keeps nothing: a plugin that
/// needs something of a member keeps that itself.
pub struct Members;

impl Members {
    /// Calls `f(guild, user, member)` for every member object of one dispatch's data.
    pub fn each(name: &str, d: &Val, mut f: impl FnMut(u64, u64, &Val)) {
        fn list<'a>(v: &'a Val, key: &str) -> &'a [Val] {
            v.get(key).map(Val::as_list).unwrap_or(&[])
        }
        fn one(guild: u64, user: Option<u64>, member: &Val, f: &mut impl FnMut(u64, u64, &Val)) {
            let id = member
                .id_at(&["user", "id"])
                .or_else(|| member.id_at(&["user_id"]))
                .or(user);
            if let Some(id) = id {
                f(guild, id, member);
            }
        }
        let f = &mut f;
        match name {
            "READY" | "READY_SUPPLEMENTAL" => {
                // `merged_members` is a list per guild, in the order of `guilds`.
                let merged = list(d, "merged_members");
                for (i, g) in list(d, "guilds").iter().enumerate() {
                    let Some(guild) = g.id_at(&["id"]) else {
                        continue;
                    };
                    let theirs = merged.get(i).map(Val::as_list).unwrap_or(&[]);
                    for m in list(g, "members").iter().chain(theirs) {
                        one(guild, None, m, f);
                    }
                }
                return;
            }
            "GUILD_CREATE" => {
                if let Some(guild) = d.id_at(&["id"]) {
                    for m in list(d, "members") {
                        one(guild, None, m, f);
                    }
                }
                return;
            }
            _ => {}
        }
        let Some(guild) = d.id_at(&["guild_id"]) else {
            return;
        };
        match name {
            "GUILD_MEMBER_ADD" | "GUILD_MEMBER_UPDATE" => one(guild, None, d, f),
            "GUILD_MEMBERS_CHUNK" => {
                for m in list(d, "members") {
                    one(guild, None, m, f);
                }
            }
            "GUILD_MEMBER_LIST_UPDATE" => {
                for op in list(d, "ops") {
                    for item in list(op, "items").iter().chain(op.get("item")) {
                        if let Some(m) = item.get("member") {
                            one(guild, None, m, f);
                        }
                    }
                }
            }
            "MESSAGE_CREATE" | "MESSAGE_UPDATE" => {
                if let Some(m) = d.get("member") {
                    one(guild, d.id_at(&["author", "id"]), m, f);
                }
            }
            "TYPING_START" | "VOICE_STATE_UPDATE" => {
                if let Some(m) = d.get("member") {
                    one(guild, d.id_at(&["user_id"]), m, f);
                }
            }
            _ => {}
        }
    }

    /// [`Members::each`] for rewriting: calls `f(guild, user, member)` for every member object of
    /// one dispatch's data, where `user` is the user object the member belongs to when the member
    /// has none of its own (a message's `author`, a mention). Also reaches the members of a
    /// message's `mentions`, which [`Members::each`] leaves to the caller.
    pub fn each_mut(name: &str, d: &mut Val, mut f: impl FnMut(u64, Option<&Val>, &mut Val)) {
        fn list_mut<'a>(v: &'a mut Val, key: &str) -> &'a mut [Val] {
            match v.get_mut(key).and_then(Val::as_list_mut) {
                Some(l) => l.as_mut_slice(),
                None => &mut [],
            }
        }
        let f = &mut f;
        match name {
            "READY" | "READY_SUPPLEMENTAL" => {
                let guilds: Vec<Option<u64>> = d
                    .get("guilds")
                    .map(Val::as_list)
                    .unwrap_or(&[])
                    .iter()
                    .map(|g| g.id_at(&["id"]))
                    .collect();
                for (g, guild) in list_mut(d, "guilds").iter_mut().zip(&guilds) {
                    if let Some(guild) = *guild {
                        for m in list_mut(g, "members") {
                            f(guild, None, m);
                        }
                    }
                }
                // `merged_members` is a list per guild, in the order of `guilds`.
                for (theirs, guild) in list_mut(d, "merged_members").iter_mut().zip(&guilds) {
                    if let (Some(guild), Some(theirs)) = (*guild, theirs.as_list_mut()) {
                        for m in theirs {
                            f(guild, None, m);
                        }
                    }
                }
                return;
            }
            "GUILD_CREATE" => {
                if let Some(guild) = d.id_at(&["id"]) {
                    for m in list_mut(d, "members") {
                        f(guild, None, m);
                    }
                }
                return;
            }
            _ => {}
        }
        let Some(guild) = d.id_at(&["guild_id"]) else {
            return;
        };
        match name {
            "GUILD_MEMBER_ADD" | "GUILD_MEMBER_UPDATE" => f(guild, None, d),
            "GUILD_MEMBERS_CHUNK" => {
                for m in list_mut(d, "members") {
                    f(guild, None, m);
                }
            }
            "GUILD_MEMBER_LIST_UPDATE" => {
                for op in list_mut(d, "ops") {
                    for item in list_mut(op, "items") {
                        if let Some(m) = item.get_mut("member") {
                            f(guild, None, m);
                        }
                    }
                    if let Some(m) = op.get_mut("item").and_then(|i| i.get_mut("member")) {
                        f(guild, None, m);
                    }
                }
            }
            "MESSAGE_CREATE" | "MESSAGE_UPDATE" => {
                let author = d.get("author").cloned();
                if let Some(m) = d.get_mut("member") {
                    f(guild, author.as_ref(), m);
                }
                for mention in list_mut(d, "mentions") {
                    let user = mention.clone();
                    if let Some(m) = mention.get_mut("member") {
                        f(guild, Some(&user), m);
                    }
                }
            }
            "TYPING_START" | "VOICE_STATE_UPDATE" => {
                // The user is only an id beside the member: a user object with just that.
                let owner = d
                    .get("user_id")
                    .cloned()
                    .map(|id| Val::Map(vec![(Val::Str("id".into()), id)]));
                if let Some(m) = d.get_mut("member") {
                    f(guild, owner.as_ref(), m);
                }
            }
            _ => {}
        }
    }
}

/// A bounded first-in first-out log, newest last.
#[derive(Debug)]
pub struct Ring<T> {
    items: VecDeque<T>,
    cap: usize,
}

impl<T> Ring<T> {
    pub fn new(cap: usize) -> Ring<T> {
        Ring {
            items: VecDeque::new(),
            cap: cap.max(1),
        }
    }
    pub fn push(&mut self, item: T) {
        self.items.push_back(item);
        while self.items.len() > self.cap {
            self.items.pop_front();
        }
    }
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> {
        self.items.iter()
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn clear(&mut self) {
        self.items.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::j;

    #[test]
    fn a_dispatch_does_not_wait_for_state_that_is_held_and_is_noted_after() {
        let fed: Fed<Vec<String>> = Fed::new(Vec::new(), |seen, name, _| seen.push(name.into()));
        fed.feed("A", &Val::Null);
        {
            let held = fed.lock();
            // On this thread a wait would never end.
            fed.feed("B", &Val::Null);
            assert_eq!(*held, ["A"]);
        }
        fed.feed("C", &Val::Null);
        assert_eq!(*fed.lock(), ["A", "B", "C"]);
    }

    #[test]
    fn a_second_accounts_login_keeps_the_first_ones_calls() {
        let mut v = VoiceStates::default();
        let login = |guild: u64, user: u64| {
            j(&format!(
                r#"{{"guilds":[{{"id":"{guild}","voice_states":[{{"user_id":"{user}","channel_id":"{guild}0"}}]}}]}}"#
            ))
        };
        v.observe("READY_SUPPLEMENTAL", &login(1, 5));
        v.observe("READY_SUPPLEMENTAL", &login(2, 6));
        assert_eq!(v.channel_of(5), Some(10));
        assert_eq!(v.channel_of(6), Some(20));
        // The same account again: who left while it was away is gone.
        v.observe("READY_SUPPLEMENTAL", &login(1, 7));
        assert_eq!(v.channel_of(5), None);
        assert_eq!(v.channel_of(6), Some(20));
    }

    #[test]
    fn dispatch_data_reads_d_or_the_bare_payload() {
        let frame = j(r#"{"op":0,"t":"X","s":1,"d":{"id":"5"}}"#);
        assert_eq!(dispatch_data(&frame).str_at(&["id"]), Some("5"));
        let bare = j(r#"{"id":"6"}"#);
        assert_eq!(dispatch_data(&bare).str_at(&["id"]), Some("6"));
        let mut frame = frame;
        dispatch_data_mut(&mut frame).set("id", j(r#""7""#));
        assert_eq!(frame.str_at(&["d", "id"]), Some("7"));
        let mut bare = bare;
        dispatch_data_mut(&mut bare).set("id", j(r#""8""#));
        assert_eq!(bare.str_at(&["id"]), Some("8"));
    }

    #[test]
    fn guilds_follow_ready_create_update_delete() {
        let mut g = Guilds::default();
        g.observe(
            "READY",
            &j(r#"{"guilds":[{"id":"1","properties":{"name":"Alpha"},"member_count":10,
                "channels":[{"id":"11","name":"general","type":0},{"id":"12","name":"Voice","type":2,"parent_id":"10"}]},
                {"id":"2","unavailable":true}]}"#),
        );
        assert_eq!(g.guild(1).unwrap().name, "Alpha");
        assert!(g.guild(2).is_none());
        assert_eq!(g.channel(12).unwrap().parent_id, Some(10));
        g.observe(
            "GUILD_CREATE",
            &j(r#"{"id":"2","name":"Beta","channels":[]}"#),
        );
        assert_eq!(
            g.guilds()
                .iter()
                .map(|x| x.name.as_str())
                .collect::<Vec<_>>(),
            ["Alpha", "Beta"]
        );
        g.observe(
            "GUILD_MEMBER_ADD",
            &j(r#"{"guild_id":"1","user":{"id":"5"}}"#),
        );
        assert_eq!(g.guild(1).unwrap().member_count, Some(11));
        g.observe("CHANNEL_DELETE", &j(r#"{"id":"11","guild_id":"1"}"#));
        assert_eq!(g.channels_of(1).len(), 1);
        g.observe("GUILD_DELETE", &j(r#"{"id":"1","unavailable":true}"#));
        assert!(g.guild(1).is_some(), "an outage is not a leave");
        g.observe("GUILD_DELETE", &j(r#"{"id":"1"}"#));
        assert!(g.guild(1).is_none() && g.channel(12).is_none());
    }

    #[test]
    fn voice_states_report_join_move_leave() {
        let mut v = VoiceStates::default();
        v.observe(
            "GUILD_CREATE",
            &j(r#"{"id":"1","voice_states":[{"user_id":"7","channel_id":"12"}]}"#),
        );
        assert_eq!(v.in_channel(12), [7]);
        let join = j(r#"{"guild_id":"1","user_id":"8","channel_id":"12"}"#);
        assert_eq!(
            v.observe("VOICE_STATE_UPDATE", &join),
            Some(VoiceChange::Joined {
                user: 8,
                channel: 12
            })
        );
        assert_eq!(
            v.observe("VOICE_STATE_UPDATE", &join),
            None,
            "mute/deafen is no change"
        );
        assert_eq!(
            v.observe(
                "VOICE_STATE_UPDATE",
                &j(r#"{"guild_id":"1","user_id":"8","channel_id":"13"}"#)
            ),
            Some(VoiceChange::Moved {
                user: 8,
                from: 12,
                to: 13
            })
        );
        assert_eq!(
            v.observe(
                "VOICE_STATE_UPDATE",
                &j(r#"{"guild_id":"1","user_id":"8","channel_id":null}"#)
            ),
            Some(VoiceChange::Left {
                user: 8,
                channel: 13
            })
        );
        assert_eq!(v.in_guild(1), [7]);
    }

    #[test]
    fn users_prefer_global_name_and_stay_bounded() {
        let mut u = Users::with_capacity(2);
        u.observe(
            "MESSAGE_CREATE",
            &j(r#"{"author":{"id":"1","username":"a","global_name":"Ann"},"mentions":[{"id":"2","username":"bob","global_name":null}]}"#),
        );
        assert_eq!(u.name(1), Some("Ann"));
        assert_eq!(u.name(2), Some("bob"));
        u.learn(&j(r#"{"id":"3","username":"cid"}"#));
        assert_eq!(u.name(1), None, "oldest evicted");
        assert_eq!(u.display(9), "<@9>");
    }

    #[test]
    fn bounded_drops_the_oldest_and_forgets_removed_ones() {
        let mut m: Bounded<u64, u32> = Bounded::new(2);
        m.insert(1, 10);
        m.insert(2, 20);
        m.insert(1, 11);
        m.insert(3, 30);
        assert_eq!(
            (m.get(&1), m.get(&2), m.get(&3)),
            (None, Some(&20), Some(&30))
        );
        assert_eq!(m.remove(&2), Some(20));
        *m.or_default(4) += 1;
        assert_eq!((m.len(), m.get(&3), m.get(&4)), (2, Some(&30), Some(&1)));
        m.retain(|k| *k != 3);
        m.insert(5, 50);
        assert_eq!((m.len(), m.get(&4), m.get(&5)), (2, Some(&1), Some(&50)));
    }

    #[test]
    fn member_objects_are_found_wherever_the_gateway_puts_them() {
        let found = |name: &str, d: &str| {
            let mut out = Vec::new();
            Members::each(name, &j(d), |g, u, _| out.push((g, u)));
            out
        };
        assert_eq!(
            found(
                "READY",
                r#"{"guilds":[{"id":"1","members":[{"user":{"id":"5"}}]},{"id":"2"}],
                    "merged_members":[[{"user_id":"6"}],[{"user_id":"7"}]]}"#
            ),
            [(1, 5), (1, 6), (2, 7)]
        );
        assert_eq!(
            found(
                "GUILD_CREATE",
                r#"{"id":"1","members":[{"user":{"id":"5"}},{}]}"#
            ),
            [(1, 5)]
        );
        assert_eq!(
            found(
                "GUILD_MEMBER_UPDATE",
                r#"{"guild_id":"1","user":{"id":"5"}}"#
            ),
            [(1, 5)]
        );
        assert_eq!(
            found(
                "GUILD_MEMBER_LIST_UPDATE",
                r#"{"guild_id":"1","ops":[{"items":[{"group":{}},{"member":{"user":{"id":"5"}}}]},
                    {"item":{"member":{"user":{"id":"6"}}}}]}"#
            ),
            [(1, 5), (1, 6)]
        );
        assert_eq!(
            found(
                "MESSAGE_CREATE",
                r#"{"guild_id":"1","author":{"id":"5"},"member":{}}"#
            ),
            [(1, 5)]
        );
        assert_eq!(
            found(
                "TYPING_START",
                r#"{"guild_id":"1","user_id":"5","member":{}}"#
            ),
            [(1, 5)]
        );
        assert_eq!(found("MESSAGE_CREATE", r#"{"author":{"id":"5"}}"#), []);
    }

    #[test]
    fn ring_keeps_the_newest() {
        let mut r = Ring::new(2);
        for i in 0..5 {
            r.push(i);
        }
        assert_eq!(r.iter().copied().collect::<Vec<_>>(), [3, 4]);
    }

    #[test]
    fn each_mut_reaches_the_members_each_reads_and_the_mentions() {
        let cases = [
            (
                "READY",
                r#"{"guilds":[{"id":"1","members":[{"user":{"id":"10"}}]},{"id":"2"}],
                   "merged_members":[[{"user_id":"11"}],[{"user_id":"12"}]]}"#,
            ),
            (
                "GUILD_CREATE",
                r#"{"id":"1","members":[{"user":{"id":"10"}},{"user":{"id":"11"}}]}"#,
            ),
            (
                "GUILD_MEMBER_UPDATE",
                r#"{"guild_id":"1","user":{"id":"10"},"nick":"x"}"#,
            ),
            (
                "GUILD_MEMBERS_CHUNK",
                r#"{"guild_id":"1","members":[{"user":{"id":"10"}}]}"#,
            ),
            (
                "GUILD_MEMBER_LIST_UPDATE",
                r#"{"guild_id":"1","ops":[{"items":[{"group":{}},{"member":{"user":{"id":"10"}}}]},
                   {"item":{"member":{"user":{"id":"11"}}}}]}"#,
            ),
            (
                "MESSAGE_CREATE",
                r#"{"guild_id":"1","author":{"id":"10"},"member":{}}"#,
            ),
            (
                "TYPING_START",
                r#"{"guild_id":"1","user_id":"10","member":{}}"#,
            ),
            ("MESSAGE_CREATE", r#"{"author":{"id":"10"}}"#),
        ];
        for (name, json) in cases {
            let mut d = j(json);
            let mut read = Vec::new();
            Members::each(name, &d, |g, u, _| read.push((g, u)));
            let mut written = Vec::new();
            Members::each_mut(name, &mut d, |g, owner, m| {
                let u = m
                    .id_at(&["user", "id"])
                    .or_else(|| m.id_at(&["user_id"]))
                    .or_else(|| owner.and_then(|o| o.id_at(&["id"])));
                written.push((g, u.unwrap()));
            });
            read.sort();
            written.sort();
            assert_eq!(read, written, "{name}");
        }
        let mut d = j(r#"{"guild_id":"1","author":{"id":"10"},
                          "mentions":[{"id":"12","member":{"nick":"n"}},{"id":"13"}]}"#);
        let mut seen = Vec::new();
        Members::each_mut("MESSAGE_CREATE", &mut d, |_, owner, m| {
            seen.push(owner.and_then(|o| o.id_at(&["id"])));
            m.set("nick", Val::Str("written".into()));
        });
        assert_eq!(seen, [Some(12)]);
        assert_eq!(d.str_at(&["mentions"]), None);
        assert_eq!(
            d.get("mentions").unwrap().as_list()[0].str_at(&["member", "nick"]),
            Some("written")
        );
    }

    #[test]
    fn who_left_voice_muted_is_not_kept() {
        let mut v = VoiceStates::default();
        let state = |user: u64, channel: &str| {
            j(&format!(
                r#"{{"guild_id":"1","user_id":"{user}","channel_id":{channel},"self_mute":true}}"#
            ))
        };
        v.observe("VOICE_STATE_UPDATE", &state(7, "\"12\""));
        for user in 100..200 {
            v.observe("VOICE_STATE_UPDATE", &state(user, "\"12\""));
            v.observe("VOICE_STATE_UPDATE", &state(user, "null"));
        }
        assert_eq!(v.quiet.len(), 1);
        for user in 200..300 {
            v.observe("VOICE_STATE_UPDATE", &state(user, "\"12\""));
        }
        let gone: Vec<String> = (200..300).map(|u| format!(r#""{u}""#)).collect();
        let gone = format!(
            r#"{{"guild_id":"1","removed_voice_states":[{}]}}"#,
            gone.join(",")
        );
        v.observe("PASSIVE_UPDATE_V2", &j(&gone));
        assert_eq!(v.quiet.len(), 1);
        assert_eq!(v.quiet_of(7), Some(Quiet::Muted));
        v.observe("GUILD_DELETE", &j(r#"{"id":"1"}"#));
        assert!(v.quiet.is_empty());
    }

    #[test]
    fn voice_states_come_from_supplemental_batches_passive_updates_and_calls() {
        let val = |s: &str| crate::testutil::j(s);
        let mut v = VoiceStates::default();
        v.observe(
            "READY_SUPPLEMENTAL",
            &val(r#"{"guilds":[{"id":"1","voice_states":[{"user_id":"7","channel_id":"12"}]}]}"#),
        );
        assert_eq!(v.channel_of(7), Some(12));
        v.observe(
            "PASSIVE_UPDATE_V2",
            &val(
                r#"{"guild_id":"1","updated_voice_states":[{"user_id":"8","channel_id":"13"}],
                 "removed_voice_states":["7"]}"#,
            ),
        );
        assert_eq!((v.channel_of(7), v.channel_of(8)), (None, Some(13)));
        v.observe(
            "VOICE_STATE_UPDATE_BATCH",
            &val(
                r#"{"guild_id":"1","voice_states":[{"user_id":"8","channel_id":null},
                 {"user_id":"9","channel_id":"13"}]}"#,
            ),
        );
        assert_eq!((v.channel_of(8), v.channel_of(9)), (None, Some(13)));
        v.observe(
            "CALL_CREATE",
            &val(r#"{"channel_id":"99","voice_states":[{"user_id":"5","channel_id":"99"}]}"#),
        );
        v.observe("GUILD_DELETE", &val(r#"{"id":"1","unavailable":true}"#));
        assert_eq!(v.channel_of(9), Some(13), "an outage keeps the calls");
        v.observe("GUILD_DELETE", &val(r#"{"id":"1"}"#));
        assert_eq!((v.channel_of(9), v.channel_of(5)), (None, Some(99)));
        v.observe("CALL_DELETE", &val(r#"{"channel_id":"99"}"#));
        assert_eq!(v.channel_of(5), None);
    }

    #[test]
    fn a_login_replaces_the_calls_of_its_own_servers_and_dms_only() {
        let mut v = VoiceStates::default();
        let mut see = |name: &str, d: &str| {
            v.observe(name, &crate::testutil::j(d));
        };
        see(
            "READY_SUPPLEMENTAL",
            r#"{"guilds":[{"id":"1","voice_states":[{"user_id":"7","channel_id":"12"}]}]}"#,
        );
        see(
            "CALL_CREATE",
            r#"{"channel_id":"30","voice_states":[{"user_id":"8","channel_id":"30"}]}"#,
        );
        // The second account logs in: server 2 and DM 31 are its own.
        see(
            "READY",
            r#"{"guilds":[{"id":"2"}],"private_channels":[{"id":"31"}]}"#,
        );
        see("READY_SUPPLEMENTAL", r#"{"guilds":[{"id":"2"}]}"#);
        // The first one again, after both hung up unseen.
        let before = (v.channel_of(7), v.channel_of(8));
        assert_eq!(before, (Some(12), Some(30)));
        let mut see = |name: &str, d: &str| {
            v.observe(name, &crate::testutil::j(d));
        };
        see(
            "READY",
            r#"{"guilds":[{"id":"1"}],"private_channels":[{"id":"30"}]}"#,
        );
        see("READY_SUPPLEMENTAL", r#"{"guilds":[{"id":"1"}]}"#);
        assert_eq!((v.channel_of(7), v.channel_of(8)), (None, None));
    }
}
