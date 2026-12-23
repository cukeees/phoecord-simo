//! The client's own sounds, changed on their way to the thread that plays them:
//! NotificationVolume (P.103), SecretRingToneEnabler (P.71) and CustomSounds.
//!
//! Phoenix asks its sound thread for a sound with a command built on the caller's stack and one
//! `send` function (`phoecord_sigs::locate::sounds`). The detour on `send` looks at the command's
//! tag: a one-shot sound (`Play`) or the looped call tone (`Ring`) has its volume, the `f32` the
//! client asks for, multiplied by the share of its [`Kind`] before the original runs. Every other
//! command (stopping a sound, soundboard sounds, soundmoji, the settings page's previews) and
//! voice and video are passed on as they are.
//!
//! A sound is never made louder: a share is 0 to 100 percent, and a volume that is not a number
//! from 0 to 1, as the client clamps it, is left alone.
//!
//! SecretRingToneEnabler gives a `Ring` that names the usual tone, `call_ringing`, one of the two
//! tones the client itself picks once in a thousand calls. The sound thread looks a tone up by its
//! name's text and starts over when the text changes, so one tone is kept until the ringing stops.
//! The Halloween and winter packs' tones and the outgoing call's have other names and stay.
//!
//! CustomSounds (Windows only): a sound with a file of the user's own is asked for at volume 0, and
//! `custom_sounds` plays the file at the volume it would have had. Its call tone goes on until the
//! client asks for silence or another tone.
//!
//! Windows x64 and Linux x86-64. `[plugins.notification_volume]`,
//! `[plugins.secret_ring_tone_enabler]` and `[plugins.custom_sounds]`, off by default: `enabled` is
//! read when the client starts, the other settings again after each edit of the settings page.

use phoecord_sigs::locate::sounds::{SECRET_TONES, SoundCommands};
use phoecord_transport::config::Config;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// NotificationVolume's table in `config.toml`.
pub const ID: &str = "notification_volume";
/// SecretRingToneEnabler's table in `config.toml`.
pub const RING_ID: &str = "secret_ring_tone_enabler";
/// CustomSounds' table in `config.toml`.
pub const CUSTOM_ID: &str = phoecord_plugins::custom_sounds::PLUGIN_ID;
/// Whether PhoeCord can play a file of its own here.
pub const PLAYS_FILES: bool = cfg!(all(windows, target_arch = "x86_64"));

/// What a sound is for; each kind has its own volume setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A new message or a mention, in any sound pack.
    Notification,
    /// The tone of a call, incoming or outgoing.
    Call,
    /// The rest: joining and leaving, muting, streams, push to talk.
    Other,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Notification, Kind::Call, Kind::Other];

    /// The kind of the sound `name`, with or without its `sounds/`: `message1`, `lofi_message1`,
    /// `halloween_call_calling`, `user_join`.
    pub fn of(name: &str) -> Kind {
        let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
        if has(&["call_ringing", "call_calling"]) {
            Kind::Call
        } else if has(&["message", "mention"]) {
            Kind::Notification
        } else {
            Kind::Other
        }
    }

    /// The setting with this kind's share; the first is Vencord's own.
    pub fn setting(self) -> &'static str {
        match self {
            Kind::Notification => "notificationVolume",
            Kind::Call => "callVolume",
            Kind::Other => "otherVolume",
        }
    }
}

/// The percent of the client's volume each [`Kind`] plays at.
static SHARES: [AtomicU8; 3] = [const { AtomicU8::new(100) }; 3];

/// The share `config` sets for `kind`: 0 to 100, and 100 without a number or with the plugin off.
pub fn share_in(config: &Config, kind: Kind) -> u8 {
    if !config.is_enabled(ID) {
        return 100;
    }
    let value = config
        .plugins
        .get(ID)
        .and_then(|t| t.get(kind.setting()))
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)));
    match value {
        Some(v) if v.is_finite() => v.round().clamp(0.0, 100.0) as u8,
        _ => 100,
    }
}

/// Whether the client has the secret tones; set before the detour goes in.
static BUNDLED: AtomicBool = AtomicBool::new(false);
/// The [`Secret`] in force, as its number.
static SECRET: AtomicU8 = AtomicU8::new(Secret::Off as u8);
/// The tone the ringing now going on was given: its place in [`SECRET_TONES`], or [`NO_TONE`].
static TONE: AtomicU8 = AtomicU8::new(NO_TONE);
const NO_TONE: u8 = u8::MAX;
/// The usual ring tone.
const USUAL_TONE: &str = "call_ringing";
const BEAT: u8 = 0;
const SNOW: u8 = 1;

/// Which secret ring tone is played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Secret {
    /// The client's own choice.
    Off,
    /// Either of the two, picked anew for each call.
    Either,
    /// Only Snow Halation (Vencord's `onlySnow`).
    Snow,
}

/// What `config` asks for.
pub fn secret_in(config: &Config) -> Secret {
    let only_snow = || {
        config
            .plugins
            .get(RING_ID)
            .and_then(|t| t.get("onlySnow"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    };
    match config.is_enabled(RING_ID) {
        false => Secret::Off,
        true if only_snow() => Secret::Snow,
        true => Secret::Either,
    }
}

/// The tone to play in place of `name`, `None` to leave it, and the tone to keep until the
/// ringing stops. `kept` is the one kept so far, `coin` picks between the two.
fn tone(secret: u8, name: Option<&str>, kept: u8, coin: bool) -> (Option<u8>, u8) {
    let rings = name == Some(USUAL_TONE);
    // The client's own one in a thousand; Vencord's `onlySnow` takes the beat out of it.
    let own_beat = name == Some(SECRET_TONES[usize::from(BEAT)]);
    let snow = secret == Secret::Snow as u8;
    if secret == Secret::Off as u8 || !(rings || own_beat && snow) {
        return (None, NO_TONE);
    }
    let tone = match kept {
        _ if snow => SNOW,
        BEAT | SNOW => kept,
        _ if coin => SNOW,
        _ => BEAT,
    };
    (Some(tone), tone)
}

/// A coin: `RandomState` is seeded by the system and differs at each call.
fn coin() -> bool {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(0_u8) & 1 == 1
}

/// Takes the settings of `config`.
pub fn apply(config: &Config) {
    #[cfg(all(windows, target_arch = "x86_64"))]
    crate::custom_sounds::apply(config);
    let secret = if BUNDLED.load(Ordering::Relaxed) {
        secret_in(config)
    } else {
        Secret::Off
    };
    SECRET.store(secret as u8, Ordering::Relaxed);
    for kind in Kind::ALL {
        SHARES[kind as usize].store(share_in(config, kind), Ordering::Relaxed);
    }
}

/// The percent the sounds of `kind` play at.
pub fn share(kind: Kind) -> u8 {
    SHARES[kind as usize].load(Ordering::Relaxed)
}

/// `volume` at `percent` of itself; `None` to leave it: at 100, and when it is no volume the
/// client would ask for.
pub fn scaled(volume: f32, percent: u8) -> Option<f32> {
    ((0.0..=1.0).contains(&volume) && percent < 100).then(|| volume * f32::from(percent) / 100.0)
}

/// Why the user's file for the sound `index` of CustomSounds cannot be used.
pub fn file_problem(index: usize) -> Option<String> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        crate::custom_sounds::problem(index)
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        let _ = index;
        None
    }
}

/// Plays the user's own sound in place of the one-shot sound `name` at `volume`; `false` when
/// there is none and the client's own is to play.
#[cfg(all(windows, target_arch = "x86_64"))]
fn own_sound(name: &str, volume: f32) -> bool {
    use phoecord_plugins::custom_sounds::{index_of, shared_mentions, sound_of};
    let Some(sound) = sound_of(name) else {
        return false;
    };
    // The client has one sound for a message, with or without a mention.
    let is_message = Kind::of(name) == Kind::Notification;
    let mention = (is_message && shared_mentions().take(std::time::Instant::now()))
        .then(|| index_of("mention"))
        .flatten();
    mention.is_some_and(|own| crate::custom_sounds::play(own, volume))
        || crate::custom_sounds::play(sound, volume)
}

/// [`own_sound`] for the call tone, which rings until it is asked for as `None`.
#[cfg(all(windows, target_arch = "x86_64"))]
fn own_ring(name: Option<&str>, volume: f32) -> bool {
    let sound = name.and_then(phoecord_plugins::custom_sounds::sound_of);
    crate::custom_sounds::ring(sound, volume)
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn own_sound(_: &str, _: f32) -> bool {
    false
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn own_ring(_: Option<&str>, _: f32) -> bool {
    false
}

/// The most a command is long.
const COMMAND: usize = 0x80;

/// Whether the offsets of `at` lie inside a command, where their fields can be.
pub fn fits(at: &SoundCommands) -> bool {
    let field = |offset: usize, len: usize, align: usize| {
        offset >= 8 && offset.is_multiple_of(align) && offset + len <= COMMAND
    };
    field(at.play.name, 24, 8)
        && field(at.play.volume, 4, 4)
        && field(at.ring.name, 16, 8)
        && field(at.ring.volume, 4, 4)
        && at.play.tag != at.ring.tag
}

/// Longer than any sound's name.
const MOST_NAME: usize = 128;

/// The text of `len` bytes at `ptr`.
///
/// # Safety
/// When `ptr` is not null, `len` bytes at it must be readable for as long as the text is used.
unsafe fn text<'a>(ptr: *const u8, len: usize) -> Option<&'a str> {
    if ptr.is_null() || len > MOST_NAME {
        return None;
    }
    // SAFETY: the caller's contract.
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(ptr, len) }).ok()
}

/// Gives a call tone in `command` its secret name and turns the volume down to its kind's share,
/// or to nothing where the user's own sound plays instead.
///
/// # Safety
/// `command` must be a live command of the client, laid out as `at` says, and `at` must [`fits`].
pub unsafe fn change(at: &SoundCommands, command: *mut u8) {
    if command.is_null() {
        return;
    }
    // SAFETY: every command opens with its tag, and the offsets of a `Play` and a `Ring` are
    // read only in one of that tag.
    unsafe {
        let word = |offset: usize| command.add(offset).cast::<usize>().read_unaligned();
        let tag = command.cast::<u64>().read_unaligned();
        let own: &dyn Fn(f32) -> bool;
        let (ring, play);
        let (kind, volume) = if tag == at.ring.tag {
            // An `Option<&'static str>`: pointer, length.
            let name = text(word(at.ring.name) as *const u8, word(at.ring.name + 8));
            let kept = TONE.load(Ordering::Relaxed);
            let (secret, keep) = tone(SECRET.load(Ordering::Relaxed), name, kept, coin());
            TONE.store(keep, Ordering::Relaxed);
            if let Some(secret) = secret {
                let secret: &'static str = SECRET_TONES[usize::from(secret)];
                let field = command.add(at.ring.name).cast::<usize>();
                field.write_unaligned(secret.as_ptr() as usize);
                field.add(1).write_unaligned(secret.len());
            }
            ring = move |volume| own_ring(name, volume);
            own = &ring;
            (Kind::Call, at.ring.volume)
        } else if tag == at.play.tag {
            // A `String`: capacity, pointer, length.
            let name = text(word(at.play.name + 8) as *const u8, word(at.play.name + 16));
            let Some(name) = name.and_then(|n| n.strip_prefix("sounds/")) else {
                return;
            };
            play = move |volume| own_sound(name, volume);
            own = &play;
            (Kind::of(name), at.play.volume)
        } else {
            return;
        };
        let volume = command.add(volume).cast::<f32>();
        let asked = volume.read_unaligned();
        let turned = scaled(asked, share(kind));
        // A volume that is none the client would ask for is left alone, own sound or not.
        if (0.0..=1.0).contains(&asked) && own(turned.unwrap_or(asked)) {
            volume.write_unaligned(0.0);
        } else if let Some(turned) = turned {
            volume.write_unaligned(turned);
        }
    }
}

#[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
pub use install::prepare_configured;

#[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
mod install {
    use super::{CUSTOM_ID, ID, Kind, PLAYS_FILES, RING_ID, Secret};
    use crate::hook::{HookError, HookSet};
    use crate::log::Logger;
    use phoecord_sigs::locate::sounds::SoundCommands;
    use phoecord_transport::config::Config;
    use std::panic::{self, AssertUnwindSafe};
    use std::sync::OnceLock;
    use std::sync::atomic::Ordering;

    /// `fn(command: *mut Command)`; the return register is passed on, whatever it holds.
    type SendFn = unsafe extern "C-unwind" fn(*mut u8) -> usize;

    struct State {
        original: usize,
        at: SoundCommands,
    }

    static STATE: OnceLock<State> = OnceLock::new();

    /// Prepares the detour in `set` when `config` switches a plugin of this module on, from the
    /// structural `sounds` target of the client at `base`, and takes the settings. Logs why not;
    /// returns what to log once the set is installed.
    ///
    /// # Safety
    /// `base` must be the load address of the image the structural locators ran on.
    pub unsafe fn prepare_configured(
        log: &Logger,
        set: &mut HookSet,
        base: usize,
        config: &Config,
    ) -> Option<String> {
        let ids = [ID, RING_ID, CUSTOM_ID]
            .into_iter()
            .filter(|id| config.is_enabled(id) && (PLAYS_FILES || *id != CUSTOM_ID))
            .collect::<Vec<_>>();
        if ids.is_empty() || crate::hooks::skip::skipped("sounds") {
            return None;
        }
        let ids = ids.join(", ");
        let found = match crate::structural::current().map(|s| &s.targets.sounds) {
            Some(Ok(found)) => *found,
            Some(Err(e)) => {
                log.log(&format!("{ids}: off ({e})"));
                return None;
            }
            None => {
                log.log(&format!(
                    "{ids}: off (no structural locators on this build)"
                ));
                return None;
            }
        };
        if !super::fits(&found) {
            log.log(&format!(
                "{ids}: off (no sound command has this layout: {found:x?})"
            ));
            return None;
        }
        super::BUNDLED.store(found.secret_tones, Ordering::Relaxed);
        if !found.secret_tones && config.is_enabled(RING_ID) {
            log.log(&format!(
                "{RING_ID}: off (this build has no secret ring tones)"
            ));
        }
        super::apply(config);
        let at = SoundCommands {
            send: base + found.send,
            ..found
        };
        // SAFETY: the sender is the unique match of its locator in this image, with the layout
        // the locator read from the functions that build the commands, checked above.
        if let Err(e) = unsafe { prepare(set, at) } {
            log.log(&format!("{ids}: not installed ({e})"));
            return None;
        }
        let shares = Kind::ALL.map(|kind| format!("{} {}%", kind.setting(), super::share(kind)));
        Some(format!(
            "{ids}: on (sender rva {:#x}, {}, secret ring tone {:?})",
            found.send,
            shares.join(", "),
            if found.secret_tones {
                super::secret_in(config)
            } else {
                Secret::Off
            }
        ))
    }

    /// Prepares the detour over the sound commands' sender; the caller installs the set.
    ///
    /// # Safety
    /// `at.send` (absolute) must be the sender located in this image and the rest of `at` the
    /// layout read there, which [`super::fits`].
    pub(super) unsafe fn prepare(set: &mut HookSet, at: SoundCommands) -> Result<(), HookError> {
        // SAFETY: forwarded from the caller; `send` takes the sender's one argument.
        let hook = unsafe { set.add(at.send as *const (), send as SendFn as *const ()) }?;
        let _ = STATE.set(State {
            original: hook.original() as usize,
            at,
        });
        Ok(())
    }

    unsafe extern "C-unwind" fn send(command: *mut u8) -> usize {
        let Some(state) = STATE.get() else {
            return 0;
        };
        // Nothing may unwind into the client; a sound left as it was plays as Discord's own.
        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: the client passes the command it just built on its stack.
            unsafe { super::change(&state.at, command) }
        }));
        // SAFETY: stored by `prepare` before the hook was installed; the client's own argument.
        unsafe {
            let original: SendFn = std::mem::transmute(state.original);
            original(command)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_sigs::locate::sounds::{Play, Ring};
    use std::sync::{Mutex, PoisonError};

    /// The shares are the process's: the tests that set them take turns.
    static TURN: Mutex<()> = Mutex::new(());

    /// Stable 2.0.101989's commands.
    const AT: SoundCommands = SoundCommands {
        send: 0,
        play: Play {
            tag: 1 << 63 | 1,
            name: 0x18,
            volume: 0x48,
        },
        ring: Ring {
            tag: 1 << 63,
            name: 0x08,
            volume: 0x18,
        },
        secret_tones: true,
    };

    fn config(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    /// A command as the client builds it.
    #[repr(C, align(8))]
    struct Command([u8; COMMAND]);

    impl Command {
        fn new(tag: u64, volume_at: usize, volume: f32) -> Command {
            let mut c = Command([0xAA; COMMAND]);
            c.put(0, &tag.to_ne_bytes());
            c.put(volume_at, &volume.to_ne_bytes());
            c
        }

        fn put(&mut self, at: usize, bytes: &[u8]) {
            self.0[at..at + bytes.len()].copy_from_slice(bytes);
        }

        fn play(name: &'static str, volume: f32) -> Command {
            let mut c = Command::new(AT.play.tag, AT.play.volume, volume);
            c.put(AT.play.name + 8, &(name.as_ptr() as usize).to_ne_bytes());
            c.put(AT.play.name + 16, &name.len().to_ne_bytes());
            c
        }

        fn ring(name: Option<&'static str>, volume: f32) -> Command {
            let mut c = Command::new(AT.ring.tag, AT.ring.volume, volume);
            let (ptr, len) = name.map_or((0, 0), |n| (n.as_ptr() as usize, n.len()));
            c.put(AT.ring.name, &ptr.to_ne_bytes());
            c.put(AT.ring.name + 8, &len.to_ne_bytes());
            c
        }

        fn volume(&self, at: usize) -> f32 {
            f32::from_ne_bytes(self.0[at..at + 4].try_into().unwrap())
        }

        /// The command after the detour's change, which touched no byte but the volume's.
        fn sent(mut self, volume_at: usize) -> f32 {
            let before = self.0;
            // SAFETY: the command is live and laid out as `AT` says.
            unsafe { change(&AT, self.0.as_mut_ptr()) };
            for (i, (was, is)) in before.iter().zip(&self.0).enumerate() {
                assert!(
                    was == is || (volume_at..volume_at + 4).contains(&i),
                    "+{i:#x}"
                );
            }
            self.volume(volume_at)
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn a_sound_is_sorted_by_its_name_in_every_sound_pack() {
        for name in ["message1", "message3", "mention2", "lofi_message1"] {
            assert_eq!(Kind::of(name), Kind::Notification, "{name}");
        }
        for name in ["call_ringing", "call_calling", "winter_call_ringing"] {
            assert_eq!(Kind::of(name), Kind::Call, "{name}");
        }
        for name in ["user_join", "mute", "halloween_deafen", "ptt_start"] {
            assert_eq!(Kind::of(name), Kind::Other, "{name}");
        }
    }

    #[test]
    fn a_share_is_a_clamped_percent_and_full_without_the_plugin() {
        let share = |extra: &str| {
            let text = format!("[plugins.notification_volume]\nenabled = true\n{extra}");
            share_in(&config(&text), Kind::Notification)
        };
        assert_eq!(share(""), 100);
        assert_eq!(share("notificationVolume = 20"), 20);
        assert_eq!(share("notificationVolume = 12.6"), 13);
        assert_eq!(share("notificationVolume = 400"), 100);
        assert_eq!(share("notificationVolume = -3"), 0);
        assert_eq!(share("notificationVolume = nan"), 100);
        assert_eq!(share("notificationVolume = \"loud\""), 100);
        assert_eq!(share("callVolume = 5"), 100);
        assert_eq!(share_in(&Config::default(), Kind::Call), 100);
        let off = config("[plugins.notification_volume]\nenabled = false\ncallVolume = 5");
        assert_eq!(share_in(&off, Kind::Call), 100);
    }

    #[test]
    fn a_volume_only_goes_down_and_a_strange_one_is_left() {
        assert_eq!(scaled(0.8, 50), Some(0.4));
        assert_eq!(scaled(1.0, 0), Some(0.0));
        assert_eq!(scaled(0.8, 100), None);
        assert_eq!(scaled(0.8, 200), None);
        for strange in [f32::NAN, f32::INFINITY, -0.5, 1.5, 1e30] {
            assert_eq!(scaled(strange, 50), None);
        }
    }

    #[test]
    fn each_kind_of_sound_plays_at_its_own_share() {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        apply(&config(
            "[plugins.notification_volume]\nenabled = true\nnotificationVolume = 50\n\
             callVolume = 25\notherVolume = 0",
        ));
        let play = |name| Command::play(name, 0.8).sent(AT.play.volume);
        assert!(close(play("sounds/message1"), 0.4));
        assert!(close(play("sounds/user_join"), 0.0));
        assert!(close(play("sounds/halloween_call_calling"), 0.2));
        // Not a sound's name: nothing is known of it, so nothing is changed.
        assert!(close(play("soundboard:12"), 0.8));
        let ring = |name| Command::ring(name, 1.0).sent(AT.ring.volume);
        assert!(close(ring(Some("call_ringing")), 0.25));
        assert!(close(ring(None), 0.25));

        apply(&Config::default());
        assert!(close(
            Command::play("sounds/message1", 0.8).sent(AT.play.volume),
            0.8
        ));
    }

    #[test]
    fn any_other_command_is_passed_on_as_it_is() {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        apply(&config(
            "[plugins.notification_volume]\nenabled = true\nnotificationVolume = 0\n\
             callVolume = 0\notherVolume = 0",
        ));
        for tag in [0, 7, 1 << 63 | 2, 1 << 63 | 7, u64::MAX] {
            let mut c = Command::new(tag, 0x48, 0.5);
            let before = c.0;
            // SAFETY: the command is live; its tag is neither of `AT`'s.
            unsafe { change(&AT, c.0.as_mut_ptr()) };
            assert_eq!(before, c.0, "{tag:#x}");
        }
        apply(&Config::default());
        // SAFETY: a null command is refused.
        unsafe { change(&AT, std::ptr::null_mut()) };
    }

    #[test]
    fn a_ringing_keeps_one_secret_tone_and_the_next_picks_again() {
        let either = Secret::Either as u8;
        let ring = Some(USUAL_TONE);
        for (coin, picked) in [(false, BEAT), (true, SNOW)] {
            assert_eq!(tone(either, ring, NO_TONE, coin), (Some(picked), picked));
            // Asked for again while it rings (a volume moved), whatever the coin says then.
            assert_eq!(tone(either, ring, picked, !coin), (Some(picked), picked));
            // Silence and the outgoing tone end it.
            assert_eq!(tone(either, None, picked, coin), (None, NO_TONE));
            assert_eq!(
                tone(either, Some("call_calling"), picked, coin),
                (None, NO_TONE)
            );
        }
    }

    #[test]
    fn only_snow_is_always_snow_and_off_is_the_clients_own() {
        let snow = Secret::Snow as u8;
        let beat = Some("call_ringing_beat");
        for name in [Some(USUAL_TONE), beat] {
            for kept in [NO_TONE, BEAT, SNOW] {
                assert_eq!(tone(snow, name, kept, false), (Some(SNOW), SNOW));
                assert_eq!(tone(Secret::Off as u8, name, kept, true), (None, NO_TONE));
            }
        }
        // Its own rare pick stays with either tone allowed, and the packs' tones always do.
        assert_eq!(tone(Secret::Either as u8, beat, NO_TONE, true).0, None);
        for name in ["halloween_call_ringing", "winter_call_ringing"] {
            assert_eq!(tone(snow, Some(name), NO_TONE, true).0, None, "{name}");
        }
    }

    #[test]
    fn the_secret_tone_is_read_from_the_config() {
        let secret = |text: &str| secret_in(&config(text));
        assert_eq!(secret(""), Secret::Off);
        assert_eq!(
            secret("[plugins.secret_ring_tone_enabler]\nonlySnow = true"),
            Secret::Off
        );
        let on = "[plugins.secret_ring_tone_enabler]\nenabled = true\n";
        assert_eq!(secret(on), Secret::Either);
        assert_eq!(secret(&format!("{on}onlySnow = false")), Secret::Either);
        assert_eq!(secret(&format!("{on}onlySnow = true")), Secret::Snow);
    }

    #[test]
    fn a_ring_command_gets_the_secret_name_and_nothing_else_changes() {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let snow = config("[plugins.secret_ring_tone_enabler]\nenabled = true\nonlySnow = true");
        let sent = |name| {
            let mut c = Command::ring(name, 0.7);
            let before = c.0;
            // SAFETY: a live command laid out as `AT` says; its name is a static text.
            unsafe {
                change(&AT, c.0.as_mut_ptr());
                let word = |at: usize| c.0.as_ptr().add(at).cast::<usize>().read_unaligned();
                let name = text(word(AT.ring.name) as *const u8, word(AT.ring.name + 8));
                assert_eq!(before[AT.ring.volume..], c.0[AT.ring.volume..]);
                assert_eq!(before[..AT.ring.name], c.0[..AT.ring.name]);
                name
            }
        };
        // A client without the tones keeps its own.
        BUNDLED.store(false, Ordering::Relaxed);
        apply(&snow);
        assert_eq!(sent(Some("call_ringing")), Some("call_ringing"));
        BUNDLED.store(true, Ordering::Relaxed);
        apply(&snow);
        assert_eq!(
            sent(Some("call_ringing")),
            Some("call_ringing_snow_halation")
        );
        assert_eq!(sent(Some("call_calling")), Some("call_calling"));
        assert_eq!(sent(None), None);
        apply(&config(
            "[plugins.secret_ring_tone_enabler]\nenabled = true",
        ));
        let first = sent(Some("call_ringing"));
        assert!(first.is_some_and(|name| SECRET_TONES.contains(&name)));
        for _ in 0..20 {
            assert_eq!(sent(Some("call_ringing")), first);
        }
        assert_eq!(sent(None), None);
        apply(&Config::default());
        assert_eq!(sent(Some("call_ringing")), Some("call_ringing"));
        BUNDLED.store(false, Ordering::Relaxed);
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn a_sound_with_a_file_is_silent_in_the_client_and_plays_at_the_same_volume() {
        use phoecord_plugins::custom_sounds::index_of;
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        apply(&config(
            "[plugins.notification_volume]\nenabled = true\nnotificationVolume = 50",
        ));
        let index = |key| index_of(key).unwrap();
        let heard = crate::custom_sounds::testing::ready(&[index("message"), index("callRinging")]);
        let play = |name, volume| Command::play(name, volume).sent(AT.play.volume);
        assert!(close(play("sounds/lofi_message1", 0.8), 0.0));
        assert_eq!(heard.all(), [Some((false, 0.4))]);
        // Without a file of its own the client's sound stays.
        assert!(close(play("sounds/user_join", 0.8), 0.8));
        assert!(close(play("sounds/message3", 0.8), 0.4));
        assert!(close(play("sounds/message1", 7.0), 7.0), "no volume");
        assert_eq!(heard.all(), []);

        let ring = |name, volume| Command::ring(name, volume).sent(AT.ring.volume);
        assert!(close(ring(Some("call_ringing"), 0.6), 0.0));
        assert!(close(ring(Some("call_ringing"), 0.3), 0.0));
        ring(None, 0.3);
        assert!(close(ring(Some("call_calling"), 0.6), 0.6));
        assert_eq!(
            heard.all(),
            [Some((true, 0.6)), Some((true, 0.3)), None, None]
        );

        // Switched off: nothing is left of it.
        apply(&Config::default());
        assert!(close(play("sounds/message1", 0.8), 0.8));
        assert_eq!(heard.all(), []);
        crate::custom_sounds::testing::end();
    }

    #[test]
    fn offsets_outside_a_command_are_refused() {
        assert!(fits(&AT));
        let mut at = AT;
        at.play.volume = COMMAND - 2;
        assert!(!fits(&at));
        let mut at = AT;
        at.ring.volume = 0;
        assert!(!fits(&at), "the tag's own place");
        let mut at = AT;
        at.ring.tag = at.play.tag;
        assert!(!fits(&at));
    }

    /// The whole way: a function of the sender's shape, hooked, gets the turned-down command.
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    #[test]
    fn the_hooked_sender_gets_the_volume_turned_down() {
        use std::sync::atomic::AtomicU32;
        static HEARD: AtomicU32 = AtomicU32::new(0);

        #[inline(never)]
        unsafe extern "C-unwind" fn sender(command: *mut u8) -> usize {
            // SAFETY: the test passes a live command.
            let volume = unsafe { command.add(AT.play.volume).cast::<f32>().read_unaligned() };
            HEARD.store(volume.to_bits(), Ordering::SeqCst);
            std::hint::black_box(HEARD.load(Ordering::SeqCst) as usize).wrapping_mul(31) | 1
        }

        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = std::hint::black_box(sender as unsafe extern "C-unwind" fn(*mut u8) -> usize);
        let mut set = crate::hook::HookSet::new();
        // SAFETY: `sender` has the client's sender's signature and `AT`'s layout.
        unsafe {
            install::prepare(
                &mut set,
                SoundCommands {
                    send: entry as usize,
                    ..AT
                },
            )
        }
        .unwrap();
        set.install_all().unwrap();
        apply(&config(
            "[plugins.notification_volume]\nenabled = true\nnotificationVolume = 50",
        ));
        let mut command = Command::play("sounds/message1", 0.6);
        // SAFETY: a live command.
        let returned = unsafe { entry(command.0.as_mut_ptr()) };
        apply(&Config::default());
        let heard = HEARD.load(Ordering::SeqCst);
        assert!(close(f32::from_bits(heard), 0.3));
        assert_eq!(returned, (heard as usize).wrapping_mul(31) | 1);
    }
}
