//! The one hook on the function that builds a voice user's row under a voice channel
//! (`voice_user_row`), shared by everything that changes that row: CallTimer's hover card
//! ([`crate::hooks::voice_user_card`]) and FakeDeafen's marks on your own row
//! ([`crate::hooks::voice_mark`]), and RoleColorEverywhere's role colours
//! ([`crate::hooks::voice_user_color`]). Each is a [`Part`]: [`add`] it, then [`install`] (which
//! detours the builder once, whoever asks first).
//!
//! The channel list calls the builder for each row, on the UI thread. Its fifth argument points
//! at the member's record, which the row and its icons only read: the user's id at `+0x48`, the
//! mute and deafen flags where `phoecord_sigs::table::voice` decodes them. A part can have the
//! client draw the row from other values ([`Part::record`]: the builder then gets a copy, the
//! client's own record stays as it is) and can draw over the element the builder wrote
//! ([`Part::after`]).

use crate::hooks::abi::Memory;
use std::sync::OnceLock;

/// Where the member's record holds the row's user id.
pub const USER_AT: usize = 0x48;
/// The record's size in the client (Stable 2.0.101652 to Canary 2.0.102037): a copy is never
/// shorter.
pub const RECORD_MIN: usize = 0x80;
/// What a copy takes when it can be read, for a build whose record is longer.
pub const RECORD_MAX: usize = 0x100;
/// How many parts the hook has room for.
const PARTS_MAX: usize = 8;

/// One call of the row builder.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    /// The row's user, read before the builder ran.
    pub user: Option<u64>,
    /// The third argument: whether the fourth is a server's id.
    pub flag: usize,
    pub guild: usize,
    /// The member's record (the fifth argument), the client's own.
    pub record: usize,
    pub arg6: usize,
    /// The ninth argument: a pointer to the context the builder asks the theme lookup with, on
    /// a build whose builder takes nine words (Stable 2.0.101652, `voice_user_color`).
    pub arg9: usize,
}

/// Something that changes a voice user's row. Every call is on the UI thread, in the middle of a
/// draw, for each row of each frame that draws one: be quick, never wait.
pub trait Part: Send + Sync {
    /// Bytes of the member's record to draw the row with instead of its own: `(offset, value)`.
    fn record(&self, row: &Row) -> Vec<(usize, u8)> {
        let _ = row;
        Vec::new()
    }

    /// Right before the builder runs: what this returns is dropped right after it returns, also
    /// when it unwinds (a palette slot lent for the call and put back on drop).
    fn during(&self, row: &Row) -> Option<Box<dyn std::any::Any>> {
        let _ = row;
        None
    }

    /// The row was built: its element is at `out`, still the caller's to take.
    ///
    /// # Safety
    /// `out` is the element the client's row builder has just written, on this thread.
    unsafe fn after(&self, row: &Row, out: usize) {
        let _ = (row, out);
    }
}

static PARTS: [OnceLock<Box<dyn Part>>; PARTS_MAX] = [const { OnceLock::new() }; PARTS_MAX];

/// Adds a part, for the rest of the process; `false` when there is no room.
pub fn add(part: Box<dyn Part>) -> bool {
    let mut part = Some(part);
    for slot in &PARTS {
        let mut taken = false;
        slot.get_or_init(|| {
            taken = true;
            part.take().expect("not given to a slot yet")
        });
        if taken {
            return true;
        }
    }
    false
}

/// The row's user, from the member's record. Read it before the builder runs.
pub fn row_user(mem: &dyn Memory, record: usize) -> Option<u64> {
    let id = mem.word(record.checked_add(USER_AT)?)? as u64;
    (id != 0).then_some(id)
}

/// A copy of a member's record, aligned as the client's.
#[repr(C, align(16))]
pub struct Copied([u8; RECORD_MAX]);

/// Copies the record at `from` into `copy` with `edits` made; `false` (use the client's own) when
/// there are none, the record cannot be read or an edit is outside what was copied.
pub fn edited(mem: &dyn Memory, from: usize, edits: &[(usize, u8)], copy: &mut Copied) -> bool {
    if edits.is_empty() || from == 0 {
        return false;
    }
    let len = if mem.read(from, &mut copy.0) {
        RECORD_MAX
    } else if mem.read(from, &mut copy.0[..RECORD_MIN]) {
        RECORD_MIN
    } else {
        return false;
    };
    if edits.iter().any(|&(at, _)| at >= len) {
        return false;
    }
    for &(at, value) in edits {
        copy.0[at] = value;
    }
    true
}

#[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
pub use hook::install;

#[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
mod hook {
    use super::*;
    use crate::hook::{HookError, HookSet};
    use crate::hooks::ProcessMemory;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The row builder takes nine words: on Windows x64 four in registers and five on the stack,
    /// on Linux (System V, 2.0.101989 to 2.0.102037) six and three. Twelve are passed on, so that
    /// none it reads is lost; the spare ones are the caller's own stack, which it never looks at.
    /// On Linux the locator refuses a builder with more, or with a float among them.
    pub(super) type RowFn = unsafe extern "C-unwind" fn(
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
        usize,
        usize,
    ) -> usize;

    pub(super) static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

    /// Prepares the hook over the row builder at `target`, unless it is prepared already; the
    /// caller installs the set.
    ///
    /// # Safety
    /// `target` must be the entry of the voice user row builder, found by its locator, with a
    /// record whose user is at [`USER_AT`] (the locator checks it).
    pub unsafe fn install(set: &mut HookSet, target: usize) -> Result<(), HookError> {
        if ORIGINAL.load(Ordering::Acquire) != 0 {
            return Ok(());
        }
        // SAFETY: forwarded from the caller's contract; `row` has the ABI of the function it
        // covers and passes its arguments on, the record's either as it came or as a copy.
        let hook = unsafe { set.add(target as *const (), row as RowFn as *const ()) }?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe extern "C-unwind" fn row(
        out: usize,
        a2: usize,
        flag: usize,
        guild: usize,
        record: usize,
        arg6: usize,
        a7: usize,
        a8: usize,
        a9: usize,
        a10: usize,
        a11: usize,
        a12: usize,
    ) -> usize {
        // On this frame, so it outlives the builder, which only borrows the record.
        let mut copy = Copied([0; RECORD_MAX]);
        // Before the call: the builder may consume what the arguments point at. What the parts
        // hold for the call is a local, dropped after the original, also when it unwinds.
        let (row, copied, held) = catch_unwind(AssertUnwindSafe(|| {
            let row = Row {
                user: row_user(&ProcessMemory, record),
                flag,
                guild,
                record,
                arg6,
                arg9: a9,
            };
            let edits: Vec<_> = parts().flat_map(|p| p.record(&row)).collect();
            let copied = edited(&ProcessMemory, record, &edits, &mut copy);
            let held: Vec<_> = parts().filter_map(|p| p.during(&row)).collect();
            (Some(row), copied, held)
        }))
        .unwrap_or((None, false, Vec::new()));
        let drawn = if copied {
            (&raw const copy) as usize
        } else {
            record
        };
        // SAFETY: the trampoline stored before install, called with the arguments given here;
        // `drawn` is the caller's record or a copy of all of it, alive until this returns.
        let returned = unsafe {
            let original: RowFn = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
            original(out, a2, flag, guild, drawn, arg6, a7, a8, a9, a10, a11, a12)
        };
        drop(held);
        if let Some(row) = row {
            for part in parts() {
                // SAFETY: the original has just written the row's element to `out`, on this
                // thread.
                let _ = catch_unwind(AssertUnwindSafe(|| unsafe { part.after(&row, out) }));
            }
        }
        returned
    }

    fn parts() -> impl Iterator<Item = &'static dyn Part> {
        PARTS.iter().map_while(|p| p.get().map(Box::as_ref))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::ProcessMemory;
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    use std::sync::{Mutex, PoisonError};

    const USER: u64 = 1_315_719_335_662_190_733;

    /// The original and the parts are the process's: the tests that call the detour take turns.
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    static TURN: Mutex<()> = Mutex::new(());

    /// Readable up to `len` bytes past `at`.
    struct Upto {
        at: usize,
        len: usize,
    }
    impl Memory for Upto {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            addr >= self.at
                && addr + buf.len() <= self.at + self.len
                && ProcessMemory.read(addr, buf)
        }
    }

    fn record() -> Copied {
        let mut r = Copied(std::array::from_fn(|i| i as u8));
        r.0[USER_AT..USER_AT + 8].copy_from_slice(&USER.to_le_bytes());
        r
    }

    #[test]
    fn the_user_is_read_from_the_record() {
        let r = record();
        let at = (&raw const r) as usize;
        assert_eq!(row_user(&ProcessMemory, at), Some(USER));
        let empty = Copied([0; RECORD_MAX]);
        for unread in [0, (&raw const empty) as usize, usize::MAX] {
            assert_eq!(row_user(&ProcessMemory, unread), None, "{unread:#x}");
        }
    }

    #[test]
    fn a_copy_has_the_edits_and_the_rest_of_the_record() {
        let r = record();
        let at = (&raw const r) as usize;
        let mut copy = Copied([0xee; RECORD_MAX]);
        assert!(edited(
            &ProcessMemory,
            at,
            &[(0x71, 1), (0x72, 1)],
            &mut copy
        ));
        for (i, (&now, &was)) in copy.0.iter().zip(&r.0).enumerate() {
            let want = if matches!(i, 0x71 | 0x72) { 1 } else { was };
            assert_eq!(now, want, "+{i:#x}");
        }
        assert_eq!(r.0[0x71], 0x71, "the client's own record is not written");
    }

    #[test]
    fn no_copy_is_used_without_edits_or_with_one_outside_the_record() {
        let r = record();
        let at = (&raw const r) as usize;
        let mut copy = Copied([0; RECORD_MAX]);
        assert!(!edited(&ProcessMemory, at, &[], &mut copy));
        assert!(!edited(&ProcessMemory, 0, &[(1, 1)], &mut copy));
        assert!(!edited(&ProcessMemory, at, &[(RECORD_MAX, 1)], &mut copy));
        // The record is the last thing on a readable page.
        let short = Upto {
            at,
            len: RECORD_MIN,
        };
        assert!(edited(&short, at, &[(0x72, 1)], &mut copy));
        assert!(!edited(&short, at, &[(RECORD_MIN, 1)], &mut copy));
        let cut = Upto {
            at,
            len: RECORD_MIN - 1,
        };
        assert!(!edited(&cut, at, &[(0x72, 1)], &mut copy));
    }

    /// The detour over a stand-in builder: the builder draws from the edited copy, gets every
    /// other argument as it came, and the parts then see the element.
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    #[test]
    fn the_builder_draws_from_the_copy_and_the_parts_see_its_element() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        static SEEN: AtomicUsize = AtomicUsize::new(0);

        /// Writes the two flags it was given and the sum of the other arguments to `out`.
        #[allow(clippy::too_many_arguments)]
        unsafe extern "C-unwind" fn builder(
            out: usize,
            a2: usize,
            a3: usize,
            a4: usize,
            record: usize,
            a6: usize,
            a7: usize,
            a8: usize,
            a9: usize,
            a10: usize,
            a11: usize,
            a12: usize,
        ) -> usize {
            // SAFETY: the test's own buffers.
            unsafe {
                let flags = *((record + 0x71) as *const [u8; 2]);
                *(out as *mut [usize; 2]) = [
                    usize::from(u16::from_le_bytes(flags)),
                    a2 + a3 + a4 + a6 + a7 + a8 + a9 + a10 + a11 + a12,
                ];
            }
            out
        }

        struct Yours;
        impl Part for Yours {
            fn record(&self, row: &Row) -> Vec<(usize, u8)> {
                if row.user == Some(USER) {
                    vec![(0x71, 1), (0x72, 1)]
                } else {
                    Vec::new()
                }
            }
            unsafe fn after(&self, row: &Row, out: usize) {
                // SAFETY: the test's own buffer.
                let flags = unsafe { *(out as *const usize) };
                SEEN.store(flags + row.guild, Ordering::SeqCst);
            }
        }

        assert!(add(Box::new(Yours)));
        hook::ORIGINAL.store(builder as hook::RowFn as usize, Ordering::SeqCst);
        let mut mine = record();
        mine.0[0x71..0x73].fill(0);
        let mut other = record();
        other.0[0x71..0x73].fill(0);
        other.0[USER_AT] ^= 1;
        for (r, flags) in [(&mine, 0x0101), (&other, 0)] {
            let mut out = [0usize; 2];
            let at = (&raw mut out) as usize;
            let record = (r as *const Copied) as usize;
            // SAFETY: the stand-in builder over this test's buffers.
            let ret = unsafe { hook::row(at, 2, 3, 0x1000, record, 6, 7, 8, 9, 10, 11, 12) };
            assert_eq!(ret, at);
            assert_eq!(out, [flags, 0x1000 + 68]);
            assert_eq!(SEEN.load(Ordering::SeqCst), flags + 0x1000);
            assert_eq!(r.0[0x71..0x73], [0, 0], "the client's own record");
        }
    }
    /// What [`Part::during`] returns lives exactly as long as the builder runs: it is given back
    /// before any [`Part::after`], and also when the builder unwinds.
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    #[test]
    fn what_a_part_holds_is_given_back_right_after_the_builder() {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        use std::sync::atomic::Ordering;

        /// The one user this part looks at, so that it leaves the other test's rows alone.
        const HELD: u64 = USER ^ 2;
        /// The second argument that makes the stand-in builder panic.
        const DIE: usize = 0xdead;
        static EVENTS: Mutex<Vec<&str>> = Mutex::new(Vec::new());
        fn event(name: &'static str) {
            EVENTS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(name);
        }

        #[allow(clippy::too_many_arguments)]
        unsafe extern "C-unwind" fn builder(
            out: usize,
            a2: usize,
            _: usize,
            _: usize,
            _: usize,
            _: usize,
            _: usize,
            _: usize,
            _: usize,
            _: usize,
            _: usize,
            _: usize,
        ) -> usize {
            event("built");
            assert_ne!(a2, DIE, "the test's own panic");
            out
        }

        struct Lent;
        impl Drop for Lent {
            fn drop(&mut self) {
                event("given back");
            }
        }
        struct Holds;
        impl Part for Holds {
            fn during(&self, row: &Row) -> Option<Box<dyn std::any::Any>> {
                (row.user == Some(HELD)).then(|| {
                    event("held");
                    Box::new(Lent) as Box<dyn std::any::Any>
                })
            }
            unsafe fn after(&self, row: &Row, _: usize) {
                if row.user == Some(HELD) {
                    event("after");
                }
            }
        }

        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(add(Box::new(Holds)));
        hook::ORIGINAL.store(builder as hook::RowFn as usize, Ordering::SeqCst);
        let mut mine = record();
        mine.0[USER_AT..USER_AT + 8].copy_from_slice(&HELD.to_le_bytes());
        let record = (&raw const mine) as usize;
        let mut out = [0usize; 2];
        let at = (&raw mut out) as usize;
        let call = |a2: usize| {
            EVENTS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            let returned = catch_unwind(AssertUnwindSafe(|| {
                // SAFETY: the stand-in builder over this test's buffers.
                unsafe { hook::row(at, a2, 0, 0, record, 0, 0, 0, 0, 0, 0, 0) }
            }));
            let events = EVENTS.lock().unwrap_or_else(PoisonError::into_inner);
            (returned.ok(), events.clone())
        };
        let whole = vec!["held", "built", "given back", "after"];
        assert_eq!(call(0), (Some(at), whole));
        assert_eq!(call(DIE), (None, vec!["held", "built", "given back"]));
    }
}
