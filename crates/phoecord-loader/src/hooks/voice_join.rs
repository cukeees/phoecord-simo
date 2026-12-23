//! VoiceChatDoubleClick (P.74): a voice channel in the sidebar joins on a second click, not the
//! first.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! The function a sidebar click reaches before the
//! client connects (`phoecord_sigs::locate::voice_join`) returns `()` and owns nothing, so a
//! detour that does not call the original cancels the join. The channel id is the argument at
//! the index the locator found (1 on Phoenix 2.0.x). A click on a channel starts a window of
//! `windowMs`; a second click on the same channel inside it runs the join, anything else is
//! dropped and, with `showHint`, a toast says to click twice.
//!
//! `[plugins.voice_chat_double_click]`: `enabled`, `windowMs` (1 to 5000, default 500) and
//! `showHint` (default false), read once when the loader starts: a change needs a client
//! restart. The hint is the in-client overlay's toast, which is drawn only when the loader runs
//! in the client's process.

use phoecord_transport::config::Config;
use std::sync::Mutex;
use std::time::Duration;

/// The plugin's table in `config.toml`.
pub const ID: &str = "voice_chat_double_click";
/// The window when `windowMs` is not set.
pub const DEFAULT_WINDOW_MS: u64 = 500;
/// The shortest and longest window.
pub const WINDOW_RANGE: (u64, u64) = (1, 5_000);

/// Whether the user switched it on.
pub fn wanted(cfg: &Config) -> bool {
    cfg.is_enabled(ID)
}

/// The double-click window: `windowMs` clamped to [`WINDOW_RANGE`].
pub fn window(cfg: &Config) -> Duration {
    let value = cfg
        .plugins
        .get(ID)
        .and_then(|t| t.get("windowMs"))
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)));
    let ms = match value {
        Some(v) if v.is_finite() => (v as u64).clamp(WINDOW_RANGE.0, WINDOW_RANGE.1),
        _ => DEFAULT_WINDOW_MS,
    };
    Duration::from_millis(ms)
}

/// Whether a single click shows the hint.
pub fn show_hint(cfg: &Config) -> bool {
    cfg.plugins
        .get(ID)
        .and_then(|t| t.get("showHint"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(false)
}

/// What to do with a click on a voice channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// The second click inside the window: join.
    Join,
    /// The first click (or one after the window, or on another channel): do not join.
    Skip,
}

/// The channel last clicked once, and when (time since a fixed start, from a monotonic clock).
#[derive(Debug, Default)]
pub struct Clicks {
    last: Option<(u64, Duration)>,
}

impl Clicks {
    pub const fn new() -> Clicks {
        Clicks { last: None }
    }

    /// Decides a click on `channel` at `now`. A second click on the same channel within `window`
    /// joins and forgets the first; any other click is remembered and skipped. A `now` before the
    /// first click never counts as a double click.
    pub fn click(&mut self, channel: u64, now: Duration, window: Duration) -> Click {
        self.click_in(channel, None, now, window)
    }

    /// Like [`Clicks::click`], knowing the channel you are connected to (`own`): a click on it
    /// joins at once (the client opens it as it does on a single click) and does not touch the
    /// click pending on another channel.
    pub fn click_in(
        &mut self,
        channel: u64,
        own: Option<u64>,
        now: Duration,
        window: Duration,
    ) -> Click {
        if own == Some(channel) {
            return Click::Join;
        }
        let double = self.last.take().is_some_and(|(last, at)| {
            last == channel && now.checked_sub(at).is_some_and(|gap| gap <= window)
        });
        if double {
            Click::Join
        } else {
            self.last = Some((channel, now));
            Click::Skip
        }
    }
}

/// The process's clicks.
#[cfg_attr(
    not(any(
        all(windows, target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64")
    )),
    allow(dead_code)
)]
static CLICKS: Mutex<Clicks> = Mutex::new(Clicks::new());

#[cfg(any(
    all(windows, target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
pub use install::prepare;

#[cfg(any(
    all(windows, target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
mod install {
    use super::{CLICKS, Click};
    use crate::hook::{HookError, HookSet};
    use phoecord_sigs::locate::voice_join::MAX_JOIN_ARGS;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{OnceLock, PoisonError};
    use std::time::{Duration, Instant};

    /// Detour slots: Phoenix 2.0.x has one join function; builds before 2.0 had two.
    pub const MAX_SLOTS: usize = 4;
    const ARGS: usize = MAX_JOIN_ARGS;

    /// A join function: five or six argument words, the channel id at [`CHANNEL_ARG`]. Forwarding
    /// six words to a five-argument join is safe.
    type JoinFn = unsafe extern "C" fn(usize, usize, usize, usize, usize, usize);

    static ORIGINALS: [AtomicUsize; MAX_SLOTS] = [const { AtomicUsize::new(0) }; MAX_SLOTS];
    static CHANNEL_ARG: AtomicUsize = AtomicUsize::new(1);
    static WINDOW_MS: AtomicU64 = AtomicU64::new(super::DEFAULT_WINDOW_MS);
    static HINT: AtomicBool = AtomicBool::new(false);
    /// Title and body of the hint toast, in the user's language.
    static HINT_TEXT: OnceLock<(String, String)> = OnceLock::new();

    fn now() -> Duration {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed()
    }

    /// Whether the join of `channel` may run now.
    fn allow(channel: u64) -> bool {
        let window = Duration::from_millis(WINDOW_MS.load(Ordering::Relaxed));
        let own = phoecord_plugins::voice_chat_double_click::own_channel();
        let click = CLICKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .click_in(channel, own, now(), window);
        if click == Click::Skip
            && HINT.load(Ordering::Relaxed)
            && let Some((title, body)) = HINT_TEXT.get()
        {
            crate::hooks::overlay::shared()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .toast(title, body);
        }
        click == Click::Join
    }

    fn run_join(slot: usize, args: [usize; ARGS]) {
        let channel = args[CHANNEL_ARG.load(Ordering::Relaxed)] as u64;
        // A panic must not unwind into the client: let the join through.
        let go = std::panic::catch_unwind(|| allow(channel)).unwrap_or(true);
        if !go {
            return;
        }
        let original = ORIGINALS[slot].load(Ordering::Acquire);
        if original == 0 {
            return;
        }
        let [a0, a1, a2, a3, a4, a5] = args;
        // SAFETY: `original` is the trampoline `prepare` stored for this slot before the hook
        // was installed; it runs the join with the client's own arguments.
        unsafe {
            let original: JoinFn = std::mem::transmute(original);
            original(a0, a1, a2, a3, a4, a5);
        }
    }

    macro_rules! detours {
        ($($join:ident => $slot:expr),+ $(,)?) => {
            $(
                extern "C" fn $join(a0: usize, a1: usize, a2: usize, a3: usize, a4: usize, a5: usize) {
                    run_join($slot, [a0, a1, a2, a3, a4, a5]);
                }
            )+
            const DETOURS: [JoinFn; MAX_SLOTS] = [$($join as JoinFn,)+];
        };
    }

    detours! {
        join_0 => 0,
        join_1 => 1,
        join_2 => 2,
        join_3 => 3,
    }

    /// Prepares a detour over each join function at `targets` (absolute addresses), the channel
    /// id being the argument `channel_arg`.
    ///
    /// # Safety
    /// Every target must be the entry of a join function located by
    /// `phoecord_sigs::locate::voice_join`, with enough relocatable bytes at its start, taking at
    /// most six argument words with the channel id at `channel_arg`.
    pub unsafe fn prepare(
        set: &mut HookSet,
        targets: &[usize],
        channel_arg: usize,
        window: Duration,
        hint: Option<(String, String)>,
    ) -> Result<(), HookError> {
        assert!(targets.len() <= MAX_SLOTS && channel_arg < ARGS);
        CHANNEL_ARG.store(channel_arg, Ordering::Relaxed);
        WINDOW_MS.store(window.as_millis() as u64, Ordering::Relaxed);
        if let Some(text) = hint {
            let _ = HINT_TEXT.set(text);
            HINT.store(true, Ordering::Relaxed);
        }
        for (slot, &target) in targets.iter().enumerate() {
            // SAFETY: forwarded from the caller's contract; each detour takes the six argument
            // words and runs the original with all of them.
            let hook = unsafe { set.add(target as *const (), DETOURS[slot] as *const ()) }?;
            ORIGINALS[slot].store(hook.original() as usize, Ordering::Release);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn config(text: &str) -> Config {
        // Tests run in parallel: each call needs its own directory.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "phoecord-voice-join-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        std::fs::write(&file, text).unwrap();
        let cfg = Config::load(&file).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        cfg
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn off_by_default_and_on_when_enabled() {
        assert!(!wanted(&Config::default()));
        assert!(wanted(&config(
            "[plugins.voice_chat_double_click]\nenabled = true"
        )));
    }

    #[test]
    fn the_window_defaults_to_half_a_second_and_is_clamped() {
        let w = |extra: &str| {
            window(&config(&format!(
                "[plugins.voice_chat_double_click]\nenabled = true\n{extra}"
            )))
        };
        assert_eq!(w(""), ms(500));
        assert_eq!(w("windowMs = 300"), ms(300));
        assert_eq!(w("windowMs = 250.5"), ms(250));
        assert_eq!(w("windowMs = 0"), ms(1));
        assert_eq!(w("windowMs = 99999"), ms(5000));
        assert_eq!(w("windowMs = \"x\""), ms(500));
    }

    #[test]
    fn the_hint_is_off_unless_asked_for() {
        assert!(!show_hint(&Config::default()));
        assert!(show_hint(&config(
            "[plugins.voice_chat_double_click]\nshowHint = true"
        )));
    }

    #[test]
    fn a_single_click_is_skipped_and_a_second_inside_the_window_joins() {
        let mut c = Clicks::new();
        assert_eq!(c.click(7, ms(1000), ms(500)), Click::Skip);
        assert_eq!(c.click(7, ms(1400), ms(500)), Click::Join);
        // The pair is used up: the next click starts again.
        assert_eq!(c.click(7, ms(1450), ms(500)), Click::Skip);
    }

    #[test]
    fn a_late_second_click_or_another_channel_does_not_join() {
        let mut c = Clicks::new();
        assert_eq!(c.click(7, ms(0), ms(500)), Click::Skip);
        assert_eq!(c.click(7, ms(501), ms(500)), Click::Skip);
        assert_eq!(c.click(8, ms(600), ms(500)), Click::Skip);
        assert_eq!(c.click(7, ms(700), ms(500)), Click::Skip);
        // Exactly on the edge still counts.
        assert_eq!(c.click(7, ms(1200), ms(500)), Click::Join);
    }

    #[test]
    fn a_single_click_on_the_channel_you_are_in_joins_at_once() {
        let mut c = Clicks::new();
        assert_eq!(c.click_in(7, Some(7), ms(0), ms(500)), Click::Join);
        // Another channel still needs two clicks, and the own one in between does not spoil them.
        assert_eq!(c.click_in(8, Some(7), ms(10), ms(500)), Click::Skip);
        assert_eq!(c.click_in(7, Some(7), ms(20), ms(500)), Click::Join);
        assert_eq!(c.click_in(8, Some(7), ms(30), ms(500)), Click::Join);
        // Not connected: every channel needs two clicks.
        assert_eq!(c.click_in(7, None, ms(1000), ms(500)), Click::Skip);
    }

    #[test]
    fn a_clock_that_runs_back_never_joins() {
        let mut c = Clicks::new();
        assert_eq!(c.click(7, ms(5000), ms(500)), Click::Skip);
        assert_eq!(c.click(7, ms(100), ms(500)), Click::Skip);
    }
}
