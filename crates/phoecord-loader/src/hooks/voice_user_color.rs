//! RoleColorEverywhere's `voiceUsers` (task P.97): a user under a voice channel in the channel
//! list is drawn in their top role's colour, as Vencord's `voiceUsers` option does.
//!
//! On Discord 2.0.x one builder draws a voice user's row (`phoecord_sigs::locate::voice_user_row`).
//! The row's user id is the word at `+0x48` of the struct its fifth argument points at; its third
//! argument is a flag and, when it is set, its fourth is the server's id (seen live on 0.1.0.2498
//! by CallTimer's hook, [`super::voice_user_card`]). The name's text style is made by a closure
//! the builder calls just before the name leaf: it reads the name's colour from the client's
//! palette, `channels-default` (`+0x1fc` on Stable 2.0.101652, probe v28), the same slot the
//! member list's role headers take ([`super::member_header`]), from the palette the theme lookup
//! gives for the context the builder's last argument points to.
//!
//! Its part of the shared hook therefore borrows that one palette slot for the length of the call: when the row's
//! user has a coloured role in the row's server (or, with no server in the arguments, in the
//! server whose voice channel the names model saw them join,
//! [`phoecord_plugins::names::Names::voice_guild`]), the slot holds the role's colour while the
//! original builds the row, and the client's own value is put back right after (also when the
//! original unwinds). A user the model does not know, or an id that is not one, colours nothing,
//! so a wrong guess about the arguments is harmless; the loader log has a line for the first rows,
//! hit or miss and without ids, for the live check. A row the client highlights takes another colour
//! (`+0x6ac`) and is left as it is.
//!
//! * **Left alone** with `voiceUsers` off, when the palette cannot be reached or the slot does not
//!   hold an opaque colour, and after a panic in the hook (a breaker switches only this hook
//!   off).
//! * **Also coloured:** whatever else the row reads from the same slot while it builds.
//!
//! Discord's new channel list draws its voice names elsewhere: [`super::voice_name_view`], which
//! lends the slot with this module's `Lender` too.
//!
//! Not run on Phoenix yet: the live check needs a server with coloured roles and someone in one
//! of its voice channels.

use crate::hooks::abi::Memory;
use crate::hooks::member_header::{Scoped, pack};
use crate::hooks::theme::MemoryWrite;

/// Id in the loader log, and the name of this hook's own breaker.
pub const ID: &str = "role_color_voice";

/// The server the builder's arguments name: the fourth, when the third (a flag byte) is set.
pub fn guild_of(flag: usize, key: usize) -> Option<u64> {
    (flag & 0xff != 0 && key != 0).then_some(key as u64)
}

/// The context the builder asks the theme lookup with: the word its last argument points to.
pub fn context_of(mem: &impl Memory, last: usize) -> Option<usize> {
    if last == 0 {
        return None;
    }
    mem.word(last).filter(|&cx| cx != 0)
}

/// Everything the part decides before the builder runs: the scope to hold while it builds, if
/// any. `name_at` is the slot's byte offset in the palette; the slot must hold an opaque colour,
/// or the palette is not the one expected.
pub fn begin<'a, M: MemoryWrite>(
    mem: &'a M,
    palette: Option<usize>,
    name_at: usize,
    user: Option<u64>,
    colour: impl Fn(u64) -> Option<u32>,
) -> Option<Scoped<'a, M>> {
    let palette = palette?;
    if !name_at.is_multiple_of(4) {
        return None;
    }
    let rgb = colour(user?)?;
    Scoped::set(mem, palette, name_at / 4, pack(rgb), |old| {
        old & 0xff == 0xff
    })
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::{Lender, prepare};

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{ID, begin, context_of, guild_of};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::ProcessMemory;
    use crate::hooks::guard::{Breaker, LogFn};
    use crate::hooks::member_header::{Scoped, palette as palette_of};
    use crate::hooks::voice_user_row::{self, Part, Row};
    use phoecord_plugins::names::shared_names;
    use phoecord_plugins::role_color_everywhere::{
        Surface, shared_options, user_color, voice_user_color,
    };
    use std::any::Any;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The words the row builder takes (Stable 2.0.101652); the ninth points to the context.
    const WORDS: usize = 9;

    /// `theme(cx) -> &Theme`.
    type ThemeFn = unsafe extern "C-unwind" fn(usize) -> usize;

    /// How many names of each list get a line in the log.
    const LOGGED: usize = 12;

    /// Lends the name's palette slot a user's role colour, for one of the two channel lists.
    pub struct Lender {
        id: &'static str,
        theme: usize,
        name_at: usize,
        log: LogFn,
        breaker: Breaker,
        logged: AtomicUsize,
    }

    impl Lender {
        /// # Safety
        /// `theme` must be the client's theme lookup, `theme(cx) -> &Theme`.
        pub unsafe fn new(id: &'static str, theme: usize, name_at: usize, log: LogFn) -> Lender {
            Lender {
                id,
                theme,
                name_at,
                log,
                breaker: Breaker::new(id),
                logged: AtomicUsize::new(0),
            }
        }

        /// The slot holding the colour of `user`'s role in `guild` (else in the server whose voice
        /// channel the names model saw them join) until the result drops; `None` when there is
        /// nothing to colour. `cx` gives the context to ask for the theme with.
        ///
        /// # Safety
        /// Call it on the thread that draws the name, right before the client's own code asks for
        /// the theme with the context `cx` gives.
        pub unsafe fn lend(
            &self,
            user: Option<u64>,
            guild: Option<u64>,
            cx: impl FnOnce() -> Option<usize>,
        ) -> Option<Scoped<'static, ProcessMemory>> {
            self.breaker.guard(
                &self.log,
                || None,
                || {
                    let names = shared_names();
                    let options = shared_options().options();
                    let on = options.on(Surface::VoiceUser);
                    // The name's own server first; the voice states the names model saw else.
                    let colour = |user: u64| match guild {
                        Some(g) => user_color(&names, options, Surface::VoiceUser, Some(g), user),
                        None => voice_user_color(&names, options, user),
                    };
                    let palette = (on && user.is_some()).then(cx).flatten().and_then(|cx| {
                        // SAFETY: the client's theme lookup (`new`), called as the client does
                        // next (this function's contract).
                        let theme = unsafe {
                            let lookup: ThemeFn = std::mem::transmute(self.theme);
                            lookup(cx)
                        };
                        palette_of(&ProcessMemory, theme)
                    });
                    let scope = begin(&ProcessMemory, palette, self.name_at, user, colour);
                    let seen = self.logged.fetch_add(1, Ordering::Relaxed);
                    if seen < LOGGED {
                        let verdict = if scope.is_some() {
                            "a role colour"
                        } else if !on {
                            "off"
                        } else if user.is_none() {
                            "no user"
                        } else if palette.is_none() {
                            "no palette"
                        } else {
                            "no role colour"
                        };
                        // No ids: these logs are posted in public.
                        let server = if guild.is_some() {
                            "known from the row"
                        } else if user.is_some_and(|u| names.voice_guild(u).is_some()) {
                            "known from voice states"
                        } else {
                            "unknown"
                        };
                        (self.log)(&format!("{}: row, server {server}: {verdict}", self.id));
                    }
                    scope
                },
            )
        }
    }

    static LENDER: OnceLock<Lender> = OnceLock::new();

    /// Adds the role colour to the shared hook on the row builder at `target`
    /// ([`voice_user_row`]) and prepares that hook if nothing did yet; the caller installs the set.
    ///
    /// # Safety
    /// `target` must be the entry of the channel list's voice user row builder and `theme` the
    /// theme lookup it calls first, both located by `phoecord_sigs::locate::voice_user_row`, the
    /// builder taking `args` integer arguments and its name style reading the name's colour at
    /// palette `name_at`.
    pub unsafe fn prepare(
        set: &mut HookSet,
        target: usize,
        theme: usize,
        args: usize,
        name_at: usize,
        log: LogFn,
    ) -> Result<(), HookError> {
        if args != WORDS {
            return Err(HookError::Detour(format!(
                "the voice user row builder takes {args} words, not the {WORDS} whose last is the context"
            )));
        }
        // SAFETY: forwarded from the caller's contract.
        let lender = unsafe { Lender::new(ID, theme, name_at, log) };
        if LENDER.set(lender).is_err() {
            return Err(HookError::Detour("already prepared".into()));
        }
        if !voice_user_row::add(Box::new(Colour)) {
            return Err(HookError::Detour(
                "the voice user row hook has no room for another part".into(),
            ));
        }
        // SAFETY: forwarded from the caller's contract; the shared hook reads the user at the
        // record's `USER_AT`, as this builder does.
        unsafe { voice_user_row::install(set, target) }
    }

    /// The role colour's part of the shared voice row hook.
    struct Colour;

    impl Part for Colour {
        fn during(&self, row: &Row) -> Option<Box<dyn Any>> {
            // SAFETY: the shared hook calls this on the builder's thread right before the builder,
            // whose first call asks for the theme with the context behind the ninth argument.
            let scope = unsafe {
                LENDER
                    .get()?
                    .lend(row.user, guild_of(row.flag, row.guild), || {
                        context_of(&ProcessMemory, row.arg9)
                    })
            };
            scope.map(|s| Box::new(s) as Box<dyn Any>)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Plain memory, byte by byte.
    #[derive(Default)]
    struct Mem {
        bytes: RefCell<HashMap<usize, u8>>,
    }

    impl Mem {
        fn put(&self, addr: usize, data: &[u8]) {
            let mut bytes = self.bytes.borrow_mut();
            for (k, b) in data.iter().enumerate() {
                bytes.insert(addr + k, *b);
            }
        }
        fn get(&self, addr: usize) -> Option<u32> {
            let mut buf = [0u8; 4];
            self.read(addr, &mut buf).then(|| u32::from_le_bytes(buf))
        }
    }

    impl Memory for Mem {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let bytes = self.bytes.borrow();
            for (k, slot) in buf.iter_mut().enumerate() {
                match bytes.get(&(addr + k)) {
                    Some(b) => *slot = *b,
                    None => return false,
                }
            }
            true
        }
    }

    impl MemoryWrite for Mem {
        fn write_u32(&self, addr: usize, value: u32) -> bool {
            self.put(addr, &value.to_le_bytes());
            true
        }
    }

    const BASE: usize = 0x10_000;
    /// The name colour's offset on Stable 2.0.101652.
    const NAME_AT: usize = 0x1fc;
    const OWN: u32 = 0xdbde_e1ff;
    const ANN: u64 = 1_423_373_969_997_824_063;

    #[test]
    fn the_server_is_the_fourth_argument_while_the_flag_is_set() {
        assert_eq!(guild_of(1, ANN as usize), Some(ANN));
        assert_eq!(guild_of(0x101, ANN as usize), Some(ANN), "a byte flag");
        assert_eq!(guild_of(0, ANN as usize), None);
        assert_eq!(
            guild_of(0x100, ANN as usize),
            None,
            "only its low byte counts"
        );
        assert_eq!(guild_of(1, 0), None);
    }

    #[test]
    fn the_context_is_read_through_the_last_argument() {
        let mem = Mem::default();
        mem.put(0x3000, &0x7777usize.to_le_bytes());
        mem.put(0x3100, &0usize.to_le_bytes());
        assert_eq!(context_of(&mem, 0x3000), Some(0x7777));
        assert_eq!(context_of(&mem, 0x3100), None, "a null context");
        assert_eq!(context_of(&mem, 0), None);
        assert_eq!(context_of(&mem, 0x5000), None, "unreadable");
    }

    #[test]
    fn the_name_slot_holds_the_role_colour_only_while_the_scope_lives() {
        let mem = Mem::default();
        let at = BASE + NAME_AT;
        mem.put(at, &OWN.to_le_bytes());
        {
            let scope = begin(&mem, Some(BASE), NAME_AT, Some(ANN), |_| Some(0x00ff00))
                .expect("a coloured role");
            assert_eq!(scope.old(), OWN);
            assert_eq!(mem.get(at), Some(0x00ff_00ff));
        }
        assert_eq!(mem.get(at), Some(OWN), "put back on drop");
    }

    #[test]
    fn nothing_is_written_without_a_palette_a_user_a_colour_or_an_opaque_slot() {
        let mem = Mem::default();
        let at = BASE + NAME_AT;
        mem.put(at, &OWN.to_le_bytes());
        let red = |_| Some(0xff0000);
        assert!(begin(&mem, None, NAME_AT, Some(ANN), red).is_none());
        assert!(begin(&mem, Some(BASE), NAME_AT, None, red).is_none());
        assert!(begin(&mem, Some(BASE), NAME_AT, Some(ANN), |_| None).is_none());
        assert!(begin(&mem, Some(BASE), NAME_AT + 1, Some(ANN), red).is_none());
        assert_eq!(mem.get(at), Some(OWN));
        let odd = Mem::default();
        odd.put(at, &0x1234_5600u32.to_le_bytes());
        assert!(begin(&odd, Some(BASE), NAME_AT, Some(ANN), red).is_none());
        assert_eq!(odd.get(at), Some(0x1234_5600));
    }
}
