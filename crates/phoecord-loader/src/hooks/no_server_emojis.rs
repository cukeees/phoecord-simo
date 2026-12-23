//! NoServerEmojis (P.39): server emoji are left out of the chat's `:` emoji autocomplete.
//!
//! Vencord (`src/plugins/noServerEmojis/index.ts`, GPL-3.0-or-later, Copyright (c) 2023
//! Vendicated and contributors) skips a server emoji while the client's emoji search folds its
//! matches. Phoenix searches emoji in native code and hands the matches, a `Vec` of mention
//! suggestions, to a collect step that turns them into the autocomplete's suggestions
//! (`phoecord_sigs::locate::autocomplete`). The hook runs just before that step: every match
//! with an emoji id (a custom, that is server, emoji; a Unicode one has none) is taken out of
//! the step's `vec::IntoIter`, and the kept ones close up in their order. The builder then makes
//! its list, the section boundaries and the selected row from the shorter list, so none of them
//! points past its end. User, channel and other suggestions, the picker, reactions and typed
//! `:name:` text are left alone.
//!
//! The matches taken out are moved past the iterator's new end, where neither the step nor the
//! iterator's drop reads them: their few small strings are leaked, never freed twice.
//!
//! `shownEmojis` (Vencord's key and values): `onlyUnicode` (the default) installs the hook,
//! `all` leaves the client alone. `currentServer` would keep the channel's own server's emoji,
//! but a match carries no server, only a section label, so for now it leaves the client alone
//! too and says so in the log.
//!
//! `[plugins.no_server_emojis]`, read once when the loader starts.

/// The plugin's table in `config.toml`.
pub const ID: &str = "no_server_emojis";

/// The setting's key, Vencord's.
pub const SHOWN: &str = "shownEmojis";

/// Where the collect step's iterator and its matches keep what the hook reads and moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offsets {
    /// The iterator's read cursor, a pointer to the next match.
    pub ptr: usize,
    /// The iterator's end pointer.
    pub end: usize,
    /// One match's size.
    pub item_size: usize,
    /// The match's `kind` byte.
    pub kind: usize,
    /// The `kind` of an emoji match.
    pub emoji: u8,
    /// The match's `id` tag, a byte whose low bit is set when the match has an id.
    pub id: usize,
}

/// Whether the match at `item` is a custom emoji.
///
/// # Safety
/// `item` points to `at.item_size` readable bytes of one match.
unsafe fn custom_emoji(item: *const u8, at: Offsets) -> bool {
    // SAFETY: the caller's contract; both bytes lie within the match.
    let (kind, id) = unsafe { (item.add(at.kind).read(), item.add(at.id).read()) };
    kind == at.emoji && id & 1 == 1
}

/// Takes every custom emoji match out of what the iterator at `iter` has left, keeping the
/// order of the rest, and returns how many it took out. The ones taken out are swapped past the
/// iterator's new end.
///
/// # Safety
/// `iter` is the `vec::IntoIter` the collect step was just handed, and `at` its offsets from
/// the same build's locator.
pub unsafe fn drop_custom_emoji(iter: *mut u8, at: Offsets) -> usize {
    if iter.is_null() || at.item_size == 0 {
        return 0;
    }
    // SAFETY: the caller's contract: both pointers lie within the iterator.
    let (ptr, end) = unsafe {
        (
            iter.add(at.ptr).cast::<*mut u8>().read_unaligned(),
            iter.add(at.end).cast::<usize>().read_unaligned(),
        )
    };
    let Some(bytes) = end.checked_sub(ptr as usize) else {
        return 0;
    };
    if ptr.is_null() || bytes == 0 || !bytes.is_multiple_of(at.item_size) {
        return 0;
    }
    let len = bytes / at.item_size;
    let mut kept = 0;
    for read in 0..len {
        // SAFETY: `read < len`, so the match lies within what the iterator has left.
        let item = unsafe { ptr.add(read * at.item_size) };
        // SAFETY: `item` is a whole match.
        if unsafe { custom_emoji(item, at) } {
            continue;
        }
        if kept != read {
            // SAFETY: `kept < read < len`, two distinct whole matches of the same buffer; a
            // swap keeps every match exactly once in it.
            unsafe {
                std::ptr::swap_nonoverlapping(ptr.add(kept * at.item_size), item, at.item_size);
            }
        }
        kept += 1;
    }
    if kept != len {
        // SAFETY: the caller's contract; the matches past the new end stay allocated and are
        // never read or dropped, and the buffer is freed by its capacity, not its end.
        unsafe {
            iter.add(at.end)
                .cast::<usize>()
                .write_unaligned(ptr as usize + kept * at.item_size);
        }
    }
    len - kept
}

/// What `shownEmojis` asks of the loader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    /// Hide every server emoji (`onlyUnicode`, the default).
    OnlyUnicode,
    /// Keep the current server's (`currentServer`): not available yet, the client is left alone.
    CurrentServer,
    /// Keep them all (`all`): nothing to do.
    All,
}

impl Shown {
    /// The setting's value; anything unknown is the default.
    #[must_use]
    pub fn parse(value: Option<&str>) -> Shown {
        match value {
            Some("currentServer") => Shown::CurrentServer,
            Some("all") => Shown::All,
            _ => Shown::OnlyUnicode,
        }
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::prepare;

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::Offsets;
    use crate::hook::{HookError, HookSet};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The collect step: the output slot, then the matches' `vec::IntoIter`.
    type CollectFn = unsafe extern "C" fn(*mut u8, *mut u8) -> *mut u8;

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static OFFSETS: OnceLock<Offsets> = OnceLock::new();

    extern "C" fn collect(out: *mut u8, iter: *mut u8) -> *mut u8 {
        let _ = std::panic::catch_unwind(|| {
            if let Some(&at) = OFFSETS.get() {
                // SAFETY: Phoenix just handed the step its iterator, not yet read.
                unsafe { super::drop_custom_emoji(iter, at) };
            }
        });
        // SAFETY: stored by `prepare` before the hook was installed; the original is run with
        // Phoenix's own arguments.
        unsafe {
            let original: CollectFn = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
            original(out, iter)
        }
    }

    /// Prepares the detour over the emoji collect step at `target`.
    ///
    /// # Safety
    /// `target` must be the entry of the chat autocomplete's emoji collect step and `at` its
    /// offsets, both from the structural locator, with enough relocatable bytes at its start.
    pub unsafe fn prepare(set: &mut HookSet, target: usize, at: Offsets) -> Result<(), HookError> {
        let _ = OFFSETS.set(at);
        // SAFETY: forwarded from the caller's contract; `collect` takes and passes on both
        // arguments the step reads.
        let hook = unsafe { set.add(target as *const (), collect as CollectFn as *const ()) }?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: usize = 8;
    const AT: Offsets = Offsets {
        ptr: 8,
        end: 24,
        item_size: SIZE,
        kind: 4,
        emoji: 5,
        id: 0,
    };
    const USER: u8 = 0;

    /// A match: id tag, padding, kind, then a marker to tell matches apart.
    fn item(id: bool, kind: u8, mark: u8) -> [u8; SIZE] {
        [u8::from(id), 0, 0, 0, kind, mark, 0, 0]
    }

    /// Runs the filter over an iterator with `items` left from index `from` of the buffer;
    /// returns what it took out, the marks left to read, then the whole buffer's marks.
    fn run(from: usize, items: &[[u8; SIZE]]) -> (usize, Vec<u8>, Vec<u8>) {
        let mut buffer = items.concat();
        let base = buffer.as_mut_ptr() as usize;
        let mut iter = [0u8; 32];
        let words = [
            base,
            base + from * SIZE,
            items.len(),
            base + items.len() * SIZE,
        ];
        for (n, word) in words.iter().enumerate() {
            iter[n * 8..n * 8 + 8].copy_from_slice(&word.to_le_bytes());
        }
        // SAFETY: `iter` holds a cursor and end over whole matches laid out as `AT` says.
        let taken = unsafe { drop_custom_emoji(iter.as_mut_ptr(), AT) };
        let word = |at: usize| usize::from_le_bytes(iter[at..at + 8].try_into().unwrap());
        let left = (word(AT.end) - word(AT.ptr)) / SIZE;
        let marks = |skip: usize, n: usize| {
            buffer
                .chunks(SIZE)
                .skip(skip)
                .take(n)
                .map(|i| i[5])
                .collect::<Vec<_>>()
        };
        (taken, marks(from, left), marks(0, items.len()))
    }

    #[test]
    fn custom_emoji_go_and_the_rest_keep_their_order() {
        let (taken, kept, all) = run(
            0,
            &[
                item(false, AT.emoji, 1),
                item(true, AT.emoji, 2),
                item(false, AT.emoji, 3),
                item(true, AT.emoji, 4),
                item(false, AT.emoji, 5),
            ],
        );
        assert_eq!(taken, 2);
        assert_eq!(kept, [1, 3, 5]);
        // Every match is still in the buffer once: nothing is lost or doubled.
        let mut all = all;
        all.sort_unstable();
        assert_eq!(all, [1, 2, 3, 4, 5]);
    }

    #[test]
    fn users_and_unicode_emoji_stay() {
        let (taken, kept, _) = run(0, &[item(true, USER, 1), item(false, AT.emoji, 2)]);
        assert_eq!((taken, kept), (0, vec![1, 2]));
    }

    #[test]
    fn a_list_of_only_server_emoji_ends_empty() {
        let (taken, kept, _) = run(0, &[item(true, AT.emoji, 1), item(true, AT.emoji, 2)]);
        assert_eq!((taken, kept), (2, vec![]));
    }

    #[test]
    fn matches_already_read_are_left_alone() {
        let (taken, kept, all) = run(
            1,
            &[
                item(true, AT.emoji, 1),
                item(true, AT.emoji, 2),
                item(false, AT.emoji, 3),
            ],
        );
        assert_eq!((taken, kept), (1, vec![3]));
        assert_eq!(all[0], 1);
    }

    #[test]
    fn a_null_or_torn_iterator_is_left_alone() {
        // SAFETY: a null iterator is refused before any read.
        assert_eq!(unsafe { drop_custom_emoji(std::ptr::null_mut(), AT) }, 0);
        // An end that is not a whole number of matches past the cursor.
        let mut buffer = item(true, AT.emoji, 1);
        let base = buffer.as_mut_ptr() as usize;
        let mut iter = [0u8; 32];
        iter[8..16].copy_from_slice(&base.to_le_bytes());
        iter[24..32].copy_from_slice(&(base + 3).to_le_bytes());
        // SAFETY: the end is refused before any match is read.
        assert_eq!(unsafe { drop_custom_emoji(iter.as_mut_ptr(), AT) }, 0);
    }

    #[test]
    fn the_setting_reads_vencords_values() {
        assert_eq!(Shown::parse(None), Shown::OnlyUnicode);
        assert_eq!(Shown::parse(Some("onlyUnicode")), Shown::OnlyUnicode);
        assert_eq!(Shown::parse(Some("currentServer")), Shown::CurrentServer);
        assert_eq!(Shown::parse(Some("all")), Shown::All);
    }
}
