//! NoMiddleClickPaste (P.38) on Linux: a middle click in a text field does not paste the primary
//! selection.
//!
//! A middle click in a rich-text field is `rich_text::PastePrimary`: the press arms a flag in the
//! field's state, the release takes it and dispatches the action, and each handler pastes what
//! `gpui::App::read_from_primary` returns ([`phoecord_sigs::locate::middle_paste`]). What the
//! loader does follows `[plugins.no_middle_click_paste] pasteScope`, read once when the loader
//! starts ([`plan`]):
//!
//! - `"always"` (the default): `App::read_from_primary` is overwritten with a `None`
//!   ([`phoecord_sigs::locate::middle_paste::X86_NO_PRIMARY`], `linux::entry`), so no handler has
//!   anything to paste, X11 and Wayland alike, in the rich-text fields and the bare ones.
//! - `"focus"`: the press is detoured ([`prepare`]). Before it runs, the window still has the
//!   focus it had: [`had_focus`] compares its focused id with the field's. When the field did not
//!   have it, the flag is cleared after the press, so the release dispatches nothing. The press
//!   itself still focuses the field and places the caret, as Vencord leaves the mouse-down alone.
//!   A bare gpui-base field (no rich-text state) pastes as before in this mode.
//!
//! Read from the code of Linux Stable 2.0.101989; not run on a Linux machine yet (2.5.1).

use super::abi::Memory;
use phoecord_plugins::no_middle_click_paste::{FOCUS, PLUGIN_ID, blocks};
use phoecord_sigs::locate::middle_paste::MiddlePress;

/// The plugin's table in `config.toml`.
pub const ID: &str = PLUGIN_ID;
/// Its setting.
pub const SCOPE: &str = "pasteScope";

/// What the loader does for the user's `pasteScope`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// The plugin is off: nothing is touched.
    Off,
    /// Every middle-click paste is refused: the primary read answers `None`.
    Never,
    /// Only a paste into a field that did not have the focus is refused: the press is hooked.
    Unfocused,
}

/// The plan for `enabled` and the `pasteScope` value, by the plugin's own rule: when even a
/// focused field is refused, every paste is.
pub fn plan(enabled: bool, scope: Option<&str>) -> Plan {
    if !enabled {
        Plan::Off
    } else if blocks(scope, true) {
        Plan::Never
    } else {
        Plan::Unfocused
    }
}

/// [`plan`] from the user's config.
pub fn plan_of(config: &phoecord_transport::config::Config) -> Plan {
    let scope = config
        .plugins
        .get(ID)
        .and_then(|t| t.get(SCOPE))
        .and_then(|v| v.as_str());
    plan(config.is_enabled(ID), scope)
}

/// Whether the field at `state` had the focus when the press reached it: the window its
/// captures (`[closure]`) hold has a focused id and it is the field's. `None` when a read is
/// refused.
pub fn had_focus(
    mem: &dyn Memory,
    layout: &MiddlePress,
    closure: usize,
    state: usize,
) -> Option<bool> {
    let captures = mem.word(closure)?;
    let window = mem.word(captures.checked_add(layout.captures_window)?)?;
    let mut focused = [0u8; 8];
    let mut field = [0u8; 8];
    if !mem.read(window.checked_add(layout.window_focus)?, &mut focused)
        || !mem.read(state.checked_add(layout.focus_handle)?, &mut field)
    {
        return None;
    }
    // `Option<FocusId>`: `None` is a zero first half.
    let some = focused[..4] != [0; 4];
    Some(some && focused == field)
}

/// Whether the press is disarmed with `pasteScope = "focus"`: only when the field is known not to
/// have had the focus (an unreadable state leaves the client's paste alone).
pub fn disarms(had_focus: Option<bool>) -> bool {
    had_focus.is_some_and(|focused| blocks(Some(FOCUS), focused))
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub use linux::prepare;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod linux {
    use super::super::guard::{Breaker, LogFn};
    use super::{MiddlePress, disarms, had_focus};
    use crate::hook::{HookError, HookSet};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct State {
        layout: MiddlePress,
        log: LogFn,
        breaker: Breaker,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

    /// Two return registers (`rax`, `rdx`): whatever the press gives back passes through whole.
    #[repr(C)]
    struct Returned(usize, usize);

    type Six = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize) -> Returned;

    /// Adds the detour on the press at `base + layout.press` to `set` (installed with the set).
    ///
    /// # Safety
    /// `layout` must be what the structural locator found on this running client, and `base` its
    /// load bias.
    pub unsafe fn prepare(
        set: &mut HookSet,
        base: usize,
        layout: MiddlePress,
        log: LogFn,
    ) -> Result<(), HookError> {
        let state = State {
            layout,
            log,
            breaker: Breaker::new("no_middle_click_paste"),
        };
        if STATE.set(state).is_err() {
            return Err(HookError::Detour(
                "the middle press hook is already prepared".into(),
            ));
        }
        let target = (base + layout.press) as *const ();
        // SAFETY: forwarded from the caller's contract: `target` is the press closure's entry,
        // whose six register arguments the entry passes on unchanged.
        let hook = unsafe { set.add(target, press_entry as *const ())? };
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }

    /// The press (System V): `rdi` = the closure, `rsi` = the field's `RichTextState`, `rdx` its
    /// `Any` vtable, `rcx` = the app. The focus is read before the press moves it to the field.
    unsafe extern "C-unwind" fn press_entry(
        closure: usize,
        state: usize,
        c: usize,
        d: usize,
        e: usize,
        f: usize,
    ) -> Returned {
        let hook = STATE.get();
        let before = hook.and_then(|h| {
            h.breaker.guard(
                &h.log,
                || None,
                || had_focus(&crate::hooks::ProcessMemory, &h.layout, closure, state),
            )
        });
        // SAFETY: the relocated press, stored before the hook was enabled, called with what the
        // client called this with.
        let out = unsafe {
            std::mem::transmute::<usize, Six>(ORIGINAL.load(Ordering::Acquire))(
                closure, state, c, d, e, f,
            )
        };
        if let Some(h) = hook
            && disarms(before)
        {
            // SAFETY: `state` is the `&mut RichTextState` the client handed the press, alive and
            // borrowed for the whole call that is still running in `App::update_entity`; the
            // press has just written this flag byte itself at the offset its own code uses.
            unsafe { ((state + h.layout.armed) as *mut u8).write(0) };
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads from a few `(address, bytes)` regions; anything else is refused.
    struct Regions(Vec<(usize, Vec<u8>)>);

    impl Memory for Regions {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            self.0.iter().any(|(at, bytes)| {
                let Some(off) = addr.checked_sub(*at) else {
                    return false;
                };
                let Some(src) = bytes.get(off..off + buf.len()) else {
                    return false;
                };
                buf.copy_from_slice(src);
                true
            })
        }
    }

    const LAYOUT: MiddlePress = MiddlePress {
        press: 0x4_0000,
        captures_window: 0x18,
        focus_handle: 0xa8,
        armed: 0x300,
        window_focus: 0x2200,
    };
    const CLOSURE: usize = 0x1000;
    const CAPTURES: usize = 0x2000;
    const WINDOW: usize = 0x10_0000;
    const STATE: usize = 0x20_0000;

    /// The closure, its captures, the window's focus and the field's focus handle.
    fn memory(window_focus: [u32; 2], field: [u32; 2]) -> Regions {
        let words = |w: &[usize]| w.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        let ids = |id: [u32; 2]| id.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        Regions(vec![
            (CLOSURE, words(&[CAPTURES])),
            (CAPTURES, words(&[1, 0x3000, 0, WINDOW])),
            (WINDOW + LAYOUT.window_focus, ids(window_focus)),
            (STATE + LAYOUT.focus_handle, ids(field)),
        ])
    }

    #[test]
    fn the_scope_picks_the_hook() {
        assert_eq!(plan(false, None), Plan::Off);
        assert_eq!(plan(false, Some("focus")), Plan::Off);
        assert_eq!(plan(true, None), Plan::Never);
        assert_eq!(plan(true, Some("always")), Plan::Never);
        assert_eq!(plan(true, Some("nonsense")), Plan::Never);
        assert_eq!(plan(true, Some("focus")), Plan::Unfocused);
    }

    #[test]
    fn a_field_has_the_focus_when_the_window_focuses_its_handle() {
        let mem = memory([7, 3], [7, 3]);
        assert_eq!(had_focus(&mem, &LAYOUT, CLOSURE, STATE), Some(true));
        // Another field has it.
        let mem = memory([8, 3], [7, 3]);
        assert_eq!(had_focus(&mem, &LAYOUT, CLOSURE, STATE), Some(false));
        let mem = memory([7, 4], [7, 3]);
        assert_eq!(had_focus(&mem, &LAYOUT, CLOSURE, STATE), Some(false));
        // Nothing has it.
        let mem = memory([0, 0], [0, 0]);
        assert_eq!(had_focus(&mem, &LAYOUT, CLOSURE, STATE), Some(false));
    }

    #[test]
    fn an_unreadable_press_is_unknown_and_left_alone() {
        let mem = Regions(Vec::new());
        assert_eq!(had_focus(&mem, &LAYOUT, CLOSURE, STATE), None);
        assert!(!disarms(None));
    }

    #[test]
    fn only_a_press_on_an_unfocused_field_is_disarmed() {
        assert!(disarms(Some(false)));
        assert!(!disarms(Some(true)));
    }
}
