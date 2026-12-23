//! UserMessagesPronouns: pronouns in chat, after the author's name (Vencord:
//! UserMessagesPronouns).
//!
//! Ported from Vencord `src/plugins/userMessagesPronouns/` (GPL-3.0-or-later, Copyright (c) 2025
//! Vendicated and contributors; authors Tyman, TheKodeToad, Ven and Elvyra). Vencord adds
//! "• pronouns" next to the timestamp of a message (or the name, in the compact layout), from
//! the author's Discord profile: the server profile's pronouns, else the global ones. Bots,
//! system messages and AutoMod actions get none, and `showSelf` leaves your own out.
//! `pronounsFormat` is `LOWERCASE` (default) or `CAPITALIZED`; newlines are removed.
//!
//! Here the plugin learns pronouns from the profiles the client itself loads
//! (`GET /users/{id}/profile`, with its `guild_id`), which is when Vencord's profile store has
//! them too, and which author wrote each message ([`shared_pronouns`]). It fetches no profile of
//! its own: one request per author in a busy channel would look like what it is. A UI hook in
//! the same process (task 2.4.13, P.10) draws "• pronouns" after the author's name in the
//! message's header: it finds the element with that name in the row ([`Pronouns::header_of`]
//! gives the names the author may be shown under, as the messages carried them). Where no such
//! element is found (a build that draws the header otherwise) it stays a muted line under the
//! message.

use crate::bounded::Bounded;
use phoecord_core::route::query_pairs;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// Vencord's `PronounsFormat.Lowercase` and `Capitalized`.
pub const FORMAT_LOWERCASE: &str = "LOWERCASE";
pub const FORMAT_CAPITALIZED: &str = "CAPITALIZED";

const MAX_MESSAGES: usize = 20_000;
const MAX_USERS: usize = 20_000;
/// Discord's message type for an AutoMod action.
const AUTO_MODERATION_ACTION: i64 = 24;
/// The longest pronouns kept (Discord allows 40).
const MAX_CHARS: usize = 80;

struct Notes {
    /// message -> (guild or 0, author); only messages that may show pronouns.
    authors: Bounded<u64, (u64, u64)>,
    global: Bounded<u64, String>,
    guild: Bounded<(u64, u64), String>,
    /// user -> (username, display name), as the messages carried them.
    names: Bounded<u64, (String, Option<String>)>,
    /// (guild, user) -> the nickname a message's `member` carried.
    nicks: Bounded<(u64, u64), String>,
    capitalized: bool,
    show_self: bool,
    /// Every account of the client.
    me: Vec<u64>,
}

pub struct Pronouns {
    notes: Mutex<Notes>,
}

impl Default for Pronouns {
    fn default() -> Self {
        Pronouns {
            notes: Mutex::new(Notes {
                authors: Bounded::new(MAX_MESSAGES),
                global: Bounded::new(MAX_USERS),
                guild: Bounded::new(MAX_USERS),
                names: Bounded::new(MAX_USERS),
                nicks: Bounded::new(MAX_USERS),
                capitalized: false,
                show_self: true,
                me: Vec::new(),
            }),
        }
    }
}

/// What the header of a message gets: the pronouns, after the author's name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Header {
    pub pronouns: String,
    /// The guild (0 outside one) and the author.
    pub guild: u64,
    pub author: u64,
    /// The names the client may show the author under: the nickname first, then the display
    /// name, then the username; each once.
    pub names: Vec<String>,
}

/// Vencord's `useFormattedPronouns`: newlines gone, then the format.
fn format(pronouns: &str, capitalized: bool) -> Option<String> {
    let cleaned: String = pronouns
        .trim()
        .chars()
        .filter(|c| *c != '\n' && *c != '\r')
        .take(MAX_CHARS)
        .collect();
    if cleaned.is_empty() {
        None
    } else if capitalized {
        Some(cleaned)
    } else {
        Some(cleaned.to_lowercase())
    }
}

impl Pronouns {
    fn lock(&self) -> MutexGuard<'_, Notes> {
        self.notes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The pronouns to show on `message`'s row, as the settings format them.
    pub fn of_message(&self, message: u64) -> Option<String> {
        let notes = self.lock();
        let (guild, author) = *notes.authors.get(&message)?;
        if !notes.show_self && notes.me.contains(&author) {
            return None;
        }
        let from_guild = (guild != 0)
            .then(|| notes.guild.get(&(guild, author)))
            .flatten()
            .and_then(|p| format(p, notes.capitalized));
        from_guild.or_else(|| {
            notes
                .global
                .get(&author)
                .and_then(|p| format(p, notes.capitalized))
        })
    }

    /// What `message`'s header gets; `None` when it shows no pronouns.
    pub fn header_of(&self, message: u64) -> Option<Header> {
        let pronouns = self.of_message(message)?;
        let notes = self.lock();
        let (guild, author) = *notes.authors.get(&message)?;
        let mut names: Vec<String> = Vec::new();
        let nick = (guild != 0)
            .then(|| notes.nicks.get(&(guild, author)))
            .flatten();
        let (user, global) = notes
            .names
            .get(&author)
            .map(|(u, g)| (Some(u), g.as_ref()))
            .unwrap_or((None, None));
        for name in [nick, global, user].into_iter().flatten() {
            if !name.is_empty() && !names.contains(name) {
                names.push(name.clone());
            }
        }
        Some(Header {
            pronouns,
            guild,
            author,
            names,
        })
    }

    fn named(
        &self,
        guild: u64,
        user: u64,
        username: &str,
        global: Option<&str>,
        nick: Option<&str>,
    ) {
        let mut notes = self.lock();
        if !username.is_empty() {
            notes
                .names
                .insert(user, (username.to_string(), global.map(str::to_string)));
        }
        if let (true, Some(nick)) = (guild != 0, nick) {
            notes.nicks.insert((guild, user), nick.to_string());
        }
    }

    fn configure(&self, capitalized: bool, show_self: bool, me: Vec<u64>) {
        let mut notes = self.lock();
        notes.capitalized = capitalized;
        notes.show_self = show_self;
        notes.me = me;
    }

    fn message(&self, id: u64, guild: u64, author: u64, shown: bool) {
        let mut notes = self.lock();
        if shown {
            notes.authors.insert(id, (guild, author));
        } else {
            notes.authors.remove(&id);
        }
    }

    fn profile(&self, user: u64, guild: Option<u64>, global: Option<&str>, local: Option<&str>) {
        let mut notes = self.lock();
        if let Some(text) = global {
            notes.global.insert(user, text.to_string());
        }
        if let (Some(guild), Some(text)) = (guild, local) {
            notes.guild.insert((guild, user), text.to_string());
        }
    }
}

/// The notes of the built-in plugin, which a UI hook in the same process reads.
pub fn shared_pronouns() -> Arc<Pronouns> {
    static SHARED: OnceLock<Arc<Pronouns>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct UserMessagesPronouns {
    manifest: Manifest,
    pronouns: Arc<Pronouns>,
}

impl UserMessagesPronouns {
    pub fn new() -> UserMessagesPronouns {
        UserMessagesPronouns::with_store(Arc::default())
    }

    /// A plugin that writes its notes to `pronouns`.
    pub fn with_store(pronouns: Arc<Pronouns>) -> UserMessagesPronouns {
        let mut manifest = Manifest::new(
            "user_messages_pronouns",
            "UserMessagesPronouns",
            env!("CARGO_PKG_VERSION"),
            "Adds pronouns to chat user messages",
        );
        manifest.layers = vec![phoecord_core::Layer::Ui];
        manifest.authors = vec![
            "Tyman".into(),
            "TheKodeToad".into(),
            "Ven".into(),
            "Elvyra".into(),
        ];
        // Vencord migrates this plugin's settings from `PronounDB`.
        manifest.vencord = Some("UserMessagesPronouns".into());
        UserMessagesPronouns { manifest, pronouns }
    }

    fn see(&self, host: &dyn Host, message: &Val, whole: bool) {
        let (Some(id), Some(author)) = (message.id_at(&["id"]), message.id_at(&["author", "id"]))
        else {
            // An edit may carry no author: it says nothing about who wrote the message.
            return;
        };
        let flag = |key| message.at(&["author", key]).and_then(Val::as_bool) == Some(true);
        let kind = message.at(&["type"]).and_then(Val::as_i64);
        let shown = !(flag("bot") || flag("system") || kind == Some(AUTO_MODERATION_ACTION));
        if !whole && message.at(&["type"]).is_none() && self.known(id) {
            return;
        }
        let guild = message
            .id_at(&["guild_id"])
            .or_else(|| {
                message
                    .id_at(&["channel_id"])
                    .and_then(|c| host.channel_guild(c))
            })
            .unwrap_or(0);
        self.pronouns.message(id, guild, author, shown);
        if let Some(username) = message.str_at(&["author", "username"]) {
            self.pronouns.named(
                guild,
                author,
                username,
                message.str_at(&["author", "global_name"]),
                message.str_at(&["member", "nick"]),
            );
        }
    }

    fn known(&self, id: u64) -> bool {
        self.pronouns.lock().authors.get(&id).is_some()
    }
}

impl Default for UserMessagesPronouns {
    fn default() -> Self {
        Self::new()
    }
}

/// `GET /channels/{id}/messages`: the history the client loads.
fn is_history(method: &str, route: &str) -> bool {
    let path = route.split('?').next().unwrap_or_default();
    let mut parts = path.trim_matches('/').split('/');
    method == "GET"
        && parts.next() == Some("channels")
        && parts.next().is_some()
        && parts.next() == Some("messages")
        && parts.next().is_none()
}

/// `GET /users/{id}/profile`: the user's id.
fn profile_of(method: &str, route: &str) -> Option<u64> {
    let path = route.split('?').next().unwrap_or_default();
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    match parts.as_slice() {
        ["users", id, "profile"] if method == "GET" => id.parse().ok(),
        _ => None,
    }
}

impl Plugin for UserMessagesPronouns {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => matches!(*name, "MESSAGE_CREATE" | "MESSAGE_UPDATE"),
            EventKind::RestResponse { method, route } => {
                is_history(method, route) || profile_of(method, route).is_some()
            }
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let format = host.setting("pronounsFormat");
        let show_self = host
            .setting("showSelf")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        self.pronouns.configure(
            format.as_ref().and_then(Val::as_str) == Some(FORMAT_CAPITALIZED),
            show_self,
            host.self_ids(),
        );
        match event {
            Event::RestResponse {
                method,
                route,
                status,
                body,
            } => {
                if is_history(method, route) {
                    body.as_list().iter().for_each(|m| self.see(host, m, true));
                } else if let (Some(user), 200) = (profile_of(method, route), status) {
                    let guild = host.request_query().and_then(|q| {
                        query_pairs(&q)
                            .into_iter()
                            .find(|(k, _)| k == "guild_id")
                            .and_then(|(_, v)| v.parse::<u64>().ok())
                    });
                    self.pronouns.profile(
                        user,
                        guild,
                        body.str_at(&["user_profile", "pronouns"]),
                        body.str_at(&["guild_member_profile", "pronouns"]),
                    );
                }
            }
            Event::Dispatch { name, payload, .. } => {
                if let Some(d) = payload.get("d") {
                    match name {
                        "MESSAGE_CREATE" => self.see(host, d, true),
                        "MESSAGE_UPDATE" => self.see(host, d, false),
                        _ => {}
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

    fn plugin() -> (UserMessagesPronouns, Arc<Pronouns>) {
        let store = Arc::new(Pronouns::default());
        (UserMessagesPronouns::with_store(store.clone()), store)
    }

    fn dispatch(p: &UserMessagesPronouns, h: &mut dyn Host, name: &str, d: &str) {
        let mut payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        assert!(p.wants(&EventKind::Dispatch { name }));
        p.on_event(
            h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
    }

    fn profile(p: &UserMessagesPronouns, h: &mut Cfg, user: u64, body: &str) {
        let route = format!("/users/{user}/profile");
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route: &route
        }));
        let mut body = j(body);
        p.on_event(
            h,
            Event::RestResponse {
                method: "GET",
                route: &route,
                status: 200,
                body: &mut body,
            },
        );
    }

    #[test]
    fn a_profiles_pronouns_show_lowercased_with_the_newlines_gone() {
        let (p, store) = plugin();
        let mut h = Cfg::default();
        dispatch(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"10","guild_id":"1","author":{"id":"7"}}"#,
        );
        assert_eq!(store.of_message(10), None);
        profile(&p, &mut h, 7, r#"{"user_profile":{"pronouns":"He/Him\n"}}"#);
        assert_eq!(store.of_message(10).as_deref(), Some("he/him"));
    }

    #[test]
    fn the_header_gets_the_names_the_author_may_be_shown_under() {
        let (p, store) = plugin();
        let mut h = Cfg::default();
        dispatch(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"10","guild_id":"1","author":{"id":"7","username":"bob","global_name":"Bob"},"member":{"nick":"Bobby"}}"#,
        );
        assert_eq!(store.header_of(10), None, "no pronouns yet");
        profile(&p, &mut h, 7, r#"{"user_profile":{"pronouns":"he/him"}}"#);
        let header = store.header_of(10).unwrap();
        assert_eq!(header.pronouns, "he/him");
        assert_eq!((header.guild, header.author), (1, 7));
        assert_eq!(header.names, ["Bobby", "Bob", "bob"]);
        // In a DM there is no nickname; a username equal to the display name is listed once.
        dispatch(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"11","author":{"id":"7","username":"bob","global_name":"bob"}}"#,
        );
        assert_eq!(store.header_of(11).unwrap().names, ["bob"]);
    }

    #[test]
    fn capitalized_keeps_the_case_and_a_server_profile_wins() {
        let (p, store) = plugin();
        let mut h = Cfg::default().with("pronounsFormat", Val::Str(FORMAT_CAPITALIZED.into()));
        dispatch(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"10","guild_id":"1","author":{"id":"7"}}"#,
        );
        profile(&p, &mut h, 7, r#"{"user_profile":{"pronouns":"He/Him"}}"#);
        h.query = Some("guild_id=1".into());
        profile(
            &p,
            &mut h,
            7,
            r#"{"user_profile":{"pronouns":"He/Him"},"guild_member_profile":{"pronouns":"They/Them"}}"#,
        );
        assert_eq!(store.of_message(10).as_deref(), Some("They/Them"));
        // Another server falls back to the global ones.
        dispatch(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"11","guild_id":"2","author":{"id":"7"}}"#,
        );
        assert_eq!(store.of_message(11).as_deref(), Some("He/Him"));
    }

    #[test]
    fn bots_system_messages_automod_and_yourself_get_none() {
        let (p, store) = plugin();
        let mut h = Cfg {
            me: Some(5),
            ..Cfg::default()
        }
        .with("showSelf", Val::Bool(false));
        for (id, d) in [
            (10, r#""author":{"id":"7","bot":true}"#),
            (11, r#""author":{"id":"7","system":true}"#),
            (12, r#""author":{"id":"7"},"type":24"#),
            (13, r#""author":{"id":"5"}"#),
            (14, r#""author":{"id":"7"}"#),
        ] {
            dispatch(
                &p,
                &mut h,
                "MESSAGE_CREATE",
                &format!(r#"{{"id":"{id}",{d}}}"#),
            );
        }
        profile(&p, &mut h, 7, r#"{"user_profile":{"pronouns":"she/her"}}"#);
        profile(&p, &mut h, 5, r#"{"user_profile":{"pronouns":"it/its"}}"#);
        let shown: Vec<u64> = (10..15)
            .filter(|id| store.of_message(*id).is_some())
            .collect();
        assert_eq!(shown, [14]);
        // With showSelf on, yourself too.
        let mut h = Cfg {
            me: Some(5),
            ..Cfg::default()
        };
        dispatch(&p, &mut h, "MESSAGE_UPDATE", r#"{"id":"13","content":"x"}"#);
        dispatch(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"15","author":{"id":"5"}}"#,
        );
        assert_eq!(store.of_message(15).as_deref(), Some("it/its"));
    }

    #[test]
    fn an_edit_without_an_author_keeps_what_was_noted_and_profile_routes_are_exact() {
        let (p, store) = plugin();
        let mut h = Cfg::default();
        dispatch(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"10","author":{"id":"7"}}"#,
        );
        profile(&p, &mut h, 7, r#"{"user_profile":{"pronouns":"she/her"}}"#);
        dispatch(
            &p,
            &mut h,
            "MESSAGE_UPDATE",
            r#"{"id":"10","content":"edited"}"#,
        );
        assert!(store.of_message(10).is_some());
        assert_eq!(
            profile_of("GET", "/users/7/profile?with_mutual_guilds=true"),
            Some(7)
        );
        assert_eq!(profile_of("POST", "/users/7/profile"), None);
        assert_eq!(profile_of("GET", "/users/7"), None);
        assert!(!is_history("GET", "/channels/1/messages/2"));
    }

    #[test]
    fn your_other_account_is_you_too() {
        let (p, store) = plugin();
        let mut h = crate::testutil::Rec::default().with("showSelf", Val::Bool(false));
        h.self_id = Some(7);
        h.other_accounts = vec![8];
        let message = |id: u64| format!(r#"{{"id":"{id}","guild_id":"1","author":{{"id":"7"}}}}"#);
        dispatch(&p, &mut h, "MESSAGE_CREATE", &message(10));
        store.profile(7, None, Some("they/them"), None);
        assert_eq!(store.of_message(10), None);
        // An event of the other account.
        (h.self_id, h.other_accounts) = (Some(8), vec![7]);
        dispatch(&p, &mut h, "MESSAGE_CREATE", &message(11));
        assert_eq!(store.of_message(10), None);
    }
}
