//! InstantScreenshare's Go Live (P.94): the client's own, started on the screen, window or camera
//! the settings name and stopped, by a hotkey or on joining a voice channel.
//!
//! The client does all of it ([`phoecord_sigs::locate::go_live`]): PhoeCord opens Discord's Go
//! Live window on the screens tab and, in the same turn, picks the source the way a click on its
//! tile does. The client then takes your own last quality and sound settings, closes that
//! window and starts; the stream, its tile and its LIVE mark are Discord's own. Stopping is the
//! voice panel button's own function, which does nothing when you do not stream.
//!
//! The source is looked up at that moment ([`super::go_live_source`]) and named with the id
//! Discord's own lists give it, so the client captures exactly that one. Screens and windows are
//! asked of Windows. A camera is looked up in the client's list of devices, and before the start
//! the client's own choice of a device runs too, as its tile does it: it takes the microphone
//! named most like the camera as the stream's sound, which is how a capture card is heard.
//!
//! Every client function runs on the client's UI thread, after a frame, with its own window and
//! app: a task of the watch chain ([`frames::add_task`]). The hotkey's thread and the plugin only
//! leave a wish. What must never happen, and how:
//!
//! - **starting unasked**: only a press of the hotkey or a join the plugin noted, which it does
//!   only with `startOnJoin` on, and only while the plugin is on;
//! - **starting late**: a wish no frame took soon (Discord draws none while it is minimized) is
//!   dropped, not kept for when the window comes back;
//! - **starting twice**: not while the client says you stream in the channel, and not again
//!   within [`SETTLE`] of a start, while Discord is still setting the stream up;
//! - **showing something else**: a source that is not there is refused, never replaced by another;
//! - **a start cut short**: the server deletes a stream when your voice state changes while it is
//!   set up, as when the hotkey's keys also mute you in Discord. One that is gone within
//!   [`CUT_SHORT`] is started once more, and the auto mute waits [`HUSH_STARTS`];
//! - **starting nowhere**: only when the client says it is in a voice channel, and for a join
//!   only when it is the channel you joined.
//!
//! With `autoMute` or `autoDeafen` you are muted or deafened while a stream of yours runs
//! ([`Hush`]), by the functions of the client's own two buttons
//! ([`phoecord_sigs::locate::self_mute`]), called here as the stop is. Whether you stream is asked
//! of the client every [`HUSH_LOOK`], so it counts for a stream started from Discord's own button
//! too. Only what this did is undone, and only when it still stands: someone who unmuted
//! meanwhile, or was muted before, is left as they are.
//!
//! A build where a part is not found keeps all of it off, with a line in `loader.log`; without the
//! two toggles only the two settings do nothing, and without the list of devices only a camera is
//! refused.
//!
//! Seen live on Stable 2.0.101989 (2026-12-23): both screens, a window by its title, a source that
//! is not there, the stop.

// The part that calls the client is Windows x64 only; the rest is tested everywhere.
#![cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]

use super::go_live_source::Source;
use phoecord_plugins::instant_screenshare::{
    AUTO_DEAFEN, AUTO_MUTE, DEFAULT_HOTKEY, HOTKEY, PLUGIN_ID, SOURCE, SOURCE_MAIN, SOURCE_NAME,
    START_ON_JOIN,
};
use phoecord_transport::config::Config;
use std::time::{Duration, Instant};

/// How long a press of the hotkey waits for a frame.
const PRESS_WAITS: Duration = Duration::from_secs(3);
/// How long after a join the stream starts: the voice connection comes first.
const JOIN_DELAY: Duration = Duration::from_secs(2);
/// When a join is too old to start anything.
const JOIN_EXPIRES: Duration = Duration::from_secs(10);
/// How long after a start no other start is made.
const SETTLE: Duration = Duration::from_secs(5);
/// How often the client is asked whether you stream, for the auto mute.
const HUSH_LOOK: Duration = Duration::from_millis(500);
/// How long the stream must be gone before the mute is undone: one that comes back at once (a
/// lost connection) must not open your microphone in between.
const HUSH_ENDS: Duration = Duration::from_secs(2);
/// How long a stream runs before it mutes you. A change of your voice state while the server still
/// sets the stream up makes it delete the stream (Stable 2.0.101989: about 0.3 s, seen live).
const HUSH_STARTS: Duration = Duration::from_secs(2);
/// A stream gone this soon after its start was deleted by the server, not stopped by you.
const CUT_SHORT: Duration = Duration::from_millis(700);

/// `MOD_ALT`, `MOD_CONTROL`, `MOD_SHIFT` and `MOD_WIN` of `RegisterHotKey`.
const ALT: u32 = 1;
const CTRL: u32 = 2;
const SHIFT: u32 = 4;
const WIN: u32 = 8;

/// A global hotkey: `RegisterHotKey`'s modifiers and virtual key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: u32,
}

/// Reads `ctrl+alt+shift+g`: any of Ctrl, Alt, Shift and Win with one letter, digit or F1 to F24,
/// in any case and with spaces. `None` for anything else, and for a key that would be taken from
/// typing: a letter or digit needs Ctrl, Alt or Win, F1 to F12 any modifier.
pub fn parse_hotkey(text: &str) -> Option<Hotkey> {
    let (mut mods, mut vk) = (0, None);
    for part in text.split('+') {
        let part = part.trim().to_ascii_lowercase();
        let modifier = match part.as_str() {
            "ctrl" | "control" => CTRL,
            "alt" => ALT,
            "shift" => SHIFT,
            "win" | "super" | "meta" => WIN,
            _ => 0,
        };
        if modifier != 0 {
            mods |= modifier;
            continue;
        }
        let key = match part.as_bytes() {
            [c] if c.is_ascii_alphanumeric() => u32::from(c.to_ascii_uppercase()),
            [b'f', digits @ ..] if (1..=2).contains(&digits.len()) => {
                let n: u32 = part[1..].parse().ok().filter(|n| (1..=24).contains(n))?;
                0x70 + n - 1
            }
            _ => return None,
        };
        if vk.replace(key).is_some() {
            return None;
        }
    }
    let vk = vk?;
    let enough = match vk {
        0x70..=0x7B => mods != 0,
        0x7C.. => true,
        _ => mods & (CTRL | ALT | WIN) != 0,
    };
    enough.then_some(Hotkey { mods, vk })
}

/// What the config says now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub on: bool,
    /// The hotkey as written, trimmed; empty for none.
    pub hotkey: String,
    pub source: Source,
    pub start_on_join: bool,
    pub auto_mute: bool,
    pub auto_deafen: bool,
}

impl Settings {
    pub fn of(cfg: &Config) -> Settings {
        let table = cfg.plugins.get(PLUGIN_ID);
        let get = |key: &str| table.and_then(|t| t.get(key));
        let on = |key: &str| get(key).and_then(toml::Value::as_bool).unwrap_or(false);
        Settings {
            on: cfg.is_enabled(PLUGIN_ID),
            hotkey: get(HOTKEY)
                .map_or(Some(DEFAULT_HOTKEY), toml::Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string(),
            source: Source::of(
                get(SOURCE)
                    .map_or(Some(SOURCE_MAIN), toml::Value::as_str)
                    .unwrap_or_default(),
                get(SOURCE_NAME)
                    .and_then(toml::Value::as_str)
                    .unwrap_or_default(),
            ),
            start_on_join: on(START_ON_JOIN),
            auto_mute: on(AUTO_MUTE),
            auto_deafen: on(AUTO_DEAFEN),
        }
    }
}

/// The client's Go Live, as [`Driver`] uses it.
pub trait Client {
    /// The voice channel this client is connected to.
    fn channel(&self) -> Option<u64>;
    /// Whether you stream in `channel`.
    fn streams(&self, channel: u64) -> bool;
    /// Ends your stream; `false` when there was none.
    fn stop(&self) -> bool;
    /// Starts streaming the chosen source, or says why not.
    fn start(&self) -> Result<(), String>;
}

/// How you can silence yourself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Silence {
    Mute,
    Deafen,
}

/// The client's own mute and deafen, as [`Hush`] uses them.
pub trait Microphone {
    /// Whether you muted and whether you deafened yourself.
    fn silenced(&self) -> (bool, bool);
    /// Presses the client's button for it.
    fn toggle(&self, what: Silence);
}

/// Mutes or deafens you while you stream.
#[derive(Default)]
pub struct Hush {
    /// Whether you streamed at the last look; `None` when nobody looked.
    live: Option<bool>,
    /// Since when a stream runs that did not mute you yet.
    fresh: Option<Instant>,
    /// What this did and has to undo.
    ours: Option<Silence>,
    /// Since when a stream is gone whose mute is still to be undone.
    gone: Option<Instant>,
}

/// What [`Hush::look`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hushed {
    On(Silence),
    Off(Silence),
    /// The client did not do it.
    Refused(Silence),
}

impl Hush {
    /// Whether there is anything to look at with these settings.
    pub fn idle(&self, settings: (bool, bool)) -> bool {
        settings == (false, false) && self.ours.is_none()
    }

    /// Nobody looks from now on: a stream seen next was there before.
    pub fn rest(&mut self) {
        self.live = None;
        self.fresh = None;
    }

    /// One look: whether you stream now, with `autoMute` and `autoDeafen` as they are.
    /// `at_once`: the plugin was switched off, so what it did is undone without a wait.
    pub fn look(
        &mut self,
        mic: &dyn Microphone,
        live: bool,
        (mute, deafen): (bool, bool),
        at_once: bool,
        now: Instant,
    ) -> Option<Hushed> {
        let before = self.live.replace(live);
        if let Some(what) = self.ours {
            if !stands(mic.silenced(), what) {
                // You changed it yourself: it is yours again.
                self.ours = None;
                self.gone = None;
                return None;
            }
            if live && !at_once {
                self.gone = None;
                return None;
            }
            let since = *self.gone.get_or_insert(now);
            if !at_once && now.saturating_duration_since(since) < HUSH_ENDS {
                return None;
            }
            self.ours = None;
            self.gone = None;
            // Deafened by you on top of the mute: unmuting would undo that too.
            if what == Silence::Mute && mic.silenced().1 {
                return None;
            }
            mic.toggle(what);
            let done = !stands(mic.silenced(), what);
            return Some(if done {
                Hushed::Off(what)
            } else {
                Hushed::Refused(what)
            });
        }
        if at_once || !live {
            self.fresh = None;
            return None;
        }
        if before == Some(false) {
            self.fresh = Some(now);
        }
        if self
            .fresh
            .is_none_or(|since| now.saturating_duration_since(since) < HUSH_STARTS)
        {
            return None;
        }
        self.fresh = None;
        let (muted, deafened) = mic.silenced();
        let what = match (deafen, mute) {
            (true, _) => Silence::Deafen,
            (false, true) if !muted => Silence::Mute,
            _ => return None,
        };
        if deafened {
            return None;
        }
        mic.toggle(what);
        if !stands(mic.silenced(), what) {
            return Some(Hushed::Refused(what));
        }
        self.ours = Some(what);
        Some(Hushed::On(what))
    }
}

fn stands((muted, deafened): (bool, bool), what: Silence) -> bool {
    match what {
        Silence::Mute => muted,
        Silence::Deafen => deafened,
    }
}

/// What became of a wish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Started,
    /// The server cut the start short, so it was started once more.
    StartedAgain,
    Stopped,
    /// You are in no voice channel.
    NoVoice,
    /// The client is no longer in the channel you joined.
    Elsewhere,
    /// You stream already, or a start is still being set up.
    Already,
    Refused(String),
}

/// Decides what a wish does.
#[derive(Default)]
pub struct Driver {
    started: Option<Instant>,
    /// The channel of a start that may still be cut short, and whether its stream was seen.
    young: Option<(u64, bool)>,
}

impl Driver {
    /// The hotkey: stops your stream, else starts one.
    pub fn toggle(&mut self, client: &dyn Client, now: Instant) -> Outcome {
        let Some(channel) = client.channel() else {
            return Outcome::NoVoice;
        };
        if client.stop() {
            self.started = None;
            self.young = None;
            return Outcome::Stopped;
        }
        self.start(client, channel, now)
    }

    /// You joined `channel` a moment ago, with `startOnJoin` on.
    pub fn joined(&mut self, client: &dyn Client, channel: u64, now: Instant) -> Outcome {
        if client.channel() != Some(channel) {
            return Outcome::Elsewhere;
        }
        self.start(client, channel, now)
    }

    /// Starts once more when the stream of the last start is gone right away. The server deletes
    /// one when your voice state changes while it is set up, as when the hotkey's keys also mute
    /// you in Discord.
    pub fn look(&mut self, client: &dyn Client, now: Instant) -> Option<Outcome> {
        let (channel, seen) = self.young?;
        let young = self
            .started
            .is_some_and(|at| now.saturating_duration_since(at) < CUT_SHORT);
        if !young || client.channel() != Some(channel) {
            self.young = None;
            return None;
        }
        if client.streams(channel) {
            self.young = Some((channel, true));
            return None;
        }
        if !seen {
            return None;
        }
        self.young = None;
        Some(match client.start() {
            Ok(()) => {
                self.started = Some(now);
                Outcome::StartedAgain
            }
            Err(e) => Outcome::Refused(e),
        })
    }

    fn start(&mut self, client: &dyn Client, channel: u64, now: Instant) -> Outcome {
        let settling = self
            .started
            .is_some_and(|at| now.saturating_duration_since(at) < SETTLE);
        if settling || client.streams(channel) {
            return Outcome::Already;
        }
        match client.start() {
            Ok(()) => {
                self.started = Some(now);
                self.young = Some((channel, false));
                Outcome::Started
            }
            Err(e) => Outcome::Refused(e),
        }
    }
}

/// What to do now with a join seen at `at`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Due {
    Wait,
    Now,
    Expired,
}

fn due(at: Instant, now: Instant) -> Due {
    let age = now.saturating_duration_since(at);
    if age < JOIN_DELAY {
        Due::Wait
    } else if age < JOIN_EXPIRES {
        Due::Now
    } else {
        Due::Expired
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use win::{Parts, install, unsupported};

#[cfg(all(windows, target_arch = "x86_64"))]
mod win {
    use super::{
        Client, Driver, Due, HUSH_LOOK, Hush, Microphone, Outcome, PRESS_WAITS, Settings, Silence,
        due, parse_hotkey,
    };
    use crate::hooks::frames;
    use crate::hooks::go_live_source::{Device, Source, camera, on_desktop};
    use phoecord_i18n::Localizer;
    use phoecord_plugins::instant_screenshare::{Joins, shared_joins};
    use phoecord_sigs::locate::go_live::{
        CAMERAS, CHANNEL, CONNECTED, CONNECTION_TEXT, Cameras, DEVICE, DEVICE_NAME, GoLive,
        MICROPHONES, NO_SETTINGS, SETTINGS,
    };
    use phoecord_sigs::locate::self_mute::{DEAF, MUTE, RESULT, SelfMute};
    use phoecord_transport::config::Config;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::{Instant, SystemTime};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetMessageW, MSG, SetTimer, WM_HOTKEY, WM_TIMER,
    };

    /// How often the config is looked at, in milliseconds.
    const LOOK_EVERY: u32 = 2_000;
    /// The hotkey's id on its thread.
    const HOTKEY_ID: i32 = 1;
    /// Room for what the connection getter writes (0x3c bytes on 2.0.101989).
    const CONNECTION_WORDS: usize = 32;
    /// Room for what the device lists' getter writes (0x160 bytes on 2.0.101989).
    const MEDIA_WORDS: usize = 128;
    /// More devices, or a longer id or name, than any PC has: the lists are not what they were.
    const TOO_MANY: usize = 4096;
    /// The microphone when none is named like the camera, as the client's own click names it.
    const DEFAULT_MICROPHONE: &str = "default";

    /// A line for `loader.log`.
    type Log = fn(&str);

    type Open = unsafe extern "C-unwind" fn(usize, usize);
    type StartAs = unsafe extern "C-unwind" fn(*mut [usize; 3], u32, u32, usize, usize);
    type Get = unsafe extern "C-unwind" fn(usize) -> usize;
    type StopOwn = unsafe extern "C-unwind" fn(*const usize, usize) -> bool;
    type Connection = unsafe extern "C-unwind" fn(*mut usize, *const usize) -> usize;
    type Toggle = unsafe extern "C-unwind" fn(*mut usize, *const usize) -> usize;
    type OwnStream = unsafe extern "C-unwind" fn(*mut [usize; 3], *const usize, u64) -> usize;
    type MediaOf = unsafe extern "C-unwind" fn(*mut usize, *const usize) -> usize;
    type DropMedia = unsafe extern "C-unwind" fn(*mut usize);
    type Select = unsafe extern "C-unwind" fn(
        usize,
        *mut [usize; 3],
        *const u8,
        usize,
        usize,
        usize,
        *const u8,
        usize,
        usize,
        usize,
    );
    type Alloc = unsafe extern "C" fn(usize, usize) -> *mut u8;
    type Dealloc = unsafe extern "C" fn(*mut u8, usize, usize);

    /// The client's functions, by their addresses in this process.
    #[derive(Clone, Copy)]
    pub struct Parts {
        pub go_live: GoLive,
        /// The list and the choice of a camera, on a build that has them.
        pub cameras: Option<Cameras>,
        /// The mute and deafen toggles, on a build that has them.
        pub self_mute: Option<SelfMute>,
        /// `__rust_alloc` and `__rust_dealloc`.
        pub alloc: usize,
        pub dealloc: usize,
    }

    /// The client during one callback on its UI thread.
    struct Live {
        parts: Parts,
        window: usize,
        app: usize,
        source: Source,
    }

    /// The client's audio and video settings with its lists of devices, dropped by the client.
    struct Media {
        words: Box<[usize; MEDIA_WORDS]>,
        drop: usize,
    }

    impl Drop for Media {
        fn drop(&mut self) {
            // SAFETY: the client's own drop of what its getter wrote here, once.
            unsafe {
                std::mem::transmute::<usize, DropMedia>(self.drop)(self.words.as_mut_ptr());
            }
        }
    }

    impl Media {
        /// The address and length of the list at `at`.
        fn list(&self, at: usize) -> (usize, usize) {
            (self.words[at / 8 + 1], self.words[at / 8 + 2])
        }

        /// The devices of the list at `at`; `None` when it does not look like one.
        fn devices(&self, at: usize) -> Option<Vec<Device>> {
            let (list, len) = self.list(at);
            if len > TOO_MANY || (len > 0 && list == 0) {
                return None;
            }
            let text = |at: usize| {
                // SAFETY: a `String` of a device in the client's list, which this holds: its
                // place in the list was checked by the locator, its length is checked here.
                unsafe {
                    let [cap, ptr, len] = (at as *const [usize; 3]).read();
                    if len > cap || len > TOO_MANY || ptr == 0 {
                        return None;
                    }
                    let bytes = std::slice::from_raw_parts(ptr as *const u8, len);
                    Some(String::from_utf8_lossy(bytes).into_owned())
                }
            };
            (0..len)
                .map(|n| {
                    let device = list + n * DEVICE;
                    Some(Device {
                        id: text(device)?,
                        name: text(device + DEVICE_NAME)?,
                    })
                })
                .collect()
        }
    }

    impl Live {
        /// Runs `f` with an `Arc<VoiceState>` of our own, as the client's button does: the state
        /// stays while `f` runs, whatever it changes.
        fn with_voice<T>(&self, f: impl FnOnce(*const usize) -> T) -> T {
            // SAFETY: the client's own getters, with its app, on its UI thread. The voice global
            // is there once the client runs: its own panels read it the same way, and nothing
            // here runs before a voice state came, the user pressed the hotkey or switched the
            // plugin on. The state is an `Arc`, a pointer to its strong count.
            unsafe {
                let global =
                    std::mem::transmute::<usize, Get>(self.parts.go_live.voice_global)(self.app);
                let state =
                    std::mem::transmute::<usize, Get>(self.parts.go_live.voice_state)(global)
                        as *const usize;
                let arc = state.read();
                let strong = &*(arc as *const AtomicUsize);
                strong.fetch_add(1, Ordering::Relaxed);
                let result = f(&arc);
                // The client's global holds it too, so this is never the last one; if it ever
                // were, the state is leaked, not freed.
                strong.fetch_sub(1, Ordering::Release);
                result
            }
        }

        /// Frees an `Option<String>` the client wrote.
        fn free(&self, string: [usize; 3]) {
            let [cap, ptr, _] = string;
            if cap != 0 && cap != usize::MAX && ptr != 0 {
                // SAFETY: a `String` of the client's allocator, given to us by value.
                unsafe {
                    std::mem::transmute::<usize, Dealloc>(self.parts.dealloc)(
                        ptr as *mut u8,
                        cap,
                        1,
                    );
                }
            }
        }

        /// What the client's connection getter writes, its text freed.
        fn connection(&self) -> [usize; CONNECTION_WORDS] {
            let mut out = [0usize; CONNECTION_WORDS];
            self.with_voice(|state| {
                // SAFETY: the client's own getter; `out` is larger than what it writes.
                unsafe {
                    std::mem::transmute::<usize, Connection>(self.parts.go_live.connection)(
                        out.as_mut_ptr(),
                        state,
                    );
                }
            });
            let text = CONNECTION_TEXT / 8;
            self.free([out[text], out[text + 1], out[text + 2]]);
            out
        }

        /// `text` as a `String` of the client's allocator.
        fn string(&self, text: &str) -> Option<[usize; 3]> {
            // SAFETY: the client's `__rust_alloc`; `text` is not empty and fits the buffer.
            unsafe {
                let buf = std::mem::transmute::<usize, Alloc>(self.parts.alloc)(text.len(), 1);
                if buf.is_null() {
                    return None;
                }
                std::ptr::copy_nonoverlapping(text.as_ptr(), buf, text.len());
                Some([text.len(), buf as usize, text.len()])
            }
        }

        /// The client's lists of devices, as its own device menus ask for them.
        fn media(&self, parts: Cameras) -> Media {
            let mut words = Box::new([0usize; MEDIA_WORDS]);
            self.with_voice(|state| {
                // SAFETY: the client's own getter; `words` is larger than what it writes.
                unsafe {
                    std::mem::transmute::<usize, MediaOf>(parts.media)(words.as_mut_ptr(), state);
                }
            });
            Media {
                words,
                drop: parts.drop_media,
            }
        }

        /// Opens the client's Go Live window.
        fn open(&self) {
            // SAFETY: the client's own action, with its window and app, outside a draw, as its
            // button's listener calls it.
            unsafe {
                std::mem::transmute::<usize, Open>(self.parts.go_live.open)(self.window, self.app);
            }
        }

        /// Starts with `source` in the window [`Live::open`] opened, and closes that.
        fn start_as(&self, mut source: [usize; 3]) {
            // SAFETY: as in `open`, a tile's action. It takes the string over and does nothing
            // but free it when no window opened.
            unsafe {
                std::mem::transmute::<usize, StartAs>(self.parts.go_live.start_as)(
                    &mut source,
                    0,
                    0,
                    self.window,
                    self.app,
                );
            }
        }

        /// Starts with the camera called `name`.
        fn start_camera(&self, name: &str) -> Result<(), String> {
            let parts = self
                .parts
                .cameras
                .ok_or("a camera cannot be shared on this version of Discord yet")?;
            // Kept until the end: the choice reads the microphones in it.
            let media = self.media(parts);
            let cameras = media
                .devices(CAMERAS)
                .ok_or("Discord's list of cameras cannot be read")?;
            let device = camera(&cameras, name)?;
            let id = format!("camera:{}", device.id);
            let no_memory = "no memory for the camera's id";
            let source = self.string(&id).ok_or(no_memory)?;
            let Some(mut chosen) = self.string(&id) else {
                self.free(source);
                return Err(no_memory.into());
            };
            self.open();
            // SAFETY: the client's own getter of the window's state, with its app; the settings
            // are read where the start itself reads them.
            let settings = unsafe {
                std::mem::transmute::<usize, Get>(parts.state)(self.app)
                    .checked_add(SETTINGS)
                    .filter(|&at| at != SETTINGS && *(at as *const usize) != NO_SETTINGS)
            };
            let Some(settings) = settings else {
                self.free(source);
                self.free(chosen);
                return Err("Discord opened no Go Live window".into());
            };
            let (microphones, count) = media.list(MICROPHONES);
            // SAFETY: the client's own choice of a device, as the click on its tile calls it, on
            // the state's settings, which nothing else holds between two callbacks of the UI
            // thread. It takes `chosen` over and only reads the rest. No microphone is
            // remembered for the device, the last two arguments.
            unsafe {
                std::mem::transmute::<usize, Select>(parts.select)(
                    settings,
                    &mut chosen,
                    device.name.as_ptr(),
                    device.name.len(),
                    microphones,
                    count,
                    DEFAULT_MICROPHONE.as_ptr(),
                    DEFAULT_MICROPHONE.len(),
                    0,
                    0,
                );
            }
            self.start_as(source);
            Ok(())
        }
    }

    impl Client for Live {
        fn channel(&self) -> Option<u64> {
            let out = self.connection();
            (out[CONNECTED / 8] as u32 == 1).then_some(out[CHANNEL / 8] as u64)
        }

        fn streams(&self, channel: u64) -> bool {
            let mut key = [usize::MAX, 0, 0];
            self.with_voice(|state| {
                // SAFETY: the client's own getter; `key` is an `Option<String>`.
                unsafe {
                    std::mem::transmute::<usize, OwnStream>(self.parts.go_live.own_stream)(
                        &mut key, state, channel,
                    );
                }
            });
            self.free(key);
            key[0] != usize::MAX
        }

        fn stop(&self) -> bool {
            self.with_voice(|state| {
                // SAFETY: the client's own stop, called as its voice panel's button calls it.
                unsafe {
                    std::mem::transmute::<usize, StopOwn>(self.parts.go_live.stop_own)(
                        state, self.app,
                    )
                }
            })
        }

        fn start(&self) -> Result<(), String> {
            if let Source::Camera(name) = &self.source {
                return self.start_camera(name);
            }
            let id = on_desktop(&self.source)?;
            let source = self.string(&id).ok_or("no memory for the source's id")?;
            self.open();
            self.start_as(source);
            Ok(())
        }
    }

    /// The client with its two toggles.
    struct Mic<'a>(&'a Live, SelfMute);

    impl Microphone for Mic<'_> {
        fn silenced(&self) -> (bool, bool) {
            let out = self.0.connection();
            let flag = |at: usize| out[at / 8].to_le_bytes()[at % 8] != 0;
            (flag(MUTE), flag(DEAF))
        }

        fn toggle(&self, what: Silence) {
            let to = match what {
                Silence::Mute => self.1.mute,
                Silence::Deafen => self.1.deafen,
            };
            let mut out = [0usize; RESULT / 8];
            self.0.with_voice(|state| {
                // SAFETY: the client's own toggle with its voice state, called on its UI thread
                // outside a draw, as its account panel does; `out` is as large as its result. An
                // error in it may own memory: it is leaked, not guessed at.
                unsafe {
                    std::mem::transmute::<usize, Toggle>(to)(out.as_mut_ptr(), state);
                }
            });
        }
    }

    /// What the threads leave for the UI thread.
    #[derive(Default)]
    struct Wishes {
        /// When the hotkey was pressed.
        pressed: Mutex<Option<Instant>>,
        /// The plugin went on after Discord's start: ask the client where you are.
        look: AtomicBool,
        on: AtomicBool,
        start_on_join: AtomicBool,
        auto_mute: AtomicBool,
        auto_deafen: AtomicBool,
        source: Mutex<Source>,
    }

    /// Shows `key` of the interface's language as a toast.
    fn toast(config: &Path, key: &str, hotkey: &str) {
        let cfg = Config::load(config).unwrap_or_default();
        let tr = Localizer::new(&crate::ui::settings::language(&cfg));
        let mut args = phoecord_i18n::Args::new();
        args.set("key", hotkey.to_string());
        crate::hooks::overlay::shared()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .toast(&tr.t("instant-screenshare-title"), &tr.t_args(key, &args));
    }

    /// Tells who has the plugin on that this build cannot do it.
    pub fn unsupported(config: &Path) {
        if Config::load(config).is_ok_and(|cfg| Settings::of(&cfg).on) {
            toast(config, "instant-screenshare-unsupported", "");
        }
    }

    /// The task run after every frame.
    struct Task {
        parts: Parts,
        wishes: Arc<Wishes>,
        joins: Arc<Joins>,
        /// The driver, and the join that waits for its time.
        state: Mutex<(Driver, Option<(u64, Instant)>)>,
        /// The auto mute, and when it last looked.
        hush: Mutex<(Hush, Option<Instant>)>,
        config: PathBuf,
        log: Log,
    }

    impl Task {
        fn run(&self, app: usize, window: usize) {
            let w = &self.wishes;
            let client = Live {
                parts: self.parts,
                window,
                app,
                source: Source::default(),
            };
            if w.look.swap(false, Ordering::AcqRel) {
                self.joins.seed(client.channel());
            }
            self.hush(&client);
            let pressed = w.pressed.try_lock().ok().and_then(|mut p| p.take());
            let join = self.joins.take_join();
            // Never held over a frame inside a frame: the client may draw while it opens.
            let Ok(mut state) = self.state.try_lock() else {
                return;
            };
            let (driver, waiting) = &mut *state;
            if join.is_some() {
                *waiting = join;
            }
            let now = Instant::now();
            if !w.on.load(Ordering::Acquire) {
                *waiting = None;
                return;
            }
            if pressed.is_none() && driver.young.is_some() {
                let client = self.sourced(client);
                if let Some(outcome) = driver.look(&client, now) {
                    self.say(outcome, false, &client.source);
                }
                return;
            }
            if let Some(at) = pressed {
                if now.saturating_duration_since(at) > PRESS_WAITS {
                    (self.log)(
                        "instant_screenshare: a press was dropped, Discord drew no frame (minimized?)",
                    );
                } else {
                    *waiting = None;
                    let client = self.sourced(client);
                    self.say(driver.toggle(&client, now), false, &client.source);
                }
                return;
            }
            let Some((channel, at)) = *waiting else {
                return;
            };
            match due(at, now) {
                Due::Wait => {}
                Due::Expired => {
                    *waiting = None;
                    (self.log)(
                        "instant_screenshare: a join was dropped, Discord drew no frame (minimized?)",
                    );
                }
                Due::Now => {
                    *waiting = None;
                    if w.start_on_join.load(Ordering::Acquire) {
                        let client = self.sourced(client);
                        let outcome = driver.joined(&client, channel, now);
                        self.say(outcome, true, &client.source);
                    }
                }
            }
        }

        /// The auto mute's look, at most every [`HUSH_LOOK`], and none with both settings off.
        fn hush(&self, client: &Live) {
            let (Some(parts), Ok(mut hush)) = (self.parts.self_mute, self.hush.try_lock()) else {
                return;
            };
            let (hush, last) = &mut *hush;
            let w = &self.wishes;
            let on = w.on.load(Ordering::Acquire);
            let settings = (
                on && w.auto_mute.load(Ordering::Acquire),
                on && w.auto_deafen.load(Ordering::Acquire),
            );
            if hush.idle(settings) {
                return hush.rest();
            }
            let now = Instant::now();
            if last.is_some_and(|at| now.saturating_duration_since(at) < HUSH_LOOK) {
                return;
            }
            *last = Some(now);
            let live = client.channel().is_some_and(|c| client.streams(c));
            if let Some(did) = hush.look(&Mic(client, parts), live, settings, !on, now) {
                (self.log)(&format!("instant_screenshare: auto mute: {did:?}"));
            }
        }

        /// `client` with the source the settings name now.
        fn sourced(&self, client: Live) -> Live {
            let source = self.wishes.source.lock();
            Live {
                source: source.unwrap_or_else(PoisonError::into_inner).clone(),
                ..client
            }
        }

        fn say(&self, outcome: Outcome, by_join: bool, source: &Source) {
            let by = if by_join { "joining" } else { "hotkey" };
            (self.log)(&format!("instant_screenshare: {by}: {outcome:?}"));
            match outcome {
                Outcome::NoVoice => toast(&self.config, "instant-screenshare-no-voice", ""),
                // Nobody pressed anything: say that the screen is seen now.
                Outcome::Started if by_join => {
                    let key = if *source == Source::MainScreen {
                        "instant-screenshare-started"
                    } else {
                        "instant-screenshare-started-source"
                    };
                    toast(&self.config, key, "");
                }
                Outcome::Refused(_) => toast(&self.config, "instant-screenshare-no-source", ""),
                _ => {}
            }
        }
    }

    /// Puts the feature in: the task on the watch chain and the hotkey's thread. The plugin and
    /// its settings are followed while Discord runs.
    ///
    /// # Safety
    /// `parts` are this process's own functions, found by their locators in its image.
    pub unsafe fn install(parts: Parts, config: PathBuf, log: Log) -> bool {
        let wishes = Arc::new(Wishes::default());
        let task = Task {
            parts,
            wishes: wishes.clone(),
            joins: shared_joins(),
            state: Mutex::default(),
            hush: Mutex::default(),
            config: config.clone(),
            log,
        };
        frames::add_task(move |app, window| task.run(app, window));
        std::thread::Builder::new()
            .name("phoecord-go-live-key".into())
            .spawn(move || keys(&wishes, &config, log))
            .is_ok()
    }

    /// What tells one version of the config file from another.
    fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }

    /// The hotkey's thread: owns the registration, follows the config.
    fn keys(wishes: &Wishes, config: &Path, log: Log) {
        let mut now = Settings::default();
        let mut seen = None;
        let mut first = true;
        // The key the thread holds, and whether a refusal was said.
        let (mut held, mut refused) = (false, false);
        // SAFETY: a timer of this thread, without a window or a callback.
        unsafe { SetTimer(std::ptr::null_mut(), 0, LOOK_EVERY, None) };
        loop {
            let file = stamp(config);
            if first || file != seen {
                // A file that cannot be read keeps the settings in force.
                if let Ok(cfg) = Config::load(config) {
                    seen = file;
                    let next = Settings::of(&cfg);
                    if next != now {
                        if held {
                            // SAFETY: this thread registered it.
                            unsafe { UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID) };
                            held = false;
                        }
                        refused = false;
                        if next.on && !now.on && !first {
                            // Nothing was followed while it was off.
                            shared_joins().forget();
                            wishes.look.store(true, Ordering::Release);
                        }
                        now = next;
                        *wishes.source.lock().unwrap_or_else(PoisonError::into_inner) =
                            now.source.clone();
                        wishes
                            .start_on_join
                            .store(now.start_on_join, Ordering::Release);
                        wishes.auto_mute.store(now.auto_mute, Ordering::Release);
                        wishes.auto_deafen.store(now.auto_deafen, Ordering::Release);
                        wishes.on.store(now.on, Ordering::Release);
                    }
                }
                first = false;
            }
            if now.on && !held && !now.hotkey.is_empty() {
                // Tried again at each look: the program that has it may let it go.
                held = parse_hotkey(&now.hotkey).is_some_and(|key| {
                    // SAFETY: a hotkey of this thread, without a window.
                    unsafe {
                        RegisterHotKey(
                            std::ptr::null_mut(),
                            HOTKEY_ID,
                            key.mods | MOD_NOREPEAT,
                            key.vk,
                        ) != 0
                    }
                });
                if held {
                    log(&format!("instant_screenshare: hotkey {} on", now.hotkey));
                } else if !refused {
                    refused = true;
                    log(&format!(
                        "instant_screenshare: hotkey {} is taken or not valid",
                        now.hotkey
                    ));
                    toast(config, "instant-screenshare-hotkey", &now.hotkey);
                }
            }
            let mut msg = MSG::default();
            loop {
                // SAFETY: this thread's own queue. 0 is WM_QUIT, -1 an error: both end it, and
                // Windows gives the hotkey back with the thread.
                if unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } <= 0 {
                    return;
                }
                match msg.message {
                    WM_HOTKEY => {
                        *wishes
                            .pressed
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
                    }
                    WM_TIMER => break,
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Fake {
        channel: Cell<Option<u64>>,
        live: Cell<bool>,
        /// A start does not show at once, as in the client.
        slow: bool,
        fails: bool,
        calls: RefCell<Vec<&'static str>>,
    }

    impl Client for Fake {
        fn channel(&self) -> Option<u64> {
            self.channel.get()
        }
        fn streams(&self, _: u64) -> bool {
            self.live.get()
        }
        fn stop(&self) -> bool {
            let was = self.live.replace(false);
            if was {
                self.calls.borrow_mut().push("stop");
            }
            was
        }
        fn start(&self) -> Result<(), String> {
            if self.fails {
                return Err("no".into());
            }
            self.calls.borrow_mut().push("start");
            self.live.set(!self.slow);
            Ok(())
        }
    }

    fn in_voice() -> Fake {
        let fake = Fake::default();
        fake.channel.set(Some(5));
        fake
    }

    #[test]
    fn the_hotkey_starts_then_stops() {
        let (mut d, c, now) = (Driver::default(), in_voice(), Instant::now());
        assert_eq!(d.toggle(&c, now), Outcome::Started);
        assert_eq!(d.toggle(&c, now), Outcome::Stopped);
        assert_eq!(d.toggle(&c, now), Outcome::Started, "a stop ends the wait");
        assert_eq!(*c.calls.borrow(), ["start", "stop", "start"]);
    }

    #[test]
    fn nothing_starts_outside_a_voice_channel() {
        let (mut d, c, now) = (Driver::default(), Fake::default(), Instant::now());
        assert_eq!(d.toggle(&c, now), Outcome::NoVoice);
        assert_eq!(d.joined(&c, 5, now), Outcome::Elsewhere);
        c.channel.set(Some(6));
        assert_eq!(d.joined(&c, 5, now), Outcome::Elsewhere);
        assert!(c.calls.borrow().is_empty());
    }

    #[test]
    fn a_stream_being_set_up_is_not_started_twice() {
        let mut c = in_voice();
        c.slow = true;
        let (mut d, now) = (Driver::default(), Instant::now());
        assert_eq!(d.toggle(&c, now), Outcome::Started);
        assert_eq!(d.toggle(&c, now + SETTLE / 2), Outcome::Already);
        assert_eq!(d.joined(&c, 5, now + SETTLE / 2), Outcome::Already);
        assert_eq!(*c.calls.borrow(), ["start"]);
        // The first one never came up: a new press may try again.
        assert_eq!(d.toggle(&c, now + SETTLE), Outcome::Started);
    }

    /// The hotkey's keys also muted you in Discord, and the server deleted the stream.
    #[test]
    fn a_start_the_server_cuts_short_is_made_once_more() {
        let (mut d, c, now) = (Driver::default(), in_voice(), Instant::now());
        assert_eq!(d.toggle(&c, now), Outcome::Started);
        assert_eq!(d.look(&c, now), None);
        c.live.set(false);
        let soon = now + CUT_SHORT / 3;
        assert_eq!(d.look(&c, soon), Some(Outcome::StartedAgain));
        c.live.set(false);
        assert_eq!(d.look(&c, soon), None, "once");
        assert_eq!(*c.calls.borrow(), ["start", "start"]);
    }

    #[test]
    fn a_stream_you_ended_stays_ended() {
        let begin = || {
            let (mut d, c, now) = (Driver::default(), in_voice(), Instant::now());
            assert_eq!(d.toggle(&c, now), Outcome::Started);
            assert_eq!(d.look(&c, now), None);
            (d, c, now)
        };
        // By the hotkey.
        let (mut d, c, now) = begin();
        assert_eq!(d.toggle(&c, now), Outcome::Stopped);
        assert_eq!(d.look(&c, now), None);
        // By Discord's own button, a moment later.
        let (mut d, c, now) = begin();
        c.live.set(false);
        assert_eq!(d.look(&c, now + CUT_SHORT), None);
        assert_eq!(d.look(&c, now), None, "forgotten");
        // By leaving the channel.
        let (mut d, c, now) = begin();
        c.live.set(false);
        c.channel.set(None);
        assert_eq!(d.look(&c, now), None);
        assert_eq!(*c.calls.borrow(), ["start"]);
    }

    #[test]
    fn a_join_leaves_a_running_stream_alone() {
        let (mut d, c, now) = (Driver::default(), in_voice(), Instant::now());
        c.live.set(true);
        assert_eq!(d.joined(&c, 5, now), Outcome::Already);
        assert!(c.calls.borrow().is_empty());
        c.live.set(false);
        assert_eq!(d.joined(&c, 5, now), Outcome::Started);
    }

    #[test]
    fn a_refused_start_is_told_and_may_be_tried_again() {
        let mut c = in_voice();
        c.fails = true;
        let (mut d, now) = (Driver::default(), Instant::now());
        assert_eq!(d.toggle(&c, now), Outcome::Refused("no".into()));
        c.fails = false;
        assert_eq!(d.toggle(&c, now), Outcome::Started);
    }

    #[test]
    fn a_join_waits_a_moment_and_does_not_wait_for_ever() {
        let at = Instant::now();
        assert_eq!(due(at, at), Due::Wait);
        assert_eq!(due(at, at + JOIN_DELAY), Due::Now);
        assert_eq!(due(at, at + JOIN_EXPIRES), Due::Expired);
    }

    #[test]
    fn hotkeys_are_read_and_typing_keys_refused() {
        let key = |mods, vk| Some(Hotkey { mods, vk });
        assert_eq!(parse_hotkey(DEFAULT_HOTKEY), key(CTRL | ALT | SHIFT, 0x47));
        assert_eq!(parse_hotkey(" Win + 7 "), key(WIN, 0x37));
        assert_eq!(parse_hotkey("shift+F9"), key(SHIFT, 0x78));
        assert_eq!(parse_hotkey("f13"), key(0, 0x7C));
        assert_eq!(parse_hotkey("ctrl+f24"), key(CTRL, 0x87));
        for bad in [
            "",
            "g",
            "shift+g",
            "f9",
            "ctrl",
            "ctrl+",
            "ctrl+a+b",
            "ctrl+f25",
            "ctrl+f0",
            "ctrl+f+9",
            "ctrl+é",
            "ctrl+space",
        ] {
            assert_eq!(parse_hotkey(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_settings_are_off_until_asked_for() {
        let of = |text: &str| Settings::of(&toml::from_str(text).unwrap());
        let bare = of("");
        assert!(!bare.on && !bare.start_on_join && !bare.auto_mute && !bare.auto_deafen);
        assert_eq!(bare.hotkey, DEFAULT_HOTKEY);
        assert_eq!(bare.source, Source::MainScreen);
        let set =
            of("[plugins.instant_screenshare]\nenabled = true\nhotkey = \" \"\nstartOnJoin = true");
        assert!(set.on && set.start_on_join && set.hotkey.is_empty());
        let mute = of("[plugins.instant_screenshare]\nautoMute = true\nautoDeafen = true");
        assert!(mute.auto_mute && mute.auto_deafen);
        let source = |text: &str| of(&format!("[plugins.instant_screenshare]\n{text}")).source;
        assert_eq!(source("sourceName = 'x'"), Source::MainScreen);
        assert_eq!(
            source("source = 'title'\nsourceName = 'x'"),
            Source::Titled("x".into())
        );
        assert_eq!(source("source = 'screen2'"), Source::Screen(2));
        assert_eq!(source("source = 2"), Source::Unknown, "not the main screen");
    }

    /// The client's two flags as its buttons change them.
    #[derive(Default)]
    struct Mic {
        muted: Cell<bool>,
        deafened: Cell<bool>,
        refuses: bool,
        presses: RefCell<Vec<Silence>>,
    }

    impl Microphone for Mic {
        fn silenced(&self) -> (bool, bool) {
            (self.muted.get(), self.deafened.get())
        }
        fn toggle(&self, what: Silence) {
            self.presses.borrow_mut().push(what);
            if self.refuses {
                return;
            }
            let flag = match what {
                Silence::Mute => &self.muted,
                Silence::Deafen => &self.deafened,
            };
            flag.set(!flag.get());
        }
    }

    const MUTE: (bool, bool) = (true, false);
    const DEAFEN: (bool, bool) = (false, true);

    /// Looks a second apart, `live` each time; what was done.
    fn looks(
        hush: &mut Hush,
        mic: &Mic,
        settings: (bool, bool),
        now: &mut Instant,
        live: &[bool],
    ) -> Vec<Hushed> {
        live.iter()
            .filter_map(|&live| {
                *now += Duration::from_secs(1);
                hush.look(mic, live, settings, false, *now)
            })
            .collect()
    }

    #[test]
    fn a_stream_mutes_you_and_its_end_undoes_it() {
        for (settings, what) in [
            (MUTE, Silence::Mute),
            (DEAFEN, Silence::Deafen),
            ((true, true), Silence::Deafen),
        ] {
            let (mut h, mic, mut now) = (Hush::default(), Mic::default(), Instant::now());
            let did = looks(&mut h, &mic, settings, &mut now, &[false, true, true]);
            assert!(did.is_empty(), "the server may still be setting it up");
            let did = looks(&mut h, &mic, settings, &mut now, &[true, true]);
            assert_eq!(did, [Hushed::On(what)]);
            // A stream that comes back within a moment opens no microphone.
            assert!(looks(&mut h, &mic, settings, &mut now, &[false, false, true]).is_empty());
            let did = looks(&mut h, &mic, settings, &mut now, &[false, false, false]);
            assert_eq!(did, [Hushed::Off(what)]);
            assert_eq!(mic.silenced(), (false, false));
        }
    }

    #[test]
    fn what_you_did_yourself_is_left_alone() {
        let end = [false, false, false, false];
        // Muted before: nothing to do, nothing to undo.
        let (mut h, mic, mut now) = (Hush::default(), Mic::default(), Instant::now());
        mic.muted.set(true);
        assert!(looks(&mut h, &mic, MUTE, &mut now, &[false, true, true, true]).is_empty());
        assert!(looks(&mut h, &mic, MUTE, &mut now, &end).is_empty());
        assert!(mic.muted.get());
        // Unmuted and muted again during the stream: the mute is yours.
        let (mut h, mic, mut now) = (Hush::default(), Mic::default(), Instant::now());
        looks(&mut h, &mic, MUTE, &mut now, &[false, true, true, true]);
        mic.muted.set(false);
        assert!(looks(&mut h, &mic, MUTE, &mut now, &[true]).is_empty());
        mic.muted.set(true);
        assert!(looks(&mut h, &mic, MUTE, &mut now, &end).is_empty());
        assert!(mic.muted.get());
        // Deafened on top.
        let (mut h, mic, mut now) = (Hush::default(), Mic::default(), Instant::now());
        looks(&mut h, &mic, MUTE, &mut now, &[false, true, true, true]);
        mic.deafened.set(true);
        assert!(looks(&mut h, &mic, MUTE, &mut now, &end).is_empty());
        assert_eq!(mic.silenced(), (true, true));
        // Deafened before, with `autoDeafen`.
        let (mut h, mic, mut now) = (Hush::default(), Mic::default(), Instant::now());
        mic.deafened.set(true);
        assert!(
            looks(
                &mut h,
                &mic,
                DEAFEN,
                &mut now,
                &[false, true, true, true, false, false, false]
            )
            .is_empty()
        );
        assert!(mic.presses.borrow().is_empty());
    }

    #[test]
    fn off_it_presses_nothing_and_a_stream_already_running_is_left_alone() {
        let (mut h, mic, mut now) = (Hush::default(), Mic::default(), Instant::now());
        assert!(h.idle((false, false)));
        assert!(
            looks(
                &mut h,
                &mic,
                (false, false),
                &mut now,
                &[false, true, true, true, false]
            )
            .is_empty()
        );
        h.rest();
        assert!(
            looks(
                &mut h,
                &mic,
                MUTE,
                &mut now,
                &[true, true, true, true, false]
            )
            .is_empty()
        );
        assert!(mic.presses.borrow().is_empty());
    }

    #[test]
    fn switched_off_in_a_stream_it_undoes_its_mute_at_once() {
        let (mut h, mic, mut now) = (Hush::default(), Mic::default(), Instant::now());
        looks(&mut h, &mic, MUTE, &mut now, &[false, true, true, true]);
        assert!(!h.idle((false, false)));
        let did = h.look(&mic, true, (false, false), true, now);
        assert_eq!(did, Some(Hushed::Off(Silence::Mute)));
        assert!(h.idle((false, false)));
        assert_eq!(mic.silenced(), (false, false));
    }

    #[test]
    fn a_client_that_refuses_is_asked_once() {
        let mic = Mic {
            refuses: true,
            ..Mic::default()
        };
        let (mut h, mut now) = (Hush::default(), Instant::now());
        let did = looks(
            &mut h,
            &mic,
            MUTE,
            &mut now,
            &[false, true, true, true, true, false],
        );
        assert_eq!(did, [Hushed::Refused(Silence::Mute)]);
        assert_eq!(mic.presses.borrow().len(), 1);
    }
}
