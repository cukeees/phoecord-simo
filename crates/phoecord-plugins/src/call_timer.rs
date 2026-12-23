//! CallTimer: how long you have been in a voice call (Vencord: CallTimer).
//!
//! Ported from Vencord `src/plugins/callTimer/index.tsx` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; author Ven). Vencord puts a timer in the voice connection's
//! panel, in one of two formats (`format`: `30d 23:00:42` or `30d 23h 00m 42s`) and, with
//! `showInHoverCard`, under the name of every user in a voice channel.
//!
//! This plugin only knows since when you are connected ([`shared_call`]): it learns it from your
//! own `VOICE_STATE_UPDATE`, and from your state in a `GUILD_CREATE` (or the `READY` and
//! `READY_SUPPLEMENTAL` guild lists, if they carry voice states) when you were in a call
//! already. Moving to another channel starts the timer again, as Vencord's does. A UI hook in
//! the same process (Phoenix, task 2.3.16) draws the time on the account panel and asks for a
//! frame every second; it reads `format` from `config.toml` itself (a change needs a restart).
//! Through the proxy nothing reads the note.
//!
//! For the hover card on a voice user it also notes since when everyone else has been in their
//! channel ([`Call::in_channel`]). The gateway does not say when a user joined, so the time
//! counts from the first change seen: someone a `GUILD_CREATE` or `READY` already lists has no
//! time until they move or rejoin. The loader draws the card over the voice user's row
//! (`hooks::voice_user_card`, task P.25; not run on Phoenix).
//!
//! Only this client's own call counts: a voice state of yours whose `session_id` is none of the
//! gateway sessions this client's `READY`s gave for your account is another device's (a phone),
//! and is ignored. The sessions are kept per account (the account switcher keeps several
//! connections, and a `READY` of another account must not make the active one's state "another
//! device's"), and every one of an account stays known (a reconnect's new session does not
//! rule out a state of the old one). A new `READY` of your account starts from nothing, as the
//! old session's note says nothing about the new one. Until a `READY` has been seen for your
//! account no state is ruled out.
//!
//! A timer that is not running when PhoeCord starts begins when it next learns of a connection;
//! being in a call at start is only noticed through a state that lists you.

use crate::state::Bounded;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

const PLUGIN_ID: &str = "call_timer";
/// The most voice users noted at once; the oldest notes are dropped first.
const MAX_USERS: usize = 20_000;
/// The most gateway sessions kept (several accounts, each with its reconnects).
const MAX_SESSIONS: usize = 16;

/// A user's channel and, when the join was seen, since when.
type Stay = (u64, Option<Instant>);

/// Since when you are connected, and to which channel; and the same for everyone seen in voice.
pub struct Call {
    /// The channel, since when, and which of your accounts is in it.
    connected: Mutex<Option<(u64, Instant, u64)>>,
    /// The gateway sessions the `READY`s of this client gave, with their account, newest last.
    sessions: Mutex<Vec<(String, u64)>>,
    /// Why the last voice state of yours went as it did, for the log of a process whose plugin
    /// host has no log of its own (the loader's).
    verdict: Mutex<&'static str>,
    users: Mutex<Bounded<u64, Stay>>,
    /// You share your screen in the call (`self_stream`): the client then draws the stream's
    /// panel above the voice panel.
    streaming: AtomicBool,
    /// Which of the once-a-launch diagnostic lines were said (bit per [`Said`]).
    said: AtomicU8,
}

/// The once-a-launch lines of [`CallTimer::state`], so a timer that never starts says why.
#[derive(Clone, Copy)]
enum Said {
    Seen = 1,
    NoSelf = 2,
    OtherDevice = 4,
    Joined = 8,
}

impl Call {
    /// `true` the first time `line` is asked for.
    fn first(&self, line: Said) -> bool {
        self.said.fetch_or(line as u8, Ordering::AcqRel) & line as u8 == 0
    }
}

impl Default for Call {
    fn default() -> Call {
        Call {
            connected: Mutex::default(),
            sessions: Mutex::default(),
            verdict: Mutex::new("no voice state of yours seen"),
            users: Mutex::new(Bounded::new(MAX_USERS)),
            streaming: AtomicBool::new(false),
            said: AtomicU8::new(0),
        }
    }
}

impl Call {
    fn lock(&self) -> MutexGuard<'_, Option<(u64, Instant, u64)>> {
        self.connected
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// How long you have been connected; `None` when you are not.
    pub fn elapsed(&self) -> Option<Duration> {
        self.lock().map(|(_, since, _)| since.elapsed())
    }

    /// The channel of the call you are in; `None` when you are not.
    pub fn channel(&self) -> Option<u64> {
        self.lock().map(|(channel, ..)| channel)
    }

    /// Whether you share your screen in the call you are in.
    pub fn streaming(&self) -> bool {
        self.lock().is_some() && self.streaming.load(Ordering::Acquire)
    }

    /// Notes a connection of your account `me` to `channel`: the timer keeps running in the same
    /// channel and starts again in another.
    fn join(&self, channel: u64, me: u64) {
        let mut connected = self.lock();
        if connected.is_none_or(|(known, _, who)| (known, who) != (channel, me)) {
            *connected = Some((channel, Instant::now(), me));
        }
    }

    /// Whether the call you are in is another account's than `me`.
    fn is_anothers(&self, me: u64) -> bool {
        self.lock().is_some_and(|(.., who)| who != me)
    }

    fn users(&self) -> MutexGuard<'_, Bounded<u64, Stay>> {
        self.users.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How long `user` has been in their voice channel; `None` when they are in none, or the
    /// join was not seen.
    pub fn in_channel(&self, user: u64) -> Option<Duration> {
        let (_, since) = *self.users().get(&user)?;
        since.map(|since| since.elapsed())
    }

    /// The voice channel `user` was last seen in.
    pub fn channel_of(&self, user: u64) -> Option<u64> {
        self.users().get(&user).map(|&(channel, _)| channel)
    }

    /// One user's voice state. `live` is a `VOICE_STATE_UPDATE`; a listed state says where a
    /// user is, not since when.
    fn note(&self, user: u64, channel: Option<u64>, live: bool) {
        let mut users = self.users();
        match channel {
            Some(channel) => {
                if users.get(&user).is_none_or(|&(known, _)| known != channel) {
                    users.insert(user, (channel, live.then(Instant::now)));
                }
            }
            None if live => {
                users.remove(&user);
            }
            None => {}
        }
    }

    /// You left the call.
    fn end(&self) {
        *self.lock() = None;
        self.streaming.store(false, Ordering::Release);
    }

    /// Forgets every note: the plugin was switched off (a timer that nobody ends would count
    /// forever), or the gateway session is a new one.
    pub fn leave(&self) {
        self.end();
        self.users().clear();
    }

    /// A `READY` of `user` with gateway session `id`: the session is remembered for that
    /// account, and when it is `me`'s (or nobody's is known) nothing known about the old session
    /// is true.
    fn new_session(&self, id: Option<String>, user: Option<u64>, me: Option<u64>) {
        if let (Some(id), Some(user)) = (id, user.or(me)) {
            let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            sessions.retain(|(known, _)| *known != id);
            sessions.push((id, user));
            let extra = sessions.len().saturating_sub(MAX_SESSIONS);
            sessions.drain(..extra);
        }
        let Some(me) = me.filter(|me| user.is_none_or(|user| user == *me)) else {
            if me.is_none() {
                self.leave();
            }
            return;
        };
        // With a second account signed in, its call and what it saw go on.
        if !self.is_anothers(me) {
            self.end();
        }
        let alone = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .all(|(_, known)| *known == me);
        if alone {
            self.users().clear();
        }
    }

    fn sessions_of(&self, user: u64) -> usize {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, u)| *u == user)
            .count()
    }

    fn say(&self, verdict: &'static str) {
        *self.verdict.lock().unwrap_or_else(PoisonError::into_inner) = verdict;
    }

    /// Why the last voice state of yours went as it did.
    pub fn verdict(&self) -> &'static str {
        *self.verdict.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a voice state of `user` with this `session_id` is another device's: some
    /// session of that account is known, and this is none of them.
    fn is_other_device(&self, user: u64, id: Option<&str>) -> bool {
        let sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let mut mine = sessions.iter().filter(|(_, u)| *u == user).peekable();
        match id {
            Some(theirs) if mine.peek().is_some() => !mine.any(|(known, _)| known == theirs),
            _ => false,
        }
    }
}

/// The note of the built-in plugin, which a UI hook in the same process reads.
pub fn shared_call() -> Arc<Call> {
    static SHARED: OnceLock<Arc<Call>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct CallTimer {
    manifest: Manifest,
    call: Arc<Call>,
}

impl CallTimer {
    pub fn new() -> CallTimer {
        CallTimer::with_call(Arc::default())
    }

    /// A plugin that writes its note to `call`.
    pub fn with_call(call: Arc<Call>) -> CallTimer {
        let mut manifest = Manifest::new(
            PLUGIN_ID,
            "CallTimer",
            env!("CARGO_PKG_VERSION"),
            "Show how long you have been in a voice call",
        );
        manifest.layers = vec![phoecord_core::Layer::Ui];
        manifest.authors = vec!["Ven".into()];
        manifest.vencord = Some("CallTimer".into());
        CallTimer { manifest, call }
    }

    /// One voice state. `leaving` says that a state without a channel means you left: a state
    /// listed in a `GUILD_CREATE` only ever names channels.
    fn state(&self, host: &mut dyn Host, state: &Val, leaving: bool) {
        // The member's user when the state has no `user_id` of its own.
        let user = state
            .id_at(&["user_id"])
            .or_else(|| state.id_at(&["member", "user", "id"]));
        if let Some(user) = user {
            self.call.note(user, state.id_at(&["channel_id"]), leaving);
        }
        let me = host.self_id();
        if self.call.first(Said::Seen) {
            host.log(&format!(
                "call timer: first voice state (user known: {}, own id known: {}, yours: {}, channel: {}, leaving-capable: {leaving})",
                user.is_some(),
                me.is_some(),
                user.is_some() && user == me,
                state.id_at(&["channel_id"]).is_some()
            ));
        }
        let Some(me) = me else {
            self.call.say("no own account id known");
            if self.call.first(Said::NoSelf) {
                host.log("call timer: no own account id known, voice states are not yours");
            }
            return;
        };
        if user != Some(me) {
            return;
        }
        let session = state.at(&["session_id"]).and_then(Val::as_str);
        if self.call.is_other_device(me, session) {
            self.call.say("another device's session");
            if self.call.first(Said::OtherDevice) {
                host.log(&format!(
                    "call timer: your voice state is another device's (its session id is {} chars, none of this client's {} for your account)",
                    session.map_or(0, str::len),
                    self.call.sessions_of(me)
                ));
            }
            return;
        }
        match state.id_at(&["channel_id"]) {
            Some(channel) => {
                self.call.join(channel, me);
                self.call.say("joined");
                if self.call.first(Said::Joined) {
                    host.log("call timer: joined, the timer runs");
                }
                let streaming = state
                    .at(&["self_stream"])
                    .and_then(Val::as_bool)
                    .unwrap_or(false);
                self.call.streaming.store(streaming, Ordering::Release);
            }
            None if leaving => {
                self.call.say("left");
                if !self.call.is_anothers(me) {
                    self.call.end();
                }
            }
            None => {}
        }
    }
}

impl CallTimer {
    /// The voice states a guild object lists.
    fn states(&self, host: &mut dyn Host, guild: &Val) {
        if let Some(states) = guild.at(&["voice_states"]) {
            states
                .as_list()
                .iter()
                .for_each(|s| self.state(&mut *host, s, false));
        }
    }

    /// The guilds of a `READY` or `READY_SUPPLEMENTAL`, if they list voice states.
    fn guilds(&self, host: &mut dyn Host, d: &Val) {
        if let Some(guilds) = d.at(&["guilds"]) {
            guilds
                .as_list()
                .iter()
                .for_each(|g| self.states(&mut *host, g));
        }
    }
}

impl Default for CallTimer {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CallTimer {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(
            event,
            EventKind::Dispatch {
                name: "VOICE_STATE_UPDATE"
                    | "GUILD_CREATE"
                    | "CALL_CREATE"
                    | "READY"
                    | "READY_SUPPLEMENTAL"
            }
        )
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Dispatch { name, payload, .. } = event
            && let Some(d) = payload.get("d")
        {
            match name {
                "VOICE_STATE_UPDATE" => self.state(host, d, true),
                // A DM or group call lists its voice states the way a server does.
                "GUILD_CREATE" | "CALL_CREATE" => self.states(host, d),
                "READY" => {
                    self.call.new_session(
                        d.at(&["session_id"])
                            .and_then(Val::as_str)
                            .map(str::to_string),
                        d.id_at(&["user", "id"]),
                        host.self_id(),
                    );
                    self.guilds(host, d);
                }
                "READY_SUPPLEMENTAL" => self.guilds(host, d),
                _ => {}
            }
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    fn dispatch(p: &CallTimer, h: &mut Rec, name: &str, d: &str) {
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

    fn plugin() -> (CallTimer, Arc<Call>, Rec) {
        let call = Arc::new(Call::default());
        let host = Rec {
            self_id: Some(7),
            ..Rec::default()
        };
        (CallTimer::with_call(call.clone()), call, host)
    }

    #[test]
    fn another_accounts_ready_does_not_make_the_active_accounts_state_another_devices() {
        let (p, call, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "READY",
            r#"{"session_id":"seven","user":{"id":"7"},"guilds":[]}"#,
        );
        // The account switcher's other connection says READY after.
        dispatch(
            &p,
            &mut h,
            "READY",
            r#"{"session_id":"eight","user":{"id":"8"},"guilds":[]}"#,
        );
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20","session_id":"seven"}"#,
        );
        assert!(call.elapsed().is_some());
        assert_eq!(call.verdict(), "joined");
        // The other account's READY did not end the call either.
        dispatch(
            &p,
            &mut h,
            "READY",
            r#"{"session_id":"eight2","user":{"id":"8"},"guilds":[]}"#,
        );
        assert!(call.elapsed().is_some());
        // A phone of account 7 is still not this client.
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"21","session_id":"phone"}"#,
        );
        assert_eq!(call.verdict(), "another device's session");
        assert_eq!(
            call.channel_of(7),
            Some(21),
            "its note is kept, its call is not"
        );
    }

    #[test]
    fn the_other_accounts_login_or_leave_does_not_stop_the_timer() {
        let (p, call, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "READY",
            r#"{"session_id":"a","user":{"id":"7"}}"#,
        );
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","session_id":"a","channel_id":"20"}"#,
        );
        // An event speaks for the account of its own connection.
        h.self_id = Some(8);
        dispatch(
            &p,
            &mut h,
            "READY",
            r#"{"session_id":"b","user":{"id":"8"}}"#,
        );
        assert_eq!(call.channel(), Some(20));
        assert_eq!(call.channel_of(7), Some(20));
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"8","session_id":"b","channel_id":null}"#,
        );
        assert_eq!(call.channel(), Some(20));
        h.self_id = Some(7);
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","session_id":"a","channel_id":null}"#,
        );
        assert_eq!(call.channel(), None);
    }

    #[test]
    fn a_reconnects_new_session_does_not_rule_out_the_old_ones_states() {
        let (p, call, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "READY",
            r#"{"session_id":"first","user":{"id":"7"},"guilds":[]}"#,
        );
        dispatch(
            &p,
            &mut h,
            "READY",
            r#"{"session_id":"second","user":{"id":"7"},"guilds":[]}"#,
        );
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20","session_id":"first"}"#,
        );
        assert!(call.elapsed().is_some());
    }

    #[test]
    fn a_timer_that_does_not_start_says_why_once() {
        let call = Arc::new(Call::default());
        let p = CallTimer::with_call(call.clone());
        // No own account id: nothing is yours.
        let mut h = Rec::default();
        let state = r#"{"user_id":"7","channel_id":"20","session_id":"abc"}"#;
        dispatch(&p, &mut h, "VOICE_STATE_UPDATE", state);
        dispatch(&p, &mut h, "VOICE_STATE_UPDATE", state);
        assert!(call.elapsed().is_none());
        assert_eq!(h.logs.len(), 2, "{:?}", h.logs);
        assert!(h.logs[1].contains("no own account id"), "{:?}", h.logs);
        // Another device's session.
        let mut h = Rec {
            self_id: Some(7),
            ..Rec::default()
        };
        call.new_session(Some("mine".into()), Some(7), Some(7));
        dispatch(&p, &mut h, "VOICE_STATE_UPDATE", state);
        assert!(call.elapsed().is_none());
        assert!(
            h.logs.iter().any(|l| l.contains("another device's")),
            "{:?}",
            h.logs
        );
        // Yours, in this session: it runs, and says so once.
        let mut h = Rec {
            self_id: Some(7),
            ..Rec::default()
        };
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20","session_id":"mine"}"#,
        );
        assert!(call.elapsed().is_some());
        assert!(h.logs.iter().any(|l| l.contains("joined, the timer runs")));
    }

    #[test]
    fn sharing_the_screen_is_noted_and_ends_with_the_call() {
        let (p, call, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20","self_stream":true}"#,
        );
        assert!(call.streaming());
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20","self_stream":false}"#,
        );
        assert!(!call.streaming());
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20","self_stream":true}"#,
        );
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":null}"#,
        );
        assert!(!call.streaming());
    }

    #[test]
    fn joining_starts_the_timer_and_leaving_stops_it() {
        let (p, call, mut h) = plugin();
        assert!(call.elapsed().is_none());
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20"}"#,
        );
        assert!(call.elapsed().is_some());
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":null}"#,
        );
        assert!(call.elapsed().is_none());
    }

    #[test]
    fn a_state_naming_its_user_only_in_the_member_and_a_dm_call_start_the_timer() {
        let (p, call, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"member":{"user":{"id":"7"}},"channel_id":"20"}"#,
        );
        assert!(call.elapsed().is_some());
        call.leave();
        dispatch(
            &p,
            &mut h,
            "CALL_CREATE",
            r#"{"channel_id":"20","voice_states":[{"user_id":"7","channel_id":"20"}]}"#,
        );
        assert!(call.elapsed().is_some());
        // The id as a number is the same user.
        call.leave();
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":7,"channel_id":20}"#,
        );
        assert!(call.elapsed().is_some());
    }

    #[test]
    fn other_users_do_nothing() {
        let (p, call, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"8","channel_id":"20"}"#,
        );
        assert!(call.elapsed().is_none());
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20"}"#,
        );
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"8","channel_id":null}"#,
        );
        assert!(call.elapsed().is_some());
        // Nobody is anyone before the account is known.
        let (p, call, mut unknown) = plugin();
        unknown.self_id = None;
        dispatch(
            &p,
            &mut unknown,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20"}"#,
        );
        assert!(call.elapsed().is_none());
    }

    #[test]
    fn the_same_channel_keeps_the_time_and_another_starts_again() {
        let (p, call, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20"}"#,
        );
        // Pretend the call is old.
        let long_ago = Instant::now()
            .checked_sub(Duration::from_secs(600))
            .expect("a clock that has run for ten minutes");
        *call.lock() = Some((20, long_ago, 7));
        // A mute or a deafen is a voice state update too.
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20","self_mute":true}"#,
        );
        assert!(call.elapsed().unwrap() >= Duration::from_secs(600));
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"21"}"#,
        );
        assert!(call.elapsed().unwrap() < Duration::from_secs(60));
    }

    #[test]
    fn a_state_from_another_device_is_not_this_clients_call() {
        let (p, call, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "READY",
            r#"{"session_id":"desktop","guilds":[]}"#,
        );
        // A phone joins: its session is not ours.
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20","session_id":"phone"}"#,
        );
        assert!(call.elapsed().is_none());
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"21","session_id":"desktop"}"#,
        );
        assert!(call.elapsed().is_some());
        // The phone leaving does not end the desktop's call.
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":null,"session_id":"phone"}"#,
        );
        assert!(call.elapsed().is_some());
        // Before a READY no state is ruled out.
        let (p, call, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20","session_id":"phone"}"#,
        );
        assert!(call.elapsed().is_some());
    }

    #[test]
    fn a_new_ready_starts_from_nothing_and_reads_the_calls_it_lists() {
        let (p, call, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20"}"#,
        );
        assert!(call.elapsed().is_some());
        dispatch(&p, &mut h, "READY", r#"{"session_id":"s2","guilds":[]}"#);
        assert!(call.elapsed().is_none());
        // A READY that lists a state of ours (this session's) starts the timer; another
        // device's does not.
        dispatch(
            &p,
            &mut h,
            "READY",
            r#"{"session_id":"s3","guilds":[{"id":"1","voice_states":[{"user_id":"7","channel_id":"5","session_id":"phone"}]}]}"#,
        );
        assert!(call.elapsed().is_none());
        dispatch(
            &p,
            &mut h,
            "READY_SUPPLEMENTAL",
            r#"{"guilds":[{"id":"1","voice_states":[{"user_id":"7","channel_id":"5","session_id":"s3"}]}]}"#,
        );
        assert!(call.elapsed().is_some());
    }

    #[test]
    fn another_user_is_timed_from_the_join_that_was_seen() {
        let (p, call, mut h) = plugin();
        // Listed as already there: where, but not since when; a mute does not start a time.
        dispatch(
            &p,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"1","voice_states":[{"user_id":"8","channel_id":"20"}]}"#,
        );
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"8","channel_id":"20","self_mute":true}"#,
        );
        assert!(call.in_channel(8).is_none());
        assert_eq!(call.channel_of(8), Some(20));
        // A move is a join that was seen, and a later listing keeps its time.
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"8","channel_id":"21"}"#,
        );
        assert!(call.in_channel(8).is_some());
        let long_ago = Instant::now()
            .checked_sub(Duration::from_secs(600))
            .expect("a clock that has run for ten minutes");
        call.users().insert(8, (21, Some(long_ago)));
        dispatch(
            &p,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"1","voice_states":[{"user_id":"8","channel_id":"21"}]}"#,
        );
        assert!(call.in_channel(8).unwrap() >= Duration::from_secs(600));
        // Your leaving the call is not theirs.
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":null}"#,
        );
        assert!(call.in_channel(8).is_some());
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"8","channel_id":null}"#,
        );
        assert!(call.in_channel(8).is_none());
    }

    #[test]
    fn a_new_session_or_a_switched_off_plugin_forgets_the_others() {
        let (p, call, mut h) = plugin();
        let join = r#"{"user_id":"8","channel_id":"20"}"#;
        dispatch(&p, &mut h, "VOICE_STATE_UPDATE", join);
        dispatch(&p, &mut h, "READY", r#"{"session_id":"s2","guilds":[]}"#);
        assert!(call.in_channel(8).is_none());
        dispatch(&p, &mut h, "VOICE_STATE_UPDATE", join);
        call.leave();
        assert!(call.in_channel(8).is_none());
    }

    #[test]
    fn leaving_clears_the_note_for_a_switched_off_plugin() {
        let (p, call, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"7","channel_id":"20"}"#,
        );
        assert!(call.elapsed().is_some());
        call.leave();
        assert!(call.elapsed().is_none());
    }

    #[test]
    fn a_guild_create_can_tell_of_a_call_already_running_but_never_ends_one() {
        let (p, call, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"1","voice_states":[{"user_id":"9","channel_id":"3"},{"user_id":"7","channel_id":"20"}]}"#,
        );
        assert!(call.elapsed().is_some());
        dispatch(
            &p,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"2","voice_states":[{"user_id":"7"}]}"#,
        );
        dispatch(&p, &mut h, "GUILD_CREATE", r#"{"id":"3"}"#);
        assert!(call.elapsed().is_some());
    }
}
