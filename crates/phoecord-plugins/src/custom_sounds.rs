//! CustomSounds: your own sound files in place of Discord's (Equicord: CustomSounds).
//!
//! After Equicord's `src/equicordplugins/customSounds` (GPL-3.0-or-later, Copyright (c) 2025
//! Vendicated and contributors; authors ScattrdBlade, TheKodeToad), which swaps the audio the web
//! client is about to play.
//!
//! Phoenix plays its sounds in native code. The loader's detour on the command that asks for one
//! (`phoecord_loader::hooks::sounds`, NotificationVolume's) makes the client's own sound silent
//! and plays the file instead (`phoecord_loader::custom_sounds`), at the volume Discord asked for
//! and NotificationVolume left, on the system's output device. This plugin is the switch, the
//! paths and what a sound's name stands for.
//!
//! Settings (`[plugins.custom_sounds]`, off by default): one path for each of [`SOUNDS`], empty
//! for Discord's own sound. A file that is missing, too large, too long or no sound leaves
//! Discord's own.
//!
//! Phoenix plays the ordinary message sound for a mention too. So that a mention can have its own,
//! the plugin remembers when a message that mentions you (by name, `@everyone` or a role) came in
//! ([`Mentions`]), and the message sound that follows it is the mention's.

use crate::names::{Names, shared_names};
use crate::one_ping_per_dm::SUPPRESS_NOTIFICATIONS;
use crate::soundboard_sound::{Limits, RATE};
use crate::state::{dispatch_data, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

pub const PLUGIN_ID: &str = "custom_sounds";

/// The largest file, and the longest sound.
pub const LIMITS: Limits = Limits {
    bytes: 10 << 20,
    frames: 30 * RATE as usize,
};

/// Each sound with a file of its own: the setting, and the client's sounds it stands for (the
/// sound packs' variants of them too, [`sound_of`]).
pub const SOUNDS: &[(&str, &[&str])] = &[
    ("message", &["message1", "message2"]),
    ("currentChannel", &["message3"]),
    ("mention", &["mention1", "mention2", "mention3"]),
    (
        "callRinging",
        &[
            "call_ringing",
            "call_ringing_beat",
            "call_ringing_snow_halation",
        ],
    ),
    ("callCalling", &["call_calling"]),
    ("userJoin", &["user_join"]),
    ("userLeave", &["user_leave"]),
    ("userMoved", &["user_moved"]),
    ("disconnect", &["disconnect"]),
    ("mute", &["mute"]),
    ("unmute", &["unmute"]),
    ("deafen", &["deafen"]),
    ("undeafen", &["undeafen"]),
    ("streamStarted", &["stream_started"]),
    ("streamEnded", &["stream_ended"]),
    ("streamUserJoined", &["stream_user_joined"]),
    ("streamUserLeft", &["stream_user_left"]),
    ("pttStart", &["ptt_start"]),
    ("pttStop", &["ptt_stop"]),
];

/// What the names of a sound pack's sounds begin with.
const PACKS: &[&str] = &[
    "halloween_",
    "winter_",
    "lofi_",
    "asmr_",
    "bit_",
    "bop_",
    "ducky_",
];

/// The place in [`SOUNDS`] of the setting `key`.
pub fn index_of(key: &str) -> Option<usize> {
    SOUNDS.iter().position(|(k, _)| *k == key)
}

/// The place in [`SOUNDS`] of the client's sound `name` (without its `sounds/`), in any pack.
pub fn sound_of(name: &str) -> Option<usize> {
    let name = PACKS
        .iter()
        .find_map(|pack| name.strip_prefix(pack))
        .unwrap_or(name);
    SOUNDS.iter().position(|(_, names)| names.contains(&name))
}

/// How long after a mention a message sound is taken for its sound.
const MENTION_SOUNDS_WITHIN: Duration = Duration::from_secs(2);

/// The mention whose sound has not played yet.
#[derive(Default)]
pub struct Mentions(Mutex<Option<Instant>>);

impl Mentions {
    fn note(&self, now: Instant) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
    }

    /// Whether the message sound asked for at `now` is a mention's; each counts once.
    pub fn take(&self, now: Instant) -> bool {
        let last = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        last.is_some_and(|at| now.saturating_duration_since(at) <= MENTION_SOUNDS_WITHIN)
    }
}

/// This process's mentions: the plugin notes them, the loader's sounds take them.
pub fn shared_mentions() -> Arc<Mentions> {
    static SHARED: OnceLock<Arc<Mentions>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct CustomSounds {
    manifest: Manifest,
    names: Arc<Names>,
    mentions: Arc<Mentions>,
}

impl CustomSounds {
    pub fn new() -> CustomSounds {
        CustomSounds::with(shared_names(), shared_mentions())
    }

    fn with(names: Arc<Names>, mentions: Arc<Mentions>) -> CustomSounds {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "CustomSounds",
            env!("CARGO_PKG_VERSION"),
            "Play your own sound files for messages, mentions, calls and other Discord sounds",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["ScattrdBlade".into(), "TheKodeToad".into()];
        CustomSounds {
            manifest: m,
            names,
            mentions,
        }
    }

    /// Whether `message` is a mention that may sound, told to the account of this event.
    fn sounds(&self, host: &dyn Host, message: &Val) -> bool {
        let author = message.id_at(&["author", "id"]);
        let flags = message.get("flags").and_then(Val::as_i64).unwrap_or(0);
        host.self_id().is_some_and(|me| {
            author != Some(me)
                && flags & SUPPRESS_NOTIFICATIONS == 0
                && crate::active_account_notifications::mentions(message, me, &self.names)
        })
    }
}

impl Default for CustomSounds {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CustomSounds {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => {
                *name == "MESSAGE_CREATE" || is_one_of(name, crate::names::EVENTS)
            }
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Dispatch { name, payload, .. } = event {
            if name == "MESSAGE_CREATE" {
                if self.sounds(host, dispatch_data(payload)) {
                    self.mentions.note(Instant::now());
                }
            } else {
                // Your roles, for the mentions of them.
                self.names.observe(name, payload);
            }
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_core::SettingKind;

    #[test]
    fn every_sound_has_an_empty_path_setting() {
        let specs = crate::settings::specs(PLUGIN_ID);
        assert_eq!(
            specs.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(),
            SOUNDS.iter().map(|(key, _)| *key).collect::<Vec<_>>()
        );
        for s in specs {
            assert_eq!(s.kind, SettingKind::Text);
            assert_eq!(s.default, Val::Str(String::new()));
        }
    }

    #[test]
    fn a_sound_is_known_by_its_name_in_every_pack() {
        let key = |name: &str| sound_of(name).map(|i| SOUNDS[i].0);
        for (name, wanted) in [
            ("message1", "message"),
            ("lofi_message1", "message"),
            ("message3", "currentChannel"),
            ("mention2", "mention"),
            ("winter_call_ringing", "callRinging"),
            ("call_ringing_snow_halation", "callRinging"),
            ("halloween_call_calling", "callCalling"),
            ("halloween_unmute", "unmute"),
            ("user_join", "userJoin"),
            ("stream_user_joined", "streamUserJoined"),
        ] {
            assert_eq!(key(name), Some(wanted), "{name}");
            assert!(index_of(wanted).is_some());
        }
        for name in ["activity_user_join", "discodo", "", "poggermode_applause"] {
            assert_eq!(key(name), None, "{name}");
        }
    }

    fn mentioned(me: u64, message: &str) -> bool {
        let mentions = Arc::new(Mentions::default());
        let p = CustomSounds::with(Arc::new(Names::default()), mentions.clone());
        let mut h = Rec {
            self_id: Some(me),
            other_accounts: vec![1],
            ..Rec::default()
        };
        let mut payload = j(&format!(
            r#"{{"op":0,"t":"MESSAGE_CREATE","d":{{"id":"10","channel_id":"5","guild_id":"7",{message}}}}}"#
        ));
        let before = payload.clone();
        let verdict = p.on_event(
            &mut h,
            Event::Dispatch {
                name: "MESSAGE_CREATE",
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        assert_eq!((verdict, &before), (Verdict::Pass, &payload));
        mentions.take(Instant::now())
    }

    #[test]
    fn a_mention_is_the_accounts_the_message_came_to() {
        let to_two = r#""author":{"id":"9"},"mentions":[{"id":"2"}]"#;
        assert!(mentioned(2, to_two));
        assert!(!mentioned(3, to_two));
        assert!(!mentioned(2, r#""author":{"id":"9"},"mentions":[]"#));
        assert!(!mentioned(
            2,
            r#""author":{"id":"2"},"mentions":[{"id":"2"}]"#
        ));
        // Made silent by the sender or by a plugin: no sound comes for it.
        assert!(!mentioned(2, &format!(r#"{to_two},"flags":4096"#)));
    }

    #[test]
    fn a_mention_is_heard_once_and_not_long_after() {
        let m = Mentions::default();
        let at = Instant::now();
        assert!(!m.take(at));
        m.note(at);
        assert!(m.take(at + Duration::from_millis(300)));
        assert!(!m.take(at + Duration::from_millis(301)));
        m.note(at);
        assert!(!m.take(at + Duration::from_secs(3)));
    }
}
