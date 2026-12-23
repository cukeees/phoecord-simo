//! The server that is open, taken from the client itself: the member list's marks
//! (ForceOwnerCrown's crown, ShowHiddenThings' timeout mark) are drawn for the server whose
//! member list is shown, and a member row gives the user, not the server.
//!
//! The server list keeps the open server to light up its entry: an `Option<GuildId>` in `Rail`
//! (`phoecord_sigs::locate::rail::open_server`, structural; `+0x6d0` on Windows Stable
//! 2.0.101321), which its entry function reads for every entry it draws. A detour on that entry
//! function reads the same two words before it calls through ([`note`]): the server list's own
//! detour when the plugin buttons under Home wrap it ([`crate::hooks::server_list`]), else one of
//! this module's own ([`prepare`]).
//!
//! It replaces the guess from the member list requests the client sends (op 14 / op 37): Discord
//! 2.0.x subscribes several servers at once and asks for nothing when a cached server is opened
//! again, so the guess went stale and the crown followed a person onto servers they do not own.
//! Nothing is guessed now: while the value is not known (the target is missed, the hook is not
//! in, the words do not read as an `Option`, or Home is open) [`current`] is `None` and the marks
//! that need a server are not drawn.

use crate::hooks::abi::Memory;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};

/// Snowflakes from 2015 on are far above this: anything below is not a server id.
const MIN_SNOWFLAKE: u64 = 1 << 32;

/// What the server list's two words say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    /// A server is open.
    Server(u64),
    /// No server: Home (direct messages) or another page.
    NoServer,
    /// The words cannot be read, or do not read as an `Option<GuildId>`: the tag word.
    Unreadable(Option<usize>),
}

/// The open server as the `Rail` at `rail` keeps it at `+field`: the tag word (0 for none, 1 for
/// a server) and the server's id after it.
pub fn read(memory: &dyn Memory, rail: usize, field: isize) -> Seen {
    let Some(at) = rail.checked_add_signed(field) else {
        return Seen::Unreadable(None);
    };
    let Some(tag) = memory.word(at) else {
        return Seen::Unreadable(None);
    };
    match tag {
        0 => Seen::NoServer,
        1 => match at.checked_add(8).and_then(|id| memory.word(id)) {
            Some(id) if id as u64 >= MIN_SNOWFLAKE => Seen::Server(id as u64),
            _ => Seen::Unreadable(Some(tag)),
        },
        other => Seen::Unreadable(Some(other)),
    }
}

/// The most lines [`Tracker::observe`] asks to log: one per change of server.
const LINES: u32 = 100;

/// The open server as last seen, and what to log when it changes.
#[derive(Debug, Default)]
pub struct Tracker {
    /// The server; 0 when none is open or it is not known.
    open: AtomicU64,
    /// Set once anything was seen.
    seen: AtomicBool,
    /// Whether the last read was unreadable, so it is said once per run of them.
    unreadable: AtomicBool,
    said: AtomicU32,
}

impl Tracker {
    /// Takes what the server list says now; the line to log when it changed.
    pub fn observe(&self, seen: Seen) -> Option<String> {
        let (open, bad) = match seen {
            Seen::Server(id) => (id, false),
            Seen::NoServer | Seen::Unreadable(_) => (0, matches!(seen, Seen::Unreadable(_))),
        };
        let first = !self.seen.swap(true, Ordering::AcqRel);
        let before = self.open.swap(open, Ordering::AcqRel);
        let was_bad = self.unreadable.swap(bad, Ordering::AcqRel);
        if !first && before == open && was_bad == bad {
            return None;
        }
        if self.said.fetch_add(1, Ordering::Relaxed) >= LINES {
            return None;
        }
        Some(match seen {
            Seen::Server(id) => format!("open server: {id}"),
            Seen::NoServer => "open server: none (Home or no server)".to_owned(),
            Seen::Unreadable(Some(tag)) => format!(
                "open server: unknown (tag {tag:#x} is not an Option); the member list's marks are \
                 hidden"
            ),
            Seen::Unreadable(None) => {
                "open server: unknown (not readable); the member list's marks are hidden".to_owned()
            }
        })
    }

    /// The server that is open; `None` when none is, or it is not known.
    pub fn current(&self) -> Option<u64> {
        Some(self.open.load(Ordering::Acquire)).filter(|&id| id != 0)
    }
}

/// Where `Rail` keeps the open server, once [`configure`]d; `isize::MIN` before.
static FIELD: AtomicIsize = AtomicIsize::new(isize::MIN);
/// Set when a detour reads it ([`watched`]).
static WATCHED: AtomicBool = AtomicBool::new(false);
static TRACKER: Tracker = Tracker {
    open: AtomicU64::new(0),
    seen: AtomicBool::new(false),
    unreadable: AtomicBool::new(false),
    said: AtomicU32::new(0),
};
static LOG: std::sync::OnceLock<crate::hooks::guard::LogFn> = std::sync::OnceLock::new();

/// Where `Rail` keeps the open server on this build, and where to log its changes. Before
/// [`note`] runs.
pub fn configure(field: isize, log: crate::hooks::guard::LogFn) {
    let _ = LOG.set(log);
    FIELD.store(field, Ordering::Release);
}

/// Marks that a detour on the entry function reads the open server: the server list's own or
/// [`prepare`]'s.
pub fn watched() {
    WATCHED.store(true, Ordering::Release);
}

/// Whether a detour reads the open server ([`watched`]).
pub fn reading() -> bool {
    WATCHED.load(Ordering::Acquire)
}

/// Reads the open server off the `Rail` at `rail`, through `memory`. Called by the entry
/// function's detour for each entry the client draws; nothing when not [`configure`]d.
pub fn note(memory: &dyn Memory, rail: usize) {
    let field = FIELD.load(Ordering::Acquire);
    if field == isize::MIN || rail == 0 {
        return;
    }
    if let Some(line) = TRACKER.observe(read(memory, rail, field))
        && let Some(log) = LOG.get()
    {
        log(&line);
    }
}

/// Servers whose member list was shown without a known owner, said once each.
static NO_OWNER: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

/// Notes that the member list of `guild` is shown but the names model has no owner for it, so no
/// crown is drawn there: the line to log, once per server (`None` after the first, or after
/// [`LINES`] servers).
pub fn owner_unknown_line(guild: u64, why: &str) -> Option<String> {
    let mut said = NO_OWNER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if said.contains(&guild) || said.len() >= LINES as usize {
        return None;
    }
    said.push(guild);
    Some(format!(
        "open server {guild}: owner unknown, no crown there ({why}); a GET /guilds/{guild} or \
         /users/@me/guilds answer through the proxy would tell it"
    ))
}

/// [`owner_unknown_line`], logged.
pub fn owner_unknown(guild: u64, why: &str) {
    if let Some(line) = owner_unknown_line(guild, why)
        && let Some(log) = LOG.get()
    {
        log(&line);
    }
}

/// The server that is open: `None` when none is, when the server list is not read on this build,
/// or when what it keeps could not be read.
pub fn current() -> Option<u64> {
    if !reading() {
        return None;
    }
    TRACKER.current()
}

#[cfg(all(feature = "dll", windows, target_arch = "x86_64"))]
pub use install::prepare;

#[cfg(all(feature = "dll", windows, target_arch = "x86_64"))]
mod install {
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The entry function: `(out, &Rail, index, a3, a4, a5, a6, a7) -> out`, as the server list's
    /// own detour passes it on.
    type EntryFn = unsafe extern "C-unwind" fn(
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) -> usize;

    static ENTRY: AtomicUsize = AtomicUsize::new(0);

    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn entry_detour(
        out: usize,
        rail: usize,
        index: usize,
        a3: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
    ) -> usize {
        // A panic here must not unwind through the client's frame.
        let _ = std::panic::catch_unwind(|| {
            super::note(&crate::hooks::detour::ProcessMemory, rail);
        });
        // SAFETY: `prepare` stored the trampoline before the detour could be installed; it has
        // the target's signature.
        let original: EntryFn = unsafe { std::mem::transmute(ENTRY.load(Ordering::Acquire)) };
        // SAFETY: the client's own call, with the arguments it made it with.
        unsafe { original(out, rail, index, a3, a4, a5, a6, a7) }
    }

    /// Prepares this module's own detour on the server list's entry function (not active until
    /// the set is installed), for when the server list's buttons do not wrap it.
    ///
    /// # Safety
    /// `entry` is the server list's entry function in this process
    /// (`phoecord_sigs::targets::OpenServer::item`), and nothing else detours it.
    pub unsafe fn prepare(set: &mut crate::hook::HookSet, entry: usize) -> Result<(), String> {
        // SAFETY: forwarded from the caller's contract; the detour has the target's signature
        // and calls the original with the same arguments.
        let hook = unsafe { set.add(entry as *const (), entry_detour as *const ()) }
            .map_err(|e| e.to_string())?;
        // Stored before the set is installed, so the detour never runs without it.
        ENTRY.store(hook.original() as usize, Ordering::Release);
        super::watched();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const VQ_DEV: u64 = 1_200_000_000_000_000_001;
    const OTHER: u64 = 1_200_000_000_000_000_002;

    /// A stand-in `Rail`: words by address.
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

    const RAIL: usize = 0x10_0000;
    const FIELD: isize = 0x6d0;

    fn rail(tag: u64, id: u64) -> Words {
        let mut w = Words::default();
        w.0.insert(RAIL + FIELD as usize, tag);
        w.0.insert(RAIL + FIELD as usize + 8, id);
        w
    }

    #[test]
    fn the_rail_says_which_server_is_open_or_that_none_is() {
        assert_eq!(read(&rail(1, VQ_DEV), RAIL, FIELD), Seen::Server(VQ_DEV));
        // Home: `None`, whatever the id word still holds.
        assert_eq!(read(&rail(0, VQ_DEV), RAIL, FIELD), Seen::NoServer);
    }

    #[test]
    fn words_that_are_no_option_of_a_server_are_unknown() {
        assert_eq!(
            read(&rail(2, VQ_DEV), RAIL, FIELD),
            Seen::Unreadable(Some(2))
        );
        assert_eq!(read(&rail(1, 7), RAIL, FIELD), Seen::Unreadable(Some(1)));
        assert_eq!(read(&Words::default(), RAIL, FIELD), Seen::Unreadable(None));
    }

    #[test]
    fn switching_servers_follows_the_rail_and_logs_each_change_once() {
        let t = Tracker::default();
        assert_eq!(t.current(), None, "nothing seen yet");
        assert_eq!(
            t.observe(Seen::Server(VQ_DEV)).as_deref(),
            Some(format!("open server: {VQ_DEV}").as_str())
        );
        assert_eq!(t.current(), Some(VQ_DEV));
        // Every entry drawn reads it again: no new line while it stays.
        assert_eq!(t.observe(Seen::Server(VQ_DEV)), None);
        // Another server, then back to a cached one: no request is sent, the rail still says so.
        assert!(t.observe(Seen::Server(OTHER)).is_some());
        assert_eq!(t.current(), Some(OTHER));
        assert!(t.observe(Seen::Server(VQ_DEV)).is_some());
        assert_eq!(t.current(), Some(VQ_DEV));
        // Home: no server, so no crown anywhere.
        assert!(t.observe(Seen::NoServer).unwrap().contains("none"));
        assert_eq!(t.current(), None);
    }

    #[test]
    fn an_unreadable_rail_hides_the_marks_instead_of_keeping_the_old_server() {
        let t = Tracker::default();
        t.observe(Seen::Server(VQ_DEV));
        assert!(t.observe(Seen::Unreadable(Some(5))).is_some());
        assert_eq!(t.current(), None);
        assert_eq!(t.observe(Seen::Unreadable(Some(5))), None, "said once");
        // Home after an unreadable run is a change worth a line.
        assert!(t.observe(Seen::NoServer).is_some());
    }

    #[test]
    fn the_log_stops_after_its_lines() {
        let t = Tracker::default();
        for i in 0..(LINES as u64 + 10) {
            let said = t.observe(Seen::Server(VQ_DEV + i % 2));
            assert_eq!(said.is_some(), i < u64::from(LINES));
        }
        // The value still follows.
        assert_eq!(t.current(), Some(VQ_DEV + 1));
    }

    #[test]
    fn a_server_without_an_owner_is_said_once() {
        let line = owner_unknown_line(VQ_DEV, "never seen").unwrap();
        assert!(line.contains(&VQ_DEV.to_string()) && line.contains("owner unknown"));
        assert_eq!(owner_unknown_line(VQ_DEV, "never seen"), None);
        assert!(owner_unknown_line(OTHER, "x").is_some());
    }

    #[test]
    fn nothing_is_open_while_no_detour_reads_the_rail() {
        // `WATCHED` is never set in the tests: the process-wide reader answers `None`.
        assert_eq!(current(), None);
    }
}
