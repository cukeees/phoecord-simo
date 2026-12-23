//! The title of PhoeCord's pages in the settings pane's header (task 2.3.24).
//!
//! The pane's header (`0x112255`) reads the client's page byte and asks the page-title function
//! (`0x8b77abe`, `(out: *mut SharedString, page: u8)`) for the title of that page: with a PhoeCord
//! page open the client is on the developer page, so the header says "Developer". Two inline
//! detours: the header sets a flag while it runs, and the title function, when that flag is set
//! and the page asked for is [`CARRIER`], writes the open PhoeCord page's name over what the
//! original gave. The title function is also used for the sidebar's rows (and 20 other places):
//! without the flag they keep "Developer".
//!
//! **Not run on Phoenix** (static, RE note `settings-sidebar-2.3.24-2026-12-01.md`, later live
//! runs of the section).

use super::element::SharedString;
use super::guard::{Breaker, LogFn};
use super::settings_host::Host;
use super::settings_sidebar::{PhoeCordPage, SELECTION, Selection};
use crate::hook::{HookError, HookSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

struct State {
    log: LogFn,
    breaker: Breaker,
    host: Arc<Host>,
}

static STATE: OnceLock<State> = OnceLock::new();
static HEADER_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static TITLE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// Set while the header runs, on the client's UI thread.
static IN_HEADER: AtomicBool = AtomicBool::new(false);
static LOGGED: AtomicBool = AtomicBool::new(false);

/// What the page title of `page` asked for from the header should be, if not the client's: the
/// open PhoeCord page's name, for the carrier page only.
pub fn title_for(
    in_header: bool,
    page: u8,
    selection: &Selection,
    name: impl Fn(PhoeCordPage) -> Option<&'static str>,
) -> Option<&'static str> {
    if !in_header || page != super::settings_sidebar::carrier() {
        return None;
    }
    name(selection.current()?)
}

/// # Safety
/// `header` and `title` must be the settings pane's header and the page title function of this
/// running client ([`crate::found::SettingsTitle`]).
pub unsafe fn prepare(
    set: &mut HookSet,
    header: usize,
    title: usize,
    host: Arc<Host>,
    log: LogFn,
) -> Result<(), HookError> {
    let state = State {
        log,
        breaker: Breaker::new("settings_title"),
        host,
    };
    if STATE.set(state).is_err() {
        return Err(HookError::Detour(
            "the settings title hook is already prepared".into(),
        ));
    }
    // macOS (P.89): both return through `x8`; a stub hands each call to its entry with the slot
    // first, and the originals are called back through thunks that move it to `x8` again.
    #[cfg(target_os = "macos")]
    let (header_detour, title_detour) = (
        crate::macos::call::sret_entry(header_entry as *const () as usize)?,
        crate::macos::call::sret_entry(title_entry as *const () as usize)?,
    );
    #[cfg(not(target_os = "macos"))]
    let (header_detour, title_detour) = (
        header_entry as *const () as usize,
        title_entry as *const () as usize,
    );
    #[cfg(target_os = "macos")]
    let original = |at: *const ()| crate::macos::call::sret_thunk(at as usize);
    #[cfg(not(target_os = "macos"))]
    let original = |at: *const ()| Ok::<usize, HookError>(at as usize);
    // SAFETY: forwarded from the caller's contract; the entries pass every argument on.
    unsafe {
        let hook = set.add(header as *const (), header_detour as *const ())?;
        HEADER_ORIGINAL.store(original(hook.original())?, Ordering::Release);
        let hook = set.add(title as *const (), title_detour as *const ())?;
        TITLE_ORIGINAL.store(original(hook.original())?, Ordering::Release);
    }
    Ok(())
}

#[cfg(windows)]
/// The header takes four register arguments and no stack ones: `rcx`..`r9` wait in the frame
/// while [`header_enter`] runs. The stack stays 16-byte aligned at every call.
#[unsafe(naked)]
unsafe extern "C" fn header_entry() {
    std::arch::naked_asm!(
        "push rsi",
        "push rdi",
        "sub rsp, 0x48",
        "mov rsi, rcx",
        "mov rdi, rdx",
        "mov [rsp + 0x38], r8",
        "mov [rsp + 0x40], r9",
        "call {enter}",
        "mov rcx, rsi",
        "mov rdx, rdi",
        "mov r8, [rsp + 0x38]",
        "mov r9, [rsp + 0x40]",
        "call qword ptr [rip + {original}]",
        "mov [rsp + 0x30], rax",
        "call {leave}",
        "mov rax, [rsp + 0x30]",
        "add rsp, 0x48",
        "pop rdi",
        "pop rsi",
        "ret",
        enter = sym header_enter,
        leave = sym header_leave,
        original = sym HEADER_ORIGINAL,
    );
}

extern "C" fn header_enter() {
    IN_HEADER.store(true, Ordering::Relaxed);
}

extern "C" fn header_leave() {
    IN_HEADER.store(false, Ordering::Relaxed);
}

#[cfg(windows)]
/// `rcx` = the title's output, `dl` = the page. The original runs first; [`title_after`] may then
/// write over its output. `rax` is the original's.
#[unsafe(naked)]
unsafe extern "C" fn title_entry() {
    std::arch::naked_asm!(
        "push rsi",
        "push rdi",
        "sub rsp, 0x28",
        "mov rsi, rcx",
        "mov rdi, rdx",
        "call qword ptr [rip + {original}]",
        "mov [rsp + 0x20], rax",
        "mov rcx, rsi",
        "mov rdx, rdi",
        "call {after}",
        "mov rax, [rsp + 0x20]",
        "add rsp, 0x28",
        "pop rdi",
        "pop rsi",
        "ret",
        after = sym title_after,
        original = sym TITLE_ORIGINAL,
    );
}

extern "C" fn title_after(out: usize, page: usize) {
    if !IN_HEADER.load(Ordering::Relaxed) {
        return;
    }
    let Some(state) = STATE.get() else { return };
    state.breaker.guard(
        &state.log,
        || (),
        || {
            let name = |which| state.host.sidebar_labels().map(|l| l.page(which));
            let Some(text) = title_for(true, (page & 0xff) as u8, &SELECTION, name) else {
                return;
            };
            // SAFETY: `out` is the output the title function has just written, a `SharedString`
            // of its own caller's; the old text is a static string of the client's or is left
            // to leak, and the new one is `'static`.
            unsafe { (out as *mut SharedString).write(SharedString::of(text)) };
            if !LOGGED.swap(true, Ordering::Relaxed) {
                (state.log)("settings title: PhoeCord's page named in the header");
            }
        },
    );
}

/// The header and the title on macOS, as an `sret_entry` stub hands them over: the slot (`x8`)
/// first, then `x0`..`x6`. Their originals are thunks taking the same shape back.
#[cfg(target_os = "macos")]
type Eight =
    unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> usize;

/// The header on macOS: every register argument passes to the original with the flag set around it.
#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
unsafe extern "C-unwind" fn header_entry(
    out: usize,
    a: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
    f: usize,
    g: usize,
) -> usize {
    header_enter();
    // SAFETY: the thunk of the relocated header, stored before the hook was enabled, called with
    // what the client called this with.
    let r = unsafe {
        std::mem::transmute::<usize, Eight>(HEADER_ORIGINAL.load(Ordering::Acquire))(
            out, a, b, c, d, e, f, g,
        )
    };
    header_leave();
    r
}

/// The page title on macOS: `x8` = the title's output, `w0` = the page.
#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
unsafe extern "C-unwind" fn title_entry(
    out: usize,
    page: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
    f: usize,
    g: usize,
) -> usize {
    // SAFETY: as in `header_entry`.
    let r = unsafe {
        std::mem::transmute::<usize, Eight>(TITLE_ORIGINAL.load(Ordering::Acquire))(
            out, page, b, c, d, e, f, g,
        )
    };
    title_after(out, page);
    r
}

/// Two return registers (`rax`, `rdx`), as System V returns a 16-byte value: whatever the
/// original gives back passes through whole.
#[cfg(target_os = "linux")]
#[repr(C)]
struct Returned(usize, usize);

#[cfg(target_os = "linux")]
type Six = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize) -> Returned;

/// The header on Linux (System V, 3.4.4): its register arguments are passed through to the
/// original with the flag set around it.
#[cfg(target_os = "linux")]
unsafe extern "C-unwind" fn header_entry(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
    f: usize,
) -> Returned {
    header_enter();
    // SAFETY: the relocated header, stored before the hook was enabled, called with what the
    // client called this with.
    let out = unsafe {
        std::mem::transmute::<usize, Six>(HEADER_ORIGINAL.load(Ordering::Acquire))(a, b, c, d, e, f)
    };
    header_leave();
    out
}

/// The page title on Linux: `rdi` = the title's output, `sil` = the page.
#[cfg(target_os = "linux")]
unsafe extern "C-unwind" fn title_entry(
    out: usize,
    page: usize,
    c: usize,
    d: usize,
    e: usize,
    f: usize,
) -> Returned {
    // SAFETY: as in `header_entry`.
    let r = unsafe {
        std::mem::transmute::<usize, Six>(TITLE_ORIGINAL.load(Ordering::Acquire))(
            out, page, c, d, e, f,
        )
    };
    title_after(out, page);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::settings_sidebar::CARRIER;

    fn name(p: PhoeCordPage) -> Option<&'static str> {
        Some(["Main", "Plugins", "Themes", "Backup"][p as usize])
    }

    #[test]
    fn the_header_names_the_open_page_and_nothing_else_is_renamed() {
        let selection = Selection::new();
        // No page open: the client's title stays.
        assert_eq!(title_for(true, CARRIER, &selection, name), None);
        selection.select(Some(PhoeCordPage::Themes));
        assert_eq!(title_for(true, CARRIER, &selection, name), Some("Themes"));
        // The sidebar's Developer row and every other caller keep the client's title.
        assert_eq!(title_for(false, CARRIER, &selection, name), None);
        // Another page's title is that page's.
        assert_eq!(title_for(true, 3, &selection, name), None);
        // Labels that cannot be kept leave the title alone.
        assert_eq!(title_for(true, CARRIER, &selection, |_| None), None);
    }
}
