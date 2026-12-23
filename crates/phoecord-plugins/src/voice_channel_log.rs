//! VoiceChannelLog: who joined, left, moved or streamed in a voice channel (Equicord:
//! VoiceChannelLog).
//!
//! Adapted from Equicord `src/equicordplugins/voiceChannelLog` (GPL-3.0-or-later, Copyright (c)
//! 2023, 2024, 2026 Vendicated and contributors; authors Sqaaakoi, thororen, nyx, Moxxie, Fres,
//! amy). Its settings keep their names and defaults.
//!
//! "View Voice Channel Logs" in the menu of a voice or stage channel opens a window with a line
//! per change, the newest first: joined, left, moved from or to another channel, and by the
//! settings a server mute or deafen, the camera and a stream. A click on "Refresh" reads it
//! again, "Clear logs" empties it.
//!
//! **Which channels.** Every voice channel the gateway tells this account of, not only the one
//! you are in, as Equicord has it. In a server that is not open Discord sends the changes in
//! bundles (`PASSIVE_UPDATE_V2`), so those carry the time they came. Direct messages have no entry:
//! their menu is not the channel menu.
//!
//! **What is kept.** In memory only, for each account on its own, the last [`PER_CHANNEL`] lines of
//! the [`CHANNELS`] channels that had one first; a restart forgets it. With `keepOnDisk` the
//! same lines are also in the plugin's `kv.json`, written at most every [`SAVE_MS`]; switched off,
//! they are taken out again. Nothing of it is logged or sent.
//!
//! Not ported: soundboard sounds (their list with previews and downloads is a window of its own),
//! embedded activities, the header bar button.

use crate::bounded::Bounded;
use crate::no_blocked_messages::{BLOCKED, relationship_user};
use crate::state::{Users, VoiceStates, dispatch_data, is_one_of};
use crate::voice_chat_utilities as channels;
use phoecord_core::modal::ModalItem;
use phoecord_core::{
    ButtonTone, Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal, ModalButton, Plugin,
    TIMER_EVENT, UiEvent, Val, Verdict,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use time::OffsetDateTime;

pub const PLUGIN_ID: &str = "voice_channel_log";
pub const MENU_LOG: &str = "voice_channel_log";
pub const JOIN_LEAVE: &str = "logJoinLeave";
pub const MUTE_DEAFEN: &str = "logMuteDeafen";
pub const VIDEO: &str = "logVideo";
pub const STREAM: &str = "logStream";
pub const IGNORE_BLOCKED: &str = "ignoreBlockedUsers";
pub const KEEP: &str = "keepOnDisk";

/// The most lines kept of a channel, and channels of an account.
const PER_CHANNEL: usize = 100;
const CHANNELS: usize = 100;
const SAVE_MS: u64 = 30_000;
const SAVE: &str = "save";
const WINDOW: &str = "log";
const REFRESH: &str = "refresh";
const CLEAR: &str = "clear";
const CLOSE: &str = "close";
/// Characters per text of the window, below what a modal takes.
const BLOCK: usize = 3_500;
/// Lines in the notification where no window can be drawn.
const NOTE_LINES: usize = 8;

/// What one person did, each with the channel it was in.
type Changes = Vec<(u64, What)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    Join,
    Leave,
    /// Out of this channel to another one.
    To(u64),
    /// Into this channel from another one.
    From(u64),
    Mute(bool),
    Deafen(bool),
    Video(bool),
    Stream(bool),
}

impl What {
    fn setting(self) -> &'static str {
        match self {
            What::Join | What::Leave | What::To(_) | What::From(_) => JOIN_LEAVE,
            What::Mute(_) | What::Deafen(_) => MUTE_DEAFEN,
            What::Video(_) => VIDEO,
            What::Stream(_) => STREAM,
        }
    }

    /// Its name on disk, and the end of its string's key.
    fn name(self) -> &'static str {
        match self {
            What::Join => "join",
            What::Leave => "leave",
            What::To(_) => "to",
            What::From(_) => "from",
            What::Mute(true) => "mute",
            What::Mute(false) => "unmute",
            What::Deafen(true) => "deafen",
            What::Deafen(false) => "undeafen",
            What::Video(true) => "video-on",
            What::Video(false) => "video-off",
            What::Stream(true) => "stream-on",
            What::Stream(false) => "stream-off",
        }
    }

    fn other(self) -> Option<u64> {
        match self {
            What::To(c) | What::From(c) => Some(c),
            _ => None,
        }
    }

    fn parse(name: &str, other: Option<u64>) -> Option<What> {
        Some(match name {
            "join" => What::Join,
            "leave" => What::Leave,
            "to" => What::To(other?),
            "from" => What::From(other?),
            "mute" => What::Mute(true),
            "unmute" => What::Mute(false),
            "deafen" => What::Deafen(true),
            "undeafen" => What::Deafen(false),
            "video-on" => What::Video(true),
            "video-off" => What::Video(false),
            "stream-on" => What::Stream(true),
            "stream-off" => What::Stream(false),
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    /// Seconds since 1970.
    at: i64,
    user: u64,
    /// The name at that time; empty when none was known.
    name: String,
    what: What,
}

impl Line {
    fn to_val(&self) -> Val {
        let mut v = Val::map();
        v.set("at", Val::Int(self.at));
        v.set("user", Val::Str(self.user.to_string()));
        v.set("name", Val::Str(self.name.clone()));
        v.set("what", Val::Str(self.what.name().into()));
        if let Some(other) = self.what.other() {
            v.set("other", Val::Str(other.to_string()));
        }
        v
    }

    fn from_val(v: &Val) -> Option<Line> {
        Some(Line {
            at: v.get("at").and_then(Val::as_i64)?,
            user: v.id_at(&["user"])?,
            name: v.str_at(&["name"]).unwrap_or_default().to_string(),
            what: What::parse(v.str_at(&["what"])?, v.id_at(&["other"]))?,
        })
    }
}

/// Someone in voice, as last told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    /// 0: a direct message's call.
    guild: u64,
    channel: u64,
    mute: bool,
    deaf: bool,
    video: bool,
    stream: bool,
}

struct Account {
    seen: HashMap<u64, Seen>,
    /// Whether the calls as of login came: before that someone new to us may have been there
    /// all along (the plugin was switched on just now).
    complete: bool,
    blocked: HashSet<u64>,
    lines: Bounded<u64, VecDeque<Line>>,
    /// The channels with lines, for the disk.
    channels: HashSet<u64>,
    /// Whether the disk was looked at, and may hold lines of this account.
    read: bool,
    on_disk: bool,
    dirty: bool,
    /// The channel of the open window.
    window: Option<u64>,
}

impl Default for Account {
    fn default() -> Self {
        Account {
            seen: HashMap::new(),
            complete: false,
            blocked: HashSet::new(),
            lines: Bounded::new(CHANNELS),
            channels: HashSet::new(),
            read: false,
            on_disk: false,
            dirty: false,
            window: None,
        }
    }
}

#[derive(Default)]
struct State {
    accounts: HashMap<u64, Account>,
    names: Users,
    /// When the next save is due.
    save: Option<Instant>,
}

fn on(host: &dyn Host, key: &str, default: bool) -> bool {
    host.setting(key)
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

fn flag(v: &Val, key: &str) -> bool {
    v.get(key).and_then(Val::as_bool) == Some(true)
}

fn list<'a>(d: &'a Val, key: &str) -> &'a [Val] {
    d.get(key).map(Val::as_list).unwrap_or_default()
}

fn kv_key(me: u64) -> String {
    format!("lines:{me}")
}

fn now() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}

/// `18:05:09`, with the day before it when it was not today.
fn clock(at: i64, now: OffsetDateTime) -> String {
    let Ok(t) = OffsetDateTime::from_unix_timestamp(at) else {
        return String::new();
    };
    let t = t.to_offset(now.offset());
    let time = format!("{:02}:{:02}:{:02}", t.hour(), t.minute(), t.second());
    if t.date() == now.date() {
        time
    } else {
        let (y, m, d) = (t.year(), u8::from(t.month()), t.day());
        format!("{y}-{m:02}-{d:02} {time}")
    }
}

impl Account {
    fn push(&mut self, channel: u64, line: Line) {
        if self.lines.get(&channel).is_none() {
            self.lines.insert(channel, VecDeque::new());
            self.channels.insert(channel);
            let lines = &self.lines;
            self.channels.retain(|c| lines.get(c).is_some());
        }
        let Some(of) = self.lines.get_mut(&channel) else {
            return;
        };
        of.push_back(line);
        while of.len() > PER_CHANNEL {
            of.pop_front();
        }
        self.dirty = true;
    }

    /// Takes the account's lines off the disk, or reads them, once; and takes them off when the
    /// setting was switched off since.
    fn sync(&mut self, host: &mut dyn Host, me: u64) {
        let keep = on(host, KEEP, false);
        if !std::mem::replace(&mut self.read, true) {
            let kept = host.kv_get(&kv_key(me)).filter(|v| *v != Val::Null);
            self.on_disk = kept.is_some();
            if let Some(kept) = kept.filter(|_| keep) {
                for of in kept.as_list() {
                    let Some(channel) = of.id_at(&["channel"]) else {
                        continue;
                    };
                    for line in list(of, "lines").iter().filter_map(Line::from_val) {
                        self.push(channel, line);
                    }
                }
                self.dirty = false;
            }
        }
        if !keep && std::mem::take(&mut self.on_disk) {
            host.kv_set(&kv_key(me), Val::Null);
        }
    }

    fn save(&mut self, host: &mut dyn Host, me: u64) {
        if !on(host, KEEP, false) || !std::mem::take(&mut self.dirty) {
            return;
        }
        let mut all = Vec::new();
        for channel in &self.channels {
            if let Some(lines) = self.lines.get(channel).filter(|l| !l.is_empty()) {
                let mut of = Val::map();
                of.set("channel", Val::Str(channel.to_string()));
                of.set("lines", Val::List(lines.iter().map(Line::to_val).collect()));
                all.push(of);
            }
        }
        self.on_disk = true;
        host.kv_set(&kv_key(me), Val::List(all));
    }

    /// Someone's voice state, or that they are in no call (`None`); what changed, by channel.
    fn note(&mut self, user: u64, new: Option<Seen>) -> Vec<(u64, What)> {
        let old = match new {
            Some(new) => self.seen.insert(user, new),
            None => self.seen.remove(&user),
        };
        match (old, new) {
            (None, Some(new)) if self.complete => vec![(new.channel, What::Join)],
            (Some(old), None) => vec![(old.channel, What::Leave)],
            (Some(old), Some(new)) => {
                let mut all = Vec::new();
                if old.channel != new.channel {
                    all.push((old.channel, What::To(new.channel)));
                    all.push((new.channel, What::From(old.channel)));
                }
                for (was, is, what) in [
                    (old.mute, new.mute, What::Mute(new.mute)),
                    (old.deaf, new.deaf, What::Deafen(new.deaf)),
                    (old.video, new.video, What::Video(new.video)),
                    (old.stream, new.stream, What::Stream(new.stream)),
                ] {
                    if was != is {
                        all.push((new.channel, what));
                    }
                }
                all
            }
            _ => Vec::new(),
        }
    }

    /// A list of everyone in a server's or a direct message's call: no change, just how it is.
    fn load(&mut self, guild: u64, states: &[Val]) {
        for v in states {
            if let (Some(user), Some(seen)) = (v.id_at(&["user_id"]), seen(v, guild)) {
                self.seen.insert(user, seen);
            }
        }
    }

    fn relationship(&mut self, r: &Val, there: bool) {
        let Some(user) = relationship_user(r) else {
            return;
        };
        if there && r.get("type").and_then(Val::as_i64) == Some(BLOCKED) {
            self.blocked.insert(user);
        } else {
            self.blocked.remove(&user);
        }
    }
}

/// A voice state with a channel.
fn seen(v: &Val, guild: u64) -> Option<Seen> {
    Some(Seen {
        guild: v.id_at(&["guild_id"]).unwrap_or(guild),
        channel: v.id_at(&["channel_id"])?,
        mute: flag(v, "mute"),
        deaf: flag(v, "deaf"),
        video: flag(v, "self_video"),
        stream: flag(v, "self_stream"),
    })
}

impl State {
    fn told(&mut self, host: &mut dyn Host, me: u64, name: &str, d: &Val) {
        self.names.observe(name, d);
        for m in list(d, "updated_members") {
            if let Some(u) = m.get("user") {
                self.names.learn(u);
            }
        }
        let State {
            accounts, names, ..
        } = self;
        let account = accounts.entry(me).or_default();
        let mut changes: Vec<(u64, String, Changes)> = Vec::new();
        let mut note = |account: &mut Account, v: &Val, guild: u64| {
            let Some(user) = v.id_at(&["user_id"]) else {
                return;
            };
            if let Some(u) = v.at(&["member", "user"]) {
                names.learn(u);
            }
            let what = account.note(user, seen(v, guild));
            if !what.is_empty() {
                let name = v
                    .str_at(&["member", "nick"])
                    .or_else(|| names.name(user))
                    .unwrap_or_default();
                changes.push((user, name.to_string(), what));
            }
        };
        let guild = d.id_at(&["guild_id"]).unwrap_or(0);
        match name {
            "READY" | "READY_SUPPLEMENTAL" => {
                account.seen.clear();
                account.complete = name == "READY_SUPPLEMENTAL";
                if name == "READY" {
                    account.blocked.clear();
                    for r in list(d, "relationships") {
                        account.relationship(r, true);
                    }
                }
                for g in list(d, "guilds") {
                    account.load(g.id_at(&["id"]).unwrap_or(0), list(g, "voice_states"));
                }
                account.sync(host, me);
            }
            "GUILD_CREATE" => {
                account.load(d.id_at(&["id"]).unwrap_or(0), list(d, "voice_states"));
            }
            "GUILD_DELETE" if !flag(d, "unavailable") => {
                let gone = d.id_at(&["id"]);
                account.seen.retain(|_, s| Some(s.guild) != gone);
            }
            "CALL_CREATE" => account.load(0, list(d, "voice_states")),
            "CALL_DELETE" if !flag(d, "unavailable") => {
                let gone = d.id_at(&["channel_id"]);
                account.seen.retain(|_, s| Some(s.channel) != gone);
            }
            "VOICE_STATE_UPDATE" => note(account, d, guild),
            "VOICE_STATE_UPDATE_BATCH" => {
                for v in list(d, "voice_states") {
                    note(account, v, guild);
                }
            }
            "PASSIVE_UPDATE_V2" => {
                for v in list(d, "updated_voice_states") {
                    note(account, v, guild);
                }
                for user in list(d, "removed_voice_states")
                    .iter()
                    .filter_map(Val::snowflake)
                {
                    if account.seen.get(&user).is_some_and(|s| s.guild == guild) {
                        let what = account.note(user, None);
                        let name = names.name(user).unwrap_or_default();
                        changes.push((user, name.to_string(), what));
                    }
                }
            }
            "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => account.relationship(d, true),
            "RELATIONSHIP_REMOVE" => account.relationship(d, false),
            _ => {}
        }
        if changes.is_empty() {
            return;
        }
        let ignore = on(host, IGNORE_BLOCKED, false);
        let at = OffsetDateTime::now_utc().unix_timestamp();
        account.sync(host, me);
        for (user, name, whats) in changes {
            if ignore && account.blocked.contains(&user) {
                continue;
            }
            for (channel, what) in whats {
                if on(host, what.setting(), true) {
                    let name = name.clone();
                    account.push(
                        channel,
                        Line {
                            at,
                            user,
                            name,
                            what,
                        },
                    );
                }
            }
        }
        if account.dirty && on(host, KEEP, false) {
            self.save_soon(host);
        }
    }

    /// Sets the save timer unless one is on its way (a plugin that was off lost its timer).
    fn save_soon(&mut self, host: &mut dyn Host) {
        let at = Instant::now();
        if self
            .save
            .is_some_and(|due| at < due + Duration::from_secs(5))
        {
            return;
        }
        self.save = host
            .schedule(SAVE_MS, SAVE)
            .ok()
            .map(|()| at + Duration::from_millis(SAVE_MS));
    }

    fn save_all(&mut self, host: &mut dyn Host) {
        self.save = None;
        for (&me, account) in &mut self.accounts {
            account.save(host, me);
        }
    }

    /// The channel's lines as shown, the newest first.
    fn shown(&self, host: &dyn Host, me: u64, channel: u64) -> Vec<String> {
        let now = now();
        let lines = self.accounts.get(&me).and_then(|a| a.lines.get(&channel));
        lines
            .into_iter()
            .flatten()
            .rev()
            .map(|l| {
                let id = l.user.to_string();
                let name = Some(l.name.as_str())
                    .filter(|n| !n.is_empty())
                    .or_else(|| self.names.name(l.user))
                    .unwrap_or(&id);
                let other = l.what.other().map_or_else(String::new, |c| {
                    channels::channel_name(c).unwrap_or_else(|| c.to_string())
                });
                let key = format!("voice_channel_log-{}", l.what.name());
                let text = host.t(&key, &[("user", name), ("channel", &other)]);
                format!("{}  {text}", clock(l.at, now))
            })
            .collect()
    }

    fn open(&mut self, host: &mut dyn Host, me: u64, channel: u64) {
        let account = self.accounts.entry(me).or_default();
        account.sync(host, me);
        account.window = Some(channel);
        let lines = self.shown(host, me, channel);
        let title = match channels::channel_name(channel) {
            Some(name) => host.t("voice_channel_log-title", &[("channel", &name)]),
            None => host.t("menu-voice-channel-log", &[]),
        };
        let mut modal = Modal::new(WINDOW, title.clone());
        if lines.is_empty() {
            modal = modal.with(ModalItem::Muted(host.t("voice_channel_log-empty", &[])));
        }
        let mut block = String::new();
        for line in &lines {
            if block.chars().count() + line.chars().count() >= BLOCK {
                modal = modal.text(std::mem::take(&mut block));
            }
            if !block.is_empty() {
                block.push('\n');
            }
            block.push_str(line);
        }
        if !block.is_empty() {
            modal = modal.text(block);
        }
        modal = modal
            .button(
                ModalButton::new(CLEAR, host.t("voice_channel_log-clear", &[]))
                    .tone(ButtonTone::Danger)
                    .keep_open(),
            )
            .button(ModalButton::new(REFRESH, host.t("voice_channel_log-refresh", &[])).keep_open())
            .button(
                ModalButton::new(CLOSE, host.t("voice_channel_log-close", &[]))
                    .tone(ButtonTone::Primary),
            );
        if host.open_modal(modal).is_err() {
            let text = if lines.is_empty() {
                host.t("voice_channel_log-empty", &[])
            } else {
                lines[..lines.len().min(NOTE_LINES)].join("\n")
            };
            host.notify(&title, &text);
        }
    }

    fn pressed(&mut self, host: &mut dyn Host, me: u64, action: &str) {
        let Some(account) = self.accounts.get_mut(&me) else {
            return;
        };
        let Some(channel) = account.window else {
            return;
        };
        match action {
            REFRESH => self.open(host, me, channel),
            CLEAR => {
                account.lines.remove(&channel);
                account.channels.remove(&channel);
                account.dirty = true;
                account.save(host, me);
                self.open(host, me, channel);
            }
            _ => account.window = None,
        }
    }
}

pub struct VoiceChannelLog {
    manifest: Manifest,
    state: Mutex<State>,
}

impl VoiceChannelLog {
    pub fn new() -> VoiceChannelLog {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "VoiceChannelLog",
            env!("CARGO_PKG_VERSION"),
            "See who joined, left, moved or streamed in a voice channel, from its menu",
        );
        m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
        m.authors = ["Sqaaakoi", "thororen", "nyx", "Moxxie", "Fres", "amy"]
            .map(String::from)
            .to_vec();
        m.menu = vec![
            MenuEntry::new(MENU_LOG, "menu-voice-channel-log")
                .with_icon("Eye")
                .in_menu(MenuKind::Channel),
        ];
        VoiceChannelLog {
            manifest: m,
            state: Mutex::default(),
        }
    }
}

impl Default for VoiceChannelLog {
    fn default() -> Self {
        Self::new()
    }
}

const RELATIONSHIPS: &[&str] = &[
    "RELATIONSHIP_ADD",
    "RELATIONSHIP_UPDATE",
    "RELATIONSHIP_REMOVE",
];

impl Plugin for VoiceChannelLog {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => {
                *name == TIMER_EVENT
                    || is_one_of(name, VoiceStates::EVENTS)
                    || is_one_of(name, channels::CHANNEL_EVENTS)
                    || is_one_of(name, RELATIONSHIPS)
            }
            EventKind::Ui { name } => matches!(*name, "channel_menu_action" | "modal_action"),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let me = host.self_id();
        match event {
            Event::Dispatch {
                name: TIMER_EVENT,
                payload,
                ..
            } => {
                if dispatch_data(payload).str_at(&["tag"]) == Some(SAVE) {
                    state.save_all(host);
                }
            }
            Event::Dispatch { name, payload, .. } => {
                let d = dispatch_data(payload);
                channels::note_channels(name, d);
                if let Some(me) = me {
                    state.told(host, me, name, d);
                }
            }
            Event::Ui(UiEvent::ChannelMenuAction {
                entry: MENU_LOG,
                channel_id,
                ..
            }) => {
                if let Some(me) = me {
                    state.open(host, me, channel_id);
                }
            }
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => {
                if let Some(me) = me {
                    state.pressed(host, me, action);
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
    use crate::testutil::{Rec, j, tr};
    use phoecord_plugin_runtime::Chain;

    const ME: u64 = 1;
    const ALT: u64 = 2;
    // Ids no other test of this process uses: the channel names are shared.
    const ROOM: u64 = 77_001;
    const OTHER: u64 = 77_002;

    fn tell(c: &Chain, h: &mut Rec, name: &str, d: &str) {
        let mut p = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        let before = p.clone();
        c.dispatch(h, name, &mut p, &mut Vec::new());
        assert_eq!(p, before, "traffic is never changed");
    }

    fn start() -> (Chain, Rec) {
        let chain = Chain::new(vec![Box::new(VoiceChannelLog::new())]);
        let mut h = Rec {
            self_id: Some(ME),
            other_accounts: vec![ALT],
            draws_modals: true,
            ..Rec::default()
        };
        login(&chain, &mut h);
        (chain, h)
    }

    fn login(c: &Chain, h: &mut Rec) {
        tell(
            c,
            h,
            "READY",
            r#"{"relationships":[{"id":"9","type":2,"user":{"id":"9","username":"troll"}}],"guilds":[]}"#,
        );
        tell(
            c,
            h,
            "GUILD_CREATE",
            &format!(
                r#"{{"id":"77000","name":"G","channels":[{{"id":"{ROOM}","type":2,"name":"Lounge"}},
                {{"id":"{OTHER}","type":2,"name":"Games"}},{{"id":"77003","type":0,"name":"text"}}]}}"#
            ),
        );
        tell(
            c,
            h,
            "READY_SUPPLEMENTAL",
            &format!(
                r#"{{"guilds":[{{"id":"77000","voice_states":[{{"user_id":"5","channel_id":"{ROOM}"}}]}}]}}"#
            ),
        );
    }

    fn voice(c: &Chain, h: &mut Rec, user: u64, channel: Option<u64>, more: &str) {
        let channel = channel.map_or("null".into(), |c| format!("\"{c}\""));
        tell(
            c,
            h,
            "VOICE_STATE_UPDATE",
            &format!(
                r#"{{"guild_id":"77000","user_id":"{user}","channel_id":{channel},
                "member":{{"user":{{"id":"{user}","username":"u{user}"}}}}{more}}}"#
            ),
        );
    }

    fn open(c: &Chain, h: &mut Rec, channel_id: u64) -> Vec<String> {
        let event = UiEvent::ChannelMenuAction {
            entry: MENU_LOG,
            channel_id,
            guild_id: Some(77_000),
        };
        c.ui_to(h, PLUGIN_ID, event);
        lines(h)
    }

    fn press(c: &Chain, h: &mut Rec, action: &str) {
        c.ui_to(
            h,
            PLUGIN_ID,
            UiEvent::ModalAction {
                modal: WINDOW,
                action,
            },
        );
    }

    /// The last window's lines without their times.
    fn lines(h: &Rec) -> Vec<String> {
        let modal = h.modals.last().unwrap();
        assert_eq!(modal.check(), Ok(()));
        let texts = modal.body.iter().filter_map(|i| match i {
            ModalItem::Text(t) => Some(t.lines()),
            _ => None,
        });
        texts
            .flatten()
            .map(|l| l.split_once("  ").unwrap().1.to_string())
            .collect()
    }

    fn t(key: &str, user: &str, channel: &str) -> String {
        tr(
            "",
            &format!("voice_channel_log-{key}"),
            &[("user", user), ("channel", channel)],
        )
    }

    #[test]
    fn a_channels_changes_are_listed_newest_first() {
        let (c, mut h) = start();
        assert!(
            open(&c, &mut h, ROOM).is_empty(),
            "who was there is no news"
        );
        voice(&c, &mut h, 6, Some(ROOM), "");
        voice(&c, &mut h, 6, Some(ROOM), r#","self_mute":true"#);
        voice(&c, &mut h, 6, Some(ROOM), r#","self_stream":true"#);
        voice(
            &c,
            &mut h,
            6,
            Some(ROOM),
            r#","mute":true,"self_video":true"#,
        );
        voice(
            &c,
            &mut h,
            6,
            Some(OTHER),
            r#","mute":true,"self_video":true"#,
        );
        voice(&c, &mut h, 5, None, "");
        assert_eq!(
            open(&c, &mut h, ROOM),
            [
                t("leave", "u5", ""),
                t("to", "u6", "Games"),
                t("stream-off", "u6", ""),
                t("video-on", "u6", ""),
                t("mute", "u6", ""),
                t("stream-on", "u6", ""),
                t("join", "u6", ""),
            ]
        );
        assert_eq!(
            h.modals.last().unwrap().title,
            tr("", "voice_channel_log-title", &[("channel", "Lounge")])
        );
        assert_eq!(open(&c, &mut h, OTHER), [t("from", "u6", "Lounge")]);
        assert!(h.kv.is_empty() && h.scheduled.is_empty());
        // The chain itself may log a slow run; no line names anyone.
        assert!(!h.logs.iter().any(|l| l.contains("u6")), "{:?}", h.logs);
    }

    #[test]
    fn bundled_changes_of_a_closed_server_are_listed_too() {
        let (c, mut h) = start();
        tell(
            &c,
            &mut h,
            "PASSIVE_UPDATE_V2",
            &format!(
                r#"{{"guild_id":"77000","updated_members":[{{"user":{{"id":"8","username":"eve"}}}}],
                "updated_voice_states":[{{"user_id":"8","channel_id":"{ROOM}"}}],"removed_voice_states":["5"]}}"#
            ),
        );
        assert_eq!(
            open(&c, &mut h, ROOM),
            [t("leave", "5", ""), t("join", "eve", "")]
        );
    }

    #[test]
    fn switched_on_in_a_session_it_takes_nobody_for_new() {
        let chain = Chain::new(vec![Box::new(VoiceChannelLog::new())]);
        let mut h = Rec {
            self_id: Some(ME),
            draws_modals: true,
            ..Rec::default()
        };
        voice(&chain, &mut h, 6, Some(ROOM), "");
        voice(&chain, &mut h, 6, None, "");
        assert_eq!(open(&chain, &mut h, ROOM), [t("leave", "u6", "")]);
    }

    #[test]
    fn each_setting_leaves_its_lines_out() {
        let all = [
            (JOIN_LEAVE, vec!["join", "leave"]),
            (MUTE_DEAFEN, vec!["mute", "deafen"]),
            (VIDEO, vec!["video-on"]),
            (STREAM, vec!["stream-on"]),
        ];
        for (key, gone) in all {
            let (c, h) = start();
            let mut h = h.with(key, Val::Bool(false));
            voice(&c, &mut h, 6, Some(ROOM), "");
            let on = r#","mute":true,"deaf":true,"self_video":true,"self_stream":true"#;
            voice(&c, &mut h, 6, Some(ROOM), on);
            voice(&c, &mut h, 6, None, "");
            let shown = open(&c, &mut h, ROOM);
            assert_eq!(shown.len(), 6 - gone.len(), "{key}");
            for what in gone {
                assert!(!shown.contains(&t(what, "u6", "")), "{key}");
            }
        }
        let (c, mut h) = start();
        voice(&c, &mut h, 9, Some(ROOM), "");
        assert_eq!(open(&c, &mut h, ROOM).len(), 1);
        let (c, h) = start();
        let mut h = h.with(IGNORE_BLOCKED, Val::Bool(true));
        voice(&c, &mut h, 9, Some(ROOM), "");
        assert!(open(&c, &mut h, ROOM).is_empty());
    }

    #[test]
    fn the_lines_are_bounded_and_the_window_holds_them() {
        let (c, mut h) = start();
        let nick = format!(
            r#","member":{{"nick":"{}","user":{{"id":"6","username":"u6"}}}}"#,
            "w".repeat(32)
        );
        for i in 0..300 {
            let channel = (i % 2 == 0).then_some(ROOM);
            voice(&c, &mut h, 6, channel, &nick);
        }
        assert_eq!(open(&c, &mut h, ROOM).len(), PER_CHANNEL);
        for channel in 0..300 {
            voice(&c, &mut h, 6, Some(88_000 + channel), "");
        }
        assert!(open(&c, &mut h, ROOM).is_empty(), "the oldest channel went");
    }

    #[test]
    fn clearing_empties_this_channel_only() {
        let (c, mut h) = start();
        voice(&c, &mut h, 6, Some(ROOM), "");
        voice(&c, &mut h, 6, Some(OTHER), "");
        open(&c, &mut h, ROOM);
        voice(&c, &mut h, 7, Some(ROOM), "");
        press(&c, &mut h, REFRESH);
        assert_eq!(lines(&h).len(), 3);
        press(&c, &mut h, CLEAR);
        assert!(lines(&h).is_empty());
        assert_eq!(open(&c, &mut h, OTHER).len(), 1);
    }

    #[test]
    fn two_accounts_keep_apart() {
        let (c, mut h) = start();
        voice(&c, &mut h, 6, Some(ROOM), "");
        h.self_id = Some(ALT);
        login(&c, &mut h);
        assert!(open(&c, &mut h, ROOM).is_empty());
        voice(&c, &mut h, 7, Some(ROOM), "");
        assert_eq!(open(&c, &mut h, ROOM), [t("join", "u7", "")]);
        press(&c, &mut h, CLEAR);
        h.self_id = Some(ME);
        assert_eq!(open(&c, &mut h, ROOM), [t("join", "u6", "")]);
    }

    #[test]
    fn on_disk_only_with_the_setting_and_gone_when_it_is_switched_off() {
        let (c, h) = start();
        let mut h = h.with(KEEP, Val::Bool(true));
        voice(&c, &mut h, 6, Some(ROOM), "");
        voice(&c, &mut h, 6, Some(OTHER), "");
        assert_eq!(h.scheduled, [(SAVE_MS, SAVE.to_string())]);
        c.dispatch(
            &mut h,
            TIMER_EVENT,
            &mut Rec::timer_frame(SAVE),
            &mut Vec::new(),
        );
        let kept = h.kv.clone();
        assert_eq!(kept.len(), 1);

        let (c, h2) = {
            let chain = Chain::new(vec![Box::new(VoiceChannelLog::new())]);
            let h = Rec {
                self_id: Some(ME),
                draws_modals: true,
                kv: kept.clone(),
                ..Rec::default()
            };
            (chain, h)
        };
        let mut h2 = h2.with(KEEP, Val::Bool(true));
        login(&c, &mut h2);
        let expected = [t("to", "u6", "Games"), t("join", "u6", "")];
        assert_eq!(open(&c, &mut h2, ROOM), expected);
        h2.settings.insert(KEEP.into(), Val::Bool(false));
        assert_eq!(open(&c, &mut h2, ROOM), expected, "still in memory");
        assert!(h2.kv.values().all(|v| *v == Val::Null));
    }

    #[test]
    fn without_a_window_a_notice_says_the_last_lines() {
        let (c, mut h) = start();
        h.draws_modals = false;
        voice(&c, &mut h, 6, Some(ROOM), "");
        let event = UiEvent::ChannelMenuAction {
            entry: MENU_LOG,
            channel_id: ROOM,
            guild_id: None,
        };
        c.ui_to(&mut h, PLUGIN_ID, event);
        assert!(h.notes[0].1.ends_with(&t("join", "u6", "")));
    }

    #[test]
    fn switched_off_it_keeps_nothing() {
        let (c, mut h) = start();
        c.set_enabled([]);
        voice(&c, &mut h, 6, Some(ROOM), "");
        c.set_enabled([PLUGIN_ID.to_string()]);
        assert!(open(&c, &mut h, ROOM).is_empty());
    }

    #[test]
    fn the_entry_is_on_voice_channels_only() {
        let _ = start();
        assert!(crate::menu_gate::applies(PLUGIN_ID, MENU_LOG, ROOM));
        assert!(!crate::menu_gate::applies(PLUGIN_ID, MENU_LOG, 77_003));
    }

    #[test]
    fn a_time_of_another_day_has_its_date() {
        let now = time::macros::datetime!(2026-12-22 18:05:09 UTC);
        assert_eq!(clock(now.unix_timestamp(), now), "18:05:09");
        assert_eq!(
            clock(now.unix_timestamp() - 86_400, now),
            "2026-12-21 18:05:09"
        );
    }
}
