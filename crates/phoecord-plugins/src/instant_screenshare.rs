//! InstantScreenshare (P.94): Go Live of a screen, a window or a camera without the picker, by a
//! hotkey (again: stop) and, only when you switch it on, on joining a voice channel (Equicord:
//! InstantScreenshare).
//!
//! Adapted from Equicord `src/equicordplugins/instantScreenshare` (GPL-3.0-or-later, Copyright
//! (c) 2025 Vendicated and contributors; authors HAHALOSAH, thororen, mart). Equicord dispatches
//! the client's `STREAM_START` with a source, its quality and sound taken from Discord's own
//! settings, and `STREAM_STOP` when you stream already; it starts on your first voice state with
//! a channel and not again before you left. Its setting is a list of the sources open at that
//! moment; here you choose a kind and, for a window or a camera, a name, which still fit after a
//! restart. When the source is gone Equicord takes the first one; here nothing is shared.
//!
//! On Phoenix the stream is started and stopped by the loader with the client's own Go Live
//! (`phoecord_loader::hooks::go_live`, found by `phoecord_sigs::locate::go_live`), so Discord
//! shows it as any other stream; the hotkey is the loader's too. This plugin is the switch, the
//! settings and the one thing that comes from the gateway: that you just joined a voice channel
//! ([`shared_joins`]). It runs where the loader reads it, in the client's process (in-process or
//! as the observer behind the proxy); the proxy's own copy notes the same and nobody reads it.
//! Traffic is never changed.
//!
//! What counts as a join is narrow, because it shares your screen: your own voice state, of this
//! client's gateway session (not your phone's), naming a channel when you were known to be in
//! none. Moving between channels, a new gateway session in the middle of a call and the first
//! state seen after the plugin was switched on in a call are no joins.
//!
//! `[plugins.instant_screenshare]`, off by default: `hotkey` (default `ctrl+alt+shift+g`, empty
//! for none), `source` (default `main`, the main screen) with `sourceName`, `startOnJoin`,
//! `autoMute` and `autoDeafen` (default off). All are read again while
//! Discord runs. The last two mute or deafen you when a stream of yours starts, however it was
//! started, and undo that after it (Equicord does it for its own starts only and leaves you
//! muted); with both on you are deafened, which mutes too, as in Equicord.

use crate::call_timer::{Call, CallTimer};
use crate::state::dispatch_data;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

/// The plugin's id, which the loader's hook asks the config about.
pub const PLUGIN_ID: &str = "instant_screenshare";
/// The setting that names the hotkey.
pub const HOTKEY: &str = "hotkey";
/// The hotkey when the setting is not there: three modifiers, which common programs leave alone.
pub const DEFAULT_HOTKEY: &str = "ctrl+alt+shift+g";
/// The setting that chooses what is shared, one of [`SOURCES`].
pub const SOURCE: &str = "source";
/// The setting with a part of the window's title or the camera's name, for [`SOURCE_TITLE`] and
/// [`SOURCE_CAMERA`].
pub const SOURCE_NAME: &str = "sourceName";
/// The main screen, the default.
pub const SOURCE_MAIN: &str = "main";
/// The screens, counted from left to right.
pub const SOURCE_SCREENS: [&str; 4] = ["screen1", "screen2", "screen3", "screen4"];
/// The window in front.
pub const SOURCE_FRONT: &str = "window";
/// The window with [`SOURCE_NAME`] in its title.
pub const SOURCE_TITLE: &str = "title";
/// The camera or capture card called [`SOURCE_NAME`], or the first one.
pub const SOURCE_CAMERA: &str = "camera";
/// Every value of [`SOURCE`], as the settings tab lists them.
pub const SOURCES: [&str; 8] = [
    SOURCE_MAIN,
    SOURCE_SCREENS[0],
    SOURCE_SCREENS[1],
    SOURCE_SCREENS[2],
    SOURCE_SCREENS[3],
    SOURCE_FRONT,
    SOURCE_TITLE,
    SOURCE_CAMERA,
];
/// The setting that starts the stream on joining a voice channel.
pub const START_ON_JOIN: &str = "startOnJoin";
/// The settings that mute or deafen you while you stream.
pub const AUTO_MUTE: &str = "autoMute";
pub const AUTO_DEAFEN: &str = "autoDeafen";

const VOICE_STATE: &str = "VOICE_STATE_UPDATE";

/// Whether you are in a voice channel, as far as this plugin saw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Place {
    /// Nothing seen since the plugin went on.
    #[default]
    Unknown,
    /// In no voice channel.
    Out,
    /// In this one, as this account; `None` when only the client said it.
    In(u64, Option<u64>),
}

#[derive(Default)]
struct State {
    place: Place,
    joined: Option<(u64, Instant)>,
}

/// Your joins, for the loader.
#[derive(Default)]
pub struct Joins(Mutex<State>);

impl Joins {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The voice state of your account `user` now names `channel`. `start` keeps the join, if it
    /// is one. With two accounts in one client the one that left may be heard after the one that
    /// joined: its leave is then not yours.
    fn moved(&self, user: u64, channel: Option<u64>, start: bool) {
        let mut s = self.lock();
        if channel.is_none() && matches!(s.place, Place::In(_, Some(who)) if who != user) {
            return;
        }
        let joined = channel.filter(|_| s.place == Place::Out);
        s.joined = joined.filter(|_| start).map(|c| (c, Instant::now()));
        s.place = channel.map_or(Place::Out, |c| Place::In(c, Some(user)));
    }

    /// A gateway session began: with nothing seen yet, you are in no channel. A place known from
    /// before stays, so the state the client sends again in a call is no join.
    fn session(&self) {
        let mut s = self.lock();
        if s.place == Place::Unknown {
            s.place = Place::Out;
        }
    }

    /// The channel you just joined and when, once.
    pub fn take_join(&self) -> Option<(u64, Instant)> {
        self.lock().joined.take()
    }

    /// Forgets everything: the plugin was off, and what it noted before may be wrong.
    pub fn forget(&self) {
        *self.lock() = State::default();
    }

    /// Where the client itself says you are, when nothing was seen yet.
    pub fn seed(&self, channel: Option<u64>) {
        let mut s = self.lock();
        if s.place == Place::Unknown {
            s.place = channel.map_or(Place::Out, |c| Place::In(c, None));
        }
    }
}

/// The note of the built-in plugin, which the loader reads in the same process.
pub fn shared_joins() -> Arc<Joins> {
    static SHARED: OnceLock<Arc<Joins>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct InstantScreenshare {
    manifest: Manifest,
    joins: Arc<Joins>,
    /// CallTimer's reading of your own voice state, which leaves out your other devices.
    call: Arc<Call>,
    follower: CallTimer,
}

impl InstantScreenshare {
    pub fn new() -> InstantScreenshare {
        InstantScreenshare::with_joins(shared_joins())
    }

    /// A plugin that writes its joins to `joins`.
    pub fn with_joins(joins: Arc<Joins>) -> InstantScreenshare {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "InstantScreenshare",
            env!("CARGO_PKG_VERSION"),
            "Share a screen, a window or a camera without the picker, by a hotkey or on joining a voice channel",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["HAHALOSAH".into(), "thororen".into(), "mart".into()];
        let call = Arc::new(Call::default());
        InstantScreenshare {
            manifest: m,
            joins,
            follower: CallTimer::with_call(call.clone()),
            call,
        }
    }
}

impl Default for InstantScreenshare {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for InstantScreenshare {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if *name == "READY" || *name == VOICE_STATE)
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let Event::Dispatch {
            name,
            payload,
            extra,
        } = event
        else {
            return Verdict::Pass;
        };
        self.follower.on_event(
            host,
            Event::Dispatch {
                name,
                payload: &mut *payload,
                extra,
            },
        );
        if name == "READY" {
            self.joins.session();
            return Verdict::Pass;
        }
        let state = dispatch_data(payload);
        let user = state
            .id_at(&["user_id"])
            .or_else(|| state.id_at(&["member", "user", "id"]));
        let Some(user) = user.filter(|&u| name == VOICE_STATE && host.self_id() == Some(u)) else {
            return Verdict::Pass;
        };
        // The follower ignored another device's state: its answer is then not this state's.
        let channel = state.id_at(&["channel_id"]);
        if self.call.verdict() == if channel.is_some() { "joined" } else { "left" } {
            let start = host
                .setting(START_ON_JOIN)
                .as_ref()
                .and_then(Val::as_bool)
                .unwrap_or(false);
            self.joins.moved(user, channel, start);
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, j};

    const ME: u64 = 77;

    fn host(start_on_join: Option<bool>) -> Cfg {
        let mut h = Cfg {
            me: Some(ME),
            ..Cfg::default()
        };
        if let Some(on) = start_on_join {
            h.settings.insert(START_ON_JOIN.into(), Val::Bool(on));
        }
        h
    }

    fn plugin() -> InstantScreenshare {
        InstantScreenshare::with_joins(Arc::default())
    }

    fn send(p: &InstantScreenshare, h: &mut Cfg, name: &str, d: &str) {
        let mut payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        let before = payload.clone();
        let verdict = p.on_event(
            h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        assert_eq!(verdict, Verdict::Pass);
        assert_eq!(payload, before, "traffic is never changed");
    }

    fn ready(p: &InstantScreenshare, h: &mut Cfg, session: &str) {
        let d = format!(r#"{{"session_id":"{session}","user":{{"id":"{ME}"}}}}"#);
        send(p, h, "READY", &d);
    }

    fn voice(p: &InstantScreenshare, h: &mut Cfg, user: u64, session: &str, channel: Option<u64>) {
        let channel = channel.map_or("null".into(), |c| format!("\"{c}\""));
        let d = format!(
            r#"{{"user_id":"{user}","session_id":"{session}","guild_id":"1","channel_id":{channel}}}"#
        );
        send(p, h, VOICE_STATE, &d);
    }

    fn join(p: &InstantScreenshare) -> Option<u64> {
        p.joins.take_join().map(|(channel, _)| channel)
    }

    /// Two accounts in one client: the other one's leave comes after your join, and your next
    /// voice state in the same call (a mute) is no join.
    #[test]
    fn the_other_accounts_late_leave_makes_no_join() {
        const OTHER: u64 = 88;
        let (p, mut h) = (plugin(), host(Some(true)));
        ready(&p, &mut h, "s");
        h.me = Some(OTHER);
        send(
            &p,
            &mut h,
            "READY",
            &format!(r#"{{"session_id":"o","user":{{"id":"{OTHER}"}}}}"#),
        );
        voice(&p, &mut h, OTHER, "o", Some(5));
        assert_eq!(join(&p), Some(5));
        h.me = Some(ME);
        voice(&p, &mut h, ME, "s", Some(6));
        h.me = Some(OTHER);
        voice(&p, &mut h, OTHER, "o", None);
        h.me = Some(ME);
        voice(&p, &mut h, ME, "s", Some(6));
        assert_eq!(join(&p), None);
        // Your own leave still ends it.
        voice(&p, &mut h, ME, "s", None);
        voice(&p, &mut h, ME, "s", Some(6));
        assert_eq!(join(&p), Some(6));
    }

    #[test]
    fn nothing_starts_unless_the_setting_is_on() {
        for setting in [None, Some(false)] {
            let (p, mut h) = (plugin(), host(setting));
            ready(&p, &mut h, "s");
            voice(&p, &mut h, ME, "s", Some(5));
            assert_eq!(join(&p), None);
        }
    }

    #[test]
    fn a_join_is_told_once_and_again_only_after_leaving() {
        let (p, mut h) = (plugin(), host(Some(true)));
        ready(&p, &mut h, "s");
        voice(&p, &mut h, ME, "s", Some(5));
        assert_eq!(join(&p), Some(5));
        assert_eq!(join(&p), None, "taken");
        // A mute, then a move.
        voice(&p, &mut h, ME, "s", Some(5));
        voice(&p, &mut h, ME, "s", Some(6));
        assert_eq!(join(&p), None);
        voice(&p, &mut h, ME, "s", None);
        voice(&p, &mut h, ME, "s", Some(6));
        assert_eq!(join(&p), Some(6));
    }

    #[test]
    fn leaving_at_once_takes_the_join_back() {
        let (p, mut h) = (plugin(), host(Some(true)));
        ready(&p, &mut h, "s");
        voice(&p, &mut h, ME, "s", Some(5));
        voice(&p, &mut h, ME, "s", None);
        assert_eq!(join(&p), None);
    }

    #[test]
    fn a_new_session_in_a_call_is_no_join() {
        let (p, mut h) = (plugin(), host(Some(true)));
        ready(&p, &mut h, "s");
        voice(&p, &mut h, ME, "s", Some(5));
        assert_eq!(join(&p), Some(5));
        ready(&p, &mut h, "s2");
        voice(&p, &mut h, ME, "s2", Some(5));
        assert_eq!(join(&p), None);
    }

    #[test]
    fn other_people_and_your_other_devices_start_nothing() {
        let (p, mut h) = (plugin(), host(Some(true)));
        ready(&p, &mut h, "s");
        voice(&p, &mut h, 78, "x", Some(5));
        voice(&p, &mut h, ME, "phone", Some(5));
        assert_eq!(join(&p), None);
        voice(&p, &mut h, ME, "s", Some(5));
        assert_eq!(join(&p), Some(5));
        // The phone's state does not make the next one of this client a join.
        voice(&p, &mut h, ME, "phone", None);
        voice(&p, &mut h, ME, "s", Some(5));
        assert_eq!(join(&p), None);
    }

    #[test]
    fn switched_on_in_a_call_the_first_state_is_no_join() {
        let (p, mut h) = (plugin(), host(Some(true)));
        voice(&p, &mut h, ME, "s", Some(5));
        assert_eq!(join(&p), None);
        p.joins.forget();
        p.joins.seed(Some(5));
        voice(&p, &mut h, ME, "s", Some(5));
        assert_eq!(join(&p), None);
        // Known from the client to be in no channel, it is one.
        p.joins.forget();
        p.joins.seed(None);
        voice(&p, &mut h, ME, "s", Some(5));
        assert_eq!(join(&p), Some(5));
        // What was seen counts more than a late look.
        p.joins.seed(None);
        voice(&p, &mut h, ME, "s", Some(5));
        assert_eq!(join(&p), None);
    }
}
