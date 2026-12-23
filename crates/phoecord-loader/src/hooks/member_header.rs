//! RoleColorEverywhere's `memberList` (task P.57): a role group's header in the member list is
//! drawn in the role's colour, as Vencord's `memberList` option does.
//!
//! On Discord 2.0.x the member list is a tree of UI nodes. The list's item builder calls one
//! builder for a role group's header (`phoecord_sigs::locate::member_header`), handing it the
//! group's key as its first two arguments: a pointer to a role's id written in decimal and the
//! length of that text (19 for a role id; seen live 2026-12-16, 2.0.101321). The
//! builder reads the header text's colour from the client's palette (`channels-default`) while
//! it builds, into a slot it passes on to the style call, so the colour is captured at build time.
//!
//! The detour therefore borrows that one palette slot for the length of the call: if either key
//! word is a role the names model knows with a colour, the slot holds the role's colour while
//! the original builds the header, and the client's own value is put back right after (also when
//! the original unwinds, [`Scoped`]'s drop). Nothing about the item's layout is assumed past the
//! two words: a key that is not a known role's id changes nothing, so a wrong guess is harmless
//! (the loader log names the first keys it saw, hit or miss, for the live check). A group that is
//! not a role (online, offline) has a key that is not a number and is left alone.
//!
//! The palette is the one the builder itself reads: its first call is the client's theme lookup
//! with the builder's last argument (the context) and it picks the palette from the result by a
//! tag (`0` the inner pointer, `1` it plus `0x70`, `2` plus `0x10`, as the builder does), so the
//! detour asks the same function the same question just before the original does ([`palette`]).
//! A palette whose slot is not an opaque colour is not the one expected and is left alone.
//!
//! * **Left alone** when the palette cannot be reached, with `memberList` off, or after a panic
//!   in the hook (a [`Breaker`] switches only this hook off). A loaded theme that paints
//!   `channels-default` is overridden for a role's header: the plugin is the user's explicit
//!   choice for those headers.
//! * **Also coloured:** whatever else that header reads from the same slot while it builds (its
//!   member count): the whole header takes the role's colour, as Vencord's does.
//!
//! Not run on Phoenix yet: the live check needs a server with coloured roles and its member list
//! scrolled to a role group.

use crate::hooks::abi::Memory;
use crate::hooks::theme::MemoryWrite;
use crate::theme::tokens;

/// Where the theme lookup's result keeps the palette's tag and its inner pointer.
const TAG_AT: usize = 0x10;
const INNER_AT: usize = 0x18;

/// Id in the loader log, and the name of this hook's own breaker.
pub const ID: &str = "role_color_header";

/// The palette token the header text's colour is read from.
pub const TOKEN: &str = "channels-default";

/// The palette slot of [`TOKEN`], `None` when the token list does not have it.
pub fn slot() -> Option<usize> {
    tokens::token_index(TOKEN)
}

/// The packed `0xRRGGBBAA` the palette holds for the role colour `rgb` (`0xRRGGBB`), opaque.
pub const fn pack(rgb: u32) -> u32 {
    (rgb << 8) | 0xff
}

/// The role a group's key names: `len` bytes of decimal digits at `ptr`, at most 20 of them.
pub fn role_of(mem: &impl Memory, ptr: usize, len: usize) -> Option<u64> {
    if ptr == 0 || len == 0 || len > 20 {
        return None;
    }
    let mut buf = [0u8; 20];
    let text = buf.get_mut(..len)?;
    if !mem.read(ptr, text) || !text.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(text)
        .ok()?
        .parse()
        .ok()
        .filter(|&id| id != 0)
}

/// The palette the theme lookup's result `theme` holds, as the header builder picks it: by the
/// tag at `+0x10` (`0` the inner pointer at `+0x18`, `1` it plus `0x70`, `2` plus `0x10`). `None`
/// for another tag or a palette whose first and last colour cannot be read.
pub fn palette(mem: &impl Memory, theme: usize) -> Option<usize> {
    let tag = mem.word(theme.checked_add(TAG_AT)?)?;
    let inner = mem.word(theme.checked_add(INNER_AT)?)?;
    let by = match tag {
        0 => 0,
        1 => 0x70,
        2 => 0x10,
        _ => return None,
    };
    let palette = inner.checked_add(by)?;
    let mut buf = [0u8; 4];
    for index in [0, tokens::TOKEN_COUNT - 1] {
        if !mem.read(palette.checked_add(4 * index)?, &mut buf) {
            return None;
        }
    }
    Some(palette)
}

/// One palette slot holding another colour for a while: put back when this drops.
pub struct Scoped<'a, M: MemoryWrite> {
    mem: &'a M,
    at: usize,
    old: u32,
}

impl<'a, M: MemoryWrite> Scoped<'a, M> {
    /// Writes `value` into slot `index` of the palette at `palette`, remembering what was there.
    /// `None` (nothing written) when the slot is out of the palette, cannot be read or written, or
    /// holds a colour `plausible` refuses.
    pub fn set(
        mem: &'a M,
        palette: usize,
        index: usize,
        value: u32,
        plausible: impl Fn(u32) -> bool,
    ) -> Option<Self> {
        if index >= tokens::TOKEN_COUNT {
            return None;
        }
        let at = palette.checked_add(4 * index)?;
        let mut buf = [0u8; 4];
        if !mem.read(at, &mut buf) {
            return None;
        }
        let old = u32::from_le_bytes(buf);
        if !plausible(old) {
            return None;
        }
        mem.write_u32(at, value).then_some(Scoped { mem, at, old })
    }

    /// What the slot held before.
    pub fn old(&self) -> u32 {
        self.old
    }
}

impl<M: MemoryWrite> Drop for Scoped<'_, M> {
    fn drop(&mut self) {
        // A refused write leaves the slot as it is: nothing more can be done from a drop.
        let _ = self.mem.write_u32(self.at, self.old);
    }
}

/// Everything the detour decides before the original runs: the scope to hold while it builds, if
/// any. The slot must hold an opaque colour (`channels-default` does in every theme), or the
/// palette is not the one expected.
pub fn begin<'a, M: MemoryWrite>(
    mem: &'a M,
    palette: Option<usize>,
    role: Option<u64>,
    colour: impl Fn(u64) -> Option<u32>,
) -> Option<Scoped<'a, M>> {
    let palette = palette?;
    let index = slot()?;
    let rgb = colour(role?)?;
    Scoped::set(mem, palette, index, pack(rgb), |old| old & 0xff == 0xff)
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::prepare;

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{ID, begin, palette as palette_of, role_of};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::ProcessMemory;
    use crate::hooks::guard::{Breaker, LogFn};
    use phoecord_plugins::names::shared_names;
    use phoecord_plugins::role_color_everywhere::{header_color_of_role, shared_options};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The header builder takes four registers and the rest on the stack; twelve words in all are
    /// passed on, so that none it reads is lost.
    type HeaderFn = unsafe extern "C-unwind" fn(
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

    /// The words a header builder is passed at most (see [`HeaderFn`]); the last is the context
    /// it asks the theme lookup with.
    const WORDS: usize = 12;

    /// `theme(cx) -> &Theme`.
    type ThemeFn = unsafe extern "C-unwind" fn(usize) -> usize;

    /// How many headers the log names (a role's colour, or the keys of one that had none).
    const LOGGED: usize = 12;

    struct State {
        theme: usize,
        log: LogFn,
        breaker: Breaker,
        logged: AtomicUsize,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

    /// Prepares the detour over the header builder at `target`; the caller installs the set.
    ///
    /// # Safety
    /// `target` must be the entry of the member list's role group header builder and `theme` the
    /// theme lookup it calls first, both located by `phoecord_sigs::locate::member_header`, the
    /// builder taking `args` integer arguments.
    pub unsafe fn prepare(
        set: &mut HookSet,
        target: usize,
        theme: usize,
        args: usize,
        log: LogFn,
    ) -> Result<(), HookError> {
        if args != WORDS {
            return Err(HookError::Detour(format!(
                "the header builder takes {args} words, not the {WORDS} the detour passes on"
            )));
        }
        let state = State {
            theme,
            log,
            breaker: Breaker::new(ID),
            logged: AtomicUsize::new(0),
        };
        if STATE.set(state).is_err() {
            return Err(HookError::Detour("already prepared".into()));
        }
        // SAFETY: forwarded from the caller's contract; `header` has the ABI of the function it
        // covers and passes every argument on unchanged.
        let hook = unsafe { set.add(target as *const (), header as HeaderFn as *const ()) }?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn header(
        a1: usize,
        a2: usize,
        a3: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
        a8: usize,
        a9: usize,
        a10: usize,
        a11: usize,
        a12: usize,
    ) -> usize {
        // The scope lives across the original and is dropped (the slot put back) after it, also
        // if the original unwinds through here.
        let _scope = STATE.get().and_then(|state| {
            state.breaker.guard(
                &state.log,
                || None,
                || {
                    let names = shared_names();
                    let options = shared_options().options();
                    let colour = |role: u64| header_color_of_role(&names, options, role);
                    let role = role_of(&ProcessMemory, a1, a2);
                    // The builder asks the theme lookup with its last argument; so does this.
                    let palette = (options
                        .on(phoecord_plugins::role_color_everywhere::Surface::MemberListHeader)
                        && a12 != 0)
                        .then(|| {
                            // SAFETY: the theme lookup the locator found as the builder's first
                            // call, called with the builder's own last argument, from inside the
                            // builder's call on its thread, as the builder does next.
                            let theme = unsafe {
                                let lookup: ThemeFn = std::mem::transmute(state.theme);
                                lookup(a12)
                            };
                            palette_of(&ProcessMemory, theme)
                        })
                        .flatten();
                    let scope = begin(&ProcessMemory, palette, role, colour);
                    let seen = state.logged.fetch_add(1, Ordering::Relaxed);
                    if seen < LOGGED {
                        let verdict = if scope.is_some() {
                            "a role with a colour"
                        } else if !options
                            .on(phoecord_plugins::role_color_everywhere::Surface::MemberListHeader)
                        {
                            "off"
                        } else if palette.is_none() {
                            "no palette"
                        } else {
                            "no role colour"
                        };
                        let model = role.map_or(String::new(), |r| names.role_state(r));
                        (state.log)(&format!(
                            "{ID}: header role {role:?}: {verdict} (model: {model})"
                        ));
                    }
                    scope
                },
            )
        });
        // SAFETY: the trampoline stored before install, called with the arguments given here.
        unsafe {
            let original: HeaderFn = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
            original(a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Plain memory, byte by byte.
    struct Palette {
        bytes: RefCell<HashMap<usize, u8>>,
        refuse_writes: bool,
    }

    impl Palette {
        fn at(base: usize, index: usize, value: u32) -> Palette {
            let mem = Palette {
                bytes: RefCell::new(HashMap::new()),
                refuse_writes: false,
            };
            mem.put(base + 4 * index, &value.to_le_bytes());
            mem
        }
        fn put(&self, addr: usize, data: &[u8]) {
            let mut bytes = self.bytes.borrow_mut();
            for (k, b) in data.iter().enumerate() {
                bytes.insert(addr + k, *b);
            }
        }
        fn put_words(&self, words: &[(usize, u64)]) {
            for &(addr, word) in words {
                self.put(addr, &word.to_le_bytes());
            }
        }
        fn get(&self, addr: usize) -> Option<u32> {
            let mut buf = [0u8; 4];
            self.read(addr, &mut buf).then(|| u32::from_le_bytes(buf))
        }
    }

    impl Memory for Palette {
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

    impl MemoryWrite for Palette {
        fn write_u32(&self, addr: usize, value: u32) -> bool {
            if self.refuse_writes {
                return false;
            }
            self.put(addr, &value.to_le_bytes());
            true
        }
    }

    const BASE: usize = 0x10_000;
    const OWN: u32 = 0xdbde_e1ff;

    fn index() -> usize {
        slot().expect("channels-default is a palette token")
    }

    #[test]
    fn the_slot_is_the_one_the_header_builder_reads() {
        // `phoecord_sigs::locate::member_header::CHANNELS_DEFAULT_AT`.
        assert_eq!(4 * index(), 0x1fc);
    }

    #[test]
    fn a_role_colour_is_packed_opaque() {
        assert_eq!(pack(0xff0000), 0xff00_00ff);
        assert_eq!(pack(0x123456), 0x1234_56ff);
    }

    #[test]
    fn a_groups_key_is_a_role_id_written_in_decimal() {
        let mem = Palette::at(0x40, 0, 0);
        mem.put(0x3000, b"1423373969997824063");
        mem.put(0x3100, b"online");
        assert_eq!(role_of(&mem, 0x3000, 19), Some(1_423_373_969_997_824_063));
        assert_eq!(
            role_of(&mem, 0x3000, 4),
            Some(1423),
            "only as long as it says"
        );
        assert_eq!(role_of(&mem, 0x3100, 6), None, "not a number");
        assert_eq!(role_of(&mem, 0x3000, 0), None);
        assert_eq!(role_of(&mem, 0x3000, 21), None, "too long for an id");
        assert_eq!(role_of(&mem, 0, 19), None);
        assert_eq!(role_of(&mem, 0x5000, 19), None, "unreadable");
    }

    #[test]
    fn the_slot_holds_the_role_colour_only_while_the_scope_lives() {
        let mem = Palette::at(BASE, index(), OWN);
        let at = BASE + 4 * index();
        {
            let scope =
                begin(&mem, Some(BASE), Some(301), |_| Some(0x00ff00)).expect("a coloured role");
            assert_eq!(scope.old(), OWN);
            assert_eq!(mem.get(at), Some(0x00ff_00ff));
        }
        assert_eq!(mem.get(at), Some(OWN), "put back on drop");
    }

    #[test]
    fn nothing_is_written_without_a_palette_a_colour_or_an_opaque_slot() {
        let mem = Palette::at(BASE, index(), OWN);
        let at = BASE + 4 * index();
        let red = |_| Some(0xff0000);
        assert!(begin(&mem, None, Some(301), red).is_none());
        assert!(begin(&mem, Some(BASE), Some(301), |_| None).is_none());
        assert!(begin(&mem, Some(BASE), None, red).is_none(), "no role");
        assert_eq!(mem.get(at), Some(OWN));
        // Not `channels-default`'s kind of slot: translucent, so not the palette expected.
        let odd = Palette::at(BASE, index(), 0x1234_5600);
        assert!(begin(&odd, Some(BASE), Some(301), red).is_none());
        assert_eq!(odd.get(BASE + 4 * index()), Some(0x1234_5600));
    }

    #[test]
    fn an_unreadable_or_unwritable_slot_is_left_as_it_is() {
        let mut mem = Palette::at(BASE, index(), OWN);
        let any = |_| true;
        assert!(Scoped::set(&mem, BASE, tokens::TOKEN_COUNT, 1, any).is_none());
        assert!(
            Scoped::set(&mem, BASE + 0x1000, index(), 1, any).is_none(),
            "unreadable"
        );
        mem.refuse_writes = true;
        assert!(
            Scoped::set(&mem, BASE, index(), 1, any).is_none(),
            "write refused"
        );
        assert_eq!(mem.get(BASE + 4 * index()), Some(OWN));
    }

    /// A theme lookup's result at `theme` with `tag`, whose inner pointer is `inner`, over a
    /// palette whose first and last colours are readable at `inner + by`.
    fn lookup(tag: usize, inner: usize, by: usize) -> Palette {
        let mem = Palette::at(inner + by, 0, 0);
        mem.put(
            inner + by + 4 * (tokens::TOKEN_COUNT - 1),
            &0u32.to_le_bytes(),
        );
        mem.put_words(&[
            (0x2000 + TAG_AT, tag as u64),
            (0x2000 + INNER_AT, inner as u64),
        ]);
        mem
    }

    #[test]
    fn the_palette_follows_the_tag_as_the_header_builder_does() {
        for (tag, by) in [(0, 0), (1, 0x70), (2, 0x10)] {
            let mem = lookup(tag, BASE, by);
            assert_eq!(palette(&mem, 0x2000), Some(BASE + by), "tag {tag}");
        }
        assert_eq!(palette(&lookup(3, BASE, 0), 0x2000), None, "an unknown tag");
        assert_eq!(
            palette(&lookup(2, BASE, 0), 0x2000),
            None,
            "colours not at the offset"
        );
        assert_eq!(
            palette(&Palette::at(0x40, 0, 0), 0x9000),
            None,
            "nothing at the lookup's result"
        );
    }
}
