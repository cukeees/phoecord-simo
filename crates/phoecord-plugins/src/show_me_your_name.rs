//! ShowMeYourName: the username next to a nickname (Vencord: ShowMeYourName).
//!
//! Adapted from Vencord `src/plugins/showMeYourName/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2023 rini; authors Rini, TheKodeToad, rae). Vencord rewrites the author's name in a message
//! header as the username and, after it in a quieter style, the name shown (or the other way
//! round), when the two differ.
//!
//! Here the plugin rewrites the traffic instead of the client's drawing (task 2.3.13): in every
//! member object the gateway sends (servers, member lists and chunks, a message's author and its
//! mentions, typing), the nickname becomes the line [`text`] gives, e.g. `bob (Bobby)`. The client
//! then draws it wherever it shows that member's name, in chat, the member list and mentions. A
//! user with no nickname whose display name differs from the username gets one too, as Vencord
//! shows them. Your own member is left alone, and outside a server (DMs) nothing changes: there is
//! no member object there.
//!
//! The plugin reads the payload into [`shared_names`] first, so the model keeps the real names,
//! and marks each line it writes ([`Names::mark_ours`]) so no later reader takes it for one.
//!
//! **Never sent back.** The client fills a moderator's "Change Nickname" field with the nickname
//! it was given (recon #8, Nanda). So in `PATCH /guilds/{guild}/members/{user}` a `nick` the plugin
//! wrote is put back to the member's real one, or dropped from the request when that is not
//! known; a nickname the moderator typed goes out as it is.
//!
//! On Phoenix 0.1.0.2208 the name in a message header could not be rewritten where it is drawn
//! (`phoecord-recon` #8: the leaf was rewritten, the screen kept the old name), hence the traffic.
//!
//! Settings (`[plugins.show_me_your_name]`), as in Vencord: `mode` (`0` username then the name
//! shown, `1` the name shown then username, `2` username only, `3` the name shown only) and
//! `displayNames` (the display name instead of the username). Not ported: `inReplies` (replies
//! are not drawn by PhoeCord), `friendNicknames` and the streamer-mode shortening.

use crate::names::{Names, User, Who, shared_names};
use crate::state::{Members, dispatch_data_mut};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::Arc;

const PLUGIN_ID: &str = "show_me_your_name";

/// The order of the two names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Username, then the name shown (Vencord's default).
    #[default]
    UserNick,
    /// The name shown, then the username.
    NickUser,
    /// The username alone.
    User,
    /// The name shown alone.
    Nick,
}

impl Mode {
    fn from_val(v: Option<Val>) -> Mode {
        match v.as_ref().and_then(Val::as_i64) {
            Some(1) => Mode::NickUser,
            Some(2) => Mode::User,
            Some(3) => Mode::Nick,
            _ => Mode::UserNick,
        }
    }
}

/// The plugin's settings, as it last read them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub mode: Mode,
    /// The display name stands for the username.
    pub display_names: bool,
}

impl Options {
    pub fn read(host: &dyn Host) -> Options {
        Options {
            mode: Mode::from_val(host.setting("mode")),
            display_names: host
                .setting("displayNames")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        }
    }
}

/// A name as this plugin draws it: `first`, then `second` in a quieter style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameText {
    pub first: String,
    pub second: Option<String>,
}

impl NameText {
    /// One line of text: `first`, then `second` in brackets. A nickname has one style, so
    /// Vencord's quieter second name is written as `first (second)`.
    pub fn line(&self) -> String {
        match &self.second {
            Some(second) => format!("{} ({second})", self.first),
            None => self.first.clone(),
        }
    }
}

/// What to draw for `who`, as Vencord does: the two names only when they differ (case aside),
/// else the name shown (in every mode but [`Mode::User`]).
pub fn text(who: &Who, options: Options) -> NameText {
    let shown = who.shown();
    let user = if options.display_names {
        who.user
            .global_name
            .as_deref()
            .unwrap_or(&who.user.username)
    } else {
        &who.user.username
    };
    let same = shown.to_lowercase() == user.to_lowercase();
    let (first, second) = match options.mode {
        _ if same && options.mode != Mode::User => (shown, None),
        Mode::UserNick => (user, Some(shown)),
        Mode::NickUser => (shown, Some(user)),
        Mode::Nick => (shown, None),
        Mode::User => (user, None),
    };
    NameText {
        first: first.to_string(),
        second: second.map(str::to_string),
    }
}

/// The inverse of [`text`] for one user: whether `line` is a nickname this plugin writes for
/// them under `options`, and if so the member's real nickname (`Some(None)`: they have none).
/// `None` when `line` is not one of ours, so it is the member's own nickname as it stands.
///
/// A line only counts when writing the recovered name again gives exactly `line`, so a real
/// nickname that merely looks similar is left alone. Modes 0 and 1 are parsed back. Mode 3 writes
/// nothing, so there is nothing to undo. Mode 2 writes the username alone and loses the real
/// nickname: that line stands for "no nickname".
pub fn unrender(user: &User, options: Options, line: &str) -> Option<Option<String>> {
    let name = if options.display_names {
        user.global_name.as_deref().unwrap_or(&user.username)
    } else {
        &user.username
    };
    let inner = match options.mode {
        Mode::Nick => return None,
        Mode::User => return (line == name).then_some(None),
        Mode::UserNick => line.strip_prefix(&format!("{name} ("))?.strip_suffix(')')?,
        Mode::NickUser => line.strip_suffix(&format!(" ({name})"))?,
    };
    if inner.is_empty() {
        return None;
    }
    // No nickname first: the inner name may just as well be the display name.
    [None, Some(inner.to_string())].into_iter().find(|real| {
        let who = Who {
            user: user.clone(),
            nick: real.clone(),
        };
        text(&who, options).line() == line
    })
}

pub struct ShowMeYourName {
    manifest: Manifest,
    names: Arc<Names>,
    /// Running in the loader behind a proxy that already rewrote the traffic (task 2.4.28): the
    /// plugin undoes its own lines for the names model and never rewrites.
    observing: bool,
}

impl ShowMeYourName {
    pub fn new() -> ShowMeYourName {
        ShowMeYourName::with_model(shared_names())
    }

    /// The plugin as the loader's observer runs it behind a proxy (task 2.4.28). The client's
    /// traffic already has the plugin's lines in it, so it recovers the real nicknames (in the
    /// payload, for the plugins after it, and in the model) and rewrites nothing.
    pub fn observer() -> ShowMeYourName {
        ShowMeYourName {
            observing: true,
            ..ShowMeYourName::new()
        }
    }

    /// The plugin, keeping what it learns in `names`.
    pub fn with_model(names: Arc<Names>) -> ShowMeYourName {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ShowMeYourName",
            env!("CARGO_PKG_VERSION"),
            "Show usernames next to nicknames",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Rini".into(), "TheKodeToad".into(), "rae".into()];
        m.vencord = Some("ShowMeYourName".into());
        ShowMeYourName {
            manifest: m,
            names,
            observing: false,
        }
    }
}

impl Default for ShowMeYourName {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ShowMeYourName {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => crate::state::is_one_of(name, crate::names::EVENTS),
            EventKind::RestRequest { method, route } => member_patch(method, route).is_some(),
            // The client's member store also takes members from REST answers; the observer sits
            // behind a proxy that already rewrote them.
            EventKind::RestResponse { method, route } => {
                !self.observing && rest_shape(method, route).is_some()
            }
            _ => false,
        }
    }

    /// The names come from the gateway: without this the loader never decodes it and the
    /// model stays empty.
    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let (name, payload) = match event {
            Event::Dispatch { name, payload, .. } => (name, payload),
            Event::RestRequest {
                method,
                route,
                body: Some(body),
            } if !self.observing => {
                return match member_patch(method, route) {
                    Some((guild, user)) if self.unwrite(guild, user, body) => Verdict::Changed,
                    _ => Verdict::Pass,
                };
            }
            Event::RestResponse {
                method,
                route,
                status: 200,
                body,
            } if !self.observing => {
                let Some(shape) = rest_shape(method, route) else {
                    return Verdict::Pass;
                };
                let options = Options::read(host);
                self.names.set_show_me_your_name(options);
                let guild = shape
                    .guild
                    .or_else(|| host.request_query().and_then(|q| query_guild(&q)));
                self.learn_rest(shape.kind, guild, body);
                return if self.rename_rest(shape.kind, body, options, host.self_id()) {
                    Verdict::Changed
                } else {
                    Verdict::Pass
                };
            }
            _ => return Verdict::Pass,
        };
        let options = Options::read(host);
        self.names.set_show_me_your_name(options);
        if self.observing {
            self.restore(name, payload, options, host.self_id());
            self.names.observe(name, payload);
            // The verdict is thrown away by the observer; nothing is rewritten.
            return Verdict::Pass;
        }
        // The real names first: the model must not learn the lines written below.
        self.names.observe(name, payload);
        if self.rename(name, payload, options, host.self_id()) {
            Verdict::Changed
        } else {
            Verdict::Pass
        }
    }
}

/// `PATCH /guilds/{guild}/members/{user}`, a member changed by a moderator (not `@me`): the
/// server and the user.
fn member_patch(method: &str, route: &str) -> Option<(u64, u64)> {
    let path = route.split('?').next().unwrap_or(route);
    let seg: Vec<&str> = path.trim_matches('/').split('/').collect();
    match (method, seg.as_slice()) {
        ("PATCH", ["guilds", guild, "members", user]) => {
            Some((guild.parse().ok()?, user.parse().ok()?))
        }
        _ => None,
    }
}

/// Which REST answers carry member objects, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RestKind {
    /// `GET /guilds/{g}/members/{u}`: the answer is a member.
    Member,
    /// `GET /guilds/{g}/members` and `.../members/search`: a list of members.
    Members,
    /// `POST /guilds/{g}/members-search`: `members: [{ member }]`.
    MembersSearch,
    /// `GET /users/{u}/profile?guild_id=`: the profile popout, its `guild_member`.
    Profile,
    /// `GET /channels/{c}/messages` and pins: a list of messages.
    Messages,
    /// `GET /channels/{c}/messages/{m}`: one message.
    Message,
    /// `GET /channels/{c}/messages/search`, `/guilds/{g}/messages/search`:
    /// `messages: [[message, ...]]`.
    Search,
    /// `GET /channels/{c}/messages/pins`: `items: [{ message }]`.
    PinItems,
}

pub(crate) struct RestShape {
    pub(crate) kind: RestKind,
    /// The server, when the route names it.
    pub(crate) guild: Option<u64>,
}

pub(crate) fn rest_shape(method: &str, route: &str) -> Option<RestShape> {
    let path = route.split('?').next().unwrap_or(route);
    let seg: Vec<&str> = path.trim_matches('/').split('/').collect();
    let num = |s: &str| s.parse::<u64>().ok();
    let (kind, guild) = match (method, seg.as_slice()) {
        ("GET", ["guilds", g, "members"]) => (RestKind::Members, num(g)),
        ("GET", ["guilds", g, "members", "search"]) => (RestKind::Members, num(g)),
        ("GET", ["guilds", g, "members", u]) if num(u).is_some() => (RestKind::Member, num(g)),
        ("POST", ["guilds", g, "members-search"]) => (RestKind::MembersSearch, num(g)),
        ("GET", ["users", u, "profile"]) if num(u).is_some() => (RestKind::Profile, None),
        ("GET", ["channels", _, "messages"]) => (RestKind::Messages, None),
        ("GET", ["channels", _, "pins"]) => (RestKind::Messages, None),
        ("GET", ["channels", _, "messages", "pins"]) => (RestKind::PinItems, None),
        ("GET", ["channels", _, "messages", "search"]) => (RestKind::Search, None),
        ("GET", ["guilds", g, "messages", "search"]) => (RestKind::Search, num(g)),
        ("GET", ["channels", _, "messages", m]) if num(m).is_some() => (RestKind::Message, None),
        _ => return None,
    };
    Some(RestShape { kind, guild })
}

/// Calls `f` for every member object of a REST answer of `kind`, with the user object it belongs
/// to when it has none of its own. EditUsers walks the same answers.
pub(crate) fn rest_members_mut(
    kind: RestKind,
    body: &mut Val,
    f: &mut dyn FnMut(Option<&Val>, &mut Val),
) {
    fn list<'a>(v: &'a mut Val, key: &str) -> &'a mut [Val] {
        match v.get_mut(key).and_then(Val::as_list_mut) {
            Some(l) => l.as_mut_slice(),
            None => &mut [],
        }
    }
    match kind {
        RestKind::Member => f(None, body),
        RestKind::Members => {
            for m in body.as_list_mut().into_iter().flatten() {
                f(None, m);
            }
        }
        RestKind::MembersSearch => {
            for item in list(body, "members") {
                let target = match item.get_mut("member") {
                    Some(m) => m,
                    None => item,
                };
                f(None, target);
            }
        }
        RestKind::Profile => {
            let owner = body.get("user").cloned();
            if let Some(m) = body.get_mut("guild_member") {
                f(owner.as_ref(), m);
            }
        }
        RestKind::Messages => {
            for m in body.as_list_mut().into_iter().flatten() {
                message_members_mut(m, f);
            }
        }
        RestKind::Message => message_members_mut(body, f),
        RestKind::Search => {
            for group in list(body, "messages") {
                for m in group.as_list_mut().into_iter().flatten() {
                    message_members_mut(m, f);
                }
            }
        }
        RestKind::PinItems => {
            for item in list(body, "items") {
                if let Some(m) = item.get_mut("message") {
                    message_members_mut(m, f);
                }
            }
        }
    }
}

/// A message object (REST): its author's member, its mentions' members and those of the message
/// it replies to.
fn message_members_mut(msg: &mut Val, f: &mut dyn FnMut(Option<&Val>, &mut Val)) {
    let author = msg.get("author").cloned();
    if let Some(m) = msg.get_mut("member") {
        f(author.as_ref(), m);
    }
    for mention in msg
        .get_mut("mentions")
        .and_then(Val::as_list_mut)
        .into_iter()
        .flatten()
    {
        let user = mention.clone();
        if let Some(m) = mention.get_mut("member") {
            f(Some(&user), m);
        }
    }
    if let Some(r) = msg.get_mut("referenced_message") {
        message_members_mut(r, f);
    }
}

/// `guild_id` of a query string.
pub(crate) fn query_guild(query: &str) -> Option<u64> {
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix("guild_id="))
        .and_then(|v| v.parse().ok())
}

impl ShowMeYourName {
    /// Puts back the real nickname in a member `PATCH` whose `nick` is one this plugin wrote, or
    /// drops `nick` when the real one is not known. Whether the body changed.
    fn unwrite(&self, guild: u64, user: u64, body: &mut Val) -> bool {
        let Some(nick) = body.str_at(&["nick"]) else {
            return false;
        };
        if !self.names.is_ours(nick) {
            return false;
        }
        match self.names.real_nick(guild, user) {
            Some(real) => body.set("nick", real.map_or(Val::Null, Val::Str)),
            None => {
                if let Val::Map(m) = body {
                    m.retain(|(k, _)| !matches!(k, Val::Str(k) | Val::Atom(k) if k == "nick"));
                }
            }
        }
        true
    }

    /// Puts the real nickname back in every member of the dispatch whose nickname is a line this
    /// plugin wrote ([`unrender`]), the inverse of [`ShowMeYourName::rename`]. Your own member was
    /// never written.
    fn restore(&self, name: &str, payload: &mut Val, options: Options, me: Option<u64>) {
        Members::each_mut(name, dispatch_data_mut(payload), |_, owner, member| {
            let user = member.get("user").or(owner);
            let id = user
                .and_then(|u| u.id_at(&["id"]))
                .or_else(|| member.id_at(&["user_id"]));
            let Some(id) = id.filter(|&id| Some(id) != me) else {
                return;
            };
            let known = user
                .and_then(|u| u.str_at(&["username"]))
                .filter(|s| !s.is_empty())
                .map(|username| User {
                    username: username.to_string(),
                    global_name: user
                        .and_then(|u| u.str_at(&["global_name"]))
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                });
            let Some(user) = known.or_else(|| self.names.who(None, id).map(|w| w.user)) else {
                return;
            };
            let Some(line) = member.str_at(&["nick"]).filter(|s| !s.is_empty()) else {
                return;
            };
            if let Some(real) = unrender(&user, options, line) {
                member.set("nick", real.map_or(Val::Null, Val::Str));
            }
        });
    }

    /// Writes the line [`text`] gives as the nickname of every member in the dispatch, but `me`.
    /// Whether anything changed.
    fn rename(&self, name: &str, payload: &mut Val, options: Options, me: Option<u64>) -> bool {
        let mut changed = false;
        Members::each_mut(name, dispatch_data_mut(payload), |_, owner, member| {
            changed |= self.rename_member(owner, member, options, me);
        });
        changed
    }

    /// The model learns the real nicknames of the members in a REST answer, before they are
    /// written over. `guild` is the server the route or its query names.
    fn learn_rest(&self, kind: RestKind, guild: Option<u64>, body: &Val) {
        let Some(guild) = guild else {
            return;
        };
        let learn = |m: &Val| {
            let mut m = m.clone();
            m.set("guild_id", Val::Str(guild.to_string()));
            self.names.observe("GUILD_MEMBER_UPDATE", &m);
        };
        match kind {
            RestKind::Member => learn(body),
            RestKind::Members => body.as_list().iter().for_each(learn),
            RestKind::MembersSearch => {
                for item in body.get("members").map(Val::as_list).unwrap_or(&[]) {
                    learn(item.get("member").unwrap_or(item));
                }
            }
            RestKind::Profile => {
                if let Some(m) = body.get("guild_member") {
                    learn(m);
                }
            }
            _ => {}
        }
    }

    /// [`ShowMeYourName::rename`] for a REST answer. Whether anything changed.
    fn rename_rest(
        &self,
        kind: RestKind,
        body: &mut Val,
        options: Options,
        me: Option<u64>,
    ) -> bool {
        let mut changed = false;
        rest_members_mut(kind, body, &mut |owner, member| {
            changed |= self.rename_member(owner, member, options, me);
        });
        changed
    }

    /// Writes the line [`text`] gives as the nickname of one member object, unless it is `me`'s.
    /// `owner` is the user object the member belongs to when it has none of its own.
    fn rename_member(
        &self,
        owner: Option<&Val>,
        member: &mut Val,
        options: Options,
        me: Option<u64>,
    ) -> bool {
        let user = member.get("user").or(owner);
        let id = user
            .and_then(|u| u.id_at(&["id"]))
            .or_else(|| member.id_at(&["user_id"]));
        let Some(id) = id.filter(|&id| Some(id) != me) else {
            return false;
        };
        let known = user
            .and_then(|u| u.str_at(&["username"]))
            .filter(|s| !s.is_empty())
            .map(|username| User {
                username: username.to_string(),
                global_name: user
                    .and_then(|u| u.str_at(&["global_name"]))
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            });
        let Some(user) = known.or_else(|| self.names.who(None, id).map(|w| w.user)) else {
            return false;
        };
        let nick = member
            .str_at(&["nick"])
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        // A payload seen twice (the client may hand one dispatch on) is already written.
        if nick.as_deref().is_some_and(|n| self.names.is_ours(n)) {
            return false;
        }
        let who = Who { user, nick };
        let line = text(&who, options).line();
        if line == who.shown() {
            return false;
        }
        self.names.mark_ours(&line);
        member.set("nick", Val::Str(line));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, j};

    fn who(username: &str, global: Option<&str>, nick: Option<&str>) -> Who {
        Who {
            user: User {
                username: username.into(),
                global_name: global.map(str::to_string),
            },
            nick: nick.map(str::to_string),
        }
    }

    fn opts(mode: Mode, display_names: bool) -> Options {
        Options {
            mode,
            display_names,
        }
    }

    #[test]
    fn the_two_names_in_the_order_of_the_mode() {
        let w = who("bob", Some("Bob B"), Some("Bobby"));
        let t = text(&w, opts(Mode::UserNick, false));
        assert_eq!(
            (t.first.as_str(), t.second.as_deref()),
            ("bob", Some("Bobby"))
        );
        let t = text(&w, opts(Mode::NickUser, false));
        assert_eq!(
            (t.first.as_str(), t.second.as_deref()),
            ("Bobby", Some("bob"))
        );
        let t = text(&w, opts(Mode::User, false));
        assert_eq!((t.first.as_str(), t.second), ("bob", None));
        let t = text(&w, opts(Mode::NickUser, true));
        assert_eq!(t.second.as_deref(), Some("Bob B"));
    }

    #[test]
    fn one_name_when_both_are_the_same_case_aside() {
        let w = who("bob", None, Some("Bob"));
        let t = text(&w, opts(Mode::UserNick, false));
        assert_eq!(
            (t.first.as_str(), t.second),
            ("Bob", None),
            "the name shown"
        );
        let t = text(&w, opts(Mode::User, false));
        assert_eq!((t.first.as_str(), t.second), ("bob", None));
        let t = text(&who("bob", None, Some("Bobby")), opts(Mode::Nick, false));
        assert_eq!((t.first.as_str(), t.second), ("Bobby", None));
    }

    #[test]
    fn the_settings_are_read_and_kept_in_the_model() {
        let names = Arc::new(Names::default());
        let plugin = ShowMeYourName::with_model(names.clone());
        let mut host = crate::testutil::Cfg::default()
            .with("mode", Val::Int(1))
            .with("displayNames", Val::Bool(true));
        let mut payload = crate::testutil::j(r#"{"user":{"id":"1","username":"me"}}"#);
        let mut extra = Vec::new();
        plugin.on_event(
            &mut host,
            Event::Dispatch {
                name: "READY",
                payload: &mut payload,
                extra: &mut extra,
            },
        );
        assert_eq!(names.show_me_your_name(), Some(opts(Mode::NickUser, true)));
    }

    const G: u64 = 100_000_000_000_000_001;
    const ME: u64 = 200_000_000_000_000_001;
    const BOB: u64 = 200_000_000_000_000_002;
    const KVI: u64 = 200_000_000_000_000_003;

    fn send(
        plugin: &ShowMeYourName,
        host: &mut crate::testutil::Cfg,
        name: &str,
        payload: &mut Val,
    ) -> Verdict {
        let mut extra = Vec::new();
        plugin.on_event(
            host,
            Event::Dispatch {
                name,
                payload,
                extra: &mut extra,
            },
        )
    }

    fn host() -> crate::testutil::Cfg {
        crate::testutil::Cfg {
            me: Some(ME),
            ..Default::default()
        }
    }

    fn nick(v: &Val, path: &[&str]) -> Option<String> {
        v.str_at(path).map(str::to_string)
    }

    #[test]
    fn a_message_author_and_a_mention_get_both_names_as_their_nickname() {
        let names = Arc::new(Names::default());
        let plugin = ShowMeYourName::with_model(names.clone());
        let mut host = host();
        let mut d = crate::testutil::j(&format!(
            r#"{{"guild_id":"{G}","author":{{"id":"{KVI}","username":"ra7air","global_name":"Kviirz"}},
               "member":{{"nick":null,"roles":[]}},
               "mentions":[{{"id":"{BOB}","username":"bob","member":{{"nick":"Bobby","roles":[]}}}}]}}"#
        ));
        assert_eq!(
            send(&plugin, &mut host, "MESSAGE_CREATE", &mut d),
            Verdict::Changed
        );
        assert_eq!(
            nick(&d, &["member", "nick"]).as_deref(),
            Some("ra7air (Kviirz)")
        );
        let mention = &d.get("mentions").unwrap().as_list()[0];
        assert_eq!(
            nick(mention, &["member", "nick"]).as_deref(),
            Some("bob (Bobby)")
        );
        // The model keeps the real names.
        assert_eq!(names.who(Some(G), KVI).unwrap().nick, None);
        assert_eq!(
            names.who(Some(G), BOB).unwrap().nick.as_deref(),
            Some("Bobby")
        );
    }

    #[test]
    fn the_member_list_is_renamed_but_not_me_nor_a_name_that_is_the_same() {
        let plugin = ShowMeYourName::with_model(Arc::new(Names::default()));
        let mut host = host();
        let mut d = crate::testutil::j(&format!(
            r#"{{"guild_id":"{G}","ops":[{{"op":"SYNC","items":[
                 {{"group":{{"id":"online"}}}},
                 {{"member":{{"user":{{"id":"{BOB}","username":"bob"}},"nick":"Bobby"}}}},
                 {{"member":{{"user":{{"id":"{ME}","username":"me"}},"nick":"Myself"}}}},
                 {{"member":{{"user":{{"id":"{KVI}","username":"ra7air"}},"nick":"RA7AIR"}}}}]}},
               {{"op":"UPDATE","item":{{"member":{{"user":{{"id":"{BOB}","username":"bob"}},"nick":"Bob2"}}}}}}]}}"#
        ));
        assert_eq!(
            send(&plugin, &mut host, "GUILD_MEMBER_LIST_UPDATE", &mut d),
            Verdict::Changed
        );
        let ops = d.get("ops").unwrap().as_list();
        let items = ops[0].get("items").unwrap().as_list();
        assert_eq!(
            nick(&items[1], &["member", "nick"]).as_deref(),
            Some("bob (Bobby)")
        );
        assert_eq!(
            nick(&items[2], &["member", "nick"]).as_deref(),
            Some("Myself"),
            "me"
        );
        assert_eq!(
            nick(&items[3], &["member", "nick"]).as_deref(),
            Some("RA7AIR"),
            "the same, case aside"
        );
        assert_eq!(
            nick(&ops[1], &["item", "member", "nick"]).as_deref(),
            Some("bob (Bob2)")
        );
    }

    #[test]
    fn a_payload_seen_twice_and_a_later_reader_are_not_fooled() {
        let names = Arc::new(Names::default());
        let plugin = ShowMeYourName::with_model(names.clone());
        let mut host = host();
        let mut d = crate::testutil::j(&format!(
            r#"{{"guild_id":"{G}","user":{{"id":"{BOB}","username":"bob"}},"nick":"Bobby","roles":[]}}"#
        ));
        assert_eq!(
            send(&plugin, &mut host, "GUILD_MEMBER_UPDATE", &mut d),
            Verdict::Changed
        );
        assert_eq!(nick(&d, &["nick"]).as_deref(), Some("bob (Bobby)"));
        // The same payload again: left as it is.
        assert_eq!(
            send(&plugin, &mut host, "GUILD_MEMBER_UPDATE", &mut d),
            Verdict::Pass
        );
        assert_eq!(nick(&d, &["nick"]).as_deref(), Some("bob (Bobby)"));
        // Another name plugin reading it after: the model still has the real nickname.
        names.observe("GUILD_MEMBER_UPDATE", &d);
        assert_eq!(
            names.who(Some(G), BOB).unwrap().nick.as_deref(),
            Some("Bobby")
        );
    }

    #[test]
    fn a_member_without_its_user_is_named_from_the_model_and_a_dm_is_left() {
        let names = Arc::new(Names::default());
        let plugin = ShowMeYourName::with_model(names.clone());
        let mut host = host();
        names.observe(
            "GUILD_CREATE",
            &crate::testutil::j(&format!(
                r#"{{"id":"{G}","owner_id":"1","roles":[],
                   "members":[{{"user":{{"id":"{BOB}","username":"bob"}},"nick":"Bobby","roles":[]}}]}}"#
            )),
        );
        let mut d = crate::testutil::j(&format!(
            r#"{{"guild_id":"{G}","user_id":"{BOB}","member":{{"nick":"Bobby","roles":[]}}}}"#
        ));
        assert_eq!(
            send(&plugin, &mut host, "TYPING_START", &mut d),
            Verdict::Changed
        );
        assert_eq!(
            nick(&d, &["member", "nick"]).as_deref(),
            Some("bob (Bobby)")
        );
        let mut dm = crate::testutil::j(&format!(
            r#"{{"author":{{"id":"{KVI}","username":"ra7air","global_name":"Kviirz"}}}}"#
        ));
        assert_eq!(
            send(&plugin, &mut host, "MESSAGE_CREATE", &mut dm),
            Verdict::Pass
        );
    }

    fn patch(plugin: &ShowMeYourName, route: &str, body: &mut Val) -> Verdict {
        let mut host = host();
        plugin.on_event(
            &mut host,
            Event::RestRequest {
                method: "PATCH",
                route,
                body: Some(body),
            },
        )
    }

    #[test]
    fn a_written_nickname_is_never_saved_to_the_server() {
        let names = Arc::new(Names::default());
        let plugin = ShowMeYourName::with_model(names.clone());
        let mut host = host();
        let mut d = crate::testutil::j(&format!(
            r#"{{"guild_id":"{G}","members":[
                 {{"user":{{"id":"{BOB}","username":"bob"}},"nick":"Bobby","roles":[]}},
                 {{"user":{{"id":"{KVI}","username":"ra7air","global_name":"Kviirz"}},"nick":null,"roles":[]}}]}}"#
        ));
        assert_eq!(
            send(&plugin, &mut host, "GUILD_MEMBERS_CHUNK", &mut d),
            Verdict::Changed
        );
        let route = |u: u64| format!("/guilds/{G}/members/{u}");
        assert!(plugin.wants(&EventKind::RestRequest {
            method: "PATCH",
            route: &route(BOB)
        }));
        assert!(!plugin.wants(&EventKind::RestRequest {
            method: "PATCH",
            route: &format!("/guilds/{G}/members/@me")
        }));
        assert!(!plugin.wants(&EventKind::RestRequest {
            method: "GET",
            route: &route(BOB)
        }));

        // Saved as the client filled it: the real nickname goes out.
        let mut body = crate::testutil::j(r#"{"nick":"bob (Bobby)","roles":["1"]}"#);
        assert_eq!(patch(&plugin, &route(BOB), &mut body), Verdict::Changed);
        assert_eq!(body.str_at(&["nick"]), Some("Bobby"));
        assert!(body.get("roles").is_some());
        // No nickname of their own: none goes out.
        let mut body = crate::testutil::j(r#"{"nick":"ra7air (Kviirz)"}"#);
        assert_eq!(patch(&plugin, &route(KVI), &mut body), Verdict::Changed);
        assert_eq!(body.get("nick"), Some(&Val::Null));
        // A nickname the moderator typed goes out as it is.
        let mut body = crate::testutil::j(r#"{"nick":"Robert"}"#);
        assert_eq!(patch(&plugin, &route(BOB), &mut body), Verdict::Pass);
        assert_eq!(body.str_at(&["nick"]), Some("Robert"));
        // A member the model does not know: the written nickname is dropped, nothing else.
        let mut body = crate::testutil::j(r#"{"nick":"bob (Bobby)","mute":true}"#);
        assert_eq!(
            patch(&plugin, &format!("/guilds/{G}/members/999"), &mut body),
            Verdict::Changed
        );
        assert_eq!(body.get("nick"), None);
        assert_eq!(body.get("mute").and_then(Val::as_bool), Some(true));
    }

    fn answer(
        plugin: &ShowMeYourName,
        method: &str,
        route: &str,
        query: Option<&str>,
        body: &mut Val,
    ) -> Verdict {
        let mut host = Cfg {
            me: Some(ME),
            query: query.map(str::to_string),
            ..Default::default()
        };
        assert!(plugin.wants(&EventKind::RestResponse { method, route }));
        plugin.on_event(
            &mut host,
            Event::RestResponse {
                method,
                route,
                status: 200,
                body,
            },
        )
    }

    #[test]
    fn the_profile_popout_keeps_the_line_and_the_model_the_real_nickname() {
        let names = Arc::new(Names::default());
        let plugin = ShowMeYourName::with_model(names.clone());
        let mut body = j(&format!(
            r#"{{"user":{{"id":"{BOB}","username":"bob","global_name":"Bob B"}},
               "user_profile":{{"bio":"hi"}},
               "guild_member":{{"user":{{"id":"{BOB}","username":"bob","global_name":"Bob B"}},
                 "nick":"Bobby","roles":["1"],"joined_at":"2024-01-01T00:00:00+00:00"}},
               "guild_member_profile":{{"guild_id":"{G}"}}}}"#
        ));
        let q = format!("with_mutual_guilds=true&guild_id={G}");
        assert_eq!(
            answer(
                &plugin,
                "GET",
                &format!("/users/{BOB}/profile"),
                Some(&q),
                &mut body
            ),
            Verdict::Changed
        );
        assert_eq!(
            nick(&body, &["guild_member", "nick"]).as_deref(),
            Some("bob (Bobby)")
        );
        assert_eq!(body.str_at(&["guild_member", "roles"]), None);
        assert_eq!(
            names.who(Some(G), BOB).unwrap().nick.as_deref(),
            Some("Bobby")
        );
        // A nickname-less member whose display name differs gets one too.
        let mut none = j(&format!(
            r#"{{"user":{{"id":"{KVI}","username":"ra7air","global_name":"Kviirz"}},
               "guild_member":{{"nick":null,"roles":[]}}}}"#
        ));
        assert_eq!(
            answer(
                &plugin,
                "GET",
                &format!("/users/{KVI}/profile"),
                None,
                &mut none
            ),
            Verdict::Changed
        );
        assert_eq!(
            nick(&none, &["guild_member", "nick"]).as_deref(),
            Some("ra7air (Kviirz)")
        );
        // Without a server (a plain profile) and my own profile: nothing.
        let mut plain = j(&format!(
            r#"{{"user":{{"id":"{BOB}","username":"bob"}},"user_profile":{{"bio":"x"}}}}"#
        ));
        assert_eq!(
            answer(
                &plugin,
                "GET",
                &format!("/users/{BOB}/profile"),
                None,
                &mut plain
            ),
            Verdict::Pass
        );
        let mut mine = j(&format!(
            r#"{{"user":{{"id":"{ME}","username":"me"}},"guild_member":{{"nick":"Mine"}}}}"#
        ));
        assert_eq!(
            answer(
                &plugin,
                "GET",
                &format!("/users/{ME}/profile"),
                None,
                &mut mine
            ),
            Verdict::Pass
        );
    }

    #[test]
    fn one_member_and_member_lists_over_rest_are_renamed() {
        let plugin = ShowMeYourName::with_model(Arc::new(Names::default()));
        let member = |id: u64, name: &str, nick: &str| {
            format!(r#"{{"user":{{"id":"{id}","username":"{name}"}},"nick":"{nick}","roles":[]}}"#)
        };
        let mut one = j(&member(BOB, "bob", "Bobby"));
        answer(
            &plugin,
            "GET",
            &format!("/guilds/{G}/members/{BOB}"),
            None,
            &mut one,
        );
        assert_eq!(nick(&one, &["nick"]).as_deref(), Some("bob (Bobby)"));

        let mut list = j(&format!(
            "[{},{}]",
            member(BOB, "bob", "Bobby"),
            member(ME, "me", "Mine")
        ));
        answer(
            &plugin,
            "GET",
            &format!("/guilds/{G}/members/search"),
            Some("query=bo&limit=10"),
            &mut list,
        );
        let l = list.as_list();
        assert_eq!(nick(&l[0], &["nick"]).as_deref(), Some("bob (Bobby)"));
        assert_eq!(nick(&l[1], &["nick"]).as_deref(), Some("Mine"), "me");

        let mut found = j(&format!(
            r#"{{"guild_id":"{G}","members":[{{"member":{},"join_source_type":0}}],"page_result_count":1}}"#,
            member(BOB, "bob", "Bobby")
        ));
        answer(
            &plugin,
            "POST",
            &format!("/guilds/{G}/members-search"),
            None,
            &mut found,
        );
        let m = &found.get("members").unwrap().as_list()[0];
        assert_eq!(nick(m, &["member", "nick"]).as_deref(), Some("bob (Bobby)"));
    }

    #[test]
    fn message_history_search_and_replies_over_rest_are_renamed() {
        let names = Arc::new(Names::default());
        let plugin = ShowMeYourName::with_model(names);
        let msg = format!(
            r#"{{"id":"1","channel_id":"5","content":"hi",
               "author":{{"id":"{KVI}","username":"ra7air","global_name":"Kviirz"}},
               "member":{{"nick":null,"roles":["1"]}},
               "mentions":[{{"id":"{BOB}","username":"bob","member":{{"nick":"Bobby","roles":[]}}}}],
               "referenced_message":{{"id":"0","author":{{"id":"{BOB}","username":"bob"}},
                 "member":{{"nick":"Bobby","roles":[]}}}}}}"#
        );
        let check = |m: &Val| {
            assert_eq!(
                nick(m, &["member", "nick"]).as_deref(),
                Some("ra7air (Kviirz)")
            );
            let mention = &m.get("mentions").unwrap().as_list()[0];
            assert_eq!(
                nick(mention, &["member", "nick"]).as_deref(),
                Some("bob (Bobby)")
            );
            assert_eq!(
                nick(m, &["referenced_message", "member", "nick"]).as_deref(),
                Some("bob (Bobby)")
            );
        };
        let mut history = j(&format!("[{msg}]"));
        assert_eq!(
            answer(
                &plugin,
                "GET",
                "/channels/5/messages",
                Some("limit=50"),
                &mut history
            ),
            Verdict::Changed
        );
        check(&history.as_list()[0]);
        let mut search = j(&format!(r#"{{"total_results":1,"messages":[[{msg}]]}}"#));
        answer(
            &plugin,
            "GET",
            &format!("/guilds/{G}/messages/search"),
            Some("content=hi"),
            &mut search,
        );
        check(&search.get("messages").unwrap().as_list()[0].as_list()[0]);
        let mut pins = j(&format!(
            r#"{{"items":[{{"pinned_at":"x","message":{msg}}}],"has_more":false}}"#
        ));
        answer(&plugin, "GET", "/channels/5/messages/pins", None, &mut pins);
        check(
            pins.get("items").unwrap().as_list()[0]
                .get("message")
                .unwrap(),
        );
        let mut single = j(&msg);
        answer(&plugin, "GET", "/channels/5/messages/1", None, &mut single);
        check(&single);
    }

    #[test]
    fn rest_answers_are_not_touched_by_the_observer_or_on_other_routes() {
        let plugin = ShowMeYourName::with_model(Arc::new(Names::default()));
        for (m, r) in [
            ("GET", "/guilds/1"),
            ("GET", "/users/@me"),
            ("PATCH", "/guilds/1/members/2"),
            ("POST", "/channels/5/messages"),
        ] {
            assert!(
                !plugin.wants(&EventKind::RestResponse {
                    method: m,
                    route: r
                }),
                "{m} {r}"
            );
        }
        let observer = ShowMeYourName::observer();
        assert!(!observer.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/guilds/1/members/2"
        }));
    }
}

#[cfg(test)]
mod observer_tests {
    use super::*;
    use crate::testutil::{Cfg, j};

    const G: u64 = 100_000_000_000_000_001;
    const ME: u64 = 200_000_000_000_000_001;
    const BOB: u64 = 200_000_000_000_000_002;

    fn user(username: &str, global: Option<&str>) -> User {
        User {
            username: username.into(),
            global_name: global.map(str::to_string),
        }
    }

    fn opts(mode: Mode, display_names: bool) -> Options {
        Options {
            mode,
            display_names,
        }
    }

    /// What the proxy's copy writes for this member.
    fn written(u: &User, nick: Option<&str>, o: Options) -> String {
        let who = Who {
            user: u.clone(),
            nick: nick.map(str::to_string),
        };
        text(&who, o).line()
    }

    #[test]
    fn every_line_the_plugin_writes_is_recovered() {
        let u = user("bob", Some("Bob B"));
        for (mode, display) in [
            (Mode::UserNick, false),
            (Mode::UserNick, true),
            (Mode::NickUser, false),
            (Mode::NickUser, true),
        ] {
            let o = opts(mode, display);
            let line = written(&u, Some("Bobby"), o);
            assert_eq!(
                unrender(&u, o, &line),
                Some(Some("Bobby".to_string())),
                "{mode:?} {display}: {line}"
            );
        }
    }

    #[test]
    fn a_user_with_no_nickname_and_another_display_name_has_none_back() {
        let u = user("bob", Some("Bob B"));
        for mode in [Mode::UserNick, Mode::NickUser] {
            let o = opts(mode, false);
            let line = written(&u, None, o);
            assert!(line.contains("Bob B"), "{line}");
            assert_eq!(unrender(&u, o, &line), Some(None), "{mode:?}: {line}");
        }
    }

    #[test]
    fn mode_two_has_lost_the_nickname_and_mode_three_wrote_nothing() {
        let u = user("bob", Some("Bob B"));
        let o = opts(Mode::User, false);
        let line = written(&u, Some("Bobby"), o);
        assert_eq!(line, "bob");
        assert_eq!(unrender(&u, o, &line), Some(None));
        assert_eq!(unrender(&u, o, "Bobby"), None, "not the username");
        // Display names stand for the username in this mode too.
        let o = opts(Mode::User, true);
        assert_eq!(unrender(&u, o, "Bob B"), Some(None));
        // Mode 3 leaves every nickname as it is, whatever it looks like.
        let o = opts(Mode::Nick, false);
        assert_eq!(unrender(&u, o, "bob (Bobby)"), None);
        assert_eq!(unrender(&u, o, "Bobby"), None);
    }

    #[test]
    fn a_nickname_that_only_looks_similar_is_left_alone() {
        let u = user("bob", None);
        let o = opts(Mode::UserNick, false);
        for line in [
            "Bobby",
            "Bob (Bobby)",  // another case of the username
            "bob (Bobby",   // no closing bracket
            "bob ()",       // nothing inside
            "bob (Bobby) ", // trailing space
            "xbob (Bobby)",
        ] {
            assert_eq!(unrender(&u, o, line), None, "{line:?}");
        }
        // The names are the same case aside, so the plugin writes one name: no two-part line.
        assert_eq!(unrender(&u, o, "bob (bob)"), None);
        let o = opts(Mode::NickUser, false);
        for line in [
            "Bobby",
            "Bobby (Bob)",
            "Bobby (bob",
            "(bob)",
            "Bobby  (bob)x",
        ] {
            assert_eq!(unrender(&u, o, line), None, "{line:?}");
        }
        assert_eq!(unrender(&u, o, "Bobby (bob)"), Some(Some("Bobby".into())));
    }

    #[test]
    fn the_observer_gets_the_real_names_from_what_the_proxy_wrote_and_rewrites_nothing() {
        let proxy_names = Arc::new(Names::default());
        let proxy = ShowMeYourName::with_model(proxy_names);
        let observer_names = Arc::new(Names::default());
        let observer = ShowMeYourName::observer();
        let observer = ShowMeYourName {
            names: observer_names.clone(),
            ..observer
        };
        let mut host = Cfg {
            me: Some(ME),
            ..Default::default()
        };
        // What the server sends, then what the proxy's copy turns it into.
        let server = format!(
            r#"{{"guild_id":"{G}","members":[
               {{"user":{{"id":"{BOB}","username":"bob","global_name":"Bob B"}},"nick":"Bobby","roles":[]}},
               {{"user":{{"id":"{ME}","username":"me"}},"nick":"Mine","roles":[]}}]}}"#
        );
        let mut seen = j(&server);
        let mut extra = Vec::new();
        proxy.on_event(
            &mut host,
            Event::Dispatch {
                name: "GUILD_MEMBERS_CHUNK",
                payload: &mut seen,
                extra: &mut extra,
            },
        );
        let members = seen.get("members").unwrap().as_list().to_vec();
        assert_eq!(members[0].str_at(&["nick"]), Some("bob (Bobby)"));
        assert_eq!(
            members[1].str_at(&["nick"]),
            Some("Mine"),
            "mine is untouched"
        );

        let verdict = observer.on_event(
            &mut host,
            Event::Dispatch {
                name: "GUILD_MEMBERS_CHUNK",
                payload: &mut seen,
                extra: &mut extra,
            },
        );
        assert_eq!(verdict, Verdict::Pass);
        assert_eq!(
            observer_names.who(Some(G), BOB).unwrap().nick.as_deref(),
            Some("Bobby")
        );
        assert_eq!(
            observer_names.who(Some(G), ME).unwrap().nick.as_deref(),
            Some("Mine")
        );
        // A moderator's PATCH is not the observer's business.
        let mut body = j(r#"{"nick":"bob (Bobby)"}"#);
        let v = observer.on_event(
            &mut host,
            Event::RestRequest {
                method: "PATCH",
                route: &format!("/guilds/{G}/members/{BOB}"),
                body: Some(&mut body),
            },
        );
        assert_eq!(v, Verdict::Pass);
        assert_eq!(body.str_at(&["nick"]), Some("bob (Bobby)"));
    }
}
