//! ValidUser: fix mentions of users the client does not know ("@unknown-user").
//!
//! Ported from Vencord `src/plugins/validUser/index.tsx` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; authors Ven, Dolfies). Vencord waits until you hover an unknown
//! mention and then fetches the user and feeds the client's user store. Here the proxy does it before
//! the client renders: when a message (a new one, an edit, or a page of history) mentions `<@id>` in
//! its text, an embed or a component and that user is not in the message's `mentions` list, the
//! plugin adds the user object to `mentions`, which is where the client reads mention names from.
//!
//! The user object comes from what already passed by (authors, mentions, member events) or else from
//! `Host::rest`: first `GET /users/{id}/profile`, the route a third-party plugin uses
//! (EUPL-1.2: see LICENSES/), and when that answers 403 or 404 (someone who
//! left the server) Vencord's `GET /users/{id}`. As in the reference mod, none of your own accounts' ids is ever added (a name
//! in an embed would become a ping; with the account switcher that means every account of the client). Pages of history and search results are both fixed.
//!
//! Limits: at most `max_per_message` lookups per message (default 15), at most `max_per_minute`
//! lookups in total (default 30), and at most 5 Discord calls per 5 s (the host's allowance for a
//! plugin). A gateway message never waits for a lookup:
//! it goes on with who is known, and the others follow in a `MESSAGE_UPDATE` ([`crate::late`]). A
//! lookup that the cap, the minute budget or the 5 s pace stops is not lost: the
//! message waits in a queue and a timer resolves the rest, 5 s apart, then pushes the finished
//! message to the client as a `MESSAGE_UPDATE`. A failure (429, 5xx) ends the lookups of that
//! pass; one log line per message names the ids left and why (cap, rate limit, lookup failed). Users Discord refuses on both routes are
//! remembered and not asked again; each of their mentions gets a placeholder user object (marked,
//! never cached as a user) named by the word in parentheses after the mention, or else by the id. Only ids, names and avatar hashes are kept, bounded to 5000 users.
//!
//! Switching it on: `[plugins.valid_user] enabled = true`, or `/phoecord toggle valid_user`.
//!
//! Not ported: the hover trigger, the fake profile badges and the profile fetch-failure dispatch
//! (they only exist for the client's user popout, Phase 2).

use crate::late::{self, Late};
use crate::state::{Shared, dispatch_data, dispatch_data_mut, is_one_of};
use phoecord_core::plugin::TIMER_EVENT;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DEFAULT_PER_MESSAGE: i64 = 15;
const DEFAULT_PER_MINUTE: i64 = 30;
const MAX_IDS_PER_MESSAGE: usize = 100;
/// The host allows a plugin this many Discord calls per [`PACE_WINDOW`].
const CALLS_PER_WINDOW: usize = 5;
const PACE_WINDOW: Duration = Duration::from_secs(5);
const PLUGIN_ID: &str = "valid_user";
/// When the ids that are left are asked for again: a little after one pace window.
const RETRY_MS: u64 = 5200;
/// Messages whose unresolved mentions were logged, so that each is logged once.
const TOLD_CAP: usize = 100;
/// Messages whose `mentions` are remembered, to complete a partial `MESSAGE_UPDATE`.
const MENTIONS_CAP: usize = 500;
/// Marks a placeholder user object, so that it is never learnt as a real one.
const STUB: &str = "phoecord_placeholder";
const MAX_STUB_NAME: usize = 32;
const CACHE_CAP: usize = 5000;
/// Dispatches whose user objects are worth keeping.
const USER_EVENTS: &[&str] = &[
    "READY",
    "GUILD_MEMBER_ADD",
    "GUILD_MEMBER_UPDATE",
    "GUILD_MEMBER_REMOVE",
    "GUILD_MEMBERS_CHUNK",
    "PRESENCE_UPDATE",
    "TYPING_START",
    "VOICE_STATE_UPDATE",
    "RELATIONSHIP_ADD",
];
/// Fields of a user object worth keeping; everything else (email, flags of the account…) is dropped.
const USER_FIELDS: &[&str] = &[
    "id",
    "username",
    "discriminator",
    "global_name",
    "avatar",
    "bot",
    "public_flags",
    "avatar_decoration_data",
];

/// A fixed one-minute window of allowed lookups.
#[derive(Default)]
struct Budget {
    start: Option<Instant>,
    used: i64,
}

impl Budget {
    fn take(&mut self, per_minute: i64) -> bool {
        let now = Instant::now();
        if self
            .start
            .is_none_or(|s| now.duration_since(s) >= Duration::from_secs(60))
        {
            self.start = Some(now);
            self.used = 0;
        }
        if self.used >= per_minute {
            return false;
        }
        self.used += 1;
        true
    }
}

/// The host's allowance of Discord calls: [`CALLS_PER_WINDOW`] per `window`.
struct Pace {
    calls: VecDeque<Instant>,
    window: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Pace {
            calls: VecDeque::new(),
            window: PACE_WINDOW,
        }
    }
}

impl Pace {
    fn room(&mut self) -> bool {
        let now = Instant::now();
        while self
            .calls
            .front()
            .is_some_and(|t| now.duration_since(*t) >= self.window)
        {
            self.calls.pop_front();
        }
        self.calls.len() < CALLS_PER_WINDOW
    }

    fn record(&mut self) {
        self.calls.push_back(Instant::now());
    }
}

#[derive(Default)]
struct State {
    users: HashMap<u64, Val>,
    order: VecDeque<u64>,
    missing: HashSet<u64>,
    budget: Budget,
    pace: Pace,
    told: VecDeque<u64>,
    /// `mentions` of messages seen, by message id.
    mentions: HashMap<u64, Vec<Val>>,
    mentions_order: VecDeque<u64>,
}

impl State {
    fn remember(&mut self, id: u64, user: Val) {
        self.missing.remove(&id);
        if self.users.insert(id, user).is_none() {
            self.order.push_back(id);
            while self.order.len() > CACHE_CAP {
                if let Some(old) = self.order.pop_front() {
                    self.users.remove(&old);
                }
            }
        }
    }

    /// Keeps a user object that has a name (a presence often carries the id only).
    fn learn(&mut self, user: Option<&Val>) {
        let real = |u: &&Val| u.str_at(&["username"]).is_some() && u.get(STUB).is_none();
        let Some(user) = user.filter(real) else {
            return;
        };
        if let (Some(id), Some(slim)) = (user.id_at(&["id"]), slim(user)) {
            self.remember(id, slim);
        }
    }

    fn keep_mentions(&mut self, msg: &Val) {
        let (Some(id), Some(list)) = (
            msg.id_at(&["id"]),
            msg.get("mentions").filter(|m| !m.as_list().is_empty()),
        ) else {
            return;
        };
        if self.mentions.insert(id, list.as_list().to_vec()).is_none() {
            self.mentions_order.push_back(id);
            while self.mentions_order.len() > MENTIONS_CAP {
                if let Some(old) = self.mentions_order.pop_front() {
                    self.mentions.remove(&old);
                }
            }
        }
    }

    fn learn_message(&mut self, msg: &Val) {
        self.keep_mentions(msg);
        self.learn(msg.get("author"));
        self.learn(msg.at(&["referenced_message", "author"]));
        for u in msg.get("mentions").map(Val::as_list).unwrap_or(&[]) {
            self.learn(Some(u));
        }
    }

    fn observe(&mut self, d: &Val) {
        self.learn(d.get("user"));
        self.learn(d.at(&["member", "user"]));
        for key in ["users", "relationships", "members"] {
            for item in d.get(key).map(Val::as_list).unwrap_or(&[]) {
                self.learn(item.get("user").or(Some(item)));
            }
        }
    }
}

pub struct ValidUser {
    manifest: Manifest,
    state: Shared<State>,
    late: Arc<Late>,
}

impl ValidUser {
    pub fn new() -> ValidUser {
        ValidUser {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "ValidUser",
                    env!("CARGO_PKG_VERSION"),
                    "Fix mentions of unknown users showing as @unknown-user",
                );
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("ValidUser".into());
                m
            },
            state: Shared::default(),
            late: late::shared(),
        }
    }
}

impl Default for ValidUser {
    fn default() -> Self {
        Self::new()
    }
}

/// A REST answer that carries messages: a page of history (`GET /channels/{id}/messages`) or a
/// message search (`GET …/messages/search`, `POST …/messages/search/tabs`).
fn has_messages(method: &str, route: &str) -> bool {
    let path = route.split('?').next().unwrap_or("");
    let seg: Vec<&str> = path.trim_matches('/').split('/').collect();
    match (method, seg.as_slice()) {
        ("GET", ["channels", _, "messages"])
        | ("GET", ["channels" | "guilds", _, "messages", "search"])
        | ("POST", ["channels" | "guilds", _, "messages", "search", "tabs"])
        // The pins of a channel (new and old form) and the mentions inbox.
        | ("GET", ["channels", _, "messages", "pins"])
        | ("GET", ["channels", _, "pins"])
        | ("GET", ["users", "@me", "mentions"]) => true,
        // One message (a jump target, a refetch).
        ("GET", ["channels", _, "messages", id]) => *id != "search",
        _ => false,
    }
}

/// The tabs of a tabbed search answer.
const SEARCH_TABS: &[&str] = &["messages", "links", "files", "media", "pins"];

/// The messages of such an answer: history is a list of them, a search groups its hits in
/// `messages` (per tab in the tabbed form).
fn each_message(body: &mut Val, f: &mut dyn FnMut(&mut Val)) {
    fn walk(v: &mut Val, depth: u8, f: &mut dyn FnMut(&mut Val)) {
        match v.as_list_mut() {
            Some(list) if depth < 2 => list.iter_mut().for_each(|v| walk(v, depth + 1, f)),
            Some(_) => {}
            None => f(v),
        }
    }
    if body.as_list_mut().is_some() {
        return walk(body, 0, f);
    }
    // The pins and the search tabs below are objects; a plain message is one too.
    if let Some(list) = body.get_mut("messages") {
        walk(list, 0, f);
    }
    // Pins: `{"items": [{"message": {…}}]}`.
    if let Some(items) = body.get_mut("items").and_then(Val::as_list_mut) {
        for item in items {
            if let Some(m) = item.get_mut("message") {
                f(m);
            }
        }
    }
    // One message.
    if body.get("id").is_some() && body.get("channel_id").is_some() {
        f(body);
    }
    if let Some(tabs) = body.get_mut("tabs") {
        for tab in SEARCH_TABS {
            if let Some(list) = tabs.get_mut(tab).and_then(|t| t.get_mut("messages")) {
                walk(list, 0, f);
            }
        }
    }
}

fn is_message_event(name: &str) -> bool {
    matches!(name, "MESSAGE_CREATE" | "MESSAGE_UPDATE")
}

/// Ids in `<@id>` and `<@!id>`; role mentions (`<@&id>`) do not count.
fn mention_ids(content: &str) -> Vec<u64> {
    let mut out = Vec::new();
    let mut rest = content;
    while let Some(i) = rest.find("<@") {
        rest = &rest[i + 2..];
        let r = rest.strip_prefix('!').unwrap_or(rest);
        let digits = r.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && r[digits..].starts_with('>')
            && let Ok(id) = r[..digits].parse::<u64>()
            && !out.contains(&id)
        {
            out.push(id);
            if out.len() >= MAX_IDS_PER_MESSAGE {
                break;
            }
        }
    }
    out
}

/// Every text of a message that the client renders mentions in: the content, embed titles,
/// descriptions, field names and values, and the text of components (to the depth Discord allows), joined by spaces.
fn mention_text(msg: &Val) -> String {
    fn components(list: Option<&Val>, depth: u8, out: &mut String) {
        for c in list.map(Val::as_list).unwrap_or(&[]) {
            push(c.str_at(&["content"]), out);
            if depth < 4 {
                components(c.get("components"), depth + 1, out);
            }
        }
    }
    fn push(text: Option<&str>, out: &mut String) {
        if let Some(t) = text.filter(|t| t.contains("<@")) {
            out.push_str(t);
            out.push(' ');
        }
    }
    let mut out = String::new();
    push(msg.str_at(&["content"]), &mut out);
    for embed in msg.get("embeds").map(Val::as_list).unwrap_or(&[]) {
        push(embed.str_at(&["title"]), &mut out);
        push(embed.str_at(&["description"]), &mut out);
        for field in embed.get("fields").map(Val::as_list).unwrap_or(&[]) {
            push(field.str_at(&["name"]), &mut out);
            push(field.str_at(&["value"]), &mut out);
        }
    }
    components(msg.get("components"), 0, &mut out);
    out
}

/// A copy of a user object with only [`USER_FIELDS`].
fn slim(user: &Val) -> Option<Val> {
    user.id_at(&["id"])?;
    let mut out = Val::map();
    for f in USER_FIELDS {
        if let Some(v) = user.get(f) {
            out.set(f, v.clone());
        }
    }
    Some(out)
}

/// The word in parentheses right after a mention of `id`, as log bots write it:
/// `<@id> (name)`.
fn name_after_mention(text: &str, id: u64) -> Option<String> {
    [format!("<@{id}>"), format!("<@!{id}>")]
        .iter()
        .flat_map(|tag| text.match_indices(tag.as_str()))
        .find_map(|(at, tag)| {
            let rest = text[at + tag.len()..].trim_start().strip_prefix('(')?;
            // Markdown escapes (`blind\_squid`) are not part of the name.
            let name = rest[..rest.find(')')?].replace('\\', "");
            let name = name.trim();
            let fits = !name.is_empty() && name.chars().count() <= MAX_STUB_NAME;
            (fits && !name.contains(['\n', '<'])).then(|| name.to_owned())
        })
}

/// A user object made up for a user Discord will not show, so that the mention reads as a name:
/// the one written next to it, or the id.
fn stub(text: &str, id: u64) -> Val {
    let name = name_after_mention(text, id).unwrap_or_else(|| id.to_string());
    let mut user = Val::map();
    user.set("id", Val::Str(id.to_string()));
    user.set("username", Val::Str(name));
    user.set("discriminator", Val::Str("0".into()));
    user.set("avatar", Val::Null);
    user.set(STUB, Val::Bool(true));
    user
}

fn limit(host: &dyn Host, key: &str, default: i64) -> i64 {
    host.setting(key)
        .and_then(|v| v.as_i64())
        .filter(|n| *n >= 0)
        .unwrap_or(default)
}

/// Why a mention was not resolved on this pass.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Why {
    /// `max_per_message` lookups were made already.
    Cap,
    /// `max_per_minute` or the 5 s pace of the host.
    Rate,
    /// Discord answered with an error that may pass (429, 5xx), or nothing usable.
    Failed,
}

impl Why {
    fn name(self) -> &'static str {
        match self {
            Why::Cap => "per-message cap",
            Why::Rate => "rate limit",
            Why::Failed => "lookup failed",
        }
    }
}

/// The answer to one user lookup.
enum Got {
    Found(Val),
    /// Both routes refuse (403/404): the user left or the account is gone.
    Refused,
    Later(Why),
}

/// Looks `id` up on the profile route, then on Vencord's, within the minute budget and the
/// 5 s pace. Logs the failures it meets.
fn lookup(host: &mut dyn Host, state: &Shared<State>, id: u64, per_minute: i64) -> Got {
    {
        let mut st = state.lock();
        if !st.pace.room() || !st.budget.take(per_minute) {
            return Got::Later(Why::Rate);
        }
        st.pace.record();
    }
    let mut route =
        format!("/users/{id}/profile?with_mutual_guilds=false&with_mutual_friends=false");
    let mut answer = host.rest("GET", &route, None);
    // The profile is refused for some users, such as one who left the server: then Vencord's
    // route, whose answer is the user itself.
    if matches!(&answer, Ok(r) if r.status == 404 || r.status == 403) {
        {
            let mut st = state.lock();
            if !st.pace.room() {
                return Got::Later(Why::Rate);
            }
            st.pace.record();
        }
        route = format!("/users/{id}");
        answer = host.rest("GET", &route, None);
    }
    match answer {
        Ok(r) if r.status == 200 => {
            let user = r.body.as_ref().and_then(|b| b.get("user").or(Some(b)));
            match user
                .filter(|u| u.str_at(&["username"]).is_some())
                .and_then(slim)
            {
                Some(u) => {
                    // The id only, no name: the live check reads this line.
                    host.log(&format!("looked up unknown user {id}"));
                    Got::Found(u)
                }
                None => {
                    host.log(&format!(
                        "lookup of user {id} skipped: answer without a user"
                    ));
                    Got::Later(Why::Failed)
                }
            }
        }
        Ok(r) if r.status == 404 || r.status == 403 => {
            host.log(&format!("user {id} not available: status {}", r.status));
            Got::Refused
        }
        // 429, 5xx or our own limiter: try again later.
        Ok(r) => {
            host.log(&format!("lookup of user {id} skipped: status {}", r.status));
            Got::Later(if r.status == 429 {
                Why::Rate
            } else {
                Why::Failed
            })
        }
        Err(e) => {
            host.log(&format!("lookup of user {id} skipped: {e}"));
            Got::Later(if e.starts_with("rate limited") {
                Why::Rate
            } else {
                Why::Failed
            })
        }
    }
}

/// Asks Discord for those of `ids` that are not known, at most `max_per_message` of them. Why
/// the others are left. Asks without holding `state`: the gateway must not wait for it.
fn ask(host: &mut dyn Host, state: &Shared<State>, ids: &[u64]) -> Why {
    let per_message = limit(host, "max_per_message", DEFAULT_PER_MESSAGE);
    let per_minute = limit(host, "max_per_minute", DEFAULT_PER_MINUTE);
    let mut lookups = 0;
    for &id in ids {
        {
            let st = state.lock();
            if st.users.contains_key(&id) || st.missing.contains(&id) {
                continue;
            }
        }
        if lookups >= per_message {
            break;
        }
        lookups += 1;
        match lookup(host, state, id, per_minute) {
            Got::Found(u) => state.lock().remember(id, u),
            Got::Refused => {
                let mut st = state.lock();
                if st.missing.len() >= CACHE_CAP {
                    st.missing.clear();
                }
                st.missing.insert(id);
            }
            // After a rate limit or a failure the other ids wait.
            Got::Later(why) => return why,
        }
    }
    Why::Cap
}

/// The `mentions` the client has for `msg`. A partial update (an embed arriving later) has none:
/// the client keeps the old list only if we do not replace it with the few users added here.
fn mentions_of(st: &State, msg: &Val) -> Vec<Val> {
    match msg.get("mentions") {
        Some(m) => m.as_list().to_vec(),
        None => msg
            .id_at(&["id"])
            .and_then(|id| st.mentions.get(&id).cloned())
            .unwrap_or_default(),
    }
}

/// The users mentioned in `text` that are not in `mentions`.
fn unlisted(host: &dyn Host, text: &str, mentions: &[Val]) -> Vec<u64> {
    let mut wanted = mention_ids(text);
    if wanted.is_empty() {
        return wanted;
    }
    let listed: HashSet<u64> = mentions.iter().filter_map(|u| u.id_at(&["id"])).collect();
    // Every account of this client, not only the one of the current connection: Phoenix pings
    // for a message whose `mentions` holds any signed-in account.
    let own: HashSet<u64> = host.self_ids().into_iter().chain(host.self_id()).collect();
    wanted.retain(|id| !listed.contains(id) && !own.contains(id));
    wanted
}

/// What a pass over one message did.
struct Resolved {
    changed: bool,
    /// Mentioned users that are not known.
    left: Vec<u64>,
}

/// Adds the missing mentioned users that are known to `msg["mentions"]`.
fn resolve(host: &dyn Host, st: &mut State, msg: &mut Val) -> Resolved {
    let text = mention_text(msg);
    st.learn_message(msg);
    let mut mentions = mentions_of(st, msg);
    let mut res = Resolved {
        changed: false,
        left: Vec::new(),
    };
    for id in unlisted(host, &text, &mentions) {
        // Added even when seen before: the client may not have stored that user.
        if let Some(u) = st.users.get(&id) {
            mentions.push(u.clone());
        } else if st.missing.contains(&id) {
            mentions.push(stub(&text, id));
        } else {
            res.left.push(id);
            continue;
        }
        res.changed = true;
    }
    if res.changed {
        msg.set("mentions", Val::List(mentions));
        st.keep_mentions(msg);
    }
    res
}

/// One log line per message with ids left: which, and why.
fn log_left(host: &mut dyn Host, st: &mut State, msg: &Val, left: &[u64], why: Why) {
    let mid = msg.id_at(&["id"]).unwrap_or(0);
    if left.is_empty() || st.told.contains(&mid) {
        return;
    }
    if st.told.len() >= TOLD_CAP {
        st.told.pop_front();
    }
    st.told.push_back(mid);
    let list: Vec<String> = left
        .iter()
        .map(|id| format!("{id} ({})", why.name()))
        .collect();
    host.log(&format!(
        "message {mid}: {} mention(s) not resolved yet, queued: {}",
        left.len(),
        list.join(", ")
    ));
}

/// Mentions the client renders from places this plugin does not read (counted for the log).
fn unscanned(msg: &Val, scanned: &str) -> usize {
    fn strings(v: &Val, depth: u8, out: &mut String) {
        match v {
            Val::Str(s) if s.contains("<@") => {
                out.push_str(s);
                out.push(' ');
            }
            Val::List(l) if depth < 8 => l.iter().for_each(|x| strings(x, depth + 1, out)),
            Val::Map(m) if depth < 8 => {
                for (k, x) in m {
                    if !matches!(k.as_str(), Some("mentions" | "author" | "member")) {
                        strings(x, depth + 1, out);
                    }
                }
            }
            _ => {}
        }
    }
    let mut all = String::new();
    strings(msg, 0, &mut all);
    let seen = mention_ids(scanned);
    mention_ids(&all)
        .into_iter()
        .filter(|id| !seen.contains(id))
        .count()
}

/// Logs the mentions of `msg` in places the client does not render.
fn log_unscanned(host: &mut dyn Host, msg: &Val) {
    let other = unscanned(msg, &mention_text(msg));
    if other > 0 {
        let mid = msg.str_at(&["id"]).unwrap_or("?");
        host.log(&format!(
            "message {mid}: {other} mention(s) in texts the client does not render mentions in, left alone"
        ));
    }
}

impl ValidUser {
    /// A message of a gateway frame: adds who is known. It does not wait for a lookup: the
    /// others come in a `MESSAGE_UPDATE` ([`ValidUser::look_up_late`]). `true` if it changed.
    fn fix_live(&self, host: &mut dyn Host, msg: &mut Val) -> bool {
        let res = resolve(host, &mut self.state.lock(), msg);
        log_unscanned(host, msg);
        if !res.left.is_empty() {
            self.keep(host, msg, late::SOON_MS);
        }
        res.changed
    }

    /// A message of a REST answer: looks up who is not known, within the limits, and keeps the
    /// rest for later. `true` if it changed.
    fn fix_loaded(&self, host: &mut dyn Host, msg: &mut Val) -> bool {
        let ids = unlisted(
            host,
            &mention_text(msg),
            &mentions_of(&self.state.lock(), msg),
        );
        let why = ask(host, &self.state, &ids);
        let res = {
            let mut st = self.state.lock();
            let res = resolve(host, &mut st, msg);
            log_left(host, &mut st, msg, &res.left, why);
            res
        };
        log_unscanned(host, msg);
        if !res.left.is_empty() {
            self.keep(host, msg, RETRY_MS);
        }
        res.changed
    }

    fn keep(&self, host: &mut dyn Host, msg: &Val, after_ms: u64) {
        if !self.late.wait(host, PLUGIN_ID, msg, after_ms) {
            host.log("a message without id and channel_id cannot be fixed later");
        }
    }

    /// The timer: a pass over the messages that wait, 5 s after the last; each that gained users
    /// goes to the client as a `MESSAGE_UPDATE` with its mentions only.
    fn look_up_late(&self, host: &mut dyn Host) {
        let mut again = false;
        // All lookups first: what is sent leaves only after this whole round, and by then the
        // client may have got a newer version of a message settled before a slow lookup.
        let mut round = Vec::new();
        for (id, msg) in self.late.of(host, PLUGIN_ID) {
            let ids = unlisted(
                host,
                &mention_text(&msg),
                &mentions_of(&self.state.lock(), &msg),
            );
            round.push((id, ask(host, &self.state, &ids)));
        }
        for (id, why) in round {
            self.late.settle(PLUGIN_ID, id, |msg| {
                let mut st = self.state.lock();
                let res = resolve(host, &mut st, msg);
                if res.changed {
                    host.emit_dispatch(late::update(msg, &["mentions"]));
                }
                log_left(host, &mut st, msg, &res.left, why);
                again |= !res.left.is_empty();
                !res.left.is_empty()
            });
        }
        if again {
            self.late.come_back(host, PLUGIN_ID, RETRY_MS);
        }
    }
}

impl Plugin for ValidUser {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => {
                is_message_event(name) || is_one_of(name, USER_EVENTS) || *name == TIMER_EVENT
            }
            EventKind::RestResponse { method, route } => has_messages(method, route),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } if name == TIMER_EVENT => {
                if self.late.is_due(host, PLUGIN_ID, name, payload) {
                    self.look_up_late(host);
                }
                Verdict::Pass
            }
            Event::Dispatch { name, payload, .. } if is_message_event(name) => {
                if self.fix_live(host, dispatch_data_mut(payload)) {
                    Verdict::Changed
                } else {
                    Verdict::Pass
                }
            }
            Event::Dispatch { name, payload, .. } if is_one_of(name, USER_EVENTS) => {
                self.state.lock().observe(dispatch_data(payload));
                Verdict::Pass
            }
            Event::RestResponse {
                method,
                route,
                status: 200,
                body,
            } if has_messages(method, route) => {
                // Authors first: a message often mentions someone who wrote on the same page.
                each_message(body, &mut |msg| self.state.lock().learn_message(msg));
                let mut changed = false;
                each_message(body, &mut |msg| changed |= self.fix_loaded(host, msg));
                if changed {
                    Verdict::Changed
                } else {
                    Verdict::Pass
                }
            }
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    fn event(p: &ValidUser, h: &mut Rec, name: &str, payload: &mut Val) -> Verdict {
        let mut extra = Vec::new();
        p.on_event(
            h,
            Event::Dispatch {
                name,
                payload,
                extra: &mut extra,
            },
        )
    }

    /// The message as the client has it in the end: the event, then its late update.
    fn dispatch(p: &ValidUser, h: &mut Rec, name: &str, payload: &mut Val) -> Verdict {
        if !is_message_event(name) {
            return event(p, h, name, payload);
        }
        let d = dispatch_data_mut(payload);
        // Messages without ids are different ones.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(10_000);
        for key in ["id", "channel_id"] {
            if d.get(key).is_none() {
                let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                d.set(key, Val::Str(id.to_string()));
            }
        }
        let asked = h.rest_calls.len();
        let mut verdict = event(p, h, name, payload);
        assert_eq!(h.rest_calls.len(), asked, "the gateway does not wait");
        let d = dispatch_data_mut(payload);
        // As the transport does with the frame that goes on.
        p.late.saw(name, d);
        if !p.late.is_empty() {
            timer(p, h);
        }
        for update in std::mem::take(&mut h.dispatched) {
            let new = update.get("d").unwrap();
            assert!(new.get("content").is_none(), "only the mentions");
            assert_eq!(new.id_at(&["id"]), d.id_at(&["id"]));
            d.set("mentions", new.get("mentions").unwrap().clone());
            verdict = Verdict::Changed;
        }
        verdict
    }

    const PROFILE: &str = r#"{"user":{"id":"55","username":"zed","global_name":"Zed","avatar":"abc","email":"secret@x"}}"#;
    const ROUTE: &str = "/users/55/profile?with_mutual_guilds=false&with_mutual_friends=false";

    #[test]
    fn mentions_in_embeds_and_components_are_looked_up() {
        let p = ValidUser::new();
        let mut h = Rec::default().answer("GET", ROUTE, 200, PROFILE);
        for body in [
            r#"{"d":{"content":"","embeds":[{"description":"joined <@55>"}]}}"#,
            r#"{"d":{"content":"","embeds":[{"fields":[{"name":"who","value":"<@!55>"}]}]}}"#,
            r#"{"d":{"content":"","components":[{"type":17,"components":[{"type":10,"content":"hi <@55>"}]}]}}"#,
        ] {
            let mut msg = j(body);
            assert_eq!(
                dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg),
                Verdict::Changed,
                "{body}"
            );
            let d = msg.get("d").unwrap();
            assert_eq!(d.get("mentions").unwrap().as_list().len(), 1);
        }
    }

    #[test]
    fn parses_user_mentions_only() {
        assert_eq!(
            mention_ids("hi <@12> and <@!34> <@&56> <@x> <@78 <@12>"),
            [12, 34]
        );
    }

    #[test]
    fn unknown_mention_is_looked_up_and_added() {
        let p = ValidUser::new();
        let mut h = Rec::default().answer("GET", ROUTE, 200, PROFILE);
        let mut msg = j(
            r#"{"id":"1","content":"hello <@55>","mentions":[],"author":{"id":"9","username":"a"}}"#,
        );
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg),
            Verdict::Changed
        );
        let m = &msg.get("mentions").unwrap().as_list()[0];
        assert_eq!(m.str_at(&["username"]), Some("zed"));
        assert!(m.get("email").is_none(), "only safe fields are copied");
        // Asked once, and the second message uses the cache.
        let mut again = j(r#"{"id":"2","content":"<@55> again","mentions":[]}"#);
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut again),
            Verdict::Changed
        );
        assert_eq!(h.rest_calls.len(), 1);
    }

    #[test]
    fn unknown_mention_is_added_in_a_real_gateway_frame() {
        use phoecord_plugin_runtime::{Chain, Outcome};
        let chain = Chain::new(vec![Box::new(ValidUser::new())]);
        let mut h = Rec::default().answer("GET", ROUTE, 200, PROFILE);
        let mut frame = j(
            r#"{"op":0,"t":"MESSAGE_CREATE","s":1,"d":{"id":"1","channel_id":"7","content":"hello <@55>","mentions":[],
               "author":{"id":"9","username":"a"}}}"#,
        );
        let out = chain.dispatch(&mut h, "MESSAGE_CREATE", &mut frame, &mut Vec::new());
        assert_eq!(out, Outcome::Untouched, "it goes on at once");
        let mut tick = j(r#"{"op":0,"d":{"tag":"late:0"}}"#);
        chain.dispatch(&mut h, TIMER_EVENT, &mut tick, &mut Vec::new());
        let frame = &h.dispatched[0];
        let m = &frame.at(&["d", "mentions"]).unwrap().as_list()[0];
        assert_eq!(m.str_at(&["username"]), Some("zed"));
    }

    /// The recorded Phoenix frame (`tests/fixtures`, scrubbed), with a mention put into its
    /// embed as a webhook's would be: not in the content, not in `mentions`.
    #[test]
    fn a_recorded_frame_with_an_unknown_mention_in_its_embed_is_fixed() {
        use phoecord_plugin_runtime::{Chain, Outcome};
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/phoenix/MESSAGE_CREATE.json"
        );
        let mut frame = j(&std::fs::read_to_string(path).unwrap());
        let d = frame.get_mut("d").unwrap();
        let embeds = d.get_mut("embeds").and_then(Val::as_list_mut).unwrap();
        embeds[0].set("description", Val::Str("joined <@55>".into()));
        let chain = Chain::new(vec![Box::new(ValidUser::new())]);
        let mut h = Rec::default().answer("GET", ROUTE, 200, PROFILE);
        let out = chain.dispatch(&mut h, "MESSAGE_CREATE", &mut frame, &mut Vec::new());
        assert_eq!(out, Outcome::Untouched, "it goes on at once");
        let mut tick = j(r#"{"op":0,"d":{"tag":"late:0"}}"#);
        chain.dispatch(&mut h, TIMER_EVENT, &mut tick, &mut Vec::new());
        let frame = &h.dispatched[0];
        let mentions = frame.at(&["d", "mentions"]).unwrap().as_list();
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].str_at(&["username"]), Some("zed"));
        assert_eq!(h.logs, ["looked up unknown user 55"]);
        assert_eq!(h.rest_calls.len(), 1);
    }

    #[test]
    fn users_seen_in_a_real_gateway_frame_are_added_without_a_lookup() {
        use phoecord_plugin_runtime::{Chain, Outcome};
        let chain = Chain::new(vec![Box::new(ValidUser::new())]);
        let mut h = Rec::default();
        let mut presence = j(
            r#"{"op":0,"t":"GUILD_MEMBER_ADD","s":1,"d":{"guild_id":"3","user":{"id":"55","username":"zed"}}}"#,
        );
        chain.dispatch(&mut h, "GUILD_MEMBER_ADD", &mut presence, &mut Vec::new());
        let mut msg = j(r#"{"op":0,"t":"MESSAGE_CREATE","s":2,"d":{"content":"<@55>"}}"#);
        let out = chain.dispatch(&mut h, "MESSAGE_CREATE", &mut msg, &mut Vec::new());
        assert_eq!(out, Outcome::Changed);
        let m = &msg.at(&["d", "mentions"]).unwrap().as_list()[0];
        assert_eq!(m.str_at(&["username"]), Some("zed"));
        assert!(h.rest_calls.is_empty());
    }

    #[test]
    fn listed_and_seen_users_cost_no_lookup() {
        let p = ValidUser::new();
        let mut h = Rec::default();
        let mut known = j(r#"{"content":"<@5>","mentions":[{"id":"5","username":"e"}]}"#);
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut known),
            Verdict::Pass
        );
        // User 5 is now known from that mentions list.
        let mut later = j(r#"{"content":"<@5>"}"#);
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_UPDATE", &mut later),
            Verdict::Changed
        );
        assert!(h.rest_calls.is_empty());
    }

    #[test]
    fn failed_lookups_are_remembered_and_budgeted() {
        let p = ValidUser::new();
        let mut h = Rec::default()
            .answer(
                "GET",
                "/users/7/profile?with_mutual_guilds=false&with_mutual_friends=false",
                404,
                "{}",
            )
            .answer("GET", "/users/7", 403, "{}")
            .with("max_per_message", Val::Int(1));
        let mut m = j(r#"{"id":"1","content":"<@7> <@8> <@9>"}"#);
        // The refused user gets a placeholder; the others wait.
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut m),
            Verdict::Changed
        );
        assert_eq!(
            h.rest_calls.len(),
            2,
            "max_per_message: one user, both routes"
        );
        let mut m = j(r#"{"id":"1","content":"<@7>"}"#);
        dispatch(&p, &mut h, "MESSAGE_CREATE", &mut m);
        assert_eq!(h.rest_calls.len(), 2, "a refused user is not asked again");
    }

    /// An embed-only mention of any account of the client must not reach `mentions`: the client
    /// pings for it. The connection's own id may be unknown and a second account may be the one
    /// mentioned.
    #[test]
    fn embed_only_mentions_of_any_own_account_are_never_added() {
        let p = ValidUser::new();
        let mut h = Rec::default().answer("GET", ROUTE, 200, PROFILE);
        h.self_id = None;
        h.other_accounts = vec![9, 10];
        for own in ["9", "10"] {
            let mut msg = j(&format!(
                r#"{{"d":{{"content":"","mentions":[],"embeds":[{{"description":"joined <@{own}> and <@55>"}}]}}}}"#
            ));
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg);
            let ids: Vec<u64> = msg
                .at(&["d", "mentions"])
                .unwrap()
                .as_list()
                .iter()
                .filter_map(|u| u.id_at(&["id"]))
                .collect();
            assert_eq!(ids, vec![55], "account {own} must not be added");
        }
        h.self_id = Some(9);
        let mut msg = j(r#"{"d":{"content":"","embeds":[{"description":"<@10>"}]}}"#);
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg),
            Verdict::Pass
        );
    }

    /// The join log of the live report: a bot's embed in loaded history.
    #[test]
    fn a_join_log_embed_in_history_is_fixed_and_yourself_is_never_added() {
        let p = ValidUser::new();
        let mut h = Rec::default().answer("GET", ROUTE, 200, PROFILE);
        h.self_id = Some(9);
        let mut body = j(
            r#"[{"content":"","author":{"id":"2","username":"log","bot":true},"mentions":[],
                "embeds":[{"description":"member <@55> (zed) joined, hi <@9>"}]}]"#,
        );
        let v = p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route: "/channels/3/messages",
                status: 200,
                body: &mut body,
            },
        );
        assert_eq!(v, Verdict::Changed);
        let mentions = body.as_list()[0].get("mentions").unwrap().as_list();
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].str_at(&["id"]), Some("55"));
        assert_eq!(h.rest_calls.len(), 1);
    }

    /// The leave log of the live report: the member profile route answers 404 for someone who
    /// left the server.
    #[test]
    fn a_user_who_left_is_looked_up_on_the_user_route() {
        let p = ValidUser::new();
        let mut h = Rec::default().answer("GET", ROUTE, 404, "{}").answer(
            "GET",
            "/users/55",
            200,
            r#"{"id":"55","username":"zed","email":"secret@x"}"#,
        );
        let mut msg = j(r#"{"content":"","embeds":[{"description":"<@55> (zed) left"}]}"#);
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg),
            Verdict::Changed
        );
        let m = &msg.get("mentions").unwrap().as_list()[0];
        assert_eq!(m.str_at(&["username"]), Some("zed"));
        assert!(m.get("email").is_none());
        assert_eq!(h.rest_calls.len(), 2);
    }

    /// Both routes refuse (403) a user who left: the name in the leave log stands in.
    #[test]
    fn a_refused_user_gets_a_placeholder_named_from_the_text() {
        let p = ValidUser::new();
        let mut h =
            Rec::default()
                .answer("GET", ROUTE, 403, "{}")
                .answer("GET", "/users/55", 403, "{}");
        for _ in 0..2 {
            let mut msg =
                j(r#"{"content":"","embeds":[{"description":"<@55> (blind\\_squid) left"}]}"#);
            assert_eq!(
                dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg),
                Verdict::Changed
            );
            let m = &msg.get("mentions").unwrap().as_list()[0];
            assert_eq!(m.str_at(&["id"]), Some("55"));
            assert_eq!(m.str_at(&["username"]), Some("blind_squid"));
            // Seen again, it is not taken for a real user.
            p.state.lock().learn_message(&msg);
            assert!(p.state.lock().users.is_empty());
        }
        assert_eq!(h.rest_calls.len(), 2, "asked once on each route");
        let mut bare = j(r#"{"content":"bye <@!55> and <@55>"}"#);
        dispatch(&p, &mut h, "MESSAGE_CREATE", &mut bare);
        let m = &bare.get("mentions").unwrap().as_list()[0];
        assert_eq!(m.str_at(&["username"]), Some("55"));
    }

    #[test]
    fn a_failed_lookup_that_may_pass_later_gets_no_placeholder() {
        let p = ValidUser::new();
        let mut h = Rec::default().answer("GET", ROUTE, 429, "{}");
        let mut msg = j(r#"{"content":"<@55> (zed)"}"#);
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg),
            Verdict::Pass
        );
    }

    #[test]
    fn a_member_who_is_removed_is_remembered() {
        let p = ValidUser::new();
        let mut h = Rec::default();
        let mut gone = j(r#"{"d":{"guild_id":"3","user":{"id":"55","username":"zed"}}}"#);
        assert!(p.wants(&EventKind::Dispatch {
            name: "GUILD_MEMBER_REMOVE"
        }));
        dispatch(&p, &mut h, "GUILD_MEMBER_REMOVE", &mut gone);
        let mut msg = j(r#"{"content":"<@55>"}"#);
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg),
            Verdict::Changed
        );
        assert!(h.rest_calls.is_empty());
    }

    #[test]
    fn search_results_are_fixed() {
        let p = ValidUser::new();
        for (method, route, text) in [
            (
                "GET",
                "/guilds/1/messages/search?content=x",
                r#"{"messages":[[{"content":"<@55>"}]]}"#,
            ),
            (
                "POST",
                "/channels/1/messages/search/tabs",
                r#"{"tabs":{"messages":{"messages":[[{"content":"<@55>"}]]}}}"#,
            ),
        ] {
            let mut h = Rec::default().answer("GET", ROUTE, 200, PROFILE);
            let mut body = j(text);
            let v = p.on_event(
                &mut h,
                Event::RestResponse {
                    method,
                    route,
                    status: 200,
                    body: &mut body,
                },
            );
            assert_eq!(v, Verdict::Changed, "{route}");
            let list = body
                .at(&["tabs", "messages", "messages"])
                .or_else(|| body.get("messages"))
                .unwrap();
            let msg = &list.as_list()[0].as_list()[0];
            assert_eq!(msg.get("mentions").unwrap().as_list().len(), 1, "{route}");
        }
    }

    #[test]
    fn history_pages_are_fixed_and_junk_does_not_panic() {
        let p = ValidUser::new();
        let mut h = Rec::default().answer("GET", ROUTE, 200, PROFILE);
        let mut body = j(r#"[{"content":"x <@55>"},{"content":null},"junk",{"mentions":3}]"#);
        let v = p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route: "/channels/3/messages?limit=50",
                status: 200,
                body: &mut body,
            },
        );
        assert_eq!(v, Verdict::Changed);
        assert_eq!(
            body.as_list()[0].get("mentions").unwrap().as_list().len(),
            1
        );
        let mut bad = j(r#"{"not":"a list"}"#);
        let v = p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route: "/channels/3/messages",
                status: 200,
                body: &mut bad,
            },
        );
        assert_eq!(v, Verdict::Pass);
    }

    fn profile_route(id: u64) -> String {
        format!("/users/{id}/profile?with_mutual_guilds=false&with_mutual_friends=false")
    }

    /// A host that knows users `100..100+n`, each named `u<id>`.
    fn crowd(n: u64) -> Rec {
        let mut h = Rec::default();
        for id in 100..100 + n {
            h = h.answer(
                "GET",
                &profile_route(id),
                200,
                &format!(r#"{{"user":{{"id":"{id}","username":"u{id}"}}}}"#),
            );
        }
        h
    }

    /// The owner's embed: roles with `·` and newlines, 15 users that nobody has seen.
    fn staff_embed() -> Val {
        j(r#"{"id":"900","channel_id":"7","content":"","mentions":[],
                "author":{"id":"2","username":"log","bot":true},
                "embeds":[{"title":"Staff",
                  "fields":[
                    {"name":"Redwood","value":"Redwood · ГА <@100>\nRedwood · ГА <@!101>"},
                    {"name":"Special","value":"Special Administrator\n<@102>\n<@103>\n<@104>"},
                    {"name":"More","value":"<@105> <@106> <@107> <@108>"}],
                  "description":"<@109> <@110> <@111> <@112> <@113> <@114>"}]}"#)
    }

    fn timer(p: &ValidUser, h: &mut Rec) {
        let mut tick = j(r#"{"op":0,"t":"PHOECORD_TIMER","d":{"tag":"late:0"}}"#);
        event(p, h, TIMER_EVENT, &mut tick);
    }

    fn names(msg: &Val) -> Vec<String> {
        let mut v: Vec<String> = msg
            .get("mentions")
            .unwrap()
            .as_list()
            .iter()
            .map(|u| u.str_at(&["username"]).unwrap().to_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn many_unknown_users_in_an_embed_are_all_resolved_within_the_pace() {
        let p = ValidUser::new();
        let mut h = crowd(15);
        let mut msg = staff_embed();
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg),
            Verdict::Changed
        );
        // The host's 5 calls per 5 s: five now, the rest waits for the timer.
        assert_eq!(h.rest_calls.len(), 5);
        assert_eq!(msg.get("mentions").unwrap().as_list().len(), 5);
        assert_eq!(
            h.scheduled,
            [late::SOON_MS, RETRY_MS].map(|ms| (ms, "late:0".to_string()))
        );
        let line = h.logs.iter().find(|l| l.contains("not resolved")).unwrap();
        assert!(
            line.contains("message 900") && line.contains("10 mention"),
            "{line}"
        );
        assert!(line.contains("114 (rate limit)"), "{line}");
        // Nothing goes out before the pace window is over.
        timer(&p, &mut h);
        assert!(h.dispatched.is_empty());
        assert_eq!(h.rest_calls.len(), 5);
        // Later: the next window lets the other ten through, and the client gets the update.
        p.state.lock().pace.window = Duration::ZERO;
        h.scheduled.clear();
        timer(&p, &mut h);
        // Ten left, five calls at a time: one more pass.
        assert_eq!(h.rest_calls.len(), 15);
        let sent = h.dispatched.last().unwrap();
        assert_eq!(sent.str_at(&["t"]), Some("MESSAGE_UPDATE"));
        let d = sent.get("d").unwrap();
        assert_eq!(d.get("mentions").unwrap().as_list().len(), 15);
        assert_eq!(d.str_at(&["id"]), Some("900"));
        assert!(p.late.is_empty());
        assert!(h.scheduled.is_empty(), "nothing left, no more timers");
    }

    #[test]
    fn a_late_name_sends_only_the_mentions_and_an_edit_replaces_what_waited() {
        let p = ValidUser::new();
        p.state.lock().pace.window = Duration::ZERO;
        let mut h = crowd(15).with("max_per_message", Val::Int(4));
        dispatch(&p, &mut h, "MESSAGE_CREATE", &mut staff_embed());
        timer(&p, &mut h);
        let Some(Val::Map(d)) = h.dispatched.last().unwrap().get("d") else {
            panic!("no update");
        };
        let keys: Vec<_> = d.iter().filter_map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["id", "channel_id", "mentions"]);
        // The author takes the mentions out: the names still looked up are not sent.
        assert!(!p.late.is_empty());
        let mut edit = j(
            r#"{"op":0,"t":"MESSAGE_UPDATE","d":{"id":"900","channel_id":"7",
                "content":"done","mentions":[],"embeds":[]}}"#,
        );
        dispatch(&p, &mut h, "MESSAGE_UPDATE", &mut edit);
        assert!(p.late.is_empty());
        let sent = h.dispatched.len();
        timer(&p, &mut h);
        assert_eq!(h.dispatched.len(), sent);
    }

    #[test]
    fn an_edit_while_another_message_is_looked_up_keeps_its_mentions() {
        let p = ValidUser::new();
        p.state.lock().pace.window = Duration::ZERO;
        let mut h = crowd(2);
        let late = p.late.clone();
        h.on_rest = Some(Box::new(move |call| {
            if call.contains("/users/101/") {
                late.saw(
                    "MESSAGE_UPDATE",
                    &j(r#"{"id":"1","content":"done","mentions":[]}"#),
                );
            }
        }));
        for (id, user) in [(1, 100), (2, 101)] {
            let mut m = j(&format!(
                r#"{{"d":{{"id":"{id}","channel_id":"7","content":"<@{user}>","mentions":[]}}}}"#
            ));
            event(&p, &mut h, "MESSAGE_CREATE", &mut m);
        }
        timer(&p, &mut h);
        assert_eq!(h.rest_calls.len(), 2);
        let ids: Vec<_> = h
            .dispatched
            .iter()
            .map(|u| u.str_at(&["d", "id"]))
            .collect();
        assert_eq!(ids, [Some("2")]);
    }

    #[test]
    fn the_per_message_cap_queues_the_rest_instead_of_dropping_it() {
        let p = ValidUser::new();
        p.state.lock().pace.window = Duration::ZERO;
        let mut h = crowd(15).with("max_per_message", Val::Int(4));
        let mut msg = staff_embed();
        dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg);
        assert_eq!(msg.get("mentions").unwrap().as_list().len(), 4);
        let line = h.logs.iter().find(|l| l.contains("not resolved")).unwrap();
        assert!(line.contains("104 (per-message cap)"), "{line}");
        assert_eq!(h.scheduled.len(), 2);
        for _ in 0..3 {
            timer(&p, &mut h);
        }
        assert_eq!(h.rest_calls.len(), 15);
        let d = h.dispatched.last().unwrap().get("d").unwrap();
        assert_eq!(d.get("mentions").unwrap().as_list().len(), 15);
        assert!(p.late.is_empty());
    }

    #[test]
    fn the_minute_budget_is_kept_and_the_wait_is_reported() {
        let p = ValidUser::new();
        p.state.lock().pace.window = Duration::ZERO;
        let mut h = crowd(15).with("max_per_minute", Val::Int(6));
        let mut msg = staff_embed();
        dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg);
        assert_eq!(h.rest_calls.len(), 6);
        let line = h.logs.iter().find(|l| l.contains("not resolved")).unwrap();
        assert!(line.contains("(rate limit)"), "{line}");
        timer(&p, &mut h);
        assert_eq!(h.rest_calls.len(), 6, "the budget is spent for this minute");
        assert!(!p.late.is_empty());
        assert_eq!(h.scheduled.len(), 3, "and the timer keeps ticking");
    }

    #[test]
    fn a_refused_user_in_an_embed_reaches_the_client_as_a_named_user() {
        let p = ValidUser::new();
        let mut h = Rec::default()
            .answer("GET", &profile_route(55), 403, "{}")
            .answer("GET", "/users/55", 404, "{}");
        let mut msg = j(r#"{"id":"1","channel_id":"7","content":"","mentions":[],
                "embeds":[{"fields":[{"name":"Left","value":"Redwood · ГА <@55>"}]}]}"#);
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg),
            Verdict::Changed
        );
        let m = &msg.get("mentions").unwrap().as_list()[0];
        assert_eq!(
            m.to_json(),
            serde_json::json!({
                "id": "55",
                "username": "55",
                "discriminator": "0",
                "avatar": null,
                STUB: true
            })
        );
        assert!(p.late.is_empty(), "a refusal is final");
        assert_eq!(h.scheduled.len(), 1);
        assert!(h.logs.iter().all(|l| !l.contains("not resolved")));
    }

    #[test]
    fn a_failing_lookup_is_retried_later_and_pushed_as_an_update() {
        let p = ValidUser::new();
        p.state.lock().pace.window = Duration::ZERO;
        let mut h = Rec::default().answer("GET", &profile_route(55), 500, "{}");
        let mut msg = j(r#"{"id":"1","channel_id":"7","content":"","mentions":[],
                "embeds":[{"description":"<@55>"}]}"#);
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg),
            Verdict::Pass
        );
        assert!(h.logs.iter().any(|l| l.contains("55 (lookup failed)")));
        h = h.answer("GET", &profile_route(55), 200, PROFILE);
        timer(&p, &mut h);
        let d = h.dispatched[0].get("d").unwrap();
        assert_eq!(names(d), ["zed"]);
    }

    /// An edit that carries the embeds only (a link preview arriving) must not wipe the
    /// mentions the client has for the message.
    #[test]
    fn a_message_update_with_embeds_only_keeps_the_known_mentions() {
        let p = ValidUser::new();
        let mut h = Rec::default().answer("GET", ROUTE, 200, PROFILE);
        let mut full = j(
            r#"{"id":"5","channel_id":"7","content":"hi <@8>","mentions":[{"id":"8","username":"eve"}]}"#,
        );
        dispatch(&p, &mut h, "MESSAGE_CREATE", &mut full);
        let mut edit = j(
            r#"{"op":0,"t":"MESSAGE_UPDATE","d":{"id":"5","channel_id":"7",
                "embeds":[{"description":"joined <@8> and <@55>"}]}}"#,
        );
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_UPDATE", &mut edit),
            Verdict::Changed
        );
        assert_eq!(names(edit.get("d").unwrap()), ["eve", "zed"]);
    }

    #[test]
    fn an_edited_message_with_full_data_is_fixed_in_a_real_gateway_frame() {
        use phoecord_plugin_runtime::{Chain, Outcome};
        let chain = Chain::new(vec![Box::new(ValidUser::new())]);
        let mut h = Rec::default().answer("GET", ROUTE, 200, PROFILE);
        let mut frame = j(
            r#"{"op":0,"t":"MESSAGE_UPDATE","s":3,"d":{"id":"5","channel_id":"7","content":"",
                "edited_timestamp":"2026-09-21T10:00:00+00:00","mentions":[],
                "embeds":[{"fields":[{"name":"a","value":"Special Administrator\n<@55>"}]}]}}"#,
        );
        let out = chain.dispatch(&mut h, "MESSAGE_UPDATE", &mut frame, &mut Vec::new());
        assert_eq!(out, Outcome::Untouched, "it goes on at once");
        let mut tick = j(r#"{"op":0,"d":{"tag":"late:0"}}"#);
        chain.dispatch(&mut h, TIMER_EVENT, &mut tick, &mut Vec::new());
        let frame = &h.dispatched[0];
        assert_eq!(names(frame.get("d").unwrap()), ["zed"]);
    }

    #[test]
    fn every_route_with_messages_is_fixed() {
        let one = r#"{"id":"1","channel_id":"3","content":"","embeds":[{"description":"<@55>"}]}"#;
        for (route, body) in [
            ("/channels/3/messages/1", one.to_string()),
            ("/channels/3/pins", format!("[{one}]")),
            (
                "/channels/3/messages/pins",
                format!(r#"{{"items":[{{"pinned_at":"x","message":{one}}}],"has_more":false}}"#),
            ),
            ("/users/@me/mentions", format!("[{one}]")),
        ] {
            let p = ValidUser::new();
            assert!(
                p.wants(&EventKind::RestResponse {
                    method: "GET",
                    route
                }),
                "{route}"
            );
            let mut h = Rec::default().answer("GET", ROUTE, 200, PROFILE);
            let mut body = j(&body);
            let v = p.on_event(
                &mut h,
                Event::RestResponse {
                    method: "GET",
                    route,
                    status: 200,
                    body: &mut body,
                },
            );
            assert_eq!(v, Verdict::Changed, "{route}");
        }
        // A search is a search, not one message called "search".
        let p = ValidUser::new();
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/channels/3/messages/search"
        }));
        assert!(!p.wants(&EventKind::RestResponse {
            method: "POST",
            route: "/channels/3/messages/1"
        }));
    }

    #[test]
    fn mentions_in_places_the_client_does_not_render_are_reported() {
        let p = ValidUser::new();
        let mut h = Rec::default();
        let mut msg = j(r#"{"id":"1","content":"","embeds":[{"footer":{"text":"by <@66>"}}]}"#);
        assert_eq!(
            dispatch(&p, &mut h, "MESSAGE_CREATE", &mut msg),
            Verdict::Pass
        );
        assert!(h.logs.iter().any(|l| l.contains("1 mention(s) in texts")));
        assert!(h.rest_calls.is_empty());
    }

    #[test]
    fn the_defaults_fit_a_big_embed() {
        assert_eq!(DEFAULT_PER_MESSAGE, 15);
        assert_eq!(mention_ids(&mention_text(&staff_embed())).len(), 15);
    }
}
