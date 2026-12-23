//! Marks after the recipient's name in the DM list on Discord 2.0.x (Windows x86-64), where the
//! DM row is no `DmRowView` but a function building GPUI `Div`s: UserVoiceShow's voice badge,
//! through the member decorations the way Phoenix mods do (`members::install_dm`).
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! The DM row renderer adds the box built around the recipient's name to the row with one call
//! of `Div::child(sret, div, &name)` (`phoecord_sigs::locate::rows::dm_row`, the call that also
//! loads `dm-status`). That `call rel32` is pointed at a stub that first runs an island,
//! `mov r9, rbp`, so [`install`]'s detour gets the row's frame as a fourth argument, and then
//! jumps to the detour. The detour runs the client's `Div::child`, reads the recipient's
//! `Option<UserId>` from the frame at the decoded offsets ([`recipient`]: a group DM has none and
//! gets nothing), and pushes the marks onto the returned `Div` as one row after the name
//! ([`crate::hooks::name_marks`]).
//!
//! Nothing is redrawn when someone joins or leaves voice: the badge follows at the DM list's next
//! draw (hover, scroll, a new message). The first row drawn and the first marks are logged.

use crate::hooks::abi::Memory;

/// Snowflakes from 2015 on are far above this; anything below is not a user id.
pub const MIN_SNOWFLAKE: u64 = 1 << 40;

/// The DM's recipient from the row's frame at `frame`: the `Option<UserId>`'s tag at `+some`,
/// its id at `+user`. `None` for a group DM (no recipient), an unreadable frame or a word that is
/// no user id.
pub fn recipient(mem: &dyn Memory, frame: usize, some: usize, user: usize) -> Option<u64> {
    if frame == 0 || mem.word(frame.checked_add(some)?)? == 0 {
        return None;
    }
    let id = mem.word(frame.checked_add(user)?)? as u64;
    (id >= MIN_SNOWFLAKE).then_some(id)
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::{Marks, install};

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::recipient;
    use crate::hook::HookError;
    use crate::hooks::element::Builders;
    use crate::hooks::guard::{Breaker, LogFn};
    use crate::hooks::name_marks::{NameMark, push_after};
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// `Div::child` by value, as the DM row adds the name box: `(sret, div, &child) -> sret`.
    type ChildFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void;

    /// What to put after the name of a DM with `user`.
    pub type Marks = Box<dyn Fn(u64) -> Vec<NameMark> + Send + Sync>;

    struct State {
        child: ChildFn,
        some: usize,
        user: usize,
        builders: Builders,
        marks: Marks,
        log: LogFn,
        breaker: Breaker,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    const LOG_FIRST_ROW: u32 = 1;
    const LOG_FIRST_MARK: u32 = 2;
    const LOG_FIRST_ERROR: u32 = 4;

    fn once(state: &State, bit: u32, line: impl FnOnce() -> String) {
        if LOGGED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
            (state.log)(&line());
        }
    }

    /// Points the DM row's name call at `site` (an absolute address) at the detour, through
    /// `island`.
    ///
    /// # Safety
    /// `site` must be the DM row's `call rel32` of `Div::child(sret, div, &child)`, `island` the
    /// code handing the row's frame register over in `r9`, `some` and `user` the frame offsets of
    /// the recipient's `Option<UserId>`, and `builders` the client's own (with text, styling and
    /// layout).
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn install(
        site: usize,
        island: &[u8],
        some: usize,
        user: usize,
        builders: Builders,
        marks: Marks,
        log: LogFn,
    ) -> Result<(), HookError> {
        let target = call_target(site).ok_or_else(|| {
            HookError::Detour(format!("{site:#x} is not a call rel32 of the DM name"))
        })?;
        // SAFETY: the caller's contract: the call's own `Div::child`, stored before the call can
        // reach the detour.
        let child = unsafe { std::mem::transmute::<usize, ChildFn>(target) };
        let state = State {
            child,
            some,
            user,
            builders,
            marks,
            log,
            breaker: Breaker::new("dm_name"),
        };
        if STATE.set(state).is_err() {
            return Err(HookError::Detour("the DM name hook is already in".into()));
        }
        // SAFETY: a `call rel32` of a three-argument `Div::child` (caller's contract); the island
        // only sets `r9`, which the call does not pass, and the detour calls the target with the
        // three arguments it came with.
        let old = unsafe {
            crate::hooks::context_menu::redirect_call_through(
                site,
                island,
                child_detour as *const () as usize,
            )
        }?;
        if old != target {
            return Err(HookError::Detour(format!(
                "{site:#x} called {old:#x}, not {target:#x}"
            )));
        }
        Ok(())
    }

    /// The target of the `call rel32` at `site`.
    fn call_target(site: usize) -> Option<usize> {
        use crate::hooks::abi::Memory;
        let mut b = [0u8; 5];
        if !crate::hooks::ProcessMemory.read(site, &mut b) || b[0] != 0xE8 {
            return None;
        }
        let rel = i32::from_le_bytes([b[1], b[2], b[3], b[4]]);
        (site + 5).checked_add_signed(rel as isize)
    }

    /// Runs the client's `Div::child`, then pushes the recipient's marks onto the `Div` it
    /// returned. `frame` is what the island put in `r9`: the row's frame register.
    unsafe extern "C" fn child_detour(
        out: *mut c_void,
        div: *mut c_void,
        child: *mut c_void,
        frame: usize,
    ) -> *mut c_void {
        let Some(state) = STATE.get() else {
            return out;
        };
        // SAFETY: forwards `Div::child`'s own arguments.
        let row = unsafe { (state.child)(out, div, child) };
        if row.is_null() {
            return row;
        }
        once(state, LOG_FIRST_ROW, || {
            "dm name: first DM row built".to_owned()
        });
        state.breaker.guard(
            &state.log,
            || (),
            || {
                let Some(user) =
                    recipient(&crate::hooks::ProcessMemory, frame, state.some, state.user)
                else {
                    return;
                };
                let marks = (state.marks)(user);
                if marks.is_empty() {
                    return;
                }
                // SAFETY: on the UI thread inside the DM row's render, `row` the live `Div`
                // `Div::child` just returned, not yet an element.
                match unsafe { push_after(&state.builders, row as usize, &marks) } {
                    Ok(_) => once(state, LOG_FIRST_MARK, || {
                        format!("dm name: first marks drawn ({} mark(s))", marks.len())
                    }),
                    Err(e) => once(state, LOG_FIRST_ERROR, || {
                        format!("dm name: marks not drawn ({e:?})")
                    }),
                }
            },
        );
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words at `0x1000`, nothing readable past them.
    struct Frame(Vec<u64>);

    impl Memory for Frame {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let Some(at) = addr.checked_sub(0x1000) else {
                return false;
            };
            let bytes: Vec<u8> = self.0.iter().flat_map(|w| w.to_le_bytes()).collect();
            match bytes.get(at..at + buf.len()) {
                Some(src) => {
                    buf.copy_from_slice(src);
                    true
                }
                None => false,
            }
        }
    }

    const ID: u64 = 1_219_803_151_180_370_021;

    #[test]
    fn a_one_to_one_dm_names_its_recipient() {
        let frame = Frame(vec![0, 1, ID]);
        assert_eq!(recipient(&frame, 0x1000, 8, 16), Some(ID));
    }

    #[test]
    fn a_group_dm_or_a_bad_word_names_nobody() {
        assert_eq!(
            recipient(&Frame(vec![0, 0, ID]), 0x1000, 8, 16),
            None,
            "no tag"
        );
        assert_eq!(
            recipient(&Frame(vec![0, 1, 42]), 0x1000, 8, 16),
            None,
            "no id"
        );
        assert_eq!(
            recipient(&Frame(vec![1]), 0x1000, 0, 64),
            None,
            "unreadable"
        );
        assert_eq!(recipient(&Frame(vec![1, ID]), 0, 0, 8), None, "no frame");
    }
}
