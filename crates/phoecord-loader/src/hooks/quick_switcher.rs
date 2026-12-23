//! QuickSwitcherFilter (P.108): people who are no friends of yours go last in the quick switcher
//! (Ctrl+K), or are left out.
//!
//! The client's search hands back the typed text without its prefix, the ranked rows and the
//! prefix (`phoecord_sigs::locate::quick_switcher`). The detour lets it run and changes the rows
//! before its caller sees them, so the window draws, selects in and steps through the changed
//! list. Without a prefix the search takes the best few rows of each kind apart, so servers and
//! channels are in the list whoever is above them; the filter only has to order it.
//!
//! What stays in its place ([`Row::wanted`]): every row that is no person, a person with a direct
//! message (the row carries its channel) and a friend
//! (`phoecord_plugins::quick_switcher_filter::Friends`). The others follow in their own order, or
//! with `others = hide` are cut off the end of the `Vec` and dropped by the client's own function.
//!
//! The list is left alone when nothing is typed (the recent channels), when a prefix asks for one
//! kind (`@name`: people), when it holds a heading, and while the friends are not known.
//! Everything read is checked first; the first thing that is not as the locator said turns the
//! hook off for this run, with a line in the log.
//!
//! Windows x64. `[plugins.quick_switcher_filter]`, off by default: `enabled` is read when the
//! client starts, `others` again after each edit of the settings page.

#![cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]

use crate::hooks::abi::Memory;
use phoecord_plugins::quick_switcher_filter::{self, OTHERS, Others};
use phoecord_sigs::locate::quick_switcher::QuickSwitcher;
use phoecord_transport::config::Config;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};

/// QuickSwitcherFilter's table in `config.toml`.
pub const ID: &str = quick_switcher_filter::PLUGIN_ID;

/// More rows than the search ever gives (100 a kind) are no list.
const MAX_ROWS: usize = 2_000;
/// Kinds a row may have; the client has 8.
const MAX_KIND: u8 = 32;

const OFF: u8 = 0;
const LOWER: u8 = 1;
const HIDE: u8 = 2;
static MODE: AtomicU8 = AtomicU8::new(OFF);

fn mode_in(config: &Config) -> u8 {
    if !config.is_enabled(ID) {
        return OFF;
    }
    let value = config.plugins.get(ID).and_then(|table| table.get(OTHERS));
    match Others::parse(value.and_then(|v| v.as_str())) {
        Others::Lower => LOWER,
        Others::Hide => HIDE,
    }
}

/// Takes the settings of `config`: at start and after an edit on the settings page.
pub fn apply(config: &Config) {
    MODE.store(mode_in(config), Ordering::Relaxed);
}

/// What the filter reads of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Row {
    kind: u8,
    /// It has a channel of its own: for a person, a direct message.
    channel: bool,
    /// The person, for a person's row.
    user: Option<u64>,
}

impl Row {
    /// Whether it keeps its place.
    fn wanted(self, is_friend: &dyn Fn(u64) -> bool) -> bool {
        self.channel || self.user.is_none_or(is_friend)
    }
}

/// The rows of a finished search, read and checked.
#[derive(Debug, PartialEq, Eq)]
struct List {
    /// The first row's address.
    at: usize,
    rows: Vec<Row>,
}

/// Reads the result at `out`: `Ok(None)` for a list that is not to be touched, `Err` when it is
/// not what the locator described.
fn read(mem: &dyn Memory, out: usize, at: &QuickSwitcher) -> Result<Option<List>, String> {
    let word = |addr: usize| mem.word(addr).ok_or_else(|| "unreadable".to_owned());
    let byte = |addr: usize| {
        let mut b = [0u8];
        mem.read(addr, &mut b)
            .then_some(b[0])
            .ok_or_else(|| "unreadable".to_owned())
    };
    if byte(out + at.prefix)? != at.no_prefix || word(out + at.query_len)? == 0 {
        return Ok(None);
    }
    let (cap, first, len) = (
        word(out + at.rows)?,
        word(out + at.rows + 8)?,
        word(out + at.rows + 16)?,
    );
    if len == 0 {
        return Ok(None);
    }
    if len > cap || len > MAX_ROWS || first == 0 || !first.is_multiple_of(8) {
        return Err(format!("the rows are no list ({len} of {cap})"));
    }
    let mut rows = Vec::with_capacity(len);
    for n in 0..len {
        let row = first + n * at.row_size;
        let kind = byte(row + at.kind)?;
        let channel = match word(row + at.channel)? {
            tag @ (0 | 1) => tag == 1,
            // A heading: not a search's list, and its other fields are not a row's.
            _ => return Ok(None),
        };
        if kind >= MAX_KIND {
            return Err(format!("a row of kind {kind}"));
        }
        let user = if kind == at.user {
            if word(row + at.user_id)? != 1 {
                return Err("a person's row without a person".to_owned());
            }
            Some(word(row + at.user_id + 8)? as u64)
        } else {
            None
        };
        rows.push(Row {
            kind,
            channel,
            user,
        });
    }
    Ok(Some(List { at: first, rows }))
}

/// The new order of `rows`, as indices: the wanted ones, then the others, each in their own
/// order; and how many are wanted.
fn order(rows: &[Row], is_friend: &dyn Fn(u64) -> bool) -> (Vec<usize>, usize) {
    let (mut order, others): (Vec<_>, Vec<_>) =
        (0..rows.len()).partition(|&n| rows[n].wanted(is_friend));
    let wanted = order.len();
    order.extend(others);
    (order, wanted)
}

/// Puts the `size`-byte rows at `first` in `order`.
///
/// # Safety
/// `first` points to `order.len()` rows this thread may write, and `order` names each index below
/// that once.
unsafe fn reorder(first: *mut u8, size: usize, order: &[usize]) {
    let mut moved = vec![0u8; order.len() * size];
    for (to, &from) in order.iter().enumerate() {
        // SAFETY: both are whole rows of their buffers; the buffers are apart.
        unsafe {
            std::ptr::copy_nonoverlapping(
                first.add(from * size),
                moved.as_mut_ptr().add(to * size),
                size,
            );
        }
    }
    // SAFETY: as above. Every row was copied out once, so each is back once.
    unsafe { std::ptr::copy_nonoverlapping(moved.as_ptr(), first, moved.len()) };
}

/// What a list held and what became of it, for the log: numbers only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Seen {
    /// Rows of each kind.
    kinds: BTreeMap<u8, usize>,
    with_dm: usize,
    friends: usize,
    others: usize,
    /// Whether an other stood above a wanted row, or was taken out.
    changed: bool,
}

impl fmt::Display for Seen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kinds = self.kinds.iter().map(|(kind, n)| format!("{kind}: {n}"));
        write!(
            f,
            "rows by kind {{{}}}, people: {} with a DM, {} friends without one, {} others{}",
            kinds.collect::<Vec<_>>().join(", "),
            self.with_dm,
            self.friends,
            self.others,
            if self.changed {
                ""
            } else {
                ", nothing to change"
            }
        )
    }
}

/// Filters the result at `out`; `None` when it was left alone. `drop_row` frees one row.
///
/// # Safety
/// `out` is the result the client's search has just written, not yet seen by anyone else, and
/// `at` the layout read from the same build. `drop_row` drops a row of that build in place.
unsafe fn filter(
    mem: &dyn Memory,
    out: usize,
    at: &QuickSwitcher,
    hide: bool,
    is_friend: &dyn Fn(u64) -> bool,
    drop_row: &dyn Fn(*mut u8),
) -> Result<Option<Seen>, String> {
    let Some(list) = read(mem, out, at)? else {
        return Ok(None);
    };
    let mut seen = Seen::default();
    for row in &list.rows {
        *seen.kinds.entry(row.kind).or_default() += 1;
        match row.user {
            Some(_) if row.channel => seen.with_dm += 1,
            Some(user) if is_friend(user) => seen.friends += 1,
            Some(_) => seen.others += 1,
            None => {}
        }
    }
    let (order, wanted) = order(&list.rows, is_friend);
    let first = list.at as *mut u8;
    if !order.is_sorted() {
        // SAFETY: `read` checked the `Vec`; the caller's contract makes it ours to change.
        unsafe { reorder(first, at.row_size, &order) };
        seen.changed = true;
    }
    if hide && wanted < order.len() {
        // SAFETY: the `Vec`'s length, read above. It is shortened before the rows are dropped,
        // so none is dropped twice.
        unsafe {
            ((out + at.rows + 16) as *mut usize).write(wanted);
            for n in wanted..order.len() {
                drop_row(first.add(n * at.row_size));
            }
        }
        seen.changed = true;
    }
    Ok(Some(seen))
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::prepare_configured;

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{HIDE, ID, MODE, OFF, Seen};
    use crate::hook::HookSet;
    use crate::hooks::ProcessMemory;
    use crate::log::Logger;
    use phoecord_plugins::quick_switcher_filter::{Friends, shared_friends};
    use phoecord_sigs::locate::quick_switcher::QuickSwitcher;
    use phoecord_transport::config::Config;
    use std::panic::{self, AssertUnwindSafe};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, OnceLock};

    /// `search(out, client, text, text_len, ..) -> out`: seven arguments on the builds read, three
    /// of them on the stack. Three more stack words are passed on as they are, so one argument
    /// more in a later build still arrives.
    type SearchFn = unsafe extern "C-unwind" fn(
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) -> usize;
    type DropFn = unsafe extern "C-unwind" fn(*mut u8);

    struct State {
        original: usize,
        drop_row: usize,
        at: QuickSwitcher,
        friends: Arc<Friends>,
        /// Something was not as the locator said: nothing is changed any more.
        broken: AtomicBool,
        /// One line each: a list while no friends are known, the first list, the first change.
        waited: AtomicBool,
        listed: AtomicBool,
        changed: AtomicBool,
    }

    static STATE: OnceLock<State> = OnceLock::new();

    /// Prepares the detour in `set` when `config` switches the plugin on, from the structural
    /// `quick_switcher` target of the client at `base`, and takes the settings. Logs why not;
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
        if !config.is_enabled(ID) || crate::hooks::skip::skipped("quick_switcher") {
            return None;
        }
        let at = match crate::structural::current().map(|s| &s.targets.quick_switcher) {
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
        // function writes.
        let hook = unsafe {
            set.add(
                (base + at.search) as *const (),
                search as SearchFn as *const (),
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
            drop_row: base + at.drop_row,
            at,
            friends: shared_friends(),
            broken: AtomicBool::new(false),
            waited: AtomicBool::new(false),
            listed: AtomicBool::new(false),
            changed: AtomicBool::new(false),
        });
        Some(format!(
            "{ID}: on (search rva {:#x}, rows of {:#x} bytes; others: {})",
            at.search,
            at.row_size,
            if MODE.load(Ordering::Relaxed) == HIDE {
                "hidden"
            } else {
                "last"
            }
        ))
    }

    fn say(line: &str) {
        Logger::from_env().log(&format!("{ID}: {line}"));
    }

    fn after(state: &State, out: usize) {
        let mode = MODE.load(Ordering::Relaxed);
        if mode == OFF || state.broken.load(Ordering::Relaxed) {
            return;
        }
        if !state.friends.known() {
            if !state.waited.swap(true, Ordering::Relaxed) {
                say("your friends are not known yet, the list stays as Discord made it");
            }
            return;
        }
        let drop_row = |row: *mut u8| {
            // SAFETY: the client's own drop of a row that is no heading, on a row just taken off
            // the end of the list, on the thread that made it.
            unsafe {
                let drop_row: DropFn = std::mem::transmute(state.drop_row);
                drop_row(row);
            }
        };
        // SAFETY: the search has just returned with its result in `out`, its caller's frame.
        let seen = unsafe {
            super::filter(
                &ProcessMemory,
                out,
                &state.at,
                mode == HIDE,
                &|user| state.friends.is_friend(user),
                &drop_row,
            )
        };
        match seen {
            Ok(None) => {}
            Ok(Some(seen)) => tell(state, &seen, mode == HIDE),
            Err(e) => {
                state.broken.store(true, Ordering::Relaxed);
                say(&format!("off for this run ({e})"));
            }
        }
    }

    fn tell(state: &State, seen: &Seen, hide: bool) {
        if !state.listed.swap(true, Ordering::Relaxed) {
            say(&format!("first list: {seen}"));
        }
        if seen.changed && !state.changed.swap(true, Ordering::Relaxed) {
            let what = if hide { "taken out" } else { "put last" };
            say(&format!("first change: {} others {what}", seen.others));
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn search(
        out: usize,
        client: usize,
        text: usize,
        len: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
        a8: usize,
        a9: usize,
    ) -> usize {
        let Some(state) = STATE.get() else {
            // Not reachable: set before the hook is installed. There is no result to give back.
            std::process::abort();
        };
        // SAFETY: stored by `prepare_configured` before the hook was installed; the client's own
        // arguments.
        let returned = unsafe {
            let original: SearchFn = std::mem::transmute(state.original);
            original(out, client, text, len, a4, a5, a6, a7, a8, a9)
        };
        // Nothing may unwind into the client; its list is whole at every step.
        if panic::catch_unwind(AssertUnwindSafe(|| after(state, out))).is_err() {
            state.broken.store(true, Ordering::Relaxed);
        }
        returned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const SIZE: usize = 0x40;
    const AT: QuickSwitcher = QuickSwitcher {
        search: 0,
        drop_row: 0,
        query_len: 0x10,
        rows: 0x18,
        prefix: 0x30,
        no_prefix: 0xff,
        row_size: SIZE,
        kind: 0x39,
        user: 0,
        channel: 0,
        user_id: 0x20,
    };
    const SERVER: u8 = 4;
    const FRIEND: u64 = 100;

    /// Reads this test's own buffers.
    struct Here;

    impl Memory for Here {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            // SAFETY: the tests only name addresses in buffers they hold.
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len());
            }
            true
        }
    }

    /// A row that says what it is, with a mark in its last byte to tell it apart.
    fn row(kind: u8, channel: u64, user: Option<u64>, mark: u8) -> [u64; SIZE / 8] {
        let mut row = [0u64; SIZE / 8];
        row[0] = channel;
        if let Some(user) = user {
            row[4] = 1;
            row[5] = user;
        }
        row[7] = u64::from(kind) << 8 | u64::from(mark) << 56;
        row
    }

    fn person(user: u64, mark: u8) -> [u64; SIZE / 8] {
        row(AT.user, 0, Some(user), mark)
    }

    fn server(mark: u8) -> [u64; SIZE / 8] {
        row(SERVER, 0, None, mark)
    }

    type Ran = (Result<Option<Seen>, String>, Vec<u8>, Vec<u8>);

    /// Runs the filter over a result: what it said, the marks of the list left, and of the rows
    /// dropped.
    fn run(hide: bool, prefix: u8, typed: usize, rows: &[[u64; SIZE / 8]]) -> Ran {
        let mut buffer = rows.concat();
        let mut out = [0usize; 7];
        out[2] = typed;
        out[3] = rows.len();
        out[4] = buffer.as_mut_ptr() as usize;
        out[5] = rows.len();
        out[6] = usize::from(prefix);
        let mark = |row: *const u8| {
            // SAFETY: a whole row of `buffer`.
            unsafe { row.add(SIZE - 1).read() }
        };
        let dropped = RefCell::new(Vec::new());
        // SAFETY: `out` is laid out as `AT` says and owned here, its rows included.
        let said = unsafe {
            filter(
                &Here,
                out.as_mut_ptr() as usize,
                &AT,
                hide,
                &|user| user == FRIEND,
                &|row| dropped.borrow_mut().push(mark(row)),
            )
        };
        let left = (0..out[5])
            // SAFETY: the list never gets longer than `buffer`.
            .map(|n| mark(unsafe { buffer.as_ptr().cast::<u8>().add(n * SIZE) }))
            .collect();
        (said, left, dropped.into_inner())
    }

    fn mixed() -> Vec<[u64; SIZE / 8]> {
        vec![
            person(1, 1),
            server(2),
            person(FRIEND, 3),
            person(2, 4),
            // Someone with a direct message, then a channel.
            row(AT.user, 1, Some(3), 5),
            row(2, 1, None, 6),
        ]
    }

    #[test]
    fn others_go_last_in_their_order() {
        let (said, left, dropped) = run(false, 0xff, 3, &mixed());
        assert_eq!(left, [2, 3, 5, 6, 1, 4]);
        assert!(dropped.is_empty());
        let said = said.unwrap().unwrap();
        assert_eq!(
            (said.with_dm, said.friends, said.others, said.changed),
            (1, 1, 2, true)
        );
        assert_eq!(
            said.to_string(),
            "rows by kind {0: 4, 2: 1, 4: 1}, people: 1 with a DM, 1 friends without one, 2 others"
        );
    }

    #[test]
    fn hidden_others_are_cut_off_and_dropped_once() {
        let (said, left, dropped) = run(true, 0xff, 3, &mixed());
        assert_eq!(left, [2, 3, 5, 6]);
        assert_eq!(dropped, [1, 4]);
        assert!(said.unwrap().unwrap().changed);
        // Already last: nothing moves, but they still go.
        let (_, left, dropped) = run(true, 0xff, 3, &[server(1), person(1, 2)]);
        assert_eq!((left, dropped), (vec![1], vec![2]));
        // Only others: an empty list.
        let (_, left, dropped) = run(true, 0xff, 3, &[person(1, 1), person(2, 2)]);
        assert_eq!((left, dropped), (vec![], vec![1, 2]));
    }

    #[test]
    fn a_list_in_order_is_not_written() {
        let (said, left, _) = run(false, 0xff, 3, &[server(1), person(1, 2)]);
        assert_eq!(left, [1, 2]);
        assert!(!said.unwrap().unwrap().changed);
    }

    #[test]
    fn a_prefix_an_empty_search_and_headings_are_left_alone() {
        for hide in [false, true] {
            // `@name`, then nothing typed.
            for (prefix, typed) in [(0, 3), (0xff, 0)] {
                let (said, left, dropped) = run(hide, prefix, typed, &mixed());
                assert_eq!(said, Ok(None));
                assert_eq!(left, [1, 2, 3, 4, 5, 6]);
                assert!(dropped.is_empty());
            }
            let mut rows = mixed();
            rows.insert(3, row(0xee, 2, None, 9));
            let (said, left, _) = run(hide, 0xff, 3, &rows);
            assert_eq!(said, Ok(None));
            assert_eq!(left, [1, 2, 3, 9, 4, 5, 6]);
        }
        assert_eq!(run(true, 0xff, 3, &[]).0, Ok(None));
    }

    #[test]
    fn what_is_not_a_row_changes_nothing() {
        let mut rows = mixed();
        rows.push(row(200, 0, None, 7));
        let (said, left, dropped) = run(true, 0xff, 3, &rows);
        assert!(said.is_err());
        assert_eq!(left, [1, 2, 3, 4, 5, 6, 7]);
        assert!(dropped.is_empty());
        // A person's row that names no person.
        assert!(run(true, 0xff, 3, &[row(AT.user, 0, None, 1)]).0.is_err());
    }

    #[test]
    fn a_torn_vec_is_refused() {
        let mut out = [0usize; 7];
        out[2] = 1;
        out[6] = 0xff;
        for (cap, first, len) in [
            (1, 8, 2),
            (2, 0, 1),
            (2, 9, 1),
            (usize::MAX, 8, MAX_ROWS + 1),
        ] {
            (out[3], out[4], out[5]) = (cap, first, len);
            assert!(read(&Here, out.as_ptr() as usize, &AT).is_err());
        }
    }

    #[test]
    fn the_settings_give_the_mode() {
        let mode = |text: &str| mode_in(&toml::from_str(text).unwrap());
        assert_eq!(
            mode("[plugins.quick_switcher_filter]\nothers = \"hide\""),
            OFF
        );
        let on = "[plugins.quick_switcher_filter]\nenabled = true\n";
        assert_eq!(mode(on), LOWER);
        assert_eq!(mode(&format!("{on}others = \"lower\"")), LOWER);
        assert_eq!(mode(&format!("{on}others = \"hide\"")), HIDE);
    }
}
