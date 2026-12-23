//! WhoReacted: who reacted to a message (Vencord: WhoReacted).
//!
//! Ported from Vencord `src/plugins/whoReacted/index.tsx` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; authors Ven, KannaDev, newwares, paige). Vencord fetches the
//! reactors of every reaction on screen with `GET /channels/{c}/messages/{m}/reactions/{emoji}`
//! (`limit=100`) and draws their avatars next to the count. This is the data part, on demand:
//!
//! - `/phoecord reactions <channel_id> <message_id>` reads the message and lists its reactions
//!   with their counts (one API call);
//! - `/phoecord reactions <channel_id> <message_id> <emoji>` lists up to 100 people who reacted
//!   with that emoji (one API call). `<emoji>` is the emoji itself (`👍`), a custom emoji as
//!   pasted (`<:name:123>` or `<a:name:123>`) or as `name:123`.
//!
//! Why not track `MESSAGE_REACTION_ADD`/`REMOVE` instead: the gateway only tells what changes
//! while PhoeCord is running, never who reacted before, so the list would be wrong for almost
//! every message. The REST lookup is complete. The cost is the host's limit of one API call per
//! second per plugin, which is why one command makes one call (it would otherwise need a sleep).
//!
//! Switching it on: `[plugins.who_reacted] enabled = true`, or `/phoecord toggle who_reacted`.
//!
//! **The avatars (P.7).** Up to five avatars beside the count in the native reaction
//! button on Linux x86-64, or on a separate line under the message with "+N" elsewhere. As in Vencord the reactors are fetched for the
//! reactions on screen only: the row asks ([`Reactors::show`]) and the plugin fetches them a few
//! at a time on its own timer ([`TICK_MS`]), within the host's limit of five calls in five
//! seconds; a message with more than ten reaction groups gets none. On proxy launches the
//! loader requests only drawn rows over IPC, leaving all fetches here. The plugin learns
//! the reactions from the history pages and messages the client loads, and keeps them current
//! with `MESSAGE_REACTION_ADD` / `REMOVE` / `REMOVE_ALL` / `REMOVE_EMOJI`. Super reactions
//! (`burst`) are left out. Not ported: `clickableAvatars` (a click on an avatar cannot open a
//! profile from here).

use crate::commands::{FnCmd, Subcommand};
use crate::state::Bounded;
use phoecord_core::plugin::TIMER_EVENT;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

pub const PLUGIN_ID: &str = "who_reacted";
/// Names shown for one emoji (Discord returns at most 100 per call).
const SHOW: usize = 40;
/// Reactions listed for one message.
const MAX_EMOJIS: usize = 30;
/// How often the plugin fetches what the rows asked for.
pub const TICK_MS: u64 = 750;
const TICK_TAG: &str = "fetch";
/// A tick that did not come by now is lost (the plugin was off when it was due).
const TICK_LOST: Duration = Duration::from_millis(10 * TICK_MS);
/// How long after a lookup that failed a row on screen asks again.
const RETRY: Duration = Duration::from_secs(60);
/// The most fetches per tick (the host allows five in five seconds).
const PER_TICK: usize = 2;
/// Vencord's limits: no avatars on a message with more reactions, and this many per reaction.
pub const MAX_REACTIONS: usize = 10;
pub const MAX_AVATARS: usize = 5;
/// Maximum UTF-8 bytes kept from an emoji name, including multi-codepoint emoji.
pub const MAX_NAME: usize = 128;
/// The most messages and users kept.
const MAX_MESSAGES: usize = 5000;
const MAX_USERS: usize = 20_000;
/// Scrolling through history must not leave an unbounded backlog of REST calls.
const MAX_QUEUE: usize = 128;
/// How long a row waits for asked reactors before it stops asking for frames.
pub const WAIT: Duration = Duration::from_secs(15);

/// A reaction's emoji.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Emoji {
    pub name: String,
    pub id: Option<u64>,
    pub animated: bool,
}

impl Emoji {
    fn of(e: &Val) -> Option<Emoji> {
        let name = e.str_at(&["name"]).unwrap_or_default();
        let id = e.id_at(&["id"]);
        (name.len() <= MAX_NAME && (id.is_some() || !name.is_empty())).then(|| Emoji {
            name: name.to_string(),
            id,
            animated: e.get("animated").and_then(Val::as_bool).unwrap_or(false),
        })
    }

    /// The `name` or `name:id` key of the reactions route.
    fn key(&self) -> String {
        match self.id {
            Some(id) => format!("{}:{id}", self.name),
            None => self.name.clone(),
        }
    }

    /// A custom emoji's picture.
    pub fn image(&self) -> Option<String> {
        let ext = if self.animated { "gif" } else { "png" };
        self.id
            .map(|id| format!("https://cdn.discordapp.com/emojis/{id}.{ext}?size=32"))
    }
}

/// One reaction under a message, as the row draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub emoji: Emoji,
    pub count: u32,
    /// Up to [`MAX_AVATARS`] users and their avatar hashes, never URLs from IPC.
    pub avatars: Vec<(u64, Option<String>)>,
    /// How many more reacted.
    pub more: u32,
}

struct Reaction {
    emoji: Emoji,
    count: u32,
    /// Who reacted; `None` until fetched.
    users: Option<Vec<u64>>,
    asked: Option<Instant>,
}

struct Note {
    channel: u64,
    reactions: Vec<Reaction>,
}

struct Store {
    messages: Bounded<u64, Note>,
    /// user -> avatar hash (`None`: the default avatar).
    avatars: Bounded<u64, Option<String>>,
    queue: VecDeque<(u64, Emoji)>,
}

impl Store {
    /// Keep only valid hashes, including for avatars learned from live events.
    fn avatar(&mut self, user: u64, hash: Option<&str>) {
        let hash = hash.filter(|h| crate::mention_avatars::is_hash(h));
        self.avatars.insert(user, hash.map(str::to_owned));
    }

    /// A fresh history page or live removal can replace a reaction during a fetch.
    /// Do not give an old response to a new group that happens to use the same emoji.
    fn requested(&mut self, id: u64, emoji: &Emoji, asked: Instant) -> Option<&mut Reaction> {
        self.messages
            .get_mut(&id)?
            .reactions
            .iter_mut()
            .find(|r| r.emoji == *emoji && r.asked == Some(asked) && r.users.is_none())
    }

    /// The list can change between a draw and a tick. Never fetch a removed, expired or
    /// already answered reaction, even when the same message has since been loaded again.
    fn next(&mut self) -> Option<(u64, Emoji, u64, Instant)> {
        while let Some((id, emoji)) = self.queue.pop_front() {
            let Some(note) = self.messages.get_mut(&id) else {
                continue;
            };
            let too_many = note.reactions.len() > MAX_REACTIONS;
            let Some(r) = note.reactions.iter_mut().find(|r| r.emoji == emoji) else {
                continue;
            };
            if let Some(at) = r.asked
                && r.users.is_none()
            {
                if !too_many && at.elapsed() < WAIT {
                    return Some((id, emoji, note.channel, at));
                }
                r.asked = None;
            }
        }
        None
    }
}

/// The built-in plugin's reactions, read by the local row UI or the proxy's IPC handler.
pub struct Reactors {
    store: Mutex<Store>,
    /// When the next tick was asked for.
    ticking: Mutex<Option<Instant>>,
}

impl Default for Reactors {
    fn default() -> Self {
        Reactors {
            store: Mutex::new(Store {
                messages: Bounded::new(MAX_MESSAGES),
                avatars: Bounded::new(MAX_USERS),
                queue: VecDeque::new(),
            }),
            ticking: Mutex::default(),
        }
    }
}

/// A user's avatar, 32 pixels. Build the URL locally even on the proxy transport.
pub fn avatar_url(user: u64, hash: Option<&str>) -> String {
    match hash.filter(|h| crate::mention_avatars::is_hash(h)) {
        Some(h) => format!("https://cdn.discordapp.com/avatars/{user}/{h}.png?size=32"),
        None => crate::mention_avatars::default_url(user),
    }
}

/// A reaction of a message object, without super reactions; `None` for one with none.
fn reaction_of(r: &Val) -> Option<(Emoji, u32)> {
    let emoji = Emoji::of(r.get("emoji")?)?;
    let count = r
        .at(&["count_details", "normal"])
        .or_else(|| r.get("count"))
        .and_then(Val::as_i64)
        .unwrap_or(0);
    (count > 0).then_some((emoji, count as u32))
}

impl Reactors {
    fn lock(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What `message`'s row shows, and whether reactors it asked for are still coming (the row
    /// then asks for frames). The first call for a reaction asks for its reactors. `None`: no
    /// reactions known, or more than [`MAX_REACTIONS`].
    pub fn show(&self, message: u64) -> Option<(Vec<Shown>, bool)> {
        let mut st = self.lock();
        let Store {
            messages,
            avatars,
            queue,
        } = &mut *st;
        let note = messages.get_mut(&message)?;
        if note.reactions.is_empty() || note.reactions.len() > MAX_REACTIONS {
            return None;
        }
        let now = Instant::now();
        let mut pending = false;
        let mut shown = Vec::new();
        for r in &mut note.reactions {
            let Some(users) = &r.users else {
                let asked = r.asked.filter(|at| now.duration_since(*at) < RETRY);
                match asked {
                    None if queue.len() < MAX_QUEUE => {
                        r.asked = Some(now);
                        queue.push_back((message, r.emoji.clone()));
                        pending = true;
                    }
                    None => {}
                    Some(at) => pending |= now.duration_since(at) < WAIT,
                }
                continue;
            };
            if users.is_empty() {
                continue;
            }
            let faces: Vec<_> = users
                .iter()
                .take(MAX_AVATARS)
                .map(|&u| (u, avatars.get(&u).cloned().flatten()))
                .collect();
            shown.push(Shown {
                emoji: r.emoji.clone(),
                count: r.count,
                more: r.count.saturating_sub(faces.len() as u32),
                avatars: faces,
            });
        }
        (!shown.is_empty() || pending).then_some((shown, pending))
    }

    /// Notes a message object's reactions; reactors already fetched stay when the count did not
    /// change.
    fn note(&self, channel: u64, m: &Val) {
        let Some(id) = m.id_at(&["id"]) else {
            return;
        };
        let list: Vec<(Emoji, u32)> = m
            .get("reactions")
            .map(Val::as_list)
            .unwrap_or(&[])
            .iter()
            .filter_map(reaction_of)
            .collect();
        let mut st = self.lock();
        // Remember even a bare message: its very first reaction can arrive live.
        let old = st.messages.remove(&id);
        let reactions = list
            .into_iter()
            .map(|(emoji, count)| {
                let kept = old.as_ref().and_then(|n| {
                    n.reactions
                        .iter()
                        .find(|r| r.emoji == emoji && r.count == count)
                });
                Reaction {
                    users: kept.and_then(|r| r.users.clone()),
                    asked: kept.and_then(|r| r.asked),
                    emoji,
                    count,
                }
            })
            .collect();
        st.messages.insert(id, Note { channel, reactions });
    }

    /// A reaction added or removed live.
    fn live(&self, name: &str, d: &Val) {
        let Some(message) = d.id_at(&["message_id"]) else {
            return;
        };
        let mut st = self.lock();
        if let (Some(user), Some(hash)) = (
            d.id_at(&["member", "user", "id"]),
            d.at(&["member", "user", "avatar"]),
        ) {
            st.avatar(user, hash.as_str());
        }
        let Some(note) = st.messages.get_mut(&message) else {
            return;
        };
        if name == "MESSAGE_REACTION_REMOVE_ALL" {
            note.reactions.clear();
            return;
        }
        let burst = d.get("burst").and_then(Val::as_bool) == Some(true);
        let (Some(emoji), false) = (d.get("emoji").and_then(Emoji::of), burst) else {
            return;
        };
        let user = d.id_at(&["user_id"]);
        let at = note.reactions.iter().position(|r| r.emoji == emoji);
        match (name, at) {
            ("MESSAGE_REACTION_REMOVE_EMOJI", Some(i)) => {
                note.reactions.remove(i);
            }
            ("MESSAGE_REACTION_ADD", Some(i)) => {
                let r = &mut note.reactions[i];
                r.count += 1;
                if let (Some(users), Some(u)) = (&mut r.users, user)
                    && !users.contains(&u)
                {
                    users.push(u);
                }
            }
            ("MESSAGE_REACTION_ADD", None) => note.reactions.push(Reaction {
                emoji,
                count: 1,
                users: user.map(|u| vec![u]),
                asked: None,
            }),
            ("MESSAGE_REACTION_REMOVE", Some(i)) => {
                let r = &mut note.reactions[i];
                r.count = r.count.saturating_sub(1);
                if let (Some(users), Some(u)) = (&mut r.users, user) {
                    users.retain(|x| *x != u);
                }
                if r.count == 0 {
                    note.reactions.remove(i);
                }
            }
            _ => {}
        }
    }

    fn ticking(&self) -> MutexGuard<'_, Option<Instant>> {
        self.ticking.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a tick has to be asked for now (and notes that it is).
    fn tick_due(&self, now: Instant) -> bool {
        let mut ticking = self.ticking();
        let due = ticking.is_none_or(|at| now.saturating_duration_since(at) > TICK_LOST);
        if due {
            *ticking = Some(now);
        }
        due
    }

    /// Fetches up to [`PER_TICK`] asked reactors; a refusal (the host's limit) waits for the
    /// next tick, a failure that may pass (no network, 429, 5xx) for [`RETRY`].
    fn fetch(&self, host: &mut dyn Host) {
        for _ in 0..PER_TICK {
            let Some((message, emoji, channel, asked)) = self.lock().next() else {
                return;
            };
            let route = format!(
                "/channels/{channel}/messages/{message}/reactions/{}?limit=100&type=0",
                encode(&emoji.key())
            );
            let users = match host.rest("GET", &route, None) {
                Ok(r) if r.status == 200 => {
                    r.body.map(|b| b.as_list().to_vec()).unwrap_or_default()
                }
                Ok(r) if r.status == 429 || r.status >= 500 => continue,
                Ok(_) => Vec::new(),
                Err(e) if e.contains("rate limited") => {
                    let mut st = self.lock();
                    if st.queue.len() < MAX_QUEUE {
                        st.queue.push_front((message, emoji));
                    } else if let Some(r) = st.requested(message, &emoji, asked) {
                        r.asked = None;
                    }
                    return;
                }
                Err(_) => continue,
            };
            let mut st = self.lock();
            let mut ids = Vec::new();
            for u in &users {
                if let Some(id) = u.id_at(&["id"]) {
                    ids.push(id);
                    st.avatar(id, u.str_at(&["avatar"]));
                }
            }
            if let Some(r) = st.requested(message, &emoji, asked) {
                r.users = Some(ids);
            }
        }
    }
}

/// The reactors of the built-in plugin in this process.
pub fn shared_reactors() -> Arc<Reactors> {
    static SHARED: OnceLock<Arc<Reactors>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// `GET /channels/{id}/messages`: the history the client loads, and the channel.
fn history_channel(method: &str, route: &str) -> Option<u64> {
    let path = route.split('?').next().unwrap_or_default();
    match path
        .trim_matches('/')
        .split('/')
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["channels", c, "messages"] if method == "GET" => c.parse().ok(),
        _ => None,
    }
}

const LIVE: &[&str] = &[
    "MESSAGE_REACTION_ADD",
    "MESSAGE_REACTION_REMOVE",
    "MESSAGE_REACTION_REMOVE_ALL",
    "MESSAGE_REACTION_REMOVE_EMOJI",
];

pub struct WhoReacted {
    manifest: Manifest,
    reactors: Arc<Reactors>,
}

impl WhoReacted {
    pub fn new() -> WhoReacted {
        WhoReacted::with_reactors(shared_reactors())
    }

    /// A plugin that keeps its reactions in `reactors`.
    pub fn with_reactors(reactors: Arc<Reactors>) -> WhoReacted {
        WhoReacted {
            reactors,
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "WhoReacted",
                    env!("CARGO_PKG_VERSION"),
                    "Lists who reacted to a message",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("WhoReacted".into());
                m
            },
        }
    }

    /// The `/phoecord reactions` command. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        FnCmd::new(
            PLUGIN_ID,
            "reactions",
            "List the reactions of a message, or who reacted with one emoji",
            |host, args| {
                let (Some(channel), Some(message)) = (
                    args.get("channel_id").and_then(digits),
                    args.get("message_id").and_then(digits),
                ) else {
                    return "Give a numeric channel id and message id.".into();
                };
                match args.get("emoji").map(str::trim).filter(|e| !e.is_empty()) {
                    None => list_reactions(host, channel, message),
                    Some(emoji) => list_reactors(host, channel, message, emoji),
                }
            },
        )
        .option("channel_id", "Channel id", true)
        .option("message_id", "Message id", true)
        .option(
            "emoji",
            "Emoji to list the reactors of; empty lists the reactions",
            false,
        )
        .boxed()
    }
}

impl Default for WhoReacted {
    fn default() -> Self {
        Self::new()
    }
}

/// An id made only of digits (ids are not parsed to numbers so any width works).
fn digits(s: &str) -> Option<&str> {
    let s = s.trim();
    (!s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit())).then_some(s)
}

/// The `name` or `name:id` key Discord's reactions route wants, from what a user typed.
fn emoji_key(input: &str) -> String {
    let t = input.trim();
    match t.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
        Some(inner) => inner
            .trim_start_matches('a')
            .trim_start_matches(':')
            .to_string(),
        None => t.trim_start_matches(':').to_string(),
    }
}

/// Percent-encode everything but unreserved characters (a `:` stays, Discord wants `name:id`).
fn encode(key: &str) -> String {
    let mut out = String::new();
    for b in key.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b':') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// How an emoji is shown and typed back: unicode as is, custom as `<:name:id>`.
fn emoji_label(e: &Val) -> String {
    let name = e.str_at(&["name"]).unwrap_or("?");
    match e.id_at(&["id"]) {
        Some(id) => format!("<:{name}:{id}>"),
        None => name.to_string(),
    }
}

fn get(host: &mut dyn Host, route: &str) -> Result<Val, String> {
    let r = host.rest("GET", route, None)?;
    match (r.status, r.body) {
        (200, Some(b)) => Ok(b),
        (403, _) => Err("Discord answered 403: you cannot read that channel or message".into()),
        (404, _) => Err("Discord answered 404: no such message (check the ids)".into()),
        (s, _) => Err(format!("Discord answered {s}")),
    }
}

fn list_reactions(host: &mut dyn Host, channel: &str, message: &str) -> String {
    // `GET .../messages/{id}` is closed to user accounts: the page around it, as the client jumps.
    let route = format!("/channels/{channel}/messages?limit=1&around={message}");
    let page = match get(host, &route) {
        Ok(page) => page,
        Err(e) => return format!("Could not read the message: {e}."),
    };
    let id = message.parse().ok();
    let Some(msg) = page.as_list().iter().find(|m| m.id_at(&["id"]) == id) else {
        return "Could not read the message: no such message (check the ids).".into();
    };
    let reactions = msg.get("reactions").map(Val::as_list).unwrap_or(&[]);
    if reactions.is_empty() {
        return "That message has no reactions.".into();
    }
    let mut out = format!("**{} reactions**", reactions.len());
    for r in reactions.iter().take(MAX_EMOJIS) {
        let count = r.get("count").and_then(Val::as_i64).unwrap_or(0);
        let Some(e) = r.get("emoji") else { continue };
        out.push_str(&format!("\n- {} x{count}", emoji_label(e)));
    }
    out.push_str("\nAdd the emoji as the last argument to see who reacted with it.");
    out
}

fn list_reactors(host: &mut dyn Host, channel: &str, message: &str, emoji: &str) -> String {
    let key = emoji_key(emoji);
    if key.is_empty() {
        return "Give the emoji itself or a custom emoji like `<:name:123>`.".into();
    }
    let route = format!(
        "/channels/{channel}/messages/{message}/reactions/{}?limit=100&type=0",
        encode(&key)
    );
    let users = match get(host, &route) {
        Ok(b) => b,
        Err(e) => return format!("Could not read the reactors: {e}."),
    };
    let users = users.as_list();
    if users.is_empty() {
        return format!("Nobody reacted with {emoji}.");
    }
    let names: Vec<String> = users
        .iter()
        .map(|u| {
            let name = u
                .str_at(&["global_name"])
                .filter(|s| !s.is_empty())
                .or_else(|| u.str_at(&["username"]))
                .unwrap_or("unknown");
            match u.id_at(&["id"]) {
                Some(id) => format!("{name} (<@{id}>)"),
                None => name.to_string(),
            }
        })
        .collect();
    let mut out = format!("**{} reacted with {emoji}**", names.len());
    for n in names.iter().take(SHOW) {
        out.push_str(&format!("\n- {n}"));
    }
    if names.len() > SHOW {
        out.push_str(&format!("\n...and {} more", names.len() - SHOW));
    }
    out
}

impl Plugin for WhoReacted {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => {
                matches!(*name, "MESSAGE_CREATE" | "MESSAGE_UPDATE")
                    || *name == TIMER_EVENT
                    || LIVE.contains(name)
            }
            EventKind::RestResponse { method, route } => history_channel(method, route).is_some(),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, .. } if name == TIMER_EVENT => {
                *self.reactors.ticking() = None;
                self.reactors.fetch(host);
            }
            Event::Dispatch { name, payload, .. } => {
                let d = crate::state::dispatch_data(payload);
                if LIVE.contains(&name) {
                    self.reactors.live(name, d);
                } else if (name == "MESSAGE_CREATE" || d.get("reactions").is_some())
                    && let Some(channel) = d.id_at(&["channel_id"])
                {
                    self.reactors.note(channel, d);
                }
            }
            Event::RestResponse {
                method,
                route,
                status: 200,
                body,
            } => {
                if let Some(channel) = history_channel(method, route) {
                    for m in body.as_list() {
                        self.reactors.note(channel, m);
                    }
                }
            }
            _ => {}
        }
        // The rows ask between events: keep a tick coming to fetch what they asked for.
        if self.reactors.tick_due(Instant::now()) && host.schedule(TICK_MS, TICK_TAG).is_err() {
            *self.reactors.ticking() = None;
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Args;
    use crate::testutil::Rec;

    fn run(h: &mut Rec, opts: &[(&str, &str)]) -> String {
        WhoReacted::new().command().run(
            h,
            &Args {
                options: opts
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            },
        )
    }

    const AROUND: &str = "/channels/1/messages?limit=1&around=9";
    const MSG: &str = r#"{"id":"9","reactions":[
        {"count":3,"emoji":{"id":null,"name":"👍"}},
        {"count":1,"emoji":{"id":"555","name":"party"}}]}"#;

    #[test]
    fn lists_reactions_with_counts() {
        let mut h = Rec::default().answer("GET", AROUND, 200, &format!("[{MSG}]"));
        let out = run(&mut h, &[("channel_id", "1"), ("message_id", "9")]);
        assert!(out.contains("2 reactions"), "{out}");
        assert!(out.contains("\u{1f44d} x3"));
        assert!(out.contains("<:party:555> x1"));
        assert_eq!(h.rest_calls.len(), 1);
    }

    #[test]
    fn lists_reactors_for_unicode_and_custom_emoji() {
        let route = "/channels/1/messages/9/reactions/%F0%9F%91%8D?limit=100&type=0";
        let mut h = Rec::default().answer(
            "GET",
            route,
            200,
            r#"[{"id":"5","username":"ann"},{"id":"6","username":"bob","global_name":"Bob"},{"x":1}]"#,
        );
        let out = run(
            &mut h,
            &[
                ("channel_id", "1"),
                ("message_id", "9"),
                ("emoji", "\u{1f44d}"),
            ],
        );
        assert!(out.contains("3 reacted with"), "{out}");
        assert!(
            out.contains("ann (<@5>)") && out.contains("Bob (<@6>)") && out.contains("unknown")
        );

        let route = "/channels/1/messages/9/reactions/party:555?limit=100&type=0";
        let mut h = Rec::default().answer("GET", route, 200, "[]");
        let out = run(
            &mut h,
            &[
                ("channel_id", "1"),
                ("message_id", "9"),
                ("emoji", "<:party:555>"),
            ],
        );
        assert!(out.starts_with("Nobody reacted"), "{out}");
        assert_eq!(h.rest_calls[0].0, format!("GET {route}"));
    }

    #[test]
    fn keys_and_encoding() {
        assert_eq!(emoji_key("<a:wave:42>"), "wave:42");
        assert_eq!(emoji_key("<:a_b:42>"), "a_b:42");
        assert_eq!(emoji_key("name:42"), "name:42");
        assert_eq!(encode("\u{1f44d}"), "%F0%9F%91%8D");
    }

    #[test]
    fn errors_bad_ids_and_disabled() {
        let mut h = Rec::default();
        assert!(run(&mut h, &[("channel_id", "x"), ("message_id", "9")]).contains("numeric"));
        assert!(run(&mut h, &[("channel_id", "1")]).contains("numeric"));
        assert!(h.rest_calls.is_empty());
        let out = run(&mut h, &[("channel_id", "1"), ("message_id", "9")]);
        assert!(out.contains("404"), "{out}");
        let mut h = Rec::default().answer("GET", AROUND, 200, r#"[{"id":"9","reactions":"?"}]"#);
        assert!(run(&mut h, &[("channel_id", "1"), ("message_id", "9")]).contains("no reactions"));
        // Deleted: the page has its neighbour.
        let mut h = Rec::default().answer("GET", AROUND, 200, r#"[{"id":"8"}]"#);
        let out = run(&mut h, &[("channel_id", "1"), ("message_id", "9")]);
        assert!(out.contains("no such message"), "{out}");
        let mut h = Rec::default();
        h.plugins.insert(PLUGIN_ID.into(), false);
        assert!(run(&mut h, &[("channel_id", "1"), ("message_id", "9")]).contains("is off"));
        assert!(h.rest_calls.is_empty());
    }

    fn dispatch(p: &WhoReacted, h: &mut Rec, name: &str, d: &str) {
        let mut payload = crate::testutil::j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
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

    fn history(p: &WhoReacted, h: &mut Rec, body: &str) {
        let route = "/channels/1/messages?limit=50";
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route
        }));
        let mut body = crate::testutil::j(body);
        p.on_event(
            h,
            Event::RestResponse {
                method: "GET",
                route,
                status: 200,
                body: &mut body,
            },
        );
    }

    const PAGE: &str = r#"[{"id":"9","reactions":[
        {"count":7,"count_details":{"normal":7,"burst":0},"emoji":{"id":null,"name":"👍"}},
        {"count":1,"count_details":{"normal":0,"burst":1},"emoji":{"id":null,"name":"🔥"}},
        {"count":1,"emoji":{"id":"555","name":"party","animated":true}}]},
        {"id":"10","content":"no reactions"}]"#;
    const THUMBS: &str = "/channels/1/messages/9/reactions/%F0%9F%91%8D?limit=100&type=0";
    const PARTY: &str = "/channels/1/messages/9/reactions/party:555?limit=100&type=0";

    #[test]
    fn the_row_asks_and_the_tick_fetches_the_avatars() {
        let store = Arc::new(Reactors::default());
        let p = WhoReacted::with_reactors(store.clone());
        let mut h = Rec::default()
            .answer(
                "GET",
                THUMBS,
                200,
                r#"[{"id":"5","avatar":"0123456789abcdef0123456789abcdef"},{"id":"4194304","avatar":null},{"id":"7"},{"id":"8"},{"id":"11"},{"id":"12"}]"#,
            )
            .answer("GET", PARTY, 200, r#"[{"id":"5","avatar":"0123456789abcdef0123456789abcdef"}]"#);
        history(&p, &mut h, PAGE);
        assert_eq!(h.scheduled, [(TICK_MS, TICK_TAG.to_string())]);
        assert_eq!(store.show(10), None, "no reactions");
        // The first look asks for both reactions (not the super reaction).
        assert_eq!(store.show(9), Some((Vec::new(), true)));
        assert!(h.rest_calls.is_empty());
        dispatch(&p, &mut h, TIMER_EVENT, r#"{"tag":"fetch"}"#);
        assert_eq!(h.rest_calls.len(), 2);
        let (shown, pending) = store.show(9).unwrap();
        assert!(!pending);
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[0].count, 7);
        assert_eq!(shown[0].avatars.len(), MAX_AVATARS);
        assert_eq!(shown[0].more, 2);
        assert_eq!(
            shown[0]
                .avatars
                .iter()
                .take(2)
                .map(|(id, h)| avatar_url(*id, h.as_deref()))
                .collect::<Vec<_>>(),
            [
                "https://cdn.discordapp.com/avatars/5/0123456789abcdef0123456789abcdef.png?size=32"
                    .to_string(),
                "https://cdn.discordapp.com/embed/avatars/1.png".to_string()
            ]
        );
        assert_eq!(
            shown[1].emoji.image().as_deref(),
            Some("https://cdn.discordapp.com/emojis/555.gif?size=32")
        );
        // Asked once: a second look fetches nothing more.
        dispatch(&p, &mut h, TIMER_EVENT, r#"{"tag":"fetch"}"#);
        assert_eq!(h.rest_calls.len(), 2);
    }

    #[test]
    fn live_reactions_keep_the_avatars_current() {
        let store = Arc::new(Reactors::default());
        let p = WhoReacted::with_reactors(store.clone());
        let mut h = Rec::default().answer("GET", PARTY, 200, r#"[{"id":"5"}]"#);
        history(
            &p,
            &mut h,
            r#"[{"id":"9","reactions":[{"count":1,"emoji":{"id":"555","name":"party"}}]}]"#,
        );
        store.show(9);
        dispatch(&p, &mut h, TIMER_EVENT, "{}");
        let add = r#"{"message_id":"9","user_id":"6","emoji":{"id":"555","name":"party"},"member":{"user":{"id":"6","avatar":"a_0123456789abcdef0123456789abcdef"}}}"#;
        dispatch(&p, &mut h, "MESSAGE_REACTION_ADD", add);
        let (shown, _) = store.show(9).unwrap();
        assert_eq!(shown[0].count, 2);
        assert_eq!(
            shown[0].avatars[1],
            (6, Some("a_0123456789abcdef0123456789abcdef".into()))
        );
        // A new emoji, from the one who added it.
        dispatch(
            &p,
            &mut h,
            "MESSAGE_REACTION_ADD",
            r#"{"message_id":"9","user_id":"6","emoji":{"id":null,"name":"👍"}}"#,
        );
        assert_eq!(store.show(9).unwrap().0.len(), 2);
        // A super reaction is left out.
        dispatch(
            &p,
            &mut h,
            "MESSAGE_REACTION_ADD",
            r#"{"message_id":"9","user_id":"6","burst":true,"emoji":{"id":null,"name":"🔥"}}"#,
        );
        assert_eq!(store.show(9).unwrap().0.len(), 2);
        dispatch(
            &p,
            &mut h,
            "MESSAGE_REACTION_REMOVE",
            r#"{"message_id":"9","user_id":"6","emoji":{"id":null,"name":"👍"}}"#,
        );
        assert_eq!(store.show(9).unwrap().0.len(), 1);
        dispatch(
            &p,
            &mut h,
            "MESSAGE_REACTION_REMOVE_EMOJI",
            r#"{"message_id":"9","emoji":{"id":"555","name":"party"}}"#,
        );
        assert_eq!(store.show(9), None);
    }

    #[test]
    fn only_current_known_reactions_reach_rest_and_the_backlog_is_bounded() {
        let store = Arc::new(Reactors::default());
        let p = WhoReacted::with_reactors(store.clone());
        let mut h = Rec::default();
        history(&p, &mut h, PAGE);
        assert_eq!(store.show(99), None);
        assert_eq!(store.show(9), Some((vec![], true)));
        dispatch(
            &p,
            &mut h,
            "MESSAGE_REACTION_REMOVE_ALL",
            r#"{"message_id":"9"}"#,
        );
        dispatch(&p, &mut h, TIMER_EVENT, "{}");
        assert!(h.rest_calls.is_empty());
        for id in 1..=MAX_QUEUE as u64 {
            store.note(
                1,
                &crate::testutil::j(&MSG.replace(r#""9""#, &id.to_string())),
            );
            store.show(id);
        }
        assert_eq!(store.lock().queue.len(), MAX_QUEUE);
    }

    #[test]
    fn a_slow_lookup_cannot_replace_a_new_group_for_the_same_emoji() {
        let store = Reactors::default();
        let message =
            crate::testutil::j(r#"{"id":"9","reactions":[{"count":2,"emoji":{"name":"👍"}}]}"#);
        store.note(1, &message);
        store.show(9);
        let (id, emoji, _, asked) = store.lock().next().unwrap();
        assert!(store.lock().requested(id, &emoji, asked).is_some());
        store.live(
            "MESSAGE_REACTION_REMOVE_ALL",
            &crate::testutil::j(r#"{"message_id":"9"}"#),
        );
        store.live(
            "MESSAGE_REACTION_ADD",
            &crate::testutil::j(r#"{"message_id":"9","user_id":"7","emoji":{"name":"👍"}}"#),
        );
        assert!(store.lock().requested(id, &emoji, asked).is_none());
        assert_eq!(store.show(id).unwrap().0[0].avatars, [(7, None)]);
    }

    #[test]
    fn the_first_live_reaction_on_a_known_bare_message_needs_no_lookup() {
        let store = Arc::new(Reactors::default());
        let p = WhoReacted::with_reactors(store.clone());
        let mut h = Rec::default();
        history(&p, &mut h, PAGE);
        dispatch(
            &p,
            &mut h,
            "MESSAGE_REACTION_ADD",
            r#"{"message_id":"10","user_id":"7","emoji":{"id":"555","name":"party"}}"#,
        );
        let (shown, pending) = store.show(10).unwrap();
        assert!(!pending);
        assert_eq!(shown[0].avatars, [(7, None)]);
        assert_eq!(avatar_url(7, Some("../bad")), avatar_url(7, None));
        assert!(h.rest_calls.is_empty());
    }

    #[test]
    fn a_refusal_waits_and_many_reactions_get_none() {
        let store = Arc::new(Reactors::default());
        let p = WhoReacted::with_reactors(store.clone());
        // No answer set up: the test host refuses like a rate limit only when told; a 404 is
        // an empty list.
        let mut h = Rec::default();
        history(
            &p,
            &mut h,
            r#"[{"id":"9","reactions":[{"count":1,"emoji":{"id":"555","name":"party"}}]}]"#,
        );
        store.show(9);
        dispatch(&p, &mut h, TIMER_EVENT, "{}");
        assert_eq!(
            store.show(9),
            None,
            "nobody: nothing shown, nothing pending"
        );
        let many: Vec<String> = (0..=MAX_REACTIONS)
            .map(|i| format!(r#"{{"count":1,"emoji":{{"id":"{}","name":"e"}}}}"#, 100 + i))
            .collect();
        history(
            &p,
            &mut h,
            &format!(r#"[{{"id":"9","reactions":[{}]}}]"#, many.join(",")),
        );
        assert_eq!(store.show(9), None);
    }

    #[test]
    fn switched_off_and_on_again_the_plugin_ticks_again() {
        let p = WhoReacted::with_reactors(Arc::default());
        let mut h = Rec::default();
        history(&p, &mut h, PAGE);
        history(&p, &mut h, PAGE);
        assert_eq!(h.scheduled.len(), 1);
        // The tick was due while the plugin was off, so it never came.
        *p.reactors.ticking() = Instant::now().checked_sub(TICK_LOST + Duration::from_secs(1));
        history(&p, &mut h, PAGE);
        assert_eq!(h.scheduled.len(), 2);
    }

    #[test]
    fn a_failed_lookup_is_tried_again_while_the_row_is_on_screen() {
        let store = Arc::new(Reactors::default());
        let p = WhoReacted::with_reactors(store.clone());
        let mut h = Rec::default().answer_once("GET", PARTY, 502, "{}").answer(
            "GET",
            PARTY,
            200,
            r#"[{"id":"5"}]"#,
        );
        let page = r#"[{"id":"9","reactions":[{"count":1,"emoji":{"id":"555","name":"party"}}]}]"#;
        history(&p, &mut h, page);
        store.show(9);
        dispatch(&p, &mut h, TIMER_EVENT, "{}");
        store.show(9);
        dispatch(&p, &mut h, TIMER_EVENT, "{}");
        assert_eq!(h.rest_calls.len(), 1, "not at once");
        let long_ago = Instant::now().checked_sub(RETRY).unwrap();
        store.lock().messages.get_mut(&9).unwrap().reactions[0].asked = Some(long_ago);
        assert_eq!(store.show(9), Some((vec![], true)));
        dispatch(&p, &mut h, TIMER_EVENT, "{}");
        assert_eq!(store.show(9).unwrap().0[0].avatars, [(5, None)]);
    }
}
