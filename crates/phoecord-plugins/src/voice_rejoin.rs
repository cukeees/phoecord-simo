//! VoiceRejoin: back into your voice channel after Discord was restarted or crashed (Equicord:
//! VoiceRejoin).
//!
//! Adapted from Equicord `src/equicordplugins/voiceRejoin/index.tsx` (GPL-3.0-or-later, Copyright
//! (c) 2024 Vendicated and contributors; authors omaw, keircn). Its settings keep their names.
//!
//! **What Phoenix does itself** (read in Stable 2.0.101989 and Canary 2.0.102113): a lost
//! connection is rejoined by the client, up to a limit of its own, so this plugin leaves that
//! alone. After a restart the client only shows "You were in a voice channel last time you left
//! Discord." with a Reconnect button, for a call of the last five minutes. This plugin is that
//! click made for you.
//!
//! **When it joins.** A `READY` of a newly started Discord, for the account that was in the call.
//! A new start is told from a reconnect by `client_launch_id` in `IDENTIFY` (the proxy may outlive
//! Discord); without one, only the first `READY` an account gets here counts. The call's time is
//! refreshed every [`BEAT_MS`] while it lasts, so `rejoinTimeout` counts from the end of the call,
//! not from its start (Equicord counts from the last change of your voice state).
//!
//! **When it does not.** You left, were disconnected or took the call to another device: the note
//! is gone at once. An account is in a call already, whichever it is: there is one note for all
//! accounts, the newest call's, so two never join. The call is over, by
//! `preventReconnectIfCallEnded`. You come back muted or deafened if you were so before, or if
//! the client says you are now: a microphone that was closed is never opened.
//!
//! Joining is the gateway op 4 FollowUser sends; the client follows its session into a channel
//! ("the gateway has this session in a channel the client left; following it"). The note is kept
//! in `kv.json` (`last`): ids, a time and the two flags of one call, no names.

use crate::state::{VoiceStates, dispatch_data, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, TIMER_EVENT, Val, Verdict};
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const PLUGIN_ID: &str = "voice_rejoin";
pub const DELAY: &str = "rejoinDelay";
pub const TIMEOUT: &str = "rejoinTimeout";
pub const PREVENT: &str = "preventReconnectIfCallEnded";
pub const ONLY_DMS: &str = "applyOnlyToDms";
/// Seconds to wait after `READY`, and since the call, by default.
pub const DEFAULT_DELAY: i64 = 2;
pub const DEFAULT_TIMEOUT: i64 = 180;

const IDENTIFY: i64 = 2;
const VOICE_STATE_UPDATE: i64 = 4;
/// What the client sends to be told about a direct message's call.
const CALL_CONNECT: i64 = 13;
/// The key of the one note.
const LAST: &str = "last";
/// How often the note's time is refreshed in a call.
const BEAT_MS: u64 = 30_000;
const BEAT: &str = "beat";
const REJOIN: &str = "rejoin:";
/// How often a channel that is not there yet, or empty, is looked at again, and how many times.
const RETRY_MS: u64 = 1_000;
const RETRIES: u32 = 5;

/// The call you were last in.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Note {
    user: u64,
    /// `None` for a direct message.
    guild: Option<u64>,
    channel: u64,
    /// When it was last known to go on, in seconds since 1970.
    at: i64,
    launch: Option<String>,
    session: Option<String>,
    mute: bool,
    deaf: bool,
}

impl Note {
    fn to_val(&self) -> Val {
        let text = |s: &Option<String>| s.clone().map_or(Val::Null, Val::Str);
        let mut v = Val::map();
        v.set("user", Val::Str(self.user.to_string()));
        v.set("guild", id_val(self.guild));
        v.set("channel", Val::Str(self.channel.to_string()));
        v.set("at", Val::Int(self.at));
        v.set("launch", text(&self.launch));
        v.set("session", text(&self.session));
        v.set("mute", Val::Bool(self.mute));
        v.set("deaf", Val::Bool(self.deaf));
        v
    }

    fn from_val(v: &Val) -> Option<Note> {
        let text = |key: &str| v.str_at(&[key]).map(str::to_string);
        Some(Note {
            user: v.id_at(&["user"])?,
            guild: v.id_at(&["guild"]),
            channel: v.id_at(&["channel"])?,
            at: v.get("at").and_then(Val::as_i64)?,
            launch: text("launch"),
            session: text("session"),
            mute: flag(v, "mute"),
            deaf: flag(v, "deaf"),
        })
    }
}

/// One signed-in account, as its own connection shows it.
#[derive(Default)]
struct Account {
    launch: Option<String>,
    session: Option<String>,
    /// Whether a `READY` came since the plugin runs.
    ready: bool,
    in_call: bool,
    /// What the client last said about your microphone and sound.
    mute: bool,
    deaf: bool,
    voices: VoiceStates,
    /// A rejoin to come, and how often its channel was looked at.
    pending: Option<(Note, u32)>,
}

#[derive(Default)]
struct State {
    accounts: HashMap<u64, Account>,
    last: Option<Note>,
    /// When the next beat is due.
    beat: Option<Instant>,
}

fn id_val(id: Option<u64>) -> Val {
    id.map_or(Val::Null, |i| Val::Str(i.to_string()))
}

fn flag(d: &Val, key: &str) -> bool {
    d.get(key).and_then(Val::as_bool) == Some(true)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed())
}

fn number(host: &dyn Host, key: &str, default: i64, min: i64, max: i64) -> i64 {
    host.setting(key)
        .and_then(|v| v.as_i64())
        .unwrap_or(default)
        .clamp(min, max)
}

/// Whether an empty channel stops the rejoin.
fn needs_company(host: &dyn Host, dm: bool) -> bool {
    match host.setting(PREVENT).as_ref().and_then(Val::as_str) {
        Some("none") => false,
        Some("dms") => dm,
        Some("servers") => !dm,
        _ => true,
    }
}

impl State {
    fn save(&self, host: &mut dyn Host) {
        host.kv_set(LAST, self.last.as_ref().map_or(Val::Null, Note::to_val));
    }

    /// `me` is in `channel` now, by what its client sent or was told.
    fn joined(&mut self, host: &mut dyn Host, me: u64, channel: u64, guild: Option<u64>) {
        let account = self.accounts.entry(me).or_default();
        account.in_call = true;
        account.pending = None;
        let note = Note {
            user: me,
            guild: guild.or_else(|| host.channel_guild(channel)),
            channel,
            at: now(),
            launch: account.launch.clone(),
            session: account.session.clone(),
            mute: account.mute,
            deaf: account.deaf,
        };
        // Muting sends the whole state again: only a real change is written.
        let same = self.last.as_ref().is_some_and(|l| {
            Note {
                at: note.at,
                ..l.clone()
            } == note
        });
        self.last = Some(note);
        if !same {
            self.save(host);
        }
        self.keep_beating(host);
    }

    /// `me` left the call, or was made to.
    fn left(&mut self, host: &mut dyn Host, me: u64) {
        let account = self.accounts.entry(me).or_default();
        if !std::mem::take(&mut account.in_call) {
            return;
        }
        if self.last.as_ref().is_some_and(|l| l.user == me) {
            self.last = None;
            self.save(host);
        }
    }

    /// Sets the next beat, unless one is on its way (a plugin that was off lost its timer).
    fn keep_beating(&mut self, host: &mut dyn Host) {
        let at = Instant::now();
        if self
            .beat
            .is_some_and(|due| at < due + Duration::from_secs(5))
        {
            return;
        }
        self.beat = host
            .schedule(BEAT_MS, BEAT)
            .ok()
            .map(|()| at + Duration::from_millis(BEAT_MS));
    }

    fn beat(&mut self, host: &mut dyn Host) {
        self.beat = None;
        let State { accounts, last, .. } = self;
        let Some(last) = last
            .as_mut()
            .filter(|l| accounts.get(&l.user).is_some_and(|a| a.in_call))
        else {
            return;
        };
        last.at = now();
        self.save(host);
        self.keep_beating(host);
    }

    fn ready(&mut self, host: &mut dyn Host, me: u64, d: &Val) {
        let account = self.accounts.entry(me).or_default();
        account.session = d.str_at(&["session_id"]).map(str::to_string);
        account.pending = None;
        account.in_call = false;
        let first = !std::mem::replace(&mut account.ready, true);
        let launch = account.launch.clone();
        if self.last.is_none() {
            self.last = host.kv_get(LAST).as_ref().and_then(Note::from_val);
        }
        let Some(note) = self.last.clone().filter(|n| n.user == me) else {
            return;
        };
        let started = match (&note.launch, &launch) {
            (Some(then), Some(now)) => then != now,
            _ => first,
        };
        if !started {
            // The client's own to rejoin or not: it says so with its next voice state.
            return;
        }
        let age = now() - note.at;
        let dm = note.guild.is_none();
        let only_dms = host.setting(ONLY_DMS).and_then(|v| v.as_bool()) == Some(true);
        if !(0..=number(host, TIMEOUT, DEFAULT_TIMEOUT, 5, 600)).contains(&age) || (only_dms && !dm)
        {
            self.last = None;
            self.save(host);
            return;
        }
        let delay = number(host, DELAY, DEFAULT_DELAY, 1, 10).unsigned_abs() * 1_000;
        if let Err(e) = host.schedule_as_event(delay, &format!("{REJOIN}{me}")) {
            return host.log(&format!("voice_rejoin: no timer ({e})"));
        }
        if dm {
            let mut ask = Val::map();
            ask.set("channel_id", Val::Str(note.channel.to_string()));
            host.emit_send(CALL_CONNECT, ask);
        }
        host.log(&format!(
            "voice_rejoin: Discord started {age} s after your last call, going back to it"
        ));
        if let Some(account) = self.accounts.get_mut(&me) {
            account.pending = Some((note, 0));
        }
    }

    /// Your own voice state in a list of the servers' calls: on another device, the call is there.
    fn elsewhere(&mut self, host: &mut dyn Host, me: u64, d: &Val) {
        let Some(account) = self.accounts.get_mut(&me) else {
            return;
        };
        let Some((note, _)) = &account.pending else {
            return;
        };
        let guilds = d
            .get("guilds")
            .map_or(std::slice::from_ref(d), Val::as_list);
        let other = guilds
            .iter()
            .flat_map(|g| g.get("voice_states").map(Val::as_list).unwrap_or_default())
            .filter(|v| v.id_at(&["user_id"]) == Some(me) && v.id_at(&["channel_id"]).is_some())
            .any(|v| v.str_at(&["session_id"]) != note.session.as_deref());
        if other {
            account.pending = None;
            host.log("voice_rejoin: you are in a call on another device, not joining");
        }
    }

    fn rejoin(&mut self, host: &mut dyn Host, me: u64) {
        let busy = self.accounts.values().any(|a| a.in_call);
        let Some(account) = self.accounts.get_mut(&me) else {
            return;
        };
        let Some((note, tries)) = account.pending.take() else {
            return;
        };
        if busy {
            return host.log("voice_rejoin: already in a call, not joining");
        }
        let dm = note.guild.is_none();
        let there = dm || host.channel_guild(note.channel) == note.guild;
        let company = account
            .voices
            .in_channel(note.channel)
            .iter()
            .any(|&u| u != me);
        if !there || (!company && needs_company(host, dm)) {
            let again = tries < RETRIES
                && host
                    .schedule_as_event(RETRY_MS, &format!("{REJOIN}{me}"))
                    .is_ok();
            if again {
                account.pending = Some((note, tries + 1));
            } else {
                self.last = None;
                self.save(host);
                host.log(if there {
                    "voice_rejoin: nobody is in that call any more, not joining"
                } else {
                    "voice_rejoin: that channel is not there any more, not joining"
                });
            }
            return;
        }
        account.mute |= note.mute;
        account.deaf |= note.deaf;
        let mut d = Val::map();
        d.set("guild_id", id_val(note.guild));
        d.set("channel_id", Val::Str(note.channel.to_string()));
        d.set("self_mute", Val::Bool(account.mute));
        d.set("self_deaf", Val::Bool(account.deaf));
        host.emit_send(VOICE_STATE_UPDATE, d);
        host.log("voice_rejoin: joined your last call again");
        self.joined(host, me, note.channel, note.guild);
    }

    fn sent(&mut self, host: &mut dyn Host, me: u64, op: i64, d: &Val) {
        let account = self.accounts.entry(me).or_default();
        if op == IDENTIFY {
            account.launch = d
                .str_at(&["properties", "client_launch_id"])
                .map(str::to_string);
            return;
        }
        account.mute = flag(d, "self_mute");
        account.deaf = flag(d, "self_deaf");
        match d.id_at(&["channel_id"]) {
            Some(channel) => self.joined(host, me, channel, d.id_at(&["guild_id"])),
            // A client that starts says "in no channel" too: that is no leaving.
            None => self.left(host, me),
        }
    }

    fn told(&mut self, host: &mut dyn Host, me: u64, name: &str, d: &Val) {
        if name == "READY" {
            self.ready(host, me, d);
        }
        self.accounts.entry(me).or_default().voices.observe(name, d);
        match name {
            "READY" | "READY_SUPPLEMENTAL" | "GUILD_CREATE" => self.elsewhere(host, me, d),
            "VOICE_STATE_UPDATE" if d.id_at(&["user_id"]) == Some(me) => {
                let account = self.accounts.entry(me).or_default();
                let session = d.str_at(&["session_id"]);
                let ours = session.is_none() || session == account.session.as_deref();
                match d.id_at(&["channel_id"]) {
                    // Moved by someone: the call is there now.
                    Some(channel) if ours && account.in_call => {
                        self.joined(host, me, channel, d.id_at(&["guild_id"]));
                    }
                    None if ours => self.left(host, me),
                    Some(_) if !ours => {
                        account.pending = None;
                        self.left(host, me);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

pub struct VoiceRejoin {
    manifest: Manifest,
    state: Mutex<State>,
}

impl VoiceRejoin {
    pub fn new() -> VoiceRejoin {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "VoiceRejoin",
            env!("CARGO_PKG_VERSION"),
            "Join your last voice channel again after Discord restarted or crashed",
        );
        m.layers = vec![phoecord_core::Layer::Network];
        m.authors = vec!["omaw".into(), "keircn".into()];
        VoiceRejoin {
            manifest: m,
            state: Mutex::default(),
        }
    }
}

impl Default for VoiceRejoin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for VoiceRejoin {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => {
                *name == TIMER_EVENT || is_one_of(name, VoiceStates::EVENTS)
            }
            EventKind::Send { op } => matches!(*op, IDENTIFY | VOICE_STATE_UPDATE),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match event {
            Event::Dispatch {
                name: TIMER_EVENT,
                payload,
                ..
            } => match dispatch_data(payload).str_at(&["tag"]) {
                Some(BEAT) => state.beat(host),
                Some(tag) => {
                    if let Some(me) = tag.strip_prefix(REJOIN).and_then(|id| id.parse().ok()) {
                        state.rejoin(host, me);
                    }
                }
                None => {}
            },
            Event::Dispatch { name, payload, .. } => {
                if let Some(me) = host.self_id() {
                    state.told(host, me, name, dispatch_data(payload));
                }
            }
            Event::Send { op, payload } => {
                if let (Some(me), Some(d)) = (host.self_id(), payload.get("d")) {
                    state.sent(host, me, op, d);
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
    use crate::testutil::{Rec, j};

    const ME: u64 = 1;
    const ALT: u64 = 2;
    const BOB: u64 = 7;

    fn host(kv: &HashMap<String, Val>) -> Rec {
        Rec {
            self_id: Some(ME),
            other_accounts: vec![ALT],
            kv: kv.clone(),
            channel_guilds: HashMap::from([(20, 10), (21, 10)]),
            ..Rec::default()
        }
    }

    fn send(p: &VoiceRejoin, h: &mut Rec, op: i64, d: &str) {
        let mut payload = j(&format!(r#"{{"op":{op},"d":{d}}}"#));
        let before = payload.clone();
        let event = Event::Send {
            op,
            payload: &mut payload,
        };
        assert_eq!(p.on_event(h, event), Verdict::Pass);
        assert_eq!(payload, before, "traffic is never changed");
    }

    fn tell(p: &VoiceRejoin, h: &mut Rec, name: &str, d: &str) {
        let mut payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        let event = Event::Dispatch {
            name,
            payload: &mut payload,
            extra: &mut Vec::new(),
        };
        assert_eq!(p.on_event(h, event), Verdict::Pass);
    }

    fn connect(p: &VoiceRejoin, h: &mut Rec, launch: &str, session: &str) {
        send(
            p,
            h,
            IDENTIFY,
            &format!(r#"{{"token":"t","properties":{{"client_launch_id":"{launch}"}}}}"#),
        );
        tell(p, h, "READY", &format!(r#"{{"session_id":"{session}"}}"#));
        // The client says it is in no channel as it starts.
        send(
            p,
            h,
            4,
            r#"{"guild_id":null,"channel_id":null,"self_mute":false}"#,
        );
    }

    fn join(p: &VoiceRejoin, h: &mut Rec, mute: bool) {
        send(
            p,
            h,
            4,
            &format!(
                r#"{{"guild_id":"10","channel_id":"20","self_mute":{mute},"self_deaf":false}}"#
            ),
        );
    }

    fn company(p: &VoiceRejoin, h: &mut Rec) {
        tell(
            p,
            h,
            "READY_SUPPLEMENTAL",
            r#"{"guilds":[{"id":"10","voice_states":[{"user_id":"7","channel_id":"20","session_id":"b"}]}]}"#,
        );
    }

    fn fire(p: &VoiceRejoin, h: &mut Rec, tag: &str) {
        let mut payload = Rec::timer_frame(tag);
        p.on_event(
            h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
    }

    /// The key/value store of a Discord that died in a call.
    fn died_in_a_call(mute: bool) -> HashMap<String, Val> {
        let (p, mut h) = (VoiceRejoin::new(), host(&HashMap::new()));
        connect(&p, &mut h, "one", "s1");
        join(&p, &mut h, mute);
        assert!(h.sent.is_empty());
        h.kv
    }

    fn joins(h: &Rec) -> Vec<&Val> {
        h.sent
            .iter()
            .filter(|(op, _)| *op == 4)
            .map(|(_, d)| d)
            .collect()
    }

    fn aged(mut kv: HashMap<String, Val>, by: i64) -> HashMap<String, Val> {
        let note = kv.get_mut(LAST).unwrap();
        let at = note.get("at").and_then(Val::as_i64).unwrap();
        note.set("at", Val::Int(at - by));
        kv
    }

    #[test]
    fn a_new_start_goes_back_to_the_call_once_and_muted_as_before() {
        let (p, mut h) = (VoiceRejoin::new(), host(&died_in_a_call(true)));
        connect(&p, &mut h, "two", "s2");
        assert_eq!(h.scheduled, [(2_000, "rejoin:1".to_string())]);
        company(&p, &mut h);
        fire(&p, &mut h, "rejoin:1");
        let sent = joins(&h);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].str_at(&["guild_id"]), Some("10"));
        assert_eq!(sent[0].str_at(&["channel_id"]), Some("20"));
        assert_eq!(sent[0].get("self_mute"), Some(&Val::Bool(true)));
        assert_eq!(sent[0].get("self_deaf"), Some(&Val::Bool(false)));
        fire(&p, &mut h, "rejoin:1");
        assert_eq!(joins(&h).len(), 1);
    }

    #[test]
    fn a_reconnect_of_the_same_discord_is_left_to_the_client() {
        let (p, mut h) = (VoiceRejoin::new(), host(&HashMap::new()));
        connect(&p, &mut h, "one", "s1");
        join(&p, &mut h, false);
        h.scheduled.clear();
        connect(&p, &mut h, "one", "s2");
        assert!(h.scheduled.is_empty());
        // The proxy outlived Discord: the same plugin sees another start.
        connect(&p, &mut h, "two", "s3");
        assert_eq!(h.scheduled, [(2_000, "rejoin:1".to_string())]);
    }

    #[test]
    fn without_a_launch_id_only_the_first_ready_counts() {
        let mut kv = died_in_a_call(false);
        kv.get_mut(LAST).unwrap().set("launch", Val::Null);
        let (p, mut h) = (VoiceRejoin::new(), host(&kv));
        tell(&p, &mut h, "READY", r#"{"session_id":"s2"}"#);
        assert_eq!(h.scheduled.len(), 1);
        tell(&p, &mut h, "READY", r#"{"session_id":"s3"}"#);
        assert_eq!(h.scheduled.len(), 1);
    }

    #[test]
    fn leaving_being_disconnected_and_another_device_end_it() {
        type Leave = fn(&VoiceRejoin, &mut Rec);
        let ways: [Leave; 3] = [
            |p, h| send(p, h, 4, r#"{"guild_id":null,"channel_id":null}"#),
            |p, h| {
                tell(
                    p,
                    h,
                    "VOICE_STATE_UPDATE",
                    r#"{"guild_id":"10","user_id":"1","session_id":"s1","channel_id":null}"#,
                );
            },
            |p, h| {
                tell(
                    p,
                    h,
                    "VOICE_STATE_UPDATE",
                    r#"{"guild_id":"10","user_id":"1","session_id":"phone","channel_id":"21"}"#,
                );
            },
        ];
        for leave in ways {
            let (p, mut h) = (VoiceRejoin::new(), host(&HashMap::new()));
            connect(&p, &mut h, "one", "s1");
            join(&p, &mut h, false);
            leave(&p, &mut h);
            assert_eq!(h.kv.get(LAST), Some(&Val::Null));
            let (p, mut h) = (VoiceRejoin::new(), host(&h.kv));
            connect(&p, &mut h, "two", "s2");
            assert!(h.scheduled.is_empty());
        }
    }

    #[test]
    fn an_old_call_is_forgotten_and_the_setting_says_what_is_old() {
        let kv = aged(died_in_a_call(false), 181);
        let (p, mut h) = (VoiceRejoin::new(), host(&kv));
        connect(&p, &mut h, "two", "s2");
        assert!(h.scheduled.is_empty());
        assert_eq!(h.kv.get(LAST), Some(&Val::Null));
        let mut h = host(&kv).with(TIMEOUT, Val::Int(300));
        connect(&VoiceRejoin::new(), &mut h, "two", "s2");
        assert_eq!(h.scheduled.len(), 1);
    }

    #[test]
    fn a_call_goes_on_being_fresh_while_it_lasts() {
        let (p, mut h) = (VoiceRejoin::new(), host(&HashMap::new()));
        connect(&p, &mut h, "one", "s1");
        join(&p, &mut h, false);
        assert_eq!(h.scheduled, [(BEAT_MS, BEAT.to_string())]);
        p.state.lock().unwrap().last.as_mut().unwrap().at -= 500;
        fire(&p, &mut h, BEAT);
        let at = h.kv[LAST].get("at").and_then(Val::as_i64).unwrap();
        assert!(now() - at < 5);
        assert_eq!(h.scheduled.len(), 2);
        send(&p, &mut h, 4, r#"{"guild_id":null,"channel_id":null}"#);
        fire(&p, &mut h, BEAT);
        assert_eq!(h.scheduled.len(), 2, "no call, no beat");
    }

    #[test]
    fn an_empty_call_is_waited_for_then_given_up_unless_the_setting_allows_it() {
        let kv = died_in_a_call(false);
        let (p, mut h) = (VoiceRejoin::new(), host(&kv));
        connect(&p, &mut h, "two", "s2");
        for _ in 0..=RETRIES {
            fire(&p, &mut h, "rejoin:1");
        }
        assert!(joins(&h).is_empty());
        assert_eq!(h.scheduled.len(), 1 + RETRIES as usize);
        assert_eq!(h.kv.get(LAST), Some(&Val::Null));
        for (mode, joined) in [("none", 1), ("dms", 1), ("servers", 0), ("both", 0)] {
            let p = VoiceRejoin::new();
            let mut h = host(&kv).with(PREVENT, Val::Str(mode.into()));
            connect(&p, &mut h, "two", "s2");
            fire(&p, &mut h, "rejoin:1");
            assert_eq!(joins(&h).len(), joined, "{mode}");
        }
    }

    #[test]
    fn a_direct_messages_call_is_asked_about_first() {
        let (p, mut h) = (VoiceRejoin::new(), host(&HashMap::new()));
        connect(&p, &mut h, "one", "s1");
        send(&p, &mut h, 4, r#"{"guild_id":null,"channel_id":"30"}"#);
        let p = VoiceRejoin::new();
        let mut h = host(&h.kv).with(ONLY_DMS, Val::Bool(true));
        connect(&p, &mut h, "two", "s2");
        assert_eq!(h.sent[0].0, CALL_CONNECT);
        assert_eq!(h.sent[0].1.str_at(&["channel_id"]), Some("30"));
        tell(
            &p,
            &mut h,
            "CALL_CREATE",
            r#"{"channel_id":"30","voice_states":[{"user_id":"7","channel_id":"30"}]}"#,
        );
        fire(&p, &mut h, "rejoin:1");
        assert_eq!(joins(&h).len(), 1);
        assert_eq!(joins(&h)[0].get("guild_id"), Some(&Val::Null));
        // A server's call with the setting on is none of its business.
        let mut h = host(&died_in_a_call(false)).with(ONLY_DMS, Val::Bool(true));
        connect(&VoiceRejoin::new(), &mut h, "two", "s2");
        assert!(h.scheduled.is_empty());
    }

    #[test]
    fn two_accounts_never_join_both() {
        // The other account's start says nothing about this one's call.
        let (p, mut h) = (VoiceRejoin::new(), host(&died_in_a_call(false)));
        h.self_id = Some(ALT);
        connect(&p, &mut h, "two", "a2");
        assert!(h.scheduled.is_empty());
        h.self_id = Some(ME);
        connect(&p, &mut h, "two", "s2");
        company(&p, &mut h);
        // The other one is in a call before the time comes.
        h.self_id = Some(ALT);
        join(&p, &mut h, false);
        h.self_id = Some(ME);
        fire(&p, &mut h, "rejoin:1");
        assert!(joins(&h).is_empty());
        // Its call is the note now, and this account's late "in no channel" does not end it.
        send(&p, &mut h, 4, r#"{"guild_id":null,"channel_id":null}"#);
        assert_eq!(h.kv[LAST].id_at(&["user"]), Some(ALT));
    }

    #[test]
    fn you_joined_something_yourself_or_are_on_your_phone() {
        let kv = died_in_a_call(false);
        let (p, mut h) = (VoiceRejoin::new(), host(&kv));
        connect(&p, &mut h, "two", "s2");
        send(&p, &mut h, 4, r#"{"guild_id":"10","channel_id":"21"}"#);
        fire(&p, &mut h, "rejoin:1");
        assert!(joins(&h).is_empty());
        for (session, joined) in [("phone", 0), ("s1", 1)] {
            let (p, mut h) = (VoiceRejoin::new(), host(&kv));
            connect(&p, &mut h, "two", "s2");
            // `s1` is what is left of the Discord that died.
            let d = format!(
                r#"{{"guilds":[{{"id":"10","voice_states":[
                    {{"user_id":"{BOB}","channel_id":"20","session_id":"b"}},
                    {{"user_id":"1","channel_id":"20","session_id":"{session}"}}]}}]}}"#
            );
            tell(&p, &mut h, "READY_SUPPLEMENTAL", &d);
            fire(&p, &mut h, "rejoin:1");
            assert_eq!(joins(&h).len(), joined, "{session}");
        }
    }

    #[test]
    fn a_channel_that_is_gone_is_not_joined() {
        let (p, mut h) = (VoiceRejoin::new(), host(&died_in_a_call(false)));
        h.channel_guilds.clear();
        connect(&p, &mut h, "two", "s2");
        company(&p, &mut h);
        for _ in 0..=RETRIES {
            fire(&p, &mut h, "rejoin:1");
        }
        assert!(joins(&h).is_empty());
    }
}
