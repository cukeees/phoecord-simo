//! RoleColorEverywhere's `voiceUsers` (task P.97) in Discord's new channel list, whose voice users'
//! names have a render of their own (`phoecord_sigs::locate::voice_name_view`, read on Stable
//! 2.0.101989 and Canary 2.0.102113); the classic list's rows are [`super::voice_user_color`]'s.
//!
//! `render(out, self, window, cx)` asks for the theme with its fourth argument, copies the name's
//! colour out of the same palette slot as the classic row (`channels-default`) and is done with the
//! palette: the later paint uses the copy, which is also part of what decides whether the name is
//! painted again. The detour therefore lends the slot the role's colour for the length of this
//! call and puts the client's own value back right after, also when the original unwinds. The
//! user's and the server's id are in `self`.
//!
//! * **Left alone** in the cases of the classic list, and a build without this render keeps the
//!   classic list's colours: each has its own hook, breaker and log lines.
//! * **Not coloured:** a highlighted or hovered name, which takes other slots.
//! * This list keeps its rows, so a role colour learned later may only show once a row is rebuilt.
//!
//! Not run on Phoenix yet.

use crate::hooks::abi::Memory;
use phoecord_sigs::locate::voice_name_view::{SERVER_AT, USER_AT};

/// Id in the loader log, and the name of this hook's own breaker.
pub const ID: &str = "role_color_voice_list";

/// The user and the server of the name view at `view`; a zero id is none.
pub fn subject(mem: &impl Memory, view: usize) -> (Option<u64>, Option<u64>) {
    let id = |at: usize| {
        let word = mem.word(view.checked_add(at)?)?;
        (view != 0 && word != 0).then_some(word as u64)
    };
    (id(USER_AT), id(SERVER_AT))
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use hook::prepare;

#[cfg(all(windows, target_arch = "x86_64"))]
mod hook {
    use super::{ID, subject};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::ProcessMemory;
    use crate::hooks::guard::LogFn;
    use crate::hooks::voice_user_color::Lender;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// `render(out, self, window, cx) -> out`.
    pub(super) type RenderFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;

    pub(super) static LENDER: OnceLock<Lender> = OnceLock::new();
    pub(super) static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

    /// Prepares the detour on the name view's render at `target`; the caller installs the set.
    ///
    /// # Safety
    /// `target` must be the render and `theme` the theme lookup it calls first with its fourth
    /// argument, both located by `phoecord_sigs::locate::voice_name_view`, the render reading the
    /// name's colour at palette `name_at`.
    pub unsafe fn prepare(
        set: &mut HookSet,
        target: usize,
        theme: usize,
        name_at: usize,
        log: LogFn,
    ) -> Result<(), HookError> {
        // SAFETY: forwarded from the caller's contract.
        let lender = unsafe { Lender::new(ID, theme, name_at, log) };
        if LENDER.set(lender).is_err() {
            return Err(HookError::Detour("already prepared".into()));
        }
        // SAFETY: forwarded from the caller's contract; `render` has the ABI of the function it
        // covers and passes its arguments on as they came.
        let hook = unsafe { set.add(target as *const (), render as RenderFn as *const ()) }?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }

    pub(super) unsafe extern "C-unwind" fn render(
        out: usize,
        view: usize,
        window: usize,
        cx: usize,
    ) -> usize {
        // A local, dropped after the original, also when that unwinds.
        let held = LENDER.get().and_then(|lender| {
            let (user, server) = subject(&ProcessMemory, view);
            // SAFETY: on the render's thread, right before it asks for the theme with `cx`.
            unsafe { lender.lend(user, server, || (cx != 0).then_some(cx)) }
        });
        // SAFETY: the trampoline stored before install, called with the client's own arguments.
        let returned = unsafe {
            let original: RenderFn = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
            original(out, view, window, cx)
        };
        drop(held);
        returned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::ProcessMemory;

    const USER: u64 = 1_315_719_335_662_190_733;
    const SERVER: u64 = 1_423_373_969_997_824_063;

    /// A view of `0xb0` bytes, as the client's, with the two ids.
    fn view(user: u64, server: u64) -> [u64; 0x16] {
        let mut words = [0x11; 0x16];
        words[USER_AT / 8] = user;
        words[SERVER_AT / 8] = server;
        words
    }

    #[test]
    fn the_user_and_the_server_are_read_from_the_view() {
        let of = |v: &[u64; 0x16]| subject(&ProcessMemory, v.as_ptr() as usize);
        assert_eq!(of(&view(USER, SERVER)), (Some(USER), Some(SERVER)));
        assert_eq!(of(&view(USER, 0)), (Some(USER), None));
        assert_eq!(of(&view(0, SERVER)), (None, Some(SERVER)));
        for unread in [0, usize::MAX] {
            assert_eq!(subject(&ProcessMemory, unread), (None, None), "{unread:#x}");
        }
    }

    /// The detour over a stand-in render: the name's slot holds the role's colour while the render
    /// runs and the client's own after it, and the arguments and the result pass through.
    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn the_slot_is_lent_only_while_the_render_runs() {
        use crate::hooks::voice_user_color::Lender;
        use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

        const NAME_AT: usize = 0x1fc;
        const OWN: u32 = 0xdbde_e1ff;
        static SLOT: AtomicUsize = AtomicUsize::new(0);
        static SEEN: AtomicU32 = AtomicU32::new(0);

        fn slot() -> u32 {
            // SAFETY: the test's palette, alive for the whole test.
            unsafe { (SLOT.load(Ordering::Relaxed) as *const u32).read_volatile() }
        }
        /// The context is the theme itself.
        unsafe extern "C-unwind" fn theme(cx: usize) -> usize {
            cx
        }
        unsafe extern "C-unwind" fn original(
            out: usize,
            _view: usize,
            window: usize,
            _cx: usize,
        ) -> usize {
            SEEN.store(slot(), Ordering::Relaxed);
            out + window
        }

        let palette = vec![OWN; 0x400];
        SLOT.store(palette.as_ptr() as usize + NAME_AT, Ordering::Relaxed);
        // The tag at +0x10 (the inner palette itself), then the inner pointer.
        let themed = [0usize, 0, 0, palette.as_ptr() as usize];

        // Ids of this test only: the names model is the process's.
        let (user, server) = (990_000_000_000_000_001, 990_000_000_000_000_002);
        phoecord_plugins::names::shared_names().observe(
            "GUILD_CREATE",
            &phoecord_core::Val::from_json(serde_json::json!({
                "id": server.to_string(),
                "roles": [{"id": "301", "color": 0x00ff00, "position": 1}],
                "members": [{"user": {"id": user.to_string(), "username": "ann"}, "roles": ["301"]}],
            })),
        );
        // SAFETY: a stand-in lookup of the lookup's signature.
        let lender = unsafe {
            Lender::new(
                ID,
                theme as *const () as usize,
                NAME_AT,
                std::sync::Arc::new(|_: &str| {}),
            )
        };
        assert!(hook::LENDER.set(lender).is_ok());
        hook::ORIGINAL.store(original as *const () as usize, Ordering::Release);
        let known = view(user, server);
        let call = |v: &[u64; 0x16]| {
            // SAFETY: the stand-ins above take these arguments.
            unsafe { hook::render(0x1000, v.as_ptr() as usize, 0x20, themed.as_ptr() as usize) }
        };
        assert_eq!(call(&known), 0x1020);
        assert_eq!(SEEN.load(Ordering::Relaxed), 0x00ff_00ff);
        assert_eq!(slot(), OWN, "put back");
        call(&view(user + 1, server));
        assert_eq!(SEEN.load(Ordering::Relaxed), OWN, "an unknown user");
    }
}
