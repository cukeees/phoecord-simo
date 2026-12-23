//! CallTimer's hover card on a voice user (task P.25), a part of the hook on the function that
//! builds a voice user's row under a voice channel ([`crate::hooks::voice_user_row`]). It is not a
//! view's render: the channel list calls it for each row. After it ran, the card
//! ([`crate::hooks::call_timer::user_card`]) goes over the element the builder wrote, which is the
//! whole of `out`.
//!
//! The row's user id is the word at `+0x48` of the struct the fifth argument points at: the
//! builder reads it there first and looks the member up by it. The third argument is a flag and,
//! when it is set, the fourth is the **guild** id (the first version took it for the user, so no
//! row ever matched: seen live on 0.1.0.2498). A card is drawn only for an id the `call_timer`
//! plugin has a join time for, so a word that is something else draws nothing.
//!
//! **Static on 0.1.0.2498** (2.5.1): the argument roles, that the card takes on the builder's
//! `out`, and whether its time moves while the pointer rests (nothing here asks for a frame).
//! With `PHOECORD_RE_VOICE_ROW=1` the hook also logs what it was called with ([`probe_line`]).

use crate::hooks::abi::Memory;
use crate::hooks::call_timer::user_card;
use crate::hooks::element::Builders;
use crate::hooks::voice_user_row::USER_AT;
use crate::ui::call_timer::Format;
use std::time::Duration;
#[cfg(all(windows, target_arch = "x86_64"))]
use {
    crate::hooks::ProcessMemory,
    crate::hooks::guard::LogFn,
    crate::hooks::voice_user_row::{Part, Row},
    std::collections::HashSet,
    std::sync::atomic::{AtomicBool, Ordering},
    std::sync::{Mutex, PoisonError},
};

/// The environment variable that turns the argument log on.
pub const PROBE_VAR: &str = "PHOECORD_RE_VOICE_ROW";
/// The words of the sixth argument's struct.
const ARG6_WORDS: usize = 5;
/// The most users the argument log names.
pub const PROBE_MAX: usize = 100;
/// The most rows logged without the probe.
#[cfg(all(windows, target_arch = "x86_64"))]
const ROW_LINES: usize = 20;

/// Draws the card over the row at `out` when `elapsed` knows the row's user.
///
/// # Safety
/// As [`user_card`]: the builders are the client's own, `out` the element the row builder has
/// just written, and this runs on the thread that built it.
pub unsafe fn decorate(
    builders: &Builders,
    mem: &dyn Memory,
    out: usize,
    user: Option<u64>,
    elapsed: impl Fn(u64) -> Option<Duration>,
    format: Format,
) {
    let Some(time) = user.and_then(elapsed) else {
        return;
    };
    // SAFETY: forwarded. A refusal leaves the row as the client drew it.
    let _ = unsafe { user_card(builders, mem, out, time, format) };
}

/// One line of the argument log: the flag, the fourth argument, the user id behind the fifth,
/// whether the plugin has seen that user in a voice channel (and which) and the sixth argument's
/// first words.
pub fn probe_line(
    mem: &dyn Memory,
    flag: usize,
    key: usize,
    arg5: usize,
    arg6: usize,
    channel: Option<u64>,
) -> String {
    let word = |at: Option<usize>| match at.and_then(|at| mem.word(at)) {
        Some(w) => format!("{w:#x}"),
        None => "?".into(),
    };
    let words: Vec<String> = (0..ARG6_WORDS)
        .map(|i| word(arg6.checked_add(8 * i)))
        .collect();
    let seen = match channel {
        Some(channel) => format!("yes channel={channel}"),
        None => "no".into(),
    };
    format!(
        "voice row probe: r8={} r9={key} arg5+0x48={} in_voice={seen} arg6=[{}]",
        flag & 0xff,
        word(arg5.checked_add(USER_AT)),
        words.join(" ")
    )
}

/// The hover card as a part of the row's hook.
#[cfg(all(windows, target_arch = "x86_64"))]
pub struct Card {
    builders: Builders,
    format: Format,
    log: LogFn,
    /// The rows already logged: (user, whether seen in voice).
    rows: Mutex<HashSet<(u64, bool)>>,
    drawn: AtomicBool,
    /// The ids already logged; `None` when the argument log is off.
    probed: Option<Mutex<HashSet<usize>>>,
}

#[cfg(all(windows, target_arch = "x86_64"))]
impl Card {
    /// # Safety
    /// `builders` (with text, styling and layout) must be the client's own functions.
    pub unsafe fn new(builders: Builders, format: Format, probe: bool, log: LogFn) -> Card {
        Card {
            builders,
            format,
            log,
            rows: Mutex::default(),
            drawn: AtomicBool::new(false),
            probed: probe.then(Mutex::default),
        }
    }

    fn probe(&self, row: &Row) {
        let Some(probed) = &self.probed else {
            return;
        };
        {
            let mut probed = probed.lock().unwrap_or_else(PoisonError::into_inner);
            if probed.len() >= PROBE_MAX || !probed.insert(row.record) {
                return;
            }
        }
        let channel = row
            .user
            .and_then(|user| phoecord_plugins::call_timer::shared_call().channel_of(user));
        (self.log)(&probe_line(
            &ProcessMemory,
            row.flag,
            row.guild,
            row.record,
            row.arg6,
            channel,
        ));
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
impl Part for Card {
    fn record(&self, row: &Row) -> Vec<(usize, u8)> {
        // Before the builder runs, which may consume what the arguments point at.
        self.probe(row);
        Vec::new()
    }

    unsafe fn after(&self, row: &Row, out: usize) {
        let user = row.user;
        if let Some(user) = user {
            // The rows of the first users, once before and once after they are seen in voice.
            let seen = phoecord_plugins::call_timer::shared_call()
                .channel_of(user)
                .is_some();
            let mut rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
            if rows.len() < ROW_LINES && rows.insert((user, seen)) {
                let yours = crate::start::observer()
                    .and_then(|e| e.shared.account.lock().ok().and_then(|a| a.user_id))
                    == Some(user);
                (self.log)(&format!(
                    "call timer: voice row built, seen in voice: {seen}, yours: {yours}"
                ));
            }
        }
        // Switched off while running: the plugin no longer hears who leaves.
        let enabled = crate::start::engine()
            .map(|e| e.cfg().is_enabled(crate::ui::call_timer::ID))
            .unwrap_or(true);
        if !enabled {
            return;
        }
        let call = phoecord_plugins::call_timer::shared_call();
        if user.and_then(|u| call.in_channel(u)).is_some()
            && !self.drawn.swap(true, Ordering::AcqRel)
        {
            (self.log)("call timer: drawing a hover card");
        }
        // SAFETY: `new`'s contract: the builders are the client's own; forwarded from the
        // caller's: the row's element has just been written to `out`, on this thread.
        unsafe {
            decorate(
                &self.builders,
                &ProcessMemory,
                out,
                user,
                |user| call.in_channel(user),
                self.format,
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;
    use std::collections::HashMap;

    const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];
    const USER: u64 = 1_315_719_335_662_190_733;

    #[derive(Default)]
    struct Words(HashMap<usize, u64>);
    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            buf.chunks_mut(8).enumerate().all(|(i, chunk)| {
                self.0.get(&(addr + i * 8)).is_some_and(|w| {
                    chunk.copy_from_slice(&w.to_le_bytes()[..chunk.len()]);
                    true
                })
            })
        }
    }

    fn run(user: Option<u64>) -> ([u64; 4], Vec<stand_in::Call>) {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        for (i, w) in ORIGINAL.into_iter().enumerate() {
            words.0.insert(at + i * 8, w);
        }
        stand_in::take();
        // SAFETY: the stand-in builders over this test's buffer.
        unsafe {
            decorate(
                &stand_in::BUILDERS,
                &words,
                at,
                user,
                |user| (user == USER).then(|| Duration::from_secs(65)),
                Format::Stopwatch,
            )
        };
        (out, stand_in::take())
    }

    #[test]
    fn the_row_of_a_user_with_a_time_gets_the_card_over_its_whole_element() {
        let (out, calls) = run(Some(USER));
        assert_ne!(out, ORIGINAL);
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, stand_in::Call::Text { text, .. } if text == "05"))
        );
    }

    #[test]
    fn nothing_is_built_without_a_known_user() {
        for user in [None, Some(USER + 1)] {
            let (out, calls) = run(user);
            assert_eq!(out, ORIGINAL, "{user:?}");
            assert!(calls.is_empty());
        }
    }

    #[test]
    fn the_argument_log_names_what_is_needed_and_marks_what_does_not_read() {
        let mut words = Words::default();
        words.0.insert(0x1000 + 0x48, 0xabc);
        words.0.insert(0x2000, 7);
        assert_eq!(
            probe_line(&words, 1, 42, 0x1000, 0x2000, Some(9)),
            "voice row probe: r8=1 r9=42 arg5+0x48=0xabc in_voice=yes channel=9 \
             arg6=[0x7 ? ? ? ?]"
        );
        assert!(probe_line(&words, 1, 42, 0, 0, None).contains("arg5+0x48=? in_voice=no"));
    }
}
