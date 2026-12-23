//! NoAccidentalCalls: the DM header's voice and video call buttons never show.
//!
//! No Vencord original in its official list; a 2.4.23 port of the reused code's plugin
//! (behaviour kept): a call still starts from the input bar's "+" menu or a right-click, only
//! the one-click header buttons are gone. The single function that answers both buttons
//! (`phoecord_sigs::locate::calls::call_buttons`: `call_buttons(out, client, channel_id) -> out`,
//! both as `Option<CallButton>` in the return slot) is replaced as a whole with a copy that
//! always answers "no button" at both slots, through the same all-ones first word the client's
//! own no-button path writes (private recon notes, `phoecord-sigs`'s `locate::calls`); `client`
//! and `channel_id` are never read, so which buttons a user can still reach does not change.
//!
//! Off until `[plugins.no_accidental_calls] enabled = true`. Read when the client starts: a
//! change needs a client restart.

use phoecord_transport::config::Config;

/// The plugin's table in `config.toml`.
pub const ID: &str = "no_accidental_calls";

/// Whether the user switched it on.
pub fn wanted(cfg: &Config) -> bool {
    cfg.is_enabled(ID)
}

#[cfg(any(
    all(windows, target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
pub use install::prepare;

#[cfg(any(
    all(windows, target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
mod install {
    use crate::hook::{HookError, HookSet};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// `Option<CallButton>`'s `None`, in the first word of a slot (the same all-ones word the
    /// client's own no-button path writes, `locate::calls::call_buttons`'s doc).
    const NO_BUTTON: u64 = u64::MAX;

    /// Byte offset of the video button's slot in `call_buttons`' output, set once in
    /// [`prepare`] before the hook set is installed (the voice button's slot is always at 0).
    static VIDEO_OFFSET: AtomicUsize = AtomicUsize::new(0);

    /// Windows x64: `call_buttons(out: *mut u8, client: *const u8, channel_id: u64) -> *mut u8`,
    /// which answers both buttons as `Option<CallButton>` in `out`.
    type CallButtonsFn = unsafe extern "C" fn(*mut u8, *const u8, u64) -> *mut u8;

    /// Prepares NoAccidentalCalls's detour over the DM header's call-buttons function at
    /// `target`, whose video slot sits `video` bytes into its output.
    ///
    /// # Safety
    /// `target` must be the entry of `call_buttons`, located by the structural locator, with
    /// enough relocatable bytes at its start; `video` must be its `video` offset on this build.
    pub unsafe fn prepare(set: &mut HookSet, target: usize, video: usize) -> Result<(), HookError> {
        VIDEO_OFFSET.store(video, Ordering::Release);
        // SAFETY: forwarded from the caller's contract; `no_calls` has the signature and ABI of
        // the function it replaces and writes only inside the output buffer the client passes.
        let detour = no_calls as CallButtonsFn as usize;
        // arm64 passes the return slot in x8: a stub moves it to the detour's first argument.
        #[cfg(target_os = "macos")]
        let detour = crate::macos::call::sret_entry(detour)
            .map_err(|e| HookError::Detour(format!("{e:?}")))?;
        // SAFETY: as above; on arm64 the stub gives `no_calls` the x86-64 shape.
        unsafe { set.add(target as *const (), detour as *const ()) }.map(drop)
    }

    /// Always answers "no button" at both slots; the original is never called.
    unsafe extern "C" fn no_calls(out: *mut u8, _client: *const u8, _channel_id: u64) -> *mut u8 {
        let video = VIDEO_OFFSET.load(Ordering::Acquire);
        // SAFETY: the client passes its own output buffer, which the original always writes in
        // full; writing its two `Option<CallButton>` slots with their `None` pattern is the only
        // write this function makes.
        unsafe {
            out.cast::<u64>().write_unaligned(NO_BUTTON);
            out.add(video).cast::<u64>().write_unaligned(NO_BUTTON);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn config(text: &str) -> Config {
        // Tests run in parallel: each call needs its own directory.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "phoecord-calls-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        std::fs::write(&file, text).unwrap();
        let cfg = Config::load(&file).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        cfg
    }

    #[test]
    fn off_by_default() {
        assert!(!wanted(&Config::default()));
        assert!(!wanted(&config("")));
    }

    #[test]
    fn on_when_enabled() {
        assert!(wanted(&config(
            "[plugins.no_accidental_calls]\nenabled = true"
        )));
    }
}
