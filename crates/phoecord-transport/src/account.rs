//! What PhoeCord knows about the signed-in account, learned from the gateway: your user, your servers
//! and their emoji, and which channel belongs to which server.

use phoecord_core::Val;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Account {
    /// The account of the newest `READY`. The client may hold several accounts (the account
    /// switcher), each with its own gateway connection through the same proxy, so this is only the
    /// fallback for an event whose connection is unknown; an event that knows its connection reads
    /// that connection's account (`ProxyHost::with_session`).
    pub user_id: Option<u64>,
    pub(crate) locales: HashMap<u64, String>,
    /// Every account a `READY` or an `IDENTIFY` token named this run.
    pub known_ids: std::collections::BTreeSet<u64>,
    /// The account of the first `READY` of this run.
    first_ready: Option<u64>,
    /// The real Nitro tier (0 = none), before Fake Nitro changes what the client sees.
    pub premium_type: i64,
    pub guild_emojis: HashMap<u64, HashSet<u64>>,
    pub channel_guild: HashMap<u64, u64>,
    self_actions: HashMap<String, Instant>,
    /// The servers each account's session should have and has, `None` for an `IDENTIFY` whose
    /// token named no account.
    sessions: HashMap<Option<u64>, Guilds>,
    /// What each account's own connection showed it.
    places: HashMap<u64, Places>,
    /// The account of the client's newest request about each channel.
    opened_by: HashMap<u64, u64>,
    /// The account of the client's newest request about any channel.
    shown: Option<u64>,
}

#[derive(Default)]
struct Guilds {
    /// The servers the account's last `IDENTIFY` held in the client's cache (before `full_ready`
    /// emptied them): the ones `READY` is expected to carry.
    cached: Vec<u64>,
    /// The servers a `READY` or a `GUILD_CREATE` carried this session.
    seen: HashSet<u64>,
}

/// The servers and channels one account has.
#[derive(Default)]
struct Places {
    guilds: HashSet<u64>,
    channels: HashSet<u64>,
}

impl Places {
    fn guild(&mut self, g: &Val) {
        self.guilds.extend(g.id_at(&["id"]));
        for key in ["channels", "threads"] {
            self.channels(g, key);
        }
    }

    fn channels(&mut self, d: &Val, key: &str) {
        let list = d.get(key).map(Val::as_list).unwrap_or_default();
        self.channels
            .extend(list.iter().filter_map(|c| c.id_at(&["id"])));
    }
}

/// [`Account::told_of`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Told {
    pub accounts: Vec<(u64, Vec<u64>)>,
    pub shown: Option<u64>,
    pub first: Option<u64>,
}

/// The channel and the server a gateway event is about.
pub fn place_of(t: &str, d: &Val) -> (Option<u64>, Option<u64>) {
    let id = d.id_at(&["id"]);
    let own = |prefix: &str| id.filter(|_| t.starts_with(prefix));
    let channel = d.id_at(&["channel_id"]).or_else(|| own("CHANNEL_"));
    let channel = channel.or_else(|| {
        id.filter(|_| matches!(t, "THREAD_CREATE" | "THREAD_UPDATE" | "THREAD_DELETE"))
    });
    let guild = d.id_at(&["guild_id"]);
    let guild = guild
        .or_else(|| id.filter(|_| matches!(t, "GUILD_CREATE" | "GUILD_UPDATE" | "GUILD_DELETE")));
    (channel, guild)
}

/// The channel and the server a route is about.
pub fn place_of_route(route: &str) -> (Option<u64>, Option<u64>) {
    let mut parts = route.trim_matches('/').split('/');
    let kind = parts.next();
    let id = parts.next().and_then(|id| id.parse().ok());
    (
        id.filter(|_| kind == Some("channels")),
        id.filter(|_| kind == Some("guilds")),
    )
}

/// The account a user token belongs to: the first segment of a user token is the base64 of the
/// account's id (digits). `None` for a token of another shape or garbage.
pub fn token_user_id(token: &str) -> Option<u64> {
    let first = token.trim().split('.').next()?;
    if first.is_empty() || first.len() > 32 {
        return None;
    }
    let (mut bits, mut have) = (0u32, 0u32);
    let mut out = Vec::new();
    for c in first.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(v);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    if out.is_empty() || !out.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(&out)
        .ok()?
        .parse()
        .ok()
        .filter(|&id| id > 0)
}

impl Account {
    pub fn is_me(&self, id: Option<u64>) -> bool {
        id.is_some() && id == self.user_id
    }

    fn guild(&mut self, g: &Val) {
        let Some(id) = g.id_at(&["id"]) else { return };
        if let Some(emojis) = g.get("emojis") {
            self.guild_emojis.insert(
                id,
                emojis
                    .as_list()
                    .iter()
                    .filter_map(|e| e.id_at(&["id"]))
                    .collect(),
            );
        }
        for key in ["channels", "threads"] {
            for c in g.get(key).map(Val::as_list).unwrap_or_default() {
                if let Some(cid) = c.id_at(&["id"]) {
                    self.channel_guild.insert(cid, id);
                }
            }
        }
    }

    /// `account`'s `IDENTIFY` held these servers in the client's cache.
    pub fn identified(&mut self, account: Option<u64>, cached: Vec<u64>) {
        self.sessions.entry(account).or_default().cached = cached;
    }

    /// The servers a dispatch brought `account`.
    pub fn brought(&mut self, account: Option<u64>, t: &str, d: &Val) {
        let guilds = match t {
            "READY" => d.get("guilds").map(Val::as_list).unwrap_or_default(),
            "GUILD_CREATE" | "GUILD_UPDATE" => std::slice::from_ref(d),
            _ => return,
        };
        let seen = &mut self.sessions.entry(account).or_default().seen;
        if t == "READY" {
            seen.clear();
        }
        seen.extend(guilds.iter().filter_map(|g| g.id_at(&["id"])));
    }

    /// The servers the client's cache held for `account`.
    pub fn cached_guilds(&self, account: Option<u64>) -> &[u64] {
        let own = self.sessions.get(&account).filter(|s| !s.cached.is_empty());
        let session = own.or_else(|| self.sessions.get(&None));
        session.map(|s| s.cached.as_slice()).unwrap_or_default()
    }

    /// The servers of [`Account::cached_guilds`] neither `READY` nor a `GUILD_CREATE` carried
    /// (yet).
    pub fn missing_guilds(&self, account: Option<u64>) -> Vec<u64> {
        let seen = self.sessions.get(&account).map(|s| &s.seen);
        let cached = self.cached_guilds(account).iter().copied();
        cached
            .filter(|g| !seen.is_some_and(|s| s.contains(g)))
            .collect()
    }

    /// The account to ask Discord about `guild` as: the one that misses it (the one that last
    /// opened a channel, when several do), else the one that has it ([`Account::account_at`]).
    pub fn account_of_guild(&self, guild: u64) -> Option<u64> {
        let missing = |a: u64| self.missing_guilds(Some(a)).contains(&guild);
        let named = self.sessions.keys().copied().flatten();
        let shown = self.shown.filter(|a| missing(*a));
        shown
            .or_else(|| named.filter(|a| missing(*a)).min())
            .or_else(|| self.account_at(None, Some(guild)))
            .or(self.user_id)
    }

    /// Every known account with the servers it was seen to have, the one that last opened a
    /// channel and the one of the first `READY`: what a proxy tells the loader, whose observer may
    /// have missed their `READY`s.
    pub fn told_of(&self) -> Told {
        let accounts = self.known_ids.iter().map(|&id| {
            let guilds = self.places.get(&id).into_iter().flat_map(|p| &p.guilds);
            let mut guilds: Vec<u64> = guilds.copied().collect();
            guilds.sort_unstable();
            (id, guilds)
        });
        Told {
            accounts: accounts.collect(),
            shown: self.shown,
            first: self.first_ready,
        }
    }

    /// Takes [`Account::told_of`] of another process. An account told without servers keeps the
    /// ones it has here; `shown` and `first` are taken as told, the teller seeing the client's
    /// requests and every `READY`.
    pub fn told(&mut self, told: &Told) {
        for (id, guilds) in &told.accounts {
            self.known_ids.insert(*id);
            phoecord_core::message_facts::note_account(*id);
            if !guilds.is_empty() {
                self.places.entry(*id).or_default().guilds = guilds.iter().copied().collect();
            }
        }
        self.shown = told.shown.or(self.shown);
        self.first_ready = told.first.or(self.first_ready);
    }

    /// The account to open for where the client does not show which, and what decided it: the
    /// open server `guild`; else (Home, or a server several have) the account a channel was last
    /// opened as, else the one that has `last`, the server last open in this run. Where nothing
    /// says, the first `READY`'s: a guess, the client's own login coming before the others'.
    pub fn profile_account(
        &self,
        guild: Option<u64>,
        last: Option<u64>,
    ) -> Option<(u64, &'static str)> {
        if self.known_ids.len() <= 1 {
            return self.user_id.map(|id| (id, "the only account known"));
        }
        let shown = self.shown.map(|id| (id, "the last channel opened"));
        let holder = |g: Option<u64>| g.and_then(|g| self.account_at(None, Some(g)));
        let open = holder(guild).map(|id| match shown {
            Some((other, source)) if other == id => (id, source),
            _ => (id, "the open server"),
        });
        open.or(shown)
            .or_else(|| holder(last).map(|id| (id, "the last open server")))
            .or_else(|| self.first_ready.map(|id| (id, "the first login (a guess)")))
            .or_else(|| self.user_id.map(|id| (id, "the newest login")))
    }

    /// What a dispatch on `account`'s own connection says of the places it has.
    pub fn saw(&mut self, account: u64, t: &str, d: &Val) {
        if t == "READY" {
            self.places.remove(&account);
        }
        let places = self.places.entry(account).or_default();
        let id = d.id_at(&["id"]);
        match t {
            "READY" => {
                for g in d.get("guilds").map(Val::as_list).unwrap_or_default() {
                    places.guild(g);
                }
                places.channels(d, "private_channels");
            }
            "GUILD_CREATE" => places.guild(d),
            // `unavailable: true` is an outage, not a leave.
            "GUILD_DELETE" if d.get("unavailable").and_then(Val::as_bool) != Some(true) => {
                if let Some(id) = id {
                    places.guilds.remove(&id);
                    let guild_of = &self.channel_guild;
                    places.channels.retain(|c| guild_of.get(c) != Some(&id));
                }
            }
            "CHANNEL_CREATE" | "THREAD_CREATE" => places.channels.extend(id),
            "CHANNEL_DELETE" | "THREAD_DELETE" => {
                if let Some(id) = id {
                    places.channels.remove(&id);
                }
            }
            "THREAD_LIST_SYNC" => places.channels(d, "threads"),
            "MESSAGE_CREATE" => places.channels.extend(d.id_at(&["channel_id"])),
            _ => {}
        }
    }

    /// The client asked Discord for `route` as `account`: a request about a channel is made for
    /// the account that has it open, never for one that waits in the account switcher. Returns the
    /// channel when it was not this account's until now.
    pub fn asked(&mut self, account: u64, route: &str) -> Option<u64> {
        let route = route.trim_matches('/');
        if route == "auth/logout" {
            self.opened_by.retain(|_, by| *by != account);
            self.shown = self.shown.filter(|shown| *shown != account);
            self.places.remove(&account);
            return None;
        }
        let mut parts = route.split('/');
        if parts.next() != Some("channels") {
            return None;
        }
        let channel = parts.next()?.parse().ok()?;
        self.shown = Some(account);
        (self.opened_by.insert(channel, account) != Some(account)).then_some(channel)
    }

    /// The account that something the user did in `channel` (or, with none, in `guild`) belongs
    /// to: the one the client last asked about the channel as, else the one whose connection has
    /// the place. Where several do, or there is no place at all (a button, a settings page), the
    /// one a channel was last opened as; `None` when that says nothing either.
    pub fn account_at(&self, channel: Option<u64>, guild: Option<u64>) -> Option<u64> {
        if channel.is_none() && guild.is_none() {
            return self.shown;
        }
        if let Some(account) = channel.and_then(|c| self.opened_by.get(&c)) {
            return Some(*account);
        }
        // A server `READY` left partial has no channels there: its accounts count by the server.
        let guild = channel
            .and_then(|c| self.channel_guild.get(&c).copied())
            .or(guild);
        let mut having = self.places.iter().filter(|(_, p)| {
            channel.is_some_and(|c| p.channels.contains(&c))
                || guild.is_some_and(|g| p.guilds.contains(&g))
        });
        let first = *having.next()?.0;
        if having.next().is_none() {
            return Some(first);
        }
        self.shown.filter(|a| {
            self.places.get(a).is_some_and(|p| {
                channel.is_some_and(|c| p.channels.contains(&c))
                    || guild.is_some_and(|g| p.guilds.contains(&g))
            })
        })
    }

    /// [`Account::account_at`], else the account that last opened a channel, else the newest
    /// `READY`'s: for an event nothing says the account of.
    pub fn account_or_shown(&self, channel: Option<u64>, guild: Option<u64>) -> Option<u64> {
        self.account_at(channel, guild)
            .or(self.shown)
            .or(self.user_id)
    }

    /// After [`Account::saw`]: a server no account of the client has any more goes, with its
    /// channels, so servers joined and left do not add up. With several accounts it stays until
    /// each of them was seen to have its places.
    pub fn forget_left(&mut self, t: &str, d: &Val) {
        // `unavailable: true` is an outage, not a leave.
        if t != "GUILD_DELETE" || d.get("unavailable").and_then(Val::as_bool) == Some(true) {
            return;
        }
        let Some(id) = d.id_at(&["id"]) else { return };
        let told = |a: &u64| self.places.contains_key(a);
        if (self.known_ids.len() > 1 && !self.known_ids.iter().all(told))
            || self.places.values().any(|p| p.guilds.contains(&id))
        {
            return;
        }
        self.guild_emojis.remove(&id);
        let (guild_of, opened_by) = (&mut self.channel_guild, &mut self.opened_by);
        guild_of.retain(|channel, guild| {
            let left = *guild == id;
            if left {
                opened_by.remove(channel);
            }
            !left
        });
    }

    /// Update from a gateway dispatch, before plugins see it.
    pub fn track(&mut self, t: &str, d: &Val) {
        match t {
            "READY" => {
                if let Some(u) = d.get("user") {
                    self.user_id = u.id_at(&["id"]);
                    self.known_ids.extend(self.user_id);
                    if let Some(id) = self.user_id {
                        phoecord_core::message_facts::note_account(id);
                    }
                    self.first_ready = self.first_ready.or(self.user_id);
                    if let Some(id) = self.user_id {
                        self.locales.remove(&id);
                        if let Some(locale) = d
                            .str_at(&["user_settings", "locale"])
                            .or_else(|| u.str_at(&["locale"]))
                        {
                            self.locales.insert(id, locale.to_owned());
                        }
                    }
                    self.premium_type = u.at(&["premium_type"]).and_then(Val::as_i64).unwrap_or(0);
                }
                for g in d.get("guilds").map(Val::as_list).unwrap_or_default() {
                    self.guild(g);
                }
            }
            "GUILD_CREATE" | "GUILD_UPDATE" => self.guild(d),
            "GUILD_EMOJIS_UPDATE" => {
                if let Some(g) = d.id_at(&["guild_id"]) {
                    let ids = d.get("emojis").map(Val::as_list).unwrap_or_default();
                    self.guild_emojis
                        .insert(g, ids.iter().filter_map(|e| e.id_at(&["id"])).collect());
                }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_CREATE" | "THREAD_UPDATE"
            | "MESSAGE_CREATE" => {
                let cid = if t == "MESSAGE_CREATE" {
                    d.id_at(&["channel_id"])
                } else {
                    d.id_at(&["id"])
                };
                if let (Some(c), Some(g)) = (cid, d.id_at(&["guild_id"])) {
                    self.channel_guild.insert(c, g);
                }
            }
            "CHANNEL_DELETE" | "THREAD_DELETE" => {
                if let Some(c) = d.id_at(&["id"]) {
                    self.channel_guild.remove(&c);
                    self.opened_by.remove(&c);
                }
            }
            "THREAD_LIST_SYNC" => {
                let g = d.id_at(&["guild_id"]);
                for th in d.get("threads").map(Val::as_list).unwrap_or_default() {
                    if let (Some(c), Some(g)) =
                        (th.id_at(&["id"]), g.or_else(|| th.id_at(&["guild_id"])))
                    {
                        self.channel_guild.insert(c, g);
                    }
                }
            }
            "USER_UPDATE" if self.is_me(d.id_at(&["id"])) => {
                if let (Some(id), Some(locale)) = (self.user_id, d.str_at(&["locale"])) {
                    self.locales.insert(id, locale.to_owned());
                }
                if let Some(p) = d.at(&["premium_type"]).and_then(Val::as_i64) {
                    self.premium_type = p;
                }
            }
            _ => {}
        }
    }

    /// Remember things you did yourself, so notifications don't report your own actions.
    pub fn record_request(&mut self, method: &str, route: &str, body: Option<&Val>) {
        let seg: Vec<&str> = route.trim_matches('/').split('/').collect();
        let key = match (method, seg.as_slice()) {
            ("DELETE", ["users", "@me", "relationships", id]) => Some(format!("friend:{id}")),
            ("PUT", ["users", "@me", "relationships", id])
                if body.and_then(|b| b.at(&["type"])).and_then(Val::as_i64) == Some(2) =>
            {
                Some(format!("friend:{id}"))
            }
            ("DELETE", ["users", "@me", "guilds", id]) | ("DELETE", ["guilds", id]) => {
                Some(format!("guild:{id}"))
            }
            ("POST", ["guilds", id, "delete"]) => Some(format!("guild:{id}")),
            ("DELETE", ["channels", id]) => Some(format!("group:{id}")),
            _ => None,
        };
        if let Some(k) = key {
            self.self_actions.insert(k, Instant::now());
        }
        self.self_actions
            .retain(|_, t| t.elapsed() < Duration::from_secs(120));
    }

    pub fn did_myself(&self, key: &str) -> bool {
        self.self_actions
            .get(key)
            .is_some_and(|t| t.elapsed() < Duration::from_secs(60))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn j(s: &str) -> Val {
        Val::from_json(serde_json::from_str(s).unwrap())
    }

    #[test]
    fn learns_from_ready() {
        let mut a = Account::default();
        a.track(
            "READY",
            &j(r#"{"user":{"id":"1","username":"me","premium_type":0},
                  "guilds":[{"id":"10","properties":{"name":"Ember"},"emojis":[{"id":"100"}],"channels":[{"id":"11"}]}],
                  "private_channels":[{"id":"20","type":3,"name":"","recipients":[{"id":"2","username":"bo"}]}],
                  "relationships":[{"id":"3","type":1,"user":{"id":"3","username":"x","global_name":"Ex"}}]}"#),
        );
        assert!(a.is_me(Some(1)));
        assert_eq!(a.channel_guild.get(&11), Some(&10));
        assert!(a.guild_emojis[&10].contains(&100));
    }

    #[test]
    fn channels_that_are_gone_are_forgotten() {
        let mut a = Account::default();
        let mut tell = |account: u64, t: &str, d: &str| {
            let d = j(d);
            a.track(t, &d);
            a.saw(account, t, &d);
            a.forget_left(t, &d);
            (a.channel_guild.len(), a.guild_emojis.len())
        };
        let ready = |me: u64| {
            format!(
                r#"{{"user":{{"id":"{me}"}},"guilds":[{{"id":"10","emojis":[{{"id":"100"}}],"channels":[{{"id":"11"}}]}}]}}"#
            )
        };
        tell(1, "READY", &ready(1));
        for id in 1000..1100 {
            let d = format!(r#"{{"id":"{id}","guild_id":"10","type":11}}"#);
            assert_eq!(tell(1, "THREAD_CREATE", &d), (2, 1));
            assert_eq!(tell(1, "THREAD_DELETE", &d), (1, 1));
        }
        for id in 2000..2100 {
            let d =
                format!(r#"{{"id":"{id}","emojis":[{{"id":"5"}}],"channels":[{{"id":"1{id}"}}]}}"#);
            assert_eq!(tell(1, "GUILD_CREATE", &d), (2, 2));
            let gone = format!(r#"{{"id":"{id}"}}"#);
            assert_eq!(tell(1, "GUILD_DELETE", &gone), (1, 1));
        }
        // An outage is no leave, and a server another account still has stays known.
        let outage = r#"{"id":"10","unavailable":true}"#;
        assert_eq!(tell(1, "GUILD_DELETE", outage), (1, 1));
        tell(2, "READY", &ready(2));
        assert_eq!(tell(1, "GUILD_DELETE", r#"{"id":"10"}"#), (1, 1));
        assert_eq!(tell(2, "GUILD_DELETE", r#"{"id":"10"}"#), (0, 0));
    }

    #[test]
    fn a_place_belongs_to_the_account_that_has_it_or_opened_it() {
        let mut a = Account::default();
        let ready = |guilds: &str| j(&format!(r#"{{"guilds":[{guilds}]}}"#));
        let (own, both) = (
            r#"{"id":"10","channels":[{"id":"11"}]}"#,
            r#"{"id":"20","channels":[{"id":"21"},{"id":"22"}]}"#,
        );
        for (account, guilds) in [(1, format!("{own},{both}")), (2, both.to_string())] {
            a.track("READY", &ready(&guilds));
            a.saw(account, "READY", &ready(&guilds));
        }
        assert_eq!(a.account_at(Some(11), None), Some(1));
        assert_eq!(a.account_at(None, Some(10)), Some(1));
        assert_eq!(a.account_at(Some(21), None), None, "both have it");
        assert_eq!(a.account_at(Some(99), None), None, "nobody has it");
        assert_eq!(a.account_at(None, None), None);
        // A request that names no channel says nothing.
        a.asked(1, "/users/@me/settings");
        assert_eq!(a.account_at(Some(21), None), None);
        a.asked(1, "/channels/21/messages");
        assert_eq!(a.account_at(Some(21), None), Some(1));
        assert_eq!(a.account_at(Some(22), None), Some(1), "the one shown");
        assert_eq!(a.account_at(None, Some(20)), Some(1));
        a.asked(2, "/channels/22/messages");
        assert_eq!(a.account_at(Some(21), None), Some(1), "opened as the first");
        assert_eq!(a.account_at(Some(22), None), Some(2));
        assert_eq!(
            a.account_at(Some(11), None),
            Some(1),
            "the second has no 11"
        );
        // The first leaves the shared server.
        a.saw(1, "GUILD_DELETE", &j(r#"{"id":"20"}"#));
        assert_eq!(a.account_at(None, Some(20)), Some(2));
    }

    #[test]
    fn remembers_own_actions() {
        let mut a = Account::default();
        a.record_request("DELETE", "/users/@me/guilds/55", None);
        assert!(a.did_myself("guild:55"));
        assert!(!a.did_myself("guild:56"));
    }
}

#[cfg(test)]
mod token_tests {
    use super::token_user_id;

    #[test]
    fn a_user_token_names_its_account() {
        // base64("1219803151180370021"), then the usual dotted tail.
        assert_eq!(
            token_user_id("MTIxOTgwMzE1MTE4MDM3MDAyMQ.GabcDe.secretsecret"),
            Some(1219803151180370021)
        );
        assert_eq!(token_user_id("MTIz.x.y"), Some(123));
        assert_eq!(token_user_id(""), None);
        assert_eq!(token_user_id("not a token"), None);
        // Valid base64, but not digits.
        assert_eq!(token_user_id("aGVsbG8.x.y"), None);
    }
}
