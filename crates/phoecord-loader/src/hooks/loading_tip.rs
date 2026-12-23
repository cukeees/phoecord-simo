//! LoadingQuotes (P.78): the user's quotes in place of the tip on the connecting screen.
//!
//! While Phoenix connects it draws "Did you know" and a tip, which it asks
//! `pick(out: *mut Tip, index)` for (`phoecord_sigs::locate::loading_tip`), again each time it
//! draws the screen. The detour writes a plain tip with one of the quotes and does not call the
//! original; without a quote for that tip (none set, the plugin off, or one of Discord's own by
//! `enableDiscordPresetQuotes`) the original answers.
//!
//! The text is a `SharedString` in its `&'static str` form, which the client copies and never
//! frees; the quotes are interned, so they stay valid after an edit.
//!
//! Windows x64. `[plugins.loading_quotes]`, off by default: `enabled` is read when the client
//! starts, the settings again after each edit of the settings page.

use crate::hooks::element::{SharedString, intern};
use phoecord_plugins::loading_quotes::{self, DEFAULT_DELIMITER, DELIMITER, PRESETS, QUOTES};
use phoecord_sigs::locate::loading_tip::{PLAIN, TEXT_AT, TIP_SIZE};
use phoecord_transport::config::Config;
use std::hash::{BuildHasher, RandomState};
use std::sync::{LazyLock, PoisonError, RwLock};

/// LoadingQuotes' table in `config.toml`.
pub const ID: &str = loading_quotes::PLUGIN_ID;

/// What the screen shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Lines {
    quotes: Vec<&'static str>,
    /// Whether Discord's own tips are in the draw.
    presets: bool,
}

static LINES: RwLock<Lines> = RwLock::new(Lines {
    quotes: Vec::new(),
    presets: false,
});
/// Another order of quotes at each start.
static SEED: LazyLock<u64> = LazyLock::new(|| RandomState::new().hash_one(0));

/// The lines `config` asks for; none with the plugin off.
fn lines_in(config: &Config) -> Lines {
    if !config.is_enabled(ID) {
        return Lines::default();
    }
    let table = config.plugins.get(ID);
    let text = |key: &str| table.and_then(|t| t.get(key)).and_then(|v| v.as_str());
    let quotes = loading_quotes::quotes(
        text(QUOTES).unwrap_or_default(),
        text(DELIMITER).unwrap_or(DEFAULT_DELIMITER),
    );
    Lines {
        quotes: quotes.iter().filter_map(|quote| intern(quote)).collect(),
        presets: table
            .and_then(|t| t.get(PRESETS))
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    }
}

/// Takes the settings of `config`: at start and after an edit on the settings page.
pub fn apply(config: &Config) {
    let lines = lines_in(config);
    *LINES.write().unwrap_or_else(PoisonError::into_inner) = lines;
}

/// The quote for the client's tip `index`, one of `count`; `None` for the client's own.
#[cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]
fn quote(index: usize, count: usize) -> Option<&'static str> {
    // The screen is being drawn: an edit in progress is not waited for.
    let lines = LINES.try_read().ok()?;
    let presets = if lines.presets { count } else { 0 };
    let at = loading_quotes::pick(*SEED, index as u64, lines.quotes.len(), presets)?;
    lines.quotes.get(at).copied()
}

/// A tip that is only a text, as the client writes one.
#[repr(C)]
#[cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]
struct Tip {
    tag: u64,
    text: SharedString,
}

const _: () = {
    assert!(size_of::<Tip>() == TIP_SIZE);
    assert!(std::mem::offset_of!(Tip, text) == TEXT_AT);
};

#[cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]
impl Tip {
    fn of(quote: &'static str) -> Tip {
        Tip {
            tag: PLAIN,
            text: SharedString::of(quote),
        }
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::prepare_configured;

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{ID, LINES, Tip};
    use crate::hook::HookSet;
    use crate::log::Logger;
    use phoecord_transport::config::Config;
    use std::panic::{self, AssertUnwindSafe};
    use std::sync::{OnceLock, PoisonError};

    /// `pick(out, index) -> out`.
    type PickFn = unsafe extern "C-unwind" fn(*mut Tip, usize) -> usize;

    struct State {
        original: usize,
        count: usize,
    }

    static STATE: OnceLock<State> = OnceLock::new();

    /// Prepares the detour in `set` when `config` switches the plugin on, from the structural
    /// `loading_tip` target of the client at `base`, and takes the settings. Logs why not;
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
        if !config.is_enabled(ID) || crate::hooks::skip::skipped("loading_tip") {
            return None;
        }
        let found = match crate::structural::current().map(|s| &s.targets.loading_tip) {
            Some(Ok(found)) => *found,
            Some(Err(e)) => {
                log.log(&format!("{ID}: off ({e})"));
                return None;
            }
            None => {
                log.log(&format!("{ID}: off (no structural locators on this build)"));
                return None;
            }
        };
        super::apply(config);
        // SAFETY: the unique match of its locator in this image, which also read there what the
        // function takes and writes.
        let hook = unsafe {
            set.add(
                (base + found.pick) as *const (),
                pick as PickFn as *const (),
            )
        };
        let hook = match hook {
            Ok(hook) => hook,
            Err(e) => {
                log.log(&format!("{ID}: not installed ({e})"));
                return None;
            }
        };
        let _ = STATE.set(State {
            original: hook.original() as usize,
            count: found.count,
        });
        let lines = LINES.read().unwrap_or_else(PoisonError::into_inner);
        Some(format!(
            "{ID}: on (tips rva {:#x}, {} of Discord's{}, {} quotes)",
            found.pick,
            found.count,
            if lines.presets { " kept" } else { "" },
            lines.quotes.len()
        ))
    }

    unsafe extern "C-unwind" fn pick(out: *mut Tip, index: usize) -> usize {
        let Some(state) = STATE.get() else {
            // Not reachable: set before the hook is installed. The caller needs a tip.
            // SAFETY: as below.
            unsafe { out.write(Tip::of("")) };
            return out as usize;
        };
        // Nothing may unwind into the client; without an answer its own tip is shown.
        let quote = panic::catch_unwind(AssertUnwindSafe(|| super::quote(index, state.count)));
        if let Ok(Some(quote)) = quote {
            // SAFETY: the client passes room for the tip on its stack, not written yet; the
            // locator checked the layout.
            unsafe { out.write(Tip::of(quote)) };
            return out as usize;
        }
        // SAFETY: stored by `prepare_configured` before the hook was installed; the client's own
        // arguments.
        unsafe {
            let original: PickFn = std::mem::transmute(state.original);
            original(out, index)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn the_settings_give_the_lines() {
        let off = config("[plugins.loading_quotes]\nadditionalQuotes = \"a|b\"");
        assert_eq!(lines_in(&off), Lines::default());
        let on = config(
            "[plugins.loading_quotes]\nenabled = true\nadditionalQuotes = \"a, b; c\"\n\
             additionalQuotesDelimiter = \";\"\nenableDiscordPresetQuotes = true",
        );
        assert_eq!(
            lines_in(&on),
            Lines {
                quotes: vec!["a, b", "c"],
                presets: true
            }
        );
        let bare = config("[plugins.loading_quotes]\nenabled = true");
        assert_eq!(lines_in(&bare), Lines::default());
    }

    /// The one test that sets the process's lines.
    #[test]
    fn an_edit_changes_the_quote_and_switching_off_gives_discords_tips_back() {
        apply(&config(
            "[plugins.loading_quotes]\nenabled = true\nadditionalQuotes = \"only this\"",
        ));
        assert_eq!(quote(3, 58), Some("only this"));
        assert_eq!(quote(usize::MAX, 58), Some("only this"));
        apply(&config(
            "[plugins.loading_quotes]\nenabled = false\nadditionalQuotes = \"only this\"",
        ));
        assert_eq!(quote(3, 58), None);
    }

    #[test]
    fn a_tip_is_a_plain_static_text() {
        let tip = Tip::of("hi");
        // SAFETY: four initialised words, checked above to be the whole of it.
        let words: [usize; 4] = unsafe { std::mem::transmute(tip) };
        assert_eq!(words[0], 0);
        assert_eq!(words[1], 0x18);
        assert_eq!(words[3], 2);
    }
}
