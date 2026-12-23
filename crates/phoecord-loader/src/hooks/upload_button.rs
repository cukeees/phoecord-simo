//! BetterUploadButton: a plain click on the chat box's "+" opens the file dialog, Shift+click
//! opens the attach menu (Vencord: BetterUploadButton, P.28).
//!
//! Inspired by Vencord `src/plugins/betterUploadButton/index.ts` (GPL-3.0-or-later, Copyright
//! (c) Vendicated and contributors), where a click uploads and a right click opens the menu.
//! Phoenix's "+" reacts to the left button only, so the menu moves to Shift+click (owner's
//! ruling, 2026-12-17).
//!
//! The detour sits on the button's click listener (`phoecord_sigs::locate::attach_button`). With
//! Shift held it runs the original, which opens the menu. On a plain click it runs the original
//! too and then presses `Down`, `Enter` ([`MENU_KEYS`]): `Down` highlights the menu's first item,
//! "Upload a File", and `Enter` opens the Windows "Open" dialog (checked by hand on Stable
//! 2.0.101652, phoecord-recon #19). The code that opens the dialog itself is not located (it
//! runs behind a run-time dispatch, probes v19–v25); once it is, `prepare` takes it as `opener`
//! and a plain click calls it instead, without the menu.
//!
//! Windows x64. `[plugins.better_upload_button]`, off by default, read once when the loader
//! starts.

/// The plugin's table in `config.toml`.
pub const ID: &str = "better_upload_button";

/// What a click on "+" does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// The client's own click: the attach menu.
    Menu,
    /// The file dialog, as the menu's "Upload a File".
    Upload,
    /// The client's menu, then [`MENU_KEYS`] to pick "Upload a File" in it.
    MenuThenKeys,
}

/// The keys that pick "Upload a File" in the open "+" menu, as virtual-key codes: `Down`
/// highlights the first item, `Enter` runs it (nothing is highlighted when the menu opens, and
/// `Enter` alone does nothing; checked by hand on Stable 2.0.101652).
pub const MENU_KEYS: &[u16] = &[VK_DOWN, VK_RETURN];
/// `VK_DOWN` and `VK_RETURN`, here so the constant builds on every platform.
const VK_DOWN: u16 = 0x28;
const VK_RETURN: u16 = 0x0D;

/// A click with Shift held keeps the menu. Otherwise the opener runs when it is known, else the
/// menu is opened and [`MENU_KEYS`] pressed when they are known, else the menu stays.
pub fn route(shift: bool, opener_known: bool, keys_known: bool) -> Route {
    match (shift, opener_known, keys_known) {
        (true, _, _) | (false, false, false) => Route::Menu,
        (false, true, _) => Route::Upload,
        (false, false, true) => Route::MenuThenKeys,
    }
}

/// Whether the hook changes anything: only with the opener or the menu's keys known.
pub fn useful(opener: usize) -> bool {
    opener != 0 || !MENU_KEYS.is_empty()
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::prepare;

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{Route, route};
    use crate::hook::{HookError, HookSet};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The click listener, `fn(pane, event, window, cx)`, passed on as eight words so a stack
    /// argument survives.
    type ClickFn =
        unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize, usize, usize);
    /// The file dialog's opener, as the "Upload a File" item calls it on the pane, with the
    /// window and the context; not located yet (phoecord-recon #19), so 0 for now.
    type OpenFn = unsafe extern "C-unwind" fn(usize, usize, usize);

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static OPENER: AtomicUsize = AtomicUsize::new(0);

    /// Presses `keys` (down and up, in order) after the menu had time to open, on a thread of its
    /// own, only if a window of the client is still in front then.
    fn press_later(keys: &'static [u16]) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        };
        let key = |vk: u16, flags: u32| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let _ = std::thread::Builder::new()
            .name("phoecord-upload-keys".into())
            .spawn(move || {
                std::thread::sleep(crate::ui::clipboard::SETTLE);
                if !crate::ui::clipboard::client_in_front() {
                    return;
                }
                let inputs = keys
                    .iter()
                    .flat_map(|&vk| [key(vk, 0), key(vk, KEYEVENTF_KEYUP)])
                    .collect::<Vec<_>>();
                // SAFETY: initialised keyboard inputs of the size given.
                unsafe {
                    SendInput(
                        inputs.len() as u32,
                        inputs.as_ptr(),
                        size_of::<INPUT>() as i32,
                    );
                }
            });
    }

    fn shift_held() -> bool {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};
        // SAFETY: reads the calling thread's key state, the UI thread that runs the click.
        (unsafe { GetKeyState(i32::from(VK_SHIFT)) } as u16 & 0x8000) != 0
    }

    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn click(
        pane: usize,
        event: usize,
        window: usize,
        cx: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
    ) {
        let opener = OPENER.load(Ordering::Acquire);
        match route(shift_held(), opener != 0, !super::MENU_KEYS.is_empty()) {
            Route::Upload => {
                // SAFETY: `prepare` stored the opener located for this build; it takes the pane,
                // window and context the listener got.
                unsafe {
                    let open: OpenFn = std::mem::transmute(opener);
                    open(pane, window, cx);
                }
            }
            route @ (Route::Menu | Route::MenuThenKeys) => {
                // SAFETY: stored by `prepare` before the hook was installed; the original runs
                // with Phoenix's own arguments.
                unsafe {
                    let original: ClickFn = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
                    original(pane, event, window, cx, a4, a5, a6, a7);
                }
                if route == Route::MenuThenKeys {
                    press_later(super::MENU_KEYS);
                }
            }
        }
    }

    /// Prepares the detour over the "+" click listener at `target`. `opener` is the file
    /// dialog's opener, or 0 while it is not located (then a click opens the menu, and presses
    /// [`super::MENU_KEYS`] when they are known).
    ///
    /// # Safety
    /// `target` must be the click listener located by `locate::attach_button`, with enough
    /// relocatable bytes at its start, and `opener`, when not 0, a function taking the pane,
    /// window and context.
    pub unsafe fn prepare(
        set: &mut HookSet,
        target: usize,
        opener: usize,
    ) -> Result<(), HookError> {
        OPENER.store(opener, Ordering::Release);
        // SAFETY: forwarded from the caller's contract; `click` takes and passes on every
        // argument word.
        let hook = unsafe { set.add(target as *const (), click as ClickFn as *const ()) }?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_keeps_the_menu_and_the_opener_goes_before_the_keys() {
        for opener in [false, true] {
            for keys in [false, true] {
                assert_eq!(route(true, opener, keys), Route::Menu);
            }
        }
        assert_eq!(route(false, true, false), Route::Upload);
        assert_eq!(route(false, true, true), Route::Upload);
        assert_eq!(route(false, false, true), Route::MenuThenKeys);
        assert_eq!(route(false, false, false), Route::Menu);
    }

    #[test]
    fn the_menu_keys_are_down_then_enter() {
        assert_eq!(MENU_KEYS, [0x28, 0x0D]);
        assert!(useful(0));
    }
}
