//! BetterSearch: its filters in the search box's menu, as Vencord shows them (P.75).
//!
//! Phoenix's menu under the search box lists "From a specific user", "Sent in a specific channel"
//! and so on, then "More filters". Vencord's BetterSearch puts its ten keys between them, each a
//! row with the key alone; a click puts the key into the box, and a key that takes a known answer
//! (`includeNsfw:`, `embedType:`) then offers the answers.
//!
//! One function builds the menu's groups of rows for the drawing, the arrow keys and Enter, so
//! rows added to what it returns are real rows of the menu. An added row is one of the client's
//! own kinds, a history entry (a tag and a `String`), whose text starts with an invisible mark
//! ([`MARK`]) no typed search has, so the other two detours know it:
//!
//! * the drawing gets the text without the mark, and the clock left of it is taken out again;
//! * the choice answers "go on with this text", as the client's own filter rows do, instead of
//!   searching for it.
//!
//! The rows' texts live as long as the client and are handed over with a capacity of zero, which
//! Rust never frees; a list that has to grow moves to a new buffer of the client's allocator.
//!
//! Windows x64, Discord 2.0.x. The functions come from `phoecord_sigs::locate::search_menu`; a
//! build where they are not found keeps its own menu, and the filters can still be typed.

#![cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]

use phoecord_plugins::better_search::{answers, keys};
use std::sync::LazyLock;

/// The plugin's table in `config.toml`.
pub const ID: &str = "better_search";

/// U+2060 WORD JOINER: no width, no break, and not on any keyboard.
const MARK: char = '\u{2060}';

/// The tags of the client's rows: "Search for …", "More filters" and a history entry.
const SEARCH_FOR: usize = 1 << 63;
const MORE_FILTERS: usize = SEARCH_FOR + 2;
const ENTRY: usize = SEARCH_FOR + 4;
/// What a choice says for "go on with this text" (a `String` right after it).
const GO_ON: usize = 1;

/// The words of a row, and of a group of rows (its `Vec` of rows first).
const ROW: usize = 7;
const GROUP: usize = 8;
/// More groups or rows than the menu ever has: a wrong reading.
const MANY: usize = 256;

/// A row of the client's menu.
type Row = [usize; ROW];

/// The menu's own rows, marked: the ten keys, then every answer (`embedType: image`).
struct Rows {
    keys: Vec<String>,
    /// The key an answer belongs to, and the answer's row.
    answers: Vec<(String, String)>,
}

static ROWS: LazyLock<Rows> = LazyLock::new(|| Rows {
    keys: keys().map(|key| format!("{MARK}{key}")).collect(),
    answers: answers()
        .map(|(key, answer)| (key.clone(), format!("{MARK}{key} {answer}")))
        .collect(),
});

/// The client's row for `text`, which must live as long as the client.
fn entry(text: &'static str) -> Row {
    [ENTRY, 0, text.as_ptr() as usize, text.len(), 0, 0, 0]
}

/// `text` without the mark when it is one of [`ROWS`].
fn unmarked(text: &str) -> Option<&'static str> {
    let rows = &*ROWS;
    rows.keys
        .iter()
        .chain(rows.answers.iter().map(|(_, row)| row))
        .find(|row| *row == text)
        .map(|row| &row[MARK.len_utf8()..])
}

/// The rows to add for the typed `text`, and whether they go before "More filters" (the keys) or
/// after "Search for …" (the answers of the key the text ends with).
fn added(text: &str, before_more: bool) -> Vec<Row> {
    let rows: &'static Rows = &ROWS;
    if before_more {
        return rows.keys.iter().map(|key| entry(key)).collect();
    }
    let last = text.split_whitespace().next_back().unwrap_or("");
    rows.answers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(last))
        .map(|(_, row)| entry(row))
        .collect()
}

/// The box's text after choosing `row` (unmarked) with `text` typed: the row at its end, in place
/// of a last word that begins it.
fn chosen(text: &str, row: &str) -> String {
    let text = text.trim();
    let last = text.split_whitespace().next_back().unwrap_or("");
    let begun = row
        .get(..last.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(last));
    let kept = if begun {
        text[..text.len() - last.len()].trim_end()
    } else {
        text
    };
    if kept.is_empty() {
        row.to_owned()
    } else {
        format!("{kept} {row}")
    }
}

/// Puts `new` at `at` into the `Vec` of rows at `vec` (capacity, pointer, length). `false`, and
/// nothing changed, when the allocator refused.
///
/// # Safety
/// `vec` must be a live `Vec` of rows owned by the client code the hook runs in, `at` at most its
/// length, and `alloc` / `dealloc` its allocator.
unsafe fn insert(alloc: usize, dealloc: usize, vec: *mut usize, at: usize, new: &[Row]) -> bool {
    const SIZE: usize = size_of::<Row>();
    // SAFETY: the caller guarantees the `Vec`. The new buffer is filled before the `Vec` points at
    // it, and the old one, whose rows were moved, is freed with its own size.
    unsafe {
        let alloc: unsafe extern "C" fn(usize, usize) -> *mut u8 = std::mem::transmute(alloc);
        let dealloc: unsafe extern "C" fn(*mut u8, usize, usize) = std::mem::transmute(dealloc);
        let (cap, old, len) = (vec.read(), vec.add(1).read() as *mut Row, vec.add(2).read());
        let total = len + new.len();
        let buffer = alloc(total * SIZE, align_of::<Row>()).cast::<Row>();
        if buffer.is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(old, buffer, at);
        std::ptr::copy_nonoverlapping(new.as_ptr(), buffer.add(at), new.len());
        std::ptr::copy_nonoverlapping(old.add(at), buffer.add(at + new.len()), len - at);
        vec.write(total);
        vec.add(1).write(buffer as usize);
        vec.add(2).write(total);
        if cap > 0 {
            dealloc(old.cast(), cap * SIZE, align_of::<Row>());
        }
    }
    true
}

/// Adds the rows for `text` to the menu's groups at `groups` (a `Vec` of them, or `None`, whose
/// capacity is no capacity). How many were added.
///
/// # Safety
/// `groups` must be the value the client's builder just returned, `alloc` / `dealloc` its
/// allocator.
unsafe fn add_rows(alloc: usize, dealloc: usize, groups: *mut usize, text: &str) -> usize {
    // SAFETY: the caller guarantees the layout: a `Vec` of `len` groups of eight words, each
    // starting with a `Vec` of rows of seven words, whose first word is the row's tag.
    unsafe {
        let (cap, at, len) = (
            groups.read(),
            groups.add(1).read() as *mut usize,
            groups.add(2).read(),
        );
        if cap > isize::MAX as usize || at.is_null() || len > MANY {
            return 0;
        }
        let mut count = 0;
        for group in (0..len).map(|i| at.add(i * GROUP)) {
            let (first, rows) = (group.add(1).read() as *const Row, group.add(2).read());
            if first.is_null() || rows > MANY {
                return count;
            }
            let tag = |i: usize| first.add(i).cast::<usize>().read();
            let (place, new) = if let Some(more) = (0..rows).find(|&i| tag(i) == MORE_FILTERS) {
                (more, added(text, true))
            } else if let Some(search) = (0..rows).find(|&i| tag(i) == SEARCH_FOR) {
                (search + 1, added(text, false))
            } else {
                continue;
            };
            if !new.is_empty() && insert(alloc, dealloc, group, place, &new) {
                count += new.len();
            }
        }
        count
    }
}

/// The text of the added row at `row`, without its mark; `None` for the client's own rows.
///
/// # Safety
/// `row` must be a live row of the client's menu.
unsafe fn ours(row: *const usize) -> Option<&'static str> {
    // SAFETY: the caller guarantees the row; an entry's `String` is live and UTF-8.
    unsafe {
        if row.read() != ENTRY {
            return None;
        }
        let (at, len) = (row.add(2).read() as *const u8, row.add(3).read());
        if at.is_null() || len == 0 || len > MANY {
            return None;
        }
        unmarked(std::str::from_utf8(std::slice::from_raw_parts(at, len)).ok()?)
    }
}

/// Takes the first of the two nodes at `nodes` (a `Vec` of them) out: an entry's clock, left of
/// its text. Returns it for its owner to drop.
///
/// # Safety
/// `nodes` must be the `Vec` of nodes the client's drawing just returned.
unsafe fn without_icon(nodes: *mut usize) -> Option<usize> {
    // SAFETY: the caller guarantees a `Vec` of pointers; with a length of two both are there.
    unsafe {
        if nodes.add(2).read() != 2 {
            return None;
        }
        let at = nodes.add(1).read() as *mut usize;
        let icon = at.read();
        at.write(at.add(1).read());
        nodes.add(2).write(1);
        Some(icon)
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::{Parts, prepare};

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{GO_ON, ID, add_rows, chosen, entry, ours, without_icon};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::client_string::put_string;
    use crate::hooks::guard::{Breaker, LogFn};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// `rows(out, state, text, len) -> out`.
    type RowsFn = unsafe extern "C-unwind" fn(*mut usize, usize, *const u8, usize) -> *mut usize;
    /// `draw(out, state, _, row, _, cx) -> out`.
    type DrawFn = unsafe extern "C-unwind" fn(
        *mut usize,
        usize,
        usize,
        *const usize,
        usize,
        usize,
    ) -> *mut usize;
    /// `choose(out, state, row, text, len) -> out`.
    type ChooseFn = unsafe extern "C-unwind" fn(
        *mut usize,
        usize,
        *const usize,
        *const u8,
        usize,
    ) -> *mut usize;
    /// `free(&mut vec::IntoIter<Node>)`.
    type FreeFn = unsafe extern "C-unwind" fn(*mut [usize; 4]);

    /// The client's functions, as addresses in this process.
    #[derive(Clone, Copy, Debug)]
    pub struct Parts {
        pub rows: usize,
        pub draw: usize,
        pub choose: usize,
        pub free: usize,
        /// The client's `__rust_alloc` and `__rust_dealloc`.
        pub allocator: (usize, usize),
    }

    struct State {
        parts: Parts,
        log: LogFn,
        breaker: Breaker,
        logged: AtomicBool,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static ROWS: AtomicUsize = AtomicUsize::new(0);
    static DRAW: AtomicUsize = AtomicUsize::new(0);
    static CHOOSE: AtomicUsize = AtomicUsize::new(0);

    /// The typed text the client hands its functions.
    ///
    /// # Safety
    /// `at` and `len` must be a live `&str` of the client.
    unsafe fn typed<'a>(at: *const u8, len: usize) -> &'a str {
        if at.is_null() || len == 0 || len > 1 << 16 {
            return "";
        }
        // SAFETY: the caller guarantees the text.
        let bytes = unsafe { std::slice::from_raw_parts(at, len) };
        std::str::from_utf8(bytes).unwrap_or("")
    }

    /// Prepares the three detours; the caller installs the set.
    ///
    /// # Safety
    /// `parts` must be the functions `phoecord_sigs::locate::search_menu` found and the client's
    /// allocator.
    pub unsafe fn prepare(set: &mut HookSet, parts: Parts, log: LogFn) -> Result<(), HookError> {
        let state = State {
            parts,
            log,
            breaker: Breaker::new(ID),
            logged: AtomicBool::new(false),
        };
        if STATE.set(state).is_err() {
            return Err(HookError::Detour("already prepared".into()));
        }
        // SAFETY: forwarded from the caller's contract; each detour has the signature of the
        // function it covers and passes every argument on.
        unsafe {
            let hook = set.add(parts.rows as *const (), rows as RowsFn as *const ())?;
            ROWS.store(hook.original() as usize, Ordering::Release);
            let hook = set.add(parts.draw as *const (), draw as DrawFn as *const ())?;
            DRAW.store(hook.original() as usize, Ordering::Release);
            let hook = set.add(parts.choose as *const (), choose as ChooseFn as *const ())?;
            CHOOSE.store(hook.original() as usize, Ordering::Release);
        }
        Ok(())
    }

    unsafe extern "C-unwind" fn rows(
        out: *mut usize,
        menu: usize,
        text: *const u8,
        len: usize,
    ) -> *mut usize {
        // SAFETY: stored by `prepare` before the hook was installed; Phoenix's own arguments.
        let made = unsafe {
            let original: RowsFn = std::mem::transmute(ROWS.load(Ordering::Acquire));
            original(out, menu, text, len)
        };
        if let Some(state) = STATE.get() {
            state.breaker.guard(
                &state.log,
                || (),
                || {
                    let (alloc, dealloc) = state.parts.allocator;
                    // SAFETY: `made` is the list the original just built, `text` its own text.
                    let count = unsafe { add_rows(alloc, dealloc, made, typed(text, len)) };
                    if count > 0 && !state.logged.swap(true, Ordering::Relaxed) {
                        (state.log)(&format!("{ID}: {count} rows added to the search menu"));
                    }
                },
            );
        }
        made
    }

    unsafe extern "C-unwind" fn draw(
        out: *mut usize,
        menu: usize,
        a2: usize,
        row: *const usize,
        a4: usize,
        cx: usize,
    ) -> *mut usize {
        // SAFETY: stored by `prepare` before the hook was installed.
        let original: DrawFn = unsafe { std::mem::transmute(DRAW.load(Ordering::Acquire)) };
        // SAFETY: `row` is the live row being drawn.
        let ours = STATE.get().and_then(|state| {
            state
                .breaker
                .guard(&state.log, || None, || unsafe { ours(row) })
                .map(|text| (state, text))
        });
        let Some((state, text)) = ours else {
            // SAFETY: Phoenix's own arguments.
            return unsafe { original(out, menu, a2, row, a4, cx) };
        };
        let plain = entry(text);
        // SAFETY: Phoenix's own arguments but the row, which is an entry as the original reads
        // it only during the call. What it returns is a new `Vec` of nodes; the node taken out
        // has no other owner, and the iterator handed over owns that one node and no buffer.
        unsafe {
            let made = original(out, menu, a2, plain.as_ptr(), a4, cx);
            if let Some(icon) = without_icon(made) {
                let icon = [icon];
                let at = icon.as_ptr();
                let mut left = [align_of::<usize>(), at as usize, 0, at.add(1) as usize];
                let free: FreeFn = std::mem::transmute(state.parts.free);
                free(&raw mut left);
            }
            made
        }
    }

    unsafe extern "C-unwind" fn choose(
        out: *mut usize,
        menu: usize,
        row: *const usize,
        text: *const u8,
        len: usize,
    ) -> *mut usize {
        let done = STATE.get().is_some_and(|state| {
            state.breaker.guard(
                &state.log,
                || false,
                || {
                    // SAFETY: `row` is the live row chosen, `text` the box's text, and `out` the
                    // original's out pointer, whose `String` slot is written before anything
                    // reads it.
                    unsafe {
                        let Some(row) = ours(row) else {
                            return false;
                        };
                        let next = chosen(typed(text, len), row);
                        let (alloc, dealloc) = state.parts.allocator;
                        if !put_string(alloc, dealloc, out.add(1) as usize, 0, 0, next.as_bytes()) {
                            return false;
                        }
                        out.write(GO_ON);
                        true
                    }
                },
            )
        });
        if done {
            return out;
        }
        // SAFETY: stored by `prepare` before the hook was installed; Phoenix's own arguments.
        unsafe {
            let original: ChooseFn = std::mem::transmute(CHOOSE.load(Ordering::Acquire));
            original(out, menu, row, text, len)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::Layout;

    extern "C" fn alloc(size: usize, align: usize) -> *mut u8 {
        // SAFETY: the tests ask for a non-zero size and a power of two.
        unsafe { std::alloc::alloc(Layout::from_size_align(size, align).unwrap()) }
    }

    extern "C" fn dealloc(ptr: *mut u8, size: usize, align: usize) {
        // SAFETY: `ptr` came from `alloc` or a `Vec` with this layout.
        unsafe { std::alloc::dealloc(ptr, Layout::from_size_align(size, align).unwrap()) }
    }

    /// The rows of a menu with one group of `tags`, after the hook saw it with `text` typed.
    fn after(tags: &[usize], text: &str) -> Vec<Row> {
        let rows: Vec<Row> = tags.iter().map(|&tag| [tag, 0, 0, 0, 0, 0, 0]).collect();
        let mut rows = std::mem::ManuallyDrop::new(rows);
        let mut group = [0usize; GROUP];
        group[..3].copy_from_slice(&[rows.capacity(), rows.as_mut_ptr() as usize, rows.len()]);
        let mut groups = [1, group.as_mut_ptr() as usize, 1];
        let shims = (alloc as *const () as usize, dealloc as *const () as usize);
        // SAFETY: the three words are a list of one group whose rows are a leaked `Vec`, taken
        // back below with the capacity the hook left.
        unsafe {
            let count = add_rows(shims.0, shims.1, groups.as_mut_ptr(), text);
            assert_eq!(count, group[2] - tags.len());
            Vec::from_raw_parts(group[1] as *mut Row, group[2], group[0])
        }
    }

    fn text_of(row: &Row) -> Option<&'static str> {
        // SAFETY: an added row points at a text that lives as long as the process.
        unsafe { ours(row.as_ptr()) }
    }

    #[test]
    fn the_ten_keys_go_before_more_filters() {
        let filter = SEARCH_FOR + 1;
        let rows = after(&[filter, filter, MORE_FILTERS], "");
        assert_eq!(rows.len(), 13);
        assert_eq!((rows[1][0], rows[12][0]), (filter, MORE_FILTERS));
        assert_eq!(text_of(&rows[2]), Some("includeNsfw:"));
        assert_eq!(text_of(&rows[11]), Some("slop:"));
        assert_eq!(text_of(&rows[0]), None);
    }

    #[test]
    fn a_key_with_known_answers_offers_them() {
        let rows = after(&[SEARCH_FOR], "cats INCLUDENSFW:");
        let texts: Vec<_> = rows.iter().filter_map(text_of).collect();
        assert_eq!(texts, ["includeNsfw: true", "includeNsfw: false"]);
        assert_eq!(after(&[SEARCH_FOR], "embedType: ").len(), 6);
        assert_eq!(after(&[SEARCH_FOR], "cats slop:").len(), 1);
        assert_eq!(after(&[SEARCH_FOR], "cats").len(), 1);
    }

    #[test]
    fn other_groups_and_no_list_stay_as_they_are() {
        assert_eq!(after(&[ENTRY, ENTRY], "").len(), 2);
        let mut none = [usize::MAX, 0, 0];
        // SAFETY: `None`, whose other words are not read.
        assert_eq!(unsafe { add_rows(0, 0, none.as_mut_ptr(), "") }, 0);
    }

    #[test]
    fn a_typed_entry_is_not_ours() {
        assert_eq!(text_of(&entry("includeNsfw:")), None);
        assert_eq!(unmarked("slop:"), None);
    }

    #[test]
    fn choosing_a_row_goes_on_with_its_text() {
        assert_eq!(chosen("", "slop:"), "slop:");
        assert_eq!(chosen("cats ", "slop:"), "cats slop:");
        assert_eq!(chosen("cats incl", "includeNsfw:"), "cats includeNsfw:");
        assert_eq!(
            chosen("cats includensfw:", "includeNsfw: true"),
            "cats includeNsfw: true"
        );
        assert_eq!(chosen("é", "slop:"), "é slop:");
    }

    #[test]
    fn the_icon_is_taken_out_and_the_text_stays() {
        let mut two = [0x10usize, 0x20];
        let mut nodes = [2, two.as_mut_ptr() as usize, 2];
        // SAFETY: a `Vec`'s three words over a live array.
        unsafe {
            assert_eq!(without_icon(nodes.as_mut_ptr()), Some(0x10));
            assert_eq!((two[0], nodes[2]), (0x20, 1));
            assert_eq!(without_icon(nodes.as_mut_ptr()), None);
        }
    }
}
