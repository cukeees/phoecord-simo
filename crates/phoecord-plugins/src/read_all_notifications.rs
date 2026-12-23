//! ReadAllNotificationsButton: mark every unread channel as read (data part).
//!
//! Ported from Vencord `src/plugins/readAllNotificationsButton/index.tsx` (GPL-3.0-or-later,
//! Copyright (c) 2023 Vendicated and contributors; author kemo). Vencord puts a "Read All" button
//! above the server list; it collects every channel and joined thread of every server that has
//! unread messages and dispatches `BULK_ACK` to the client. Here the button sits in the server
//! list (and `/phoecord readall` does the same), and the ack goes to Discord as
//! `POST /read-states/ack-bulk` (what the client's own `BULK_ACK` sends), so every device is
//! marked read. Unread DMs and group DMs are marked too.
//!
//! How it knows what is unread: the plugin follows `READY` (guilds with their channels and joined
//! threads, DMs, read states), `GUILD_CREATE`, channel and thread updates, `MESSAGE_CREATE`,
//! `MESSAGE_ACK`, the newest message ids of servers the client has not opened (`PASSIVE_UPDATE_V1`,
//! `PASSIVE_UPDATE_V2`, `CHANNEL_UNREAD_UPDATE`: Discord sends those servers no `MESSAGE_CREATE`)
//! and the client's own acks (`POST …/messages/{id}/ack`, `POST
//! /read-states/ack-bulk`), and keeps only ids: for each channel the last message id and the
//! last read id, for each account of the client (the account switcher keeps several). A channel counts as unread when its last message is newer than the last read
//! one. A server channel or thread Discord sent no read state for counts as read up to the moment
//! you joined the server (or the thread), as the client counts it; a DM without one is left alone.
//!
//! #782: Phoenix asks `READY` for the read states changed since its own cache only
//! (`client_state.read_state_version`), so the plugin saw two or three of them and found almost
//! nothing unread. The proxy now asks for all of them while this plugin is on
//! (`phoecord_transport::full_ready::ask_full_read_state`). After Discord accepts an ack, the
//! client gets a `MESSAGE_ACK` for each channel, so its badges clear at once even when Discord's
//! own echo reaches only the other sessions.
//!
//! Limits: nothing is sent automatically. One request carries at most `max_channels` channels
//! (default 100, the most the client sends at once, never more than 100); if more are unread, the
//! rest follow in further requests about [`NEXT_MS`] apart (at most [`MAX_ROUNDS`] per click), and
//! a 429 waits for Discord's `retry-after`. If Discord refuses a request that holds channels with
//! no read state (one you may not see), it is sent again with the others only.
//!
//! The button (2.4.24, entry [`BUTTON`] in `MenuKind::ServerList`): a "Read All" button under Home in
//! the server list on Phoenix, drawn by the loader. A click runs the same ack as the command and
//! tells you the result in a notification.

use crate::commands::{Kept, Subcommand, invocation, is_interaction, kept_answer};
use crate::quest_master::parse_iso;
use crate::state::{Shared, dispatch_data};
use phoecord_core::plugin::TIMER_EVENT;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Plugin, UiEvent, Val, Verdict,
};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const PLUGIN_ID: &str = "read_all_notifications_button";
const TITLE: &str = "ReadAllNotificationsButton";
const SUB: &str = "readall";
const BATCH: i64 = 100;
/// The server list button's entry id.
pub const BUTTON: &str = "read_all";
/// The timer tag of the next request of a run.
const NEXT: &str = "read_all_next";
/// Pause between two requests of one run, in ms.
const NEXT_MS: u64 = 1_500;
/// The most requests one click sends (with the default 100 per request: 3000 channels).
const MAX_ROUNDS: u32 = 30;
const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;
const DM: i64 = 1;
const GROUP_DM: i64 = 3;
const EVENTS: &[&str] = &[
    "READY",
    "GUILD_CREATE",
    "GUILD_DELETE",
    "CHANNEL_CREATE",
    "CHANNEL_UPDATE",
    "CHANNEL_DELETE",
    "THREAD_CREATE",
    "THREAD_UPDATE",
    "THREAD_DELETE",
    "THREAD_LIST_SYNC",
    "MESSAGE_CREATE",
    "MESSAGE_ACK",
    "PASSIVE_UPDATE_V1",
    "PASSIVE_UPDATE_V2",
    "CHANNEL_UNREAD_UPDATE",
];

/// Text, voice, announcement, stage, forum and media channels, the three thread kinds, DMs and
/// group DMs. A forum's (or media channel's) last message is its newest post, and the client shows
/// it unread until that is acked, as Vencord's `GuildChannelStore` `SELECTABLE` list acks it.
fn readable_kind(kind: i64) -> bool {
    matches!(
        kind,
        0 | 2 | 5 | 13 | 15 | 16 | 10 | 11 | 12 | DM | GROUP_DM
    )
}

/// The first snowflake of the moment of an ISO 8601 time (`joined_at`, `join_timestamp`).
fn snowflake_of(iso: Option<&str>) -> u64 {
    iso.and_then(parse_iso)
        .map(|ms| ((ms - DISCORD_EPOCH_MS).max(0) as u64) << 22)
        .unwrap_or(0)
}

/// `(channel, message)` of the client's own `POST /channels/{c}/messages/{m}/ack`.
fn acked(method: &str, route: &str) -> Option<(u64, u64)> {
    if method != "POST" {
        return None;
    }
    let route = route.split('?').next().unwrap_or(route);
    let parts: Vec<&str> = route.trim_matches('/').split('/').collect();
    match parts.as_slice() {
        ["channels", channel, "messages", message, "ack"] => {
            Some((channel.parse().ok()?, message.parse().ok()?))
        }
        _ => None,
    }
}

fn is_bulk_ack(method: &str, route: &str) -> bool {
    method == "POST"
        && route
            .split('?')
            .next()
            .unwrap_or(route)
            .trim_end_matches('/')
            == "/read-states/ack-bulk"
}

#[derive(Clone, Copy, Default)]
struct Chan {
    /// `0` for DMs.
    guild: u64,
    last: u64,
    /// `None` until Discord (or an ack) told us.
    read: Option<u64>,
    /// Where the client counts a channel without a read state as read up to: the snowflake of
    /// joining the server or thread; `0` (DMs) means unknown, so it is left alone.
    joined: u64,
    /// Discord refused an ack that held it while it had no read state: not tried again.
    refused: bool,
}

impl Chan {
    /// The id it is read up to, known or guessed, and whether it was known.
    fn read_up_to(&self) -> Option<(u64, bool)> {
        match self.read {
            Some(r) => Some((r, true)),
            None if self.joined > 0 && !self.refused => Some((self.joined, false)),
            None => None,
        }
    }
}

/// One channel to ack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Unread {
    channel: u64,
    last: u64,
    /// Whether Discord sent a read state for it (else it is the join-time guess).
    known: bool,
}

/// Channel id -> last and read message ids.
#[derive(Default)]
struct Reads {
    chans: HashMap<u64, Chan>,
    /// Guild id -> snowflake of the moment you joined it.
    joined: HashMap<u64, u64>,
    /// The newest read state version seen (`READY.read_state.version`, `MESSAGE_ACK.version`).
    version: Option<Val>,
    /// The last `MESSAGE_ACK` Discord sent, the shape the acks given to the client copy.
    ack_shape: Option<Val>,
    /// Channels marked by the run in progress (a click and its follow-up requests).
    run: Option<Run>,
}

#[derive(Clone, Copy)]
struct Run {
    marked: usize,
    rounds: u32,
    since: Instant,
}

impl Run {
    fn new() -> Run {
        Run {
            marked: 0,
            rounds: 0,
            since: Instant::now(),
        }
    }
}

/// A run older than this is taken as lost (its timer never came: a restart, the plugin turned off).
const STALE: Duration = Duration::from_secs(5 * 60);

impl Reads {
    /// Whether the account has `channel`, or a channel of `guild` (`0`: not asked).
    fn has(&self, guild: u64, channel: u64) -> bool {
        self.chans.contains_key(&channel)
            || (guild != 0
                && (self.joined.contains_key(&guild)
                    || self.chans.values().any(|c| c.guild == guild)))
    }

    fn add_channel(&mut self, guild: u64, c: &Val) {
        let Some(id) = c.id_at(&["id"]) else { return };
        let kind = c.get("type").and_then(Val::as_i64);
        if !kind.is_some_and(readable_kind) {
            self.chans.remove(&id);
            return;
        }
        let last = c.id_at(&["last_message_id"]).unwrap_or(0);
        let guild_joined = self.joined.get(&guild).copied().unwrap_or(0);
        // A thread counts from joining it, when Discord says.
        let thread_joined = snowflake_of(c.str_at(&["member", "join_timestamp"]));
        let e = self.chans.entry(id).or_default();
        e.guild = guild;
        e.last = e.last.max(last);
        if guild != 0 {
            e.joined = thread_joined.max(guild_joined);
        }
    }

    fn load_read_states(&mut self, d: &Val) {
        let rs = d.get("read_state");
        if let Some(v) = rs.and_then(|m| m.get("version")) {
            self.version = Some(v.clone());
        }
        let entries = match rs {
            Some(Val::Map(_)) => rs.and_then(|m| m.get("entries")),
            other => other,
        };
        for e in entries.map(Val::as_list).unwrap_or(&[]) {
            // Other types (server events, notification centre) are not channels.
            if e.get("read_state_type")
                .and_then(Val::as_i64)
                .is_some_and(|t| t != 0)
            {
                continue;
            }
            let read = e
                .id_at(&["last_message_id"])
                .or_else(|| e.id_at(&["last_acked_id"]));
            if let (Some(id), Some(read)) = (e.id_at(&["id"]), read) {
                // Kept for a channel that comes later (a server that was unavailable).
                self.chans.entry(id).or_default().read = Some(read);
            }
        }
    }

    fn observe(&mut self, name: &str, d: &Val, me: Option<u64>) {
        match name {
            "READY" => {
                for g in d.get("guilds").map(Val::as_list).unwrap_or(&[]) {
                    self.add_guild(g);
                }
                for c in d.get("private_channels").map(Val::as_list).unwrap_or(&[]) {
                    self.add_channel(0, c);
                }
                self.load_read_states(d);
            }
            "GUILD_CREATE" => self.add_guild(d),
            "GUILD_DELETE" => {
                if d.get("unavailable").and_then(Val::as_bool) != Some(true)
                    && let Some(g) = d.id_at(&["id"])
                {
                    self.chans.retain(|_, c| c.guild != g);
                    self.joined.remove(&g);
                }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_CREATE" | "THREAD_UPDATE" => {
                let g = d.id_at(&["guild_id"]).unwrap_or(0);
                let dm = matches!(d.get("type").and_then(Val::as_i64), Some(DM | GROUP_DM));
                if g != 0 || dm {
                    self.add_channel(g, d);
                }
            }
            "THREAD_LIST_SYNC" => {
                if let Some(g) = d.id_at(&["guild_id"]) {
                    let joined: HashSet<u64> = d
                        .get("members")
                        .map(Val::as_list)
                        .unwrap_or(&[])
                        .iter()
                        .filter_map(|m| m.id_at(&["id"]))
                        .collect();
                    for t in d.get("threads").map(Val::as_list).unwrap_or(&[]) {
                        if t.id_at(&["id"]).is_some_and(|id| joined.contains(&id))
                            || t.get("member").is_some()
                        {
                            self.add_channel(g, t);
                        }
                    }
                }
            }
            "CHANNEL_DELETE" | "THREAD_DELETE" => {
                if let Some(id) = d.id_at(&["id"]) {
                    self.chans.remove(&id);
                }
            }
            "MESSAGE_CREATE" => {
                let (Some(ch), Some(mid)) = (d.id_at(&["channel_id"]), d.id_at(&["id"])) else {
                    return;
                };
                let mine = me.is_some() && d.id_at(&["author", "id"]) == me;
                let c = match self.chans.get_mut(&ch) {
                    Some(c) => c,
                    // A DM PhoeCord had not seen (a new one, or one READY left out): it was
                    // read before this message.
                    None if d.get("guild_id").is_none() => {
                        let c = self.chans.entry(ch).or_default();
                        c.read = Some(0);
                        c
                    }
                    None => return,
                };
                c.last = c.last.max(mid);
                // The client acks your own messages itself.
                if mine {
                    c.read = Some(c.last);
                }
            }
            // A server the client has not opened gets no `MESSAGE_CREATE`: Discord sends its
            // channels' newest message ids in these instead, and the client's badges follow them
            // (a user report on 1.0.5: big servers set to mentions only stayed unread after
            // "Nothing unread.").
            "PASSIVE_UPDATE_V1" | "PASSIVE_UPDATE_V2" | "CHANNEL_UNREAD_UPDATE" => {
                for list in ["updated_channels", "channels", "channel_unread_updates"] {
                    for c in d.get(list).map(Val::as_list).unwrap_or(&[]) {
                        if let (Some(id), Some(last)) =
                            (c.id_at(&["id"]), c.id_at(&["last_message_id"]))
                            && let Some(e) = self.chans.get_mut(&id)
                        {
                            e.last = e.last.max(last);
                        }
                    }
                }
            }
            "MESSAGE_ACK" => {
                if let Some(v) = d.get("version") {
                    self.version = Some(v.clone());
                }
                self.ack_shape = Some(d.clone());
                if let (Some(ch), Some(mid)) = (d.id_at(&["channel_id"]), d.id_at(&["message_id"]))
                {
                    self.read(ch, mid);
                }
            }
            _ => {}
        }
    }

    /// The client (or Discord) read `channel` up to `message`.
    fn read(&mut self, channel: u64, message: u64) {
        let c = self.chans.entry(channel).or_default();
        c.read = Some(c.read.map_or(message, |r| r.max(message)));
    }

    /// The client's own `POST /read-states/ack-bulk`.
    fn bulk_read(&mut self, body: &Val) {
        for s in body.get("read_states").map(Val::as_list).unwrap_or(&[]) {
            if s.get("read_state_type")
                .and_then(Val::as_i64)
                .is_some_and(|t| t != 0)
            {
                continue;
            }
            if let (Some(c), Some(m)) = (s.id_at(&["channel_id"]), s.id_at(&["message_id"])) {
                self.read(c, m);
            }
        }
    }

    fn add_guild(&mut self, g: &Val) {
        let Some(gid) = g.id_at(&["id"]) else { return };
        let joined = snowflake_of(g.str_at(&["joined_at"]));
        if joined > 0 {
            self.joined.insert(gid, joined);
        }
        for list in ["channels", "threads"] {
            for c in g.get(list).map(Val::as_list).unwrap_or(&[]) {
                self.add_channel(gid, c);
            }
        }
    }

    /// Every unread channel: the ones with a read state first, each part sorted by channel id.
    fn unread(&self) -> Vec<Unread> {
        let mut v: Vec<Unread> = self
            .chans
            .iter()
            .filter_map(|(id, c)| {
                let (read, known) = c.read_up_to()?;
                (c.last > 0 && c.last > read).then_some(Unread {
                    channel: *id,
                    last: c.last,
                    known,
                })
            })
            .collect();
        v.sort_unstable_by_key(|u| (!u.known, u.channel));
        v
    }

    /// A `MESSAGE_ACK` frame for the client: the shape of Discord's last one, or the fields
    /// Discord sends.
    fn ack_frame(&self, channel: u64, message: u64) -> Val {
        let mut d = match &self.ack_shape {
            Some(m @ Val::Map(_)) => m.clone(),
            _ => {
                let mut m = Val::map();
                m.set("flags", Val::Null);
                m
            }
        };
        d.set("channel_id", Val::Str(channel.to_string()));
        d.set("message_id", Val::Str(message.to_string()));
        d.remove("mention_count");
        d.set("version", self.version.clone().unwrap_or(Val::Int(0)));
        Val::Map(vec![
            (Val::Str("op".into()), Val::Int(0)),
            (Val::Str("t".into()), Val::Str("MESSAGE_ACK".into())),
            (Val::Str("d".into()), d),
        ])
    }
}

/// The [`Reads`] of each account of the client: each has its own read states, servers and DMs, and
/// a click marks its own account's only.
#[derive(Clone, Default)]
struct Accounts(Shared<HashMap<Option<u64>, Shared<Reads>>>);

impl Accounts {
    /// The reads of `account`. What was noted before any account was known is the first one's.
    fn of(&self, account: Option<u64>) -> Shared<Reads> {
        let mut all = self.0.lock();
        if account.is_some()
            && !all.contains_key(&account)
            && let Some(unnamed) = all.remove(&None)
        {
            all.insert(account, unnamed);
        }
        all.entry(account).or_default().clone()
    }

    /// The accounts that have `channel` or a channel of `guild` (`0`: not asked).
    fn having(&self, guild: u64, channel: u64) -> Vec<Option<u64>> {
        let all = self.0.lock();
        let having = all.iter().filter(|(_, r)| r.lock().has(guild, channel));
        having.map(|(id, _)| *id).collect()
    }

    /// The accounts a dispatch or an ack about `channel` (or `guild`) is for: `account`, whose
    /// event it is, unless only others have the place (the in-process transport does not know the
    /// connection and names the newest account).
    fn about(&self, account: Option<u64>, guild: u64, channel: u64) -> Vec<Option<u64>> {
        if self.0.lock().len() < 2 {
            return vec![account];
        }
        let having = self.having(guild, channel);
        if having.is_empty() || having.contains(&account) {
            return vec![account];
        }
        having
    }

    fn observe(&self, name: &str, d: &Val, account: Option<u64>) {
        let channel = match name {
            "MESSAGE_CREATE" | "MESSAGE_ACK" => d.id_at(&["channel_id"]),
            _ => None,
        };
        let guild = match name {
            "READY" => None,
            "GUILD_CREATE" | "GUILD_DELETE" => d.id_at(&["id"]),
            _ => d.id_at(&["guild_id"]),
        };
        let (guild, channel) = (guild.unwrap_or(0), channel.unwrap_or(0));
        let mut about = self.about(account, guild, channel);
        // A channel's newest message is the same for every account that has the channel.
        if matches!(
            name,
            "MESSAGE_CREATE" | "PASSIVE_UPDATE_V1" | "PASSIVE_UPDATE_V2" | "CHANNEL_UNREAD_UPDATE"
        ) {
            about.extend(self.having(guild, channel));
            about.sort_unstable();
            about.dedup();
        }
        for id in about {
            self.of(id).lock().observe(name, d, id);
        }
    }
}

fn ack_body(batch: &[Unread]) -> Val {
    let states = batch
        .iter()
        .map(|u| {
            let mut s = Val::map();
            s.set("channel_id", Val::Str(u.channel.to_string()));
            s.set("message_id", Val::Str(u.last.to_string()));
            s.set("read_state_type", Val::Int(0));
            s
        })
        .collect();
    let mut body = Val::map();
    body.set("read_states", Val::List(states));
    body
}

/// Seconds Discord asks to wait after a 429 (`retry-after`, or `retry_after` in the body).
fn retry_ms(r: &phoecord_core::plugin::HostResponse) -> u64 {
    let header = r
        .headers
        .iter()
        .find(|(k, _)| k == "retry-after")
        .and_then(|(_, v)| v.trim().parse::<f64>().ok());
    let body = r.body.as_ref().and_then(|b| match b.get("retry_after") {
        Some(Val::Float(f)) => Some(*f),
        Some(Val::Int(n)) => Some(*n as f64),
        _ => None,
    });
    let secs = header.or(body).unwrap_or(2.0).clamp(0.5, 60.0);
    (secs * 1000.0).ceil() as u64 + 250
}

/// What one request did.
enum Step {
    /// Nothing was unread.
    Nothing,
    /// `n` channels marked; `left` still unread.
    Marked { n: usize, left: usize },
    /// Discord asked to wait this long (ms).
    Wait(u64),
    /// It failed; the text says why.
    Failed(String),
}

/// One `ack-bulk` request with the next unread channels (at most `max_channels`). Marked channels
/// get a `MESSAGE_ACK` in the client.
fn one_request(host: &mut dyn Host, reads: &Shared<Reads>) -> Step {
    let max = host
        .setting("max_channels")
        .and_then(|v| v.as_i64())
        .unwrap_or(BATCH)
        .clamp(1, BATCH) as usize;
    let unread = reads.lock().unread();
    if unread.is_empty() {
        return Step::Nothing;
    }
    let mut batch: Vec<Unread> = unread[..unread.len().min(max)].to_vec();
    let mut answer = host.rest("POST", "/read-states/ack-bulk", Some(&ack_body(&batch)));
    // Discord may refuse a channel you cannot see; those are the guessed ones. Try again without.
    if let Ok(r) = &answer
        && (400..500).contains(&r.status)
        && r.status != 429
        && batch.iter().any(|u| !u.known)
    {
        let mut st = reads.lock();
        for u in batch.iter().filter(|u| !u.known) {
            if let Some(c) = st.chans.get_mut(&u.channel) {
                c.refused = true;
            }
        }
        drop(st);
        batch.retain(|u| u.known);
        if batch.is_empty() {
            let left = reads.lock().unread().len();
            return Step::Marked { n: 0, left };
        }
        answer = host.rest("POST", "/read-states/ack-bulk", Some(&ack_body(&batch)));
    }
    match answer {
        Ok(r) if (200..300).contains(&r.status) => {
            let mut st = reads.lock();
            let mut frames = Vec::with_capacity(batch.len());
            for u in &batch {
                st.read(u.channel, u.last);
                frames.push(st.ack_frame(u.channel, u.last));
            }
            let left = st.unread().len();
            drop(st);
            for f in frames {
                host.emit_dispatch(f);
            }
            Step::Marked {
                n: batch.len(),
                left,
            }
        }
        Ok(r) if r.status == 429 => Step::Wait(retry_ms(&r)),
        Ok(r) => Step::Failed(format!(
            "Discord answered {}; nothing was marked.",
            r.status
        )),
        Err(e) => Step::Failed(format!("Could not mark channels as read: {e}")),
    }
}

/// Runs one request of a run (a click starts it, timers continue it) and says what happened, or
/// `None` while the run goes on quietly (a later request will tell).
fn round(host: &mut dyn Host, reads: &Shared<Reads>, first: bool) -> Option<String> {
    let step = one_request(host, reads);
    let mut st = reads.lock();
    let run = st.run.get_or_insert_with(Run::new);
    run.rounds += 1;
    if let Step::Marked { n, .. } = step {
        run.marked += n;
    }
    let (marked, rounds) = (run.marked, run.rounds);
    let left = match step {
        Step::Marked { left, .. } => left,
        Step::Wait(_) => st.unread().len(),
        Step::Nothing | Step::Failed(_) => 0,
    };
    let wait = match step {
        Step::Wait(ms) => ms,
        _ => NEXT_MS,
    };
    if let Step::Failed(why) = step {
        st.run = None;
        return Some(if marked > 0 {
            format!("Marked {marked} channels as read, then: {why}")
        } else {
            why
        });
    }
    if left == 0 {
        st.run = None;
        return Some(if marked == 0 {
            "Nothing unread.".into()
        } else {
            format!("Marked {marked} channels as read.")
        });
    }
    if rounds >= MAX_ROUNDS {
        st.run = None;
        return Some(format!(
            "Marked {marked} channels as read, {left} more are unread: click again."
        ));
    }
    drop(st);
    next(host, reads, wait, marked, left, first)
}

/// Schedules the next request of a run; on the first one, says that more follow.
fn next(
    host: &mut dyn Host,
    reads: &Shared<Reads>,
    after_ms: u64,
    marked: usize,
    left: usize,
    first: bool,
) -> Option<String> {
    if let Err(e) = host.schedule(after_ms, NEXT) {
        reads.lock().run = None;
        return Some(format!(
            "Marked {marked} channels as read, {left} more are unread ({e}): click again."
        ));
    }
    first.then(|| {
        if marked == 0 {
            format!("Discord asks to wait; {left} unread channels follow in a moment.")
        } else {
            format!("Marked {marked} channels as read; the other {left} follow in a moment.")
        }
    })
}

/// A click or the command: starts a run, unless one is going on.
///
/// Claims `run` inside the same lock as the check, before the first request goes out: `round`'s
/// own request is synchronous and can take over half a second, and a second click (a user
/// double-clicking because the first looked like it did nothing) lands on another thread while
/// it is in flight. Leaving `run` unset until `round` returns left that whole window open: both
/// clicks saw no run, both started their own `ack-bulk`, and the two results raced each other
/// (one notification stepping on the other looks like the button did nothing).
fn mark_all(host: &mut dyn Host, reads: &Shared<Reads>) -> String {
    {
        let mut st = reads.lock();
        match st.run {
            Some(run) if run.since.elapsed() < STALE => {
                return "Already marking channels as read; one moment.".into();
            }
            _ => st.run = Some(Run::new()),
        }
    }
    round(host, reads, true).unwrap_or_default()
}

pub struct ReadAllNotificationsButton {
    manifest: Manifest,
    reads: Accounts,
    /// What `/phoecord readall` shows.
    kept: Kept,
}

impl ReadAllNotificationsButton {
    pub fn new() -> ReadAllNotificationsButton {
        ReadAllNotificationsButton {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    TITLE,
                    env!("CARGO_PKG_VERSION"),
                    "Read all server notifications at once",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("ReadAllNotificationsButton".into());
                m.menu = vec![
                    MenuEntry::new(BUTTON, "server-list-read-all").in_menu(MenuKind::ServerList),
                ];
                m
            },
            reads: Accounts::default(),
            kept: Kept::default(),
        }
    }

    /// `/phoecord readall`. Register it with `Commands::with`. The run itself starts in
    /// [`Plugin::on_event`]: the timer of its next requests has to be this plugin's own.
    pub fn command(&self) -> Box<dyn Subcommand> {
        kept_answer(
            PLUGIN_ID,
            SUB,
            "Mark all unread channels and DMs as read",
            &self.kept,
        )
        .boxed()
    }
}

impl Default for ReadAllNotificationsButton {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ReadAllNotificationsButton {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => EVENTS.contains(name) || *name == TIMER_EVENT,
            EventKind::Ui { name } => *name == "server_list_action",
            EventKind::RestRequest { method, route } => {
                acked(method, route).is_some()
                    || is_bulk_ack(method, route)
                    || is_interaction(method, route)
            }
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Ui(UiEvent::ServerListAction { entry }) => {
                if entry == BUTTON {
                    let reads = self.reads.of(host.self_id());
                    let said = mark_all(host, &reads);
                    host.notify(TITLE, &said);
                }
            }
            Event::RestRequest {
                method,
                route,
                body,
            } => {
                if let Some((c, m)) = acked(method, route) {
                    for id in self.reads.about(host.self_id(), 0, c) {
                        self.reads.of(id).lock().read(c, m);
                    }
                } else if is_bulk_ack(method, route)
                    && let Some(b) = body
                {
                    self.reads.of(host.self_id()).lock().bulk_read(b);
                } else if is_interaction(method, route)
                    && body
                        .and_then(|b| invocation(b))
                        .is_some_and(|i| i.sub == SUB)
                {
                    let reads = self.reads.of(host.self_id());
                    let said = mark_all(host, &reads);
                    *self.kept.lock() = Some(said);
                }
            }
            Event::Dispatch { name, payload, .. } if name == TIMER_EVENT => {
                let d = dispatch_data(payload);
                if d.str_at(&["tag"]) == Some(NEXT) {
                    let reads = self.reads.of(host.self_id());
                    if let Some(said) = round(host, &reads, false) {
                        host.notify(TITLE, &said);
                    }
                }
            }
            Event::Dispatch { name, payload, .. } => {
                self.reads
                    .observe(name, dispatch_data(payload), host.self_id());
            }
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Args;
    use crate::testutil::{Rec, j};

    fn feed(p: &ReadAllNotificationsButton, h: &mut Rec, name: &str, payload: &str) {
        let mut payload = j(payload);
        let mut extra = Vec::new();
        p.on_event(
            h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut extra,
            },
        );
    }

    /// The reads of the one account a test has.
    fn only(p: &ReadAllNotificationsButton) -> Shared<Reads> {
        let all = p.reads.0.lock();
        assert_eq!(all.len(), 1);
        all.values().next().unwrap().clone()
    }

    fn tick(p: &ReadAllNotificationsButton, h: &mut Rec) {
        let mut frame = Rec::timer_frame(NEXT);
        p.on_event(
            h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut frame,
                extra: &mut Vec::new(),
            },
        );
    }

    fn click(p: &ReadAllNotificationsButton, h: &mut Rec) {
        p.on_event(h, Event::Ui(UiEvent::ServerListAction { entry: BUTTON }));
    }

    /// `/phoecord readall` as the client sends it, and the answer shown.
    fn readall(p: &ReadAllNotificationsButton, h: &mut Rec) -> String {
        let mut body = j(
            r#"{"type":2,"data":{"name":"phoecord","options":[{"type":1,"name":"readall","options":[]}]}}"#,
        );
        p.on_event(
            h,
            Event::RestRequest {
                method: "POST",
                route: "/interactions",
                body: Some(&mut body),
            },
        );
        p.command().run(h, &Args { options: vec![] })
    }

    /// The command's further requests are timers of this plugin, so they come (a subcommand's
    /// own body runs as `commands`).
    #[test]
    fn the_commands_run_starts_in_the_plugin_itself() {
        let p = ReadAllNotificationsButton::new();
        assert!(p.wants(&EventKind::RestRequest {
            method: "POST",
            route: "/interactions"
        }));
        let mut h = Rec::default().answer("POST", "/read-states/ack-bulk", 204, "{}");
        feed(&p, &mut h, "READY", READY);
        let unasked = p.command().run(&mut h, &Args { options: vec![] });
        assert!(h.rest_calls.is_empty(), "not from the command's body");
        assert!(!unasked.contains("Marked"), "{unasked}");
        assert_eq!(readall(&p, &mut h), "Marked 1 channels as read.");
    }

    fn acked_ids(body: &Val) -> Vec<(String, String)> {
        body.get("read_states")
            .unwrap()
            .as_list()
            .iter()
            .map(|s| {
                (
                    s.str_at(&["channel_id"]).unwrap().to_string(),
                    s.str_at(&["message_id"]).unwrap().to_string(),
                )
            })
            .collect()
    }

    fn unread_ids(p: &ReadAllNotificationsButton) -> Vec<(u64, u64)> {
        only(p)
            .lock()
            .unread()
            .iter()
            .map(|u| (u.channel, u.last))
            .collect()
    }

    const READY: &str = r#"{"guilds":[{"id":"1","channels":[
        {"id":"10","type":0,"last_message_id":"500"},
        {"id":"11","type":0,"last_message_id":"600"},
        {"id":"12","type":4},
        {"id":"13","type":14,"last_message_id":"700"}]}],
        "read_state":{"entries":[{"id":"10","last_message_id":"400"},{"id":"11","last_message_id":"600"},{"id":"13","last_message_id":"1"}]}}"#;

    #[test]
    fn unread_channels_are_acked_in_bulk_and_the_client_is_told() {
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec::default().answer("POST", "/read-states/ack-bulk", 204, "{}");
        feed(&p, &mut h, "READY", READY);
        let out = readall(&p, &mut h);
        assert_eq!(out, "Marked 1 channels as read.");
        let body = h.rest_calls[0].1.clone().unwrap();
        assert_eq!(acked_ids(&body), [("10".into(), "500".into())]);
        assert_eq!(
            body.get("read_states").unwrap().as_list()[0]
                .get("read_state_type")
                .and_then(Val::as_i64),
            Some(0)
        );
        // The client gets the ack too, so its badge clears.
        assert_eq!(h.dispatched.len(), 1);
        let f = &h.dispatched[0];
        assert_eq!(f.str_at(&["t"]), Some("MESSAGE_ACK"));
        assert_eq!(f.str_at(&["d", "channel_id"]), Some("10"));
        assert_eq!(f.str_at(&["d", "message_id"]), Some("500"));
        // Now nothing is left, and no second request goes out.
        let out = readall(&p, &mut h);
        assert_eq!(out, "Nothing unread.");
        assert_eq!(h.rest_calls.len(), 1);
    }

    #[test]
    fn the_server_list_button_declares_its_entry_and_acks_like_the_command() {
        let p = ReadAllNotificationsButton::new();
        let entry = &p.manifest().menu[0];
        assert_eq!(
            (entry.id.as_str(), entry.menu),
            (BUTTON, MenuKind::ServerList)
        );
        assert!(p.wants(&EventKind::Ui {
            name: "server_list_action"
        }));
        let mut h = Rec::default().answer("POST", "/read-states/ack-bulk", 204, "{}");
        feed(&p, &mut h, "READY", READY);
        click(&p, &mut h);
        assert_eq!(h.rest_calls.len(), 1);
        assert_eq!(h.notes.last().unwrap().1, "Marked 1 channels as read.");
        p.on_event(
            &mut h,
            Event::Ui(UiEvent::ServerListAction { entry: "other" }),
        );
        assert_eq!(h.rest_calls.len(), 1, "not its entry");
    }

    #[test]
    fn unread_channels_are_acked_from_a_real_gateway_frame() {
        use phoecord_plugin_runtime::Chain;
        let p = ReadAllNotificationsButton::new();
        let cmd = p.command();
        let chain = Chain::new(vec![Box::new(p)]);
        let mut h = Rec::default().answer("POST", "/read-states/ack-bulk", 204, "{}");
        let mut frame = j(&format!(r#"{{"op":0,"t":"READY","s":1,"d":{READY}}}"#));
        chain.dispatch(&mut h, "READY", &mut frame, &mut Vec::new());
        let mut body = j(
            r#"{"type":2,"data":{"name":"phoecord","options":[{"type":1,"name":"readall","options":[]}]}}"#,
        );
        chain.rest_request(&mut h, "POST", "/interactions", Some(&mut body));
        let out = cmd.run(&mut h, &Args { options: vec![] });
        assert_eq!(out, "Marked 1 channels as read.");
    }

    /// A full `READY` of Phoenix after #782's fix, as the gateway sends it (snowflakes made up but
    /// in real ranges): `joined_at` on the guild, a joined thread with its `member`, DMs in
    /// `private_channels`, read states with `read_state_type`, `badge_count` and `last_acked_id`,
    /// and a non-channel read state (type 2, a server's events) with a guild's id.
    const PHOENIX_READY: &str = r#"{
        "user":{"id":"900000000000000001"},
        "guilds":[{"id":"1100000000000000000","data_mode":"full",
            "joined_at":"2023-06-01T12:00:00.000000+00:00",
            "channels":[
                {"id":"1100000000000000010","type":0,"last_message_id":"1300000000000000500"},
                {"id":"1100000000000000011","type":0,"last_message_id":"1300000000000000600"},
                {"id":"1100000000000000012","type":2,"last_message_id":"1300000000000000700"},
                {"id":"1100000000000000013","type":0,"last_message_id":"1000000000000000000"},
                {"id":"1100000000000000014","type":5,"last_message_id":null},
                {"id":"1100000000000000015","type":4}],
            "threads":[{"id":"1100000000000000020","type":11,"parent_id":"1100000000000000010",
                "last_message_id":"1300000000000000800",
                "member":{"join_timestamp":"2024-01-01T00:00:00.000000+00:00","flags":1}}]}],
        "private_channels":[
            {"id":"1200000000000000001","type":1,"last_message_id":"1300000000000000900","recipient_ids":["5"]},
            {"id":"1200000000000000002","type":3,"last_message_id":"1300000000000000950","recipient_ids":["5","6"]},
            {"id":"1200000000000000003","type":1,"last_message_id":"1300000000000000990","recipient_ids":["7"]},
            {"id":"1200000000000000004","type":1,"last_message_id":"1300000000000000991","recipient_ids":["8"]}],
        "read_state":{"version":51362,"partial":false,"entries":[
            {"id":"1100000000000000010","last_message_id":"1300000000000000400","mention_count":2,"flags":0,"last_pin_timestamp":"1970-01-01T00:00:00+00:00"},
            {"id":"1100000000000000011","last_message_id":"1300000000000000600","mention_count":0},
            {"id":"1200000000000000001","last_message_id":"1300000000000000800","read_state_type":0,"badge_count":0},
            {"id":"1200000000000000002","last_acked_id":"1300000000000000950","read_state_type":0},
            {"id":"1200000000000000003","last_message_id":0,"read_state_type":0},
            {"id":"1100000000000000000","read_state_type":2,"last_acked_id":"1300000000000009999","badge_count":16}]}}"#;

    #[test]
    fn a_full_phoenix_ready_finds_channels_threads_and_dms() {
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec::default().answer("POST", "/read-states/ack-bulk", 204, "{}");
        feed(&p, &mut h, "READY", PHOENIX_READY);
        let unread = only(&p).lock().unread();
        let got: Vec<(u64, bool)> = unread.iter().map(|u| (u.channel, u.known)).collect();
        assert_eq!(
            got,
            [
                // Read states first: a channel read up to 400 of 500, a DM read up to 800 of
                // 900, a DM whose read state is `0` (never read).
                (1_100_000_000_000_000_010, true),
                (1_200_000_000_000_000_001, true),
                (1_200_000_000_000_000_003, true),
                // No read state: a voice channel and a joined thread with messages after you
                // joined count as unread, as the client counts them.
                (1_100_000_000_000_000_012, false),
                (1_100_000_000_000_000_020, false),
            ],
            "channel 11 is read, 13's last message is older than joining, 14 has none, the group \
             DM was read (`last_acked_id`), DM 4 has no read state, the type 2 state is a guild's"
        );
        click(&p, &mut h);
        assert_eq!(h.rest_calls.len(), 1);
        assert_eq!(h.dispatched.len(), 5);
        assert!(only(&p).lock().unread().is_empty());
        // A new message in a read channel makes it unread again; one in your own name does not.
        let me = Rec {
            self_id: Some(900_000_000_000_000_001),
            ..Rec::default()
        };
        let mut h = me.answer("POST", "/read-states/ack-bulk", 204, "{}");
        feed(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"1300000000000001000","channel_id":"1100000000000000011","guild_id":"1100000000000000000","author":{"id":"5"}}"#,
        );
        feed(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"1300000000000001001","channel_id":"1100000000000000010","guild_id":"1100000000000000000","author":{"id":"900000000000000001"}}"#,
        );
        assert_eq!(
            unread_ids(&p),
            [(1_100_000_000_000_000_011, 1_300_000_000_000_001_000)]
        );
    }

    #[test]
    fn a_partial_read_state_still_counts_what_it_holds() {
        // What Phoenix gets without the proxy's change: a partial list. Its entries still count.
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec::default();
        feed(
            &p,
            &mut h,
            "READY",
            r#"{"guilds":[{"id":"1","channels":[{"id":"10","type":0,"last_message_id":"50"}]}],
                "read_state":{"version":7,"partial":true,"entries":[{"id":"10","last_message_id":"40","read_state_type":0}]}}"#,
        );
        assert_eq!(unread_ids(&p), [(10, 50)]);
    }

    #[test]
    fn read_states_before_their_server_and_new_dms_count() {
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec::default();
        feed(
            &p,
            &mut h,
            "READY",
            r#"{"guilds":[],"unavailable_guilds":[{"id":"2","unavailable":true}],
                "read_state":{"entries":[{"id":"20","last_message_id":"5"}]}}"#,
        );
        assert!(unread_ids(&p).is_empty());
        feed(
            &p,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"2","joined_at":"2020-01-01T00:00:00+00:00","channels":[{"id":"20","type":0,"last_message_id":"9"}]}"#,
        );
        assert_eq!(unread_ids(&p), [(20, 9)]);
        // A DM READY did not carry: someone writes, it is unread.
        feed(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"30","channel_id":"300","author":{"id":"5"}}"#,
        );
        // A message in a server channel PhoeCord does not know (a thread you did not join): left.
        feed(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"31","channel_id":"301","guild_id":"2","author":{"id":"5"}}"#,
        );
        assert_eq!(unread_ids(&p), [(20, 9), (300, 30)]);
    }

    #[test]
    fn servers_not_opened_move_by_passive_updates_and_forums_count() {
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec::default().answer("POST", "/read-states/ack-bulk", 204, "{}");
        feed(
            &p,
            &mut h,
            "READY",
            r#"{"guilds":[{"id":"1","channels":[
                {"id":"10","type":0,"last_message_id":"500"},
                {"id":"11","type":0,"last_message_id":"600"},
                {"id":"14","type":15,"last_message_id":"800"}]},
                {"id":"2","channels":[{"id":"20","type":5,"last_message_id":"50"}]}],
                "read_state":{"entries":[{"id":"10","last_message_id":"500"},
                {"id":"11","last_message_id":"600"},{"id":"14","last_message_id":"700"},
                {"id":"20","last_message_id":"50"}]}}"#,
        );
        // The forum's newest post is past its read state.
        assert_eq!(unread_ids(&p), [(14, 800)]);
        feed(
            &p,
            &mut h,
            "PASSIVE_UPDATE_V2",
            r#"{"guild_id":"1","updated_channels":[
                {"id":"10","last_message_id":"510","last_pin_timestamp":null},
                {"id":"99","last_message_id":"999"}],
                "updated_voice_states":[],"removed_voice_states":[]}"#,
        );
        feed(
            &p,
            &mut h,
            "PASSIVE_UPDATE_V1",
            r#"{"guild_id":"1","channels":[{"id":"11","last_message_id":"590"}]}"#,
        );
        feed(
            &p,
            &mut h,
            "CHANNEL_UNREAD_UPDATE",
            r#"{"guild_id":"2","channel_unread_updates":[{"id":"20","last_message_id":"60"}]}"#,
        );
        // An older id does not move a channel back; an unknown channel is not added.
        assert_eq!(unread_ids(&p), [(10, 510), (14, 800), (20, 60)]);
        click(&p, &mut h);
        assert_eq!(
            acked_ids(h.rest_calls[0].1.as_ref().unwrap()),
            [
                ("10".into(), "510".into()),
                ("14".into(), "800".into()),
                ("20".into(), "60".into())
            ]
        );
        assert!(unread_ids(&p).is_empty());
    }

    #[test]
    fn messages_and_acks_move_the_state() {
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec {
            self_id: Some(7),
            ..Rec::default()
        };
        feed(&p, &mut h, "READY", READY);
        feed(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"650","channel_id":"11","guild_id":"1","author":{"id":"3"}}"#,
        );
        feed(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"900","channel_id":"10","guild_id":"1","author":{"id":"7"}}"#,
        );
        feed(
            &p,
            &mut h,
            "MESSAGE_ACK",
            r#"{"channel_id":"10","message_id":"900","version":51370}"#,
        );
        assert_eq!(unread_ids(&p), [(11, 650)]);
        feed(&p, &mut h, "GUILD_DELETE", r#"{"id":"1"}"#);
        assert!(unread_ids(&p).is_empty());
    }

    #[test]
    fn the_clients_own_acks_are_followed() {
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec::default();
        let rd = r#"{"guilds":[{"id":"1","channels":[
            {"id":"10","type":0,"last_message_id":"500"},{"id":"11","type":0,"last_message_id":"600"}]}],
            "read_state":{"entries":[{"id":"10","last_message_id":"1"},{"id":"11","last_message_id":"1"}]}}"#;
        feed(&p, &mut h, "READY", rd);
        let route = "/channels/10/messages/500/ack";
        assert!(p.wants(&EventKind::RestRequest {
            method: "POST",
            route
        }));
        p.on_event(
            &mut h,
            Event::RestRequest {
                method: "POST",
                route,
                body: None,
            },
        );
        let mut body =
            j(r#"{"read_states":[{"channel_id":"11","message_id":"600","read_state_type":0}]}"#);
        assert!(p.wants(&EventKind::RestRequest {
            method: "POST",
            route: "/read-states/ack-bulk"
        }));
        p.on_event(
            &mut h,
            Event::RestRequest {
                method: "POST",
                route: "/read-states/ack-bulk",
                body: Some(&mut body),
            },
        );
        assert!(unread_ids(&p).is_empty());
        assert!(!p.wants(&EventKind::RestRequest {
            method: "GET",
            route
        }));
    }

    #[test]
    fn the_acks_given_to_the_client_copy_discords_shape() {
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec::default().answer("POST", "/read-states/ack-bulk", 204, "{}");
        feed(&p, &mut h, "READY", READY);
        feed(
            &p,
            &mut h,
            "MESSAGE_ACK",
            r#"{"version":51400,"message_id":"1","last_viewed":4000,"flags":0,"channel_id":"99","mention_count":3}"#,
        );
        click(&p, &mut h);
        let d = h.dispatched[0].get("d").unwrap();
        assert_eq!(d.str_at(&["channel_id"]), Some("10"));
        assert_eq!(d.str_at(&["message_id"]), Some("500"));
        assert_eq!(d.get("version").and_then(Val::as_i64), Some(51400));
        assert_eq!(d.get("last_viewed").and_then(Val::as_i64), Some(4000));
        assert!(d.get("mention_count").is_none());
    }

    #[test]
    fn many_unread_go_out_in_several_requests_from_one_click() {
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec::default().with("max_channels", Val::Int(2)).answer(
            "POST",
            "/read-states/ack-bulk",
            204,
            "{}",
        );
        let many: Vec<String> = (1..=5)
            .map(|i| format!(r#"{{"id":"{i}0","type":0,"last_message_id":"90"}}"#))
            .collect();
        let rs: Vec<String> = (1..=5)
            .map(|i| format!(r#"{{"id":"{i}0","last_message_id":"5"}}"#))
            .collect();
        feed(
            &p,
            &mut h,
            "READY",
            &format!(
                r#"{{"guilds":[{{"id":"1","channels":[{}]}}],"read_state":[{}]}}"#,
                many.join(","),
                rs.join(",")
            ),
        );
        click(&p, &mut h);
        assert_eq!(
            h.notes.last().unwrap().1,
            "Marked 2 channels as read; the other 3 follow in a moment."
        );
        assert_eq!(h.scheduled, [(NEXT_MS, NEXT.to_string())]);
        // A second click meanwhile does not start another run.
        click(&p, &mut h);
        assert_eq!(h.rest_calls.len(), 1);
        assert!(h.notes.last().unwrap().1.starts_with("Already marking"));
        tick(&p, &mut h);
        assert_eq!(h.notes.len(), 2, "the middle request is quiet");
        tick(&p, &mut h);
        assert_eq!(h.rest_calls.len(), 3);
        assert_eq!(h.notes.last().unwrap().1, "Marked 5 channels as read.");
        assert_eq!(h.dispatched.len(), 5);
        assert!(only(&p).lock().run.is_none());
    }

    #[test]
    fn a_429_waits_and_a_refusal_drops_the_guessed_channels() {
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec::default()
            .answer_once(
                "POST",
                "/read-states/ack-bulk",
                429,
                r#"{"message":"You are being rate limited.","retry_after":1.5,"global":false}"#,
            )
            .answer_once("POST", "/read-states/ack-bulk", 403, r#"{"code":50001}"#)
            .answer("POST", "/read-states/ack-bulk", 204, "{}");
        // 10 has a read state; 11 has none and a message after joining (perhaps hidden from you).
        feed(
            &p,
            &mut h,
            "READY",
            r#"{"guilds":[{"id":"1","joined_at":"2016-01-01T00:00:00+00:00","channels":[
                {"id":"10","type":0,"last_message_id":"9000000000000000000"},
                {"id":"11","type":0,"last_message_id":"9000000000000000001"}]}],
                "read_state":{"entries":[{"id":"10","last_message_id":"5"}]}}"#,
        );
        click(&p, &mut h);
        assert_eq!(
            h.notes.last().unwrap().1,
            "Discord asks to wait; 2 unread channels follow in a moment."
        );
        assert_eq!(h.scheduled[0], (1_750, NEXT.to_string()));
        tick(&p, &mut h);
        // 403 with both, then again with 10 alone.
        assert_eq!(h.rest_calls.len(), 3);
        assert_eq!(
            acked_ids(h.rest_calls[2].1.as_ref().unwrap()),
            [("10".into(), "9000000000000000000".into())]
        );
        assert_eq!(h.notes.last().unwrap().1, "Marked 1 channels as read.");
        assert!(only(&p).lock().unread().is_empty(), "11 is not tried again");
    }

    #[test]
    fn failures_and_junk() {
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec::default();
        feed(&p, &mut h, "READY", READY);
        // No answer scripted: the 404 is reported and nothing is marked read.
        let out = readall(&p, &mut h);
        assert!(out.contains("404"), "{out}");
        assert_eq!(unread_ids(&p).len(), 1);
        assert!(h.dispatched.is_empty());
        assert!(only(&p).lock().run.is_none(), "a failure ends the run");
        for junk in [
            r#"null"#,
            r#"{"guilds":"x","read_state":5}"#,
            r#"[1]"#,
            r#"{"guilds":[{"id":"1","joined_at":"nope","channels":[{"id":"x"}]}],"private_channels":7}"#,
        ] {
            feed(&p, &mut h, "READY", junk);
        }
        feed(
            &p,
            &mut h,
            "THREAD_LIST_SYNC",
            r#"{"guild_id":"1","threads":5}"#,
        );
        assert_eq!(snowflake_of(Some("2015-01-01T00:00:00+00:00")), 0);
        assert_eq!(snowflake_of(Some("2015-01-01T00:00:01+00:00")), 1000 << 22);
    }

    /// A minimal [`Host`] whose `rest` blocks until told to answer, so a test can land a second
    /// `mark_all` call while the first one's request is still in flight.
    struct BlockingHost {
        started: std::sync::mpsc::Sender<()>,
        go: std::sync::mpsc::Receiver<()>,
    }

    impl Host for BlockingHost {
        fn setting(&self, _key: &str) -> Option<Val> {
            None
        }
        fn kv_get(&self, _key: &str) -> Option<Val> {
            None
        }
        fn kv_set(&mut self, _key: &str, _value: Val) {}
        fn self_id(&self) -> Option<u64> {
            None
        }
        fn notify(&mut self, _title: &str, _body: &str) {}
        fn log(&mut self, _message: &str) {}
        fn emit_send(&mut self, _op: i64, _payload: Val) {}
        fn guild_emojis(&self, _guild_id: u64) -> Vec<u64> {
            Vec::new()
        }
        fn channel_guild(&self, _channel_id: u64) -> Option<u64> {
            None
        }
        fn rest(
            &mut self,
            _method: &str,
            _route: &str,
            _body: Option<&Val>,
        ) -> Result<phoecord_core::plugin::HostResponse, String> {
            let _ = self.started.send(());
            let _ = self.go.recv();
            Ok(phoecord_core::plugin::HostResponse::new(204))
        }
    }

    /// #845: a click while the previous one's `ack-bulk` is still in flight must not start a
    /// second run. Before the fix, `run` was claimed only after `round`'s request returned, so a
    /// click landing on another thread during that window (a user double-clicking because the
    /// first click looked like it did nothing) slipped past the "already marking" guard and fired
    /// its own concurrent request.
    #[test]
    fn a_click_while_the_first_requests_runs_is_turned_away() {
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec::default();
        feed(&p, &mut h, "READY", READY);
        let reads = only(&p);

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel();
        let first = std::thread::spawn(move || {
            let mut host = BlockingHost {
                started: started_tx,
                go: go_rx,
            };
            mark_all(&mut host, &reads)
        });

        // Wait until the first click's request has actually started (it is parked in `rest`).
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        // The second click, on this thread, while the first is still in flight.
        let second = mark_all(&mut h, &only(&p));
        assert_eq!(second, "Already marking channels as read; one moment.");
        assert!(h.rest_calls.is_empty(), "turned away before any request");

        go_tx.send(()).unwrap();
        assert_eq!(first.join().unwrap(), "Marked 1 channels as read.");
    }

    #[test]
    fn joined_threads_from_a_thread_list_sync_count() {
        let p = ReadAllNotificationsButton::new();
        let mut h = Rec::default();
        feed(
            &p,
            &mut h,
            "READY",
            r#"{"guilds":[{"id":"1","joined_at":"2015-01-01T00:00:00+00:00","channels":[]}],
                "read_state":{"entries":[{"id":"40","last_message_id":"1"}]}}"#,
        );
        feed(
            &p,
            &mut h,
            "THREAD_LIST_SYNC",
            r#"{"guild_id":"1","threads":[
                {"id":"40","type":11,"last_message_id":"50"},
                {"id":"41","type":11,"last_message_id":"60"}],
                "members":[{"id":"40","user_id":"7"}]}"#,
        );
        assert_eq!(unread_ids(&p), [(40, 50)], "41 is not joined");
    }

    /// Two accounts in one client, both in server 1: each has read states of its own.
    #[test]
    fn a_click_marks_what_its_own_account_has_unread() {
        let p = ReadAllNotificationsButton::new();
        let as_account = |id: u64| {
            let host = Rec {
                self_id: Some(id),
                other_accounts: vec![101, 202],
                ..Rec::default()
            };
            host.answer("POST", "/read-states/ack-bulk", 204, "{}")
        };
        let (mut first, mut second) = (as_account(101), as_account(202));
        let ready = |own: &str, read: &str| {
            format!(
                r#"{{"guilds":[
                    {{"id":"1","channels":[{{"id":"10","type":0,"last_message_id":"500"}}]}},
                    {{"id":"{own}","channels":[{{"id":"{own}0","type":0,"last_message_id":"600"}}]}}],
                    "read_state":{{"entries":[{{"id":"10","last_message_id":"{read}"}},
                        {{"id":"{own}0","last_message_id":"1"}}]}}}}"#
            )
        };
        feed(&p, &mut first, "READY", &ready("2", "500"));
        feed(&p, &mut second, "READY", &ready("3", "400"));
        let acks = |h: &mut Rec| {
            click(&p, h);
            let calls = std::mem::take(&mut h.rest_calls);
            let bodies = calls.into_iter().filter_map(|(_, body)| body);
            bodies.flat_map(|b| acked_ids(&b)).collect::<Vec<_>>()
        };
        assert_eq!(acks(&mut first), [("20".into(), "600".into())]);
        let both = [("10".into(), "500".into()), ("30".into(), "600".into())];
        assert_eq!(acks(&mut second), both, "not marked by the first's click");
        // The first writes in the shared channel: read for it, unread for the second.
        let message = r#"{"id":"700","channel_id":"10","guild_id":"1","author":{"id":"101"}}"#;
        feed(&p, &mut first, "MESSAGE_CREATE", message);
        assert!(acks(&mut first).is_empty());
        assert_eq!(acks(&mut second), [("10".into(), "700".into())]);
        // In-process a dispatch may come under the newest account's name: the server says whose.
        let message = r#"{"id":"800","channel_id":"20","guild_id":"2","author":{"id":"5"}}"#;
        feed(&p, &mut second, "MESSAGE_CREATE", message);
        assert!(acks(&mut second).is_empty());
        assert_eq!(acks(&mut first), [("20".into(), "800".into())]);
    }
}
