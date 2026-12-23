//! The early hooks on Linux (task 3.4.3): what `DllMain` installs before the client's code runs
//! on Windows (`client_state`, `gateway_send_text`, the two list orders), from the constructor
//! before the client's `main`. The access gate is not one of them, same as on macOS: craciu25yt's
//! report (#906) showed Discord's own Phoenix access screen does reach Linux, but the constructor
//! has no structural result yet to find it in, so `linux::entry::patch_access` does it later, from
//! the worker thread, once the structural scan has run (the sign-in path re-reads the gate on
//! every render, so a late patch still catches it).
//!
//! Each target is placed by the cached structural result of this build ([`super::locate`]: the
//! constructor has no time to locate anything itself, as on Windows) and hooked only when it has a
//! **System V entry** ([`sysv_entry`]). The Windows detours are naked functions that read their
//! arguments from `rcx` / `rdx` / `r8` / `r9` and the structures by the Windows build's offsets;
//! on Linux Phoenix the same function takes them in `rdi` / `rsi` / `rdx` / `rcx`, so placing a
//! Windows entry there would corrupt the client. Until 3.4.4 brings the System V entries, every
//! target is located and logged and nothing is patched: the client runs untouched.
//!
//! One write does go in here: HideNitroClutter's rows (`crate::hooks::hide_nitro_clutter`), a
//! data pointer per row in the client's static slots, which the client copies once `main` runs.
//!
//! Nothing here logs (the worker does, [`status`]); nothing panics out of the constructor.

use super::running::Running;
use crate::found::{CLIENT_STATE, DM_LIST_IDS, GATEWAY_SEND_TEXT, RAIL_ITEMS_CLONE};
use crate::structural::Structural;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The constructor's early hooks, in install order.
pub const EARLY: [&str; 4] = [
    CLIENT_STATE,
    GATEWAY_SEND_TEXT,
    RAIL_ITEMS_CLONE,
    DM_LIST_IDS,
];

/// A System V detour for an early target: the entry the target jumps to, and where the entry
/// finds the relocated original (the Windows modules' `ORIGINAL`).
#[derive(Clone, Copy)]
pub struct SysvEntry {
    pub entry: *const (),
    pub original: &'static AtomicUsize,
}

/// The System V entry of an early target. None exists yet: the hooks' Linux entries and their
/// structure layouts on the Linux build are task 3.4.4, which answers here per target
/// (`CLIENT_STATE => Some(SysvEntry { .. })`).
pub fn sysv_entry(name: &str) -> Option<SysvEntry> {
    let _ = name;
    None
}

/// What the constructor did, one line per hook, for the worker's log.
static STATUS: OnceLock<Vec<String>> = OnceLock::new();

/// What [`install`] did; empty before it ran.
pub fn status() -> &'static [String] {
    STATUS.get().map_or(&[], Vec::as_slice)
}

/// Installs what can be installed, from the constructor; never panics out.
pub fn install(data_dir: Option<std::path::PathBuf>) {
    let lines = std::panic::catch_unwind(|| run(data_dir))
        .unwrap_or_else(|_| vec!["early hooks: the install panicked; none is in".to_string()]);
    let _ = STATUS.set(lines);
}

fn run(data_dir: Option<std::path::PathBuf>) -> Vec<String> {
    // The access gate is patched later, from the worker thread (module doc), not here.
    let mut out = Vec::new();
    let running = match Running::read() {
        Ok(r) => r,
        Err(e) => {
            out.push(format!("early hooks off: {e}"));
            return out;
        }
    };
    let Some(build) = running.build() else {
        out.push(format!(
            "early hooks off: no build in the path of {} (a phoenix-x.y.z folder)",
            running.exe.display()
        ));
        return out;
    };
    let cached = data_dir
        .map(|d| super::locate::cache_path(&d))
        .and_then(|c| super::locate::cached_by_version(&c, &build));
    let Some(targets) = cached else {
        out.push(format!(
            "early hooks off: nothing located for build {build} yet (`phoecord launch` locates \
             before the client starts; this run's worker does it otherwise)"
        ));
        return out;
    };
    let s = Structural { targets };
    for name in EARLY {
        let line = match s.rva(name) {
            Some(Ok(rva)) => place(&running, name, rva),
            Some(Err(e)) => format!("{name}: not located ({e}); not hooked"),
            None => format!("{name}: no structural locator; not hooked"),
        };
        out.push(line);
    }
    // HideNitroClutter's rows: the client copies their slots once `main` runs, so here or never.
    let config = phoecord_transport::config::Config::load(
        &phoecord_transport::config::Paths::resolve().config,
    )
    .unwrap_or_default();
    let hidden = crate::hooks::hide_nitro_clutter::wanted(&config);
    out.extend(crate::hooks::hide_nitro_clutter::install_rows(
        &running,
        &s.targets.tweaks,
        &hidden,
    ));
    out
}

/// Hooks `name` at `rva` when it has a System V entry; the line says what happened.
fn place(running: &Running, name: &str, rva: u32) -> String {
    let Some(sysv) = sysv_entry(name) else {
        return format!(
            "{name}: located at rva {rva:#x}; not hooked: its detour reads Win64 registers, the \
             System V entry is task 3.4.4"
        );
    };
    let inside = running
        .code()
        .is_ok_and(|(start, code)| (start..start + code.len() as u32).contains(&rva));
    if !inside {
        return format!("{name}: rva {rva:#x} is outside the code; not hooked");
    }
    let target = running.address(rva);
    let Ok(mut set) = crate::hook::global().lock() else {
        return format!("{name}: the hook set is poisoned; not hooked");
    };
    let before = set.len();
    // SAFETY: `target` is the entry of the function the structural locator found for `name` on
    // this build, inside the executable's code; `sysv.entry` is the System V detour written for
    // that very function, with its signature and ABI.
    let added = unsafe { set.add(target as *const (), sysv.entry) };
    let result = added.and_then(|hook| {
        sysv.original
            .store(hook.original() as usize, Ordering::Release);
        set.install_all()
    });
    match result {
        Ok(()) => format!("{name}: hook in at rva {rva:#x} before the client started"),
        Err(e) => {
            let _ = set.roll_back(before);
            format!("{name}: not hooked: {e}")
        }
    }
}
