//! Joining the client's dismiss stack (`mana_gpui::components::dismiss::Stacks`), so Escape
//! closes PhoeCord's modal and not the User Settings it is drawn in.
//!
//! The client closes the top entry of this stack on Escape before any keybinding runs. An entry
//! is registered anew by every render of the view that shows the layer, and is gone with the
//! first render that does not register it. [`Dismiss::register`] does what the client's own
//! modal in User Settings does: `build` makes the entry's config around an on-dismiss closure,
//! PhoeCord puts its own vtable where the builder put the closure's, and `register` takes the
//! config. The two functions and the kind are those `phoecord-sigs`' `dismiss_stack` finds
//! (static, Phoenix `0.1.0.2498`).
//!
//! **Not run on Phoenix** (2.5.1).

use crate::hooks::abi::Memory;
use std::sync::OnceLock;

/// `build(out, name, len, kind, closure)`: fills a config; the closure is moved into its `Rc`.
pub type BuildFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize);
/// `register(config, window, app)`, which takes the config.
pub type RegisterFn = unsafe extern "C-unwind" fn(usize, usize, usize);
/// The closure's call: `(closure, window, app)`.
pub type OnDismiss = unsafe extern "C-unwind" fn(usize, usize, usize);

/// In `build` of `0.1.0.2498`: the `lea` of the closure's own vtable.
pub const VTABLE_LEA: usize = 330;
/// The entry's kind, as the client's User Settings modal passes it.
const KIND: usize = 0x0F;
/// The entry's name: one layer of PhoeCord's at a time. The client keeps the pointer.
static NAME: &str = "phoecord-settings-modal";
/// Room for a config (`0x88` bytes on this build) and for the closure the builder copies.
const CONFIG_WORDS: usize = 0x20;
const CLOSURE_BYTES: usize = 0x400;

#[repr(C, align(16))]
struct Config([usize; CONFIG_WORDS]);

#[repr(C, align(16))]
struct Closure([u8; CLOSURE_BYTES]);

/// A `dyn Fn` vtable.
#[repr(C)]
struct VTable {
    drop_in_place: unsafe extern "C-unwind" fn(usize),
    size: usize,
    align: usize,
    call_once: OnDismiss,
    call_mut: OnDismiss,
    call: OnDismiss,
}

unsafe extern "C-unwind" fn no_drop(_: usize) {}

/// The client's functions and PhoeCord's closure.
pub struct Dismiss {
    build: BuildFn,
    register: RegisterFn,
    /// The vtable the builder puts in the config.
    theirs: usize,
    ours: &'static VTable,
}

impl Dismiss {
    /// From the builder at `build` and the registrar at `register`; `on_dismiss` runs on
    /// Escape. `None` when the builder does not hold its vtable where this build does.
    ///
    /// # Safety
    /// `build` and `register` are those functions of the running client.
    pub unsafe fn at(
        mem: &dyn Memory,
        build: usize,
        register: usize,
        on_dismiss: OnDismiss,
    ) -> Option<Dismiss> {
        // SAFETY: forwarded; the builder is called where its code is.
        unsafe { Self::called_through(mem, build, build, register, on_dismiss) }
    }

    /// [`Dismiss::at`] with the builder's code read at `build` and the builder called through
    /// `call_build`: on arm64 a thunk that hands it the config in `x8` (P.89).
    ///
    /// # Safety
    /// As [`Dismiss::at`]; `call_build` calls `build` with the x86-64 argument shape.
    pub unsafe fn called_through(
        mem: &dyn Memory,
        build: usize,
        call_build: usize,
        register: usize,
        on_dismiss: OnDismiss,
    ) -> Option<Dismiss> {
        let theirs = if cfg!(target_arch = "aarch64") {
            vtable_of_arm64(mem, build)?
        } else {
            vtable_of(mem, build)?
        };
        // SAFETY: forwarded.
        unsafe { Self::with_vtable(mem, theirs, call_build, register, on_dismiss) }
    }

    /// The entry around the client's closure vtable `theirs`, once found.
    ///
    /// # Safety
    /// As [`Dismiss::called_through`]; `theirs` is the vtable the builder stores.
    unsafe fn with_vtable(
        mem: &dyn Memory,
        theirs: usize,
        call_build: usize,
        register: usize,
        on_dismiss: OnDismiss,
    ) -> Option<Dismiss> {
        // The same size and align as the client's closure, so it frees what it allocated.
        let (size, align) = (mem.word(theirs + 8)?, mem.word(theirs + 16)?);
        if size > CLOSURE_BYTES || !align.is_power_of_two() || align > 16 {
            return None;
        }
        let ours = Box::leak(Box::new(VTable {
            drop_in_place: no_drop,
            size,
            align,
            call_once: on_dismiss,
            call_mut: on_dismiss,
            call: on_dismiss,
        }));
        // SAFETY: the caller's contract; a function pointer is one address.
        unsafe {
            Some(Dismiss {
                build: std::mem::transmute::<usize, BuildFn>(call_build),
                register: std::mem::transmute::<usize, RegisterFn>(register),
                theirs,
                ours,
            })
        }
    }

    /// Puts the layer on the stack for the frame being rendered. `false` when the config does
    /// not hold the client's vtable: nothing is registered then.
    ///
    /// # Safety
    /// Called from a view's render on the client's UI thread, with its window and app.
    pub unsafe fn register(&self, window: usize, app: usize) -> bool {
        let mut config = Config([0; CONFIG_WORDS]);
        let closure = Closure([0; CLOSURE_BYTES]);
        // SAFETY: the caller's contract; the builder fills the config, which is larger than
        // its own, and copies at most the closure's size from the zeros.
        unsafe {
            (self.build)(
                (&raw mut config) as usize,
                NAME.as_ptr() as usize,
                NAME.len(),
                KIND,
                (&raw const closure) as usize,
            );
        }
        let Some(slot) = config.0.iter().position(|word| *word == self.theirs) else {
            return false;
        };
        config.0[slot] = std::ptr::from_ref(self.ours) as usize;
        // SAFETY: the caller's contract; `register` moves the config in.
        unsafe { (self.register)((&raw mut config) as usize, window, app) };
        true
    }
}

/// The vtable the builder `build` gives the entry's closure: the `lea` at [`VTABLE_LEA`] on
/// 0.1.0.2498, else (Discord 2.0.x, 0x117 on 2.0.101321) the last `lea r64, [rip + disp32]` within
/// [`BUILD_REACH`] bytes whose target reads as a closure vtable (drop glue, a size and an
/// alignment). A wrong pick registers nothing: `register` only swaps a vtable it finds.
fn vtable_of(mem: &dyn Memory, build: usize) -> Option<usize> {
    if let Some(vtable) =
        lea_at(mem, build.checked_add(VTABLE_LEA)?).filter(|&v| looks_like_vtable(mem, v))
    {
        return Some(vtable);
    }
    let mut code = [0u8; BUILD_REACH];
    if !mem.read(build, &mut code) {
        return None;
    }
    (0..BUILD_REACH - 7)
        .filter(|&off| {
            code[off] & 0xF8 == 0x48 && code[off + 1] == 0x8D && code[off + 2] & 0xC7 == 0x05
        })
        .filter_map(|off| lea_at(mem, build + off))
        .filter(|&v| looks_like_vtable(mem, v))
        .last()
}

/// [`vtable_of`] on arm64: the last `adrp xd; add xd, xd, #lo` pair before the builder's first
/// unconditional branch or `ret` (within [`BUILD_REACH`]) whose target reads as a closure vtable.
/// On macOS 2.0.101321 the builder's body is a run of outlined calls ending in its tail branch,
/// with the vtable pair (`adrp x8; add x8, x8, #0x9a8`) the one before it; stopping at the
/// branch keeps the next function's pairs out.
fn vtable_of_arm64(mem: &dyn Memory, build: usize) -> Option<usize> {
    let mut code = [0u8; BUILD_REACH];
    if !mem.read(build, &mut code) {
        return None;
    }
    let words = code
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&w| u32::from_le_bytes(w))
        .collect::<Vec<_>>();
    let end = words
        .iter()
        .position(|&w| w & 0xFC00_0000 == 0x1400_0000 || w == 0xD65F_03C0)
        .unwrap_or(words.len());
    (0..end.saturating_sub(1))
        .filter_map(|i| {
            let at = build + 4 * i;
            adrp_add(at, words[i], words[i + 1])
        })
        .filter(|&v| looks_like_vtable(mem, v))
        .last()
}

/// The address `adrp xd, page; add xd, xd, #lo` at `at` makes, when the two words are that pair.
fn adrp_add(at: usize, adrp: u32, add: u32) -> Option<usize> {
    if adrp & 0x9F00_0000 != 0x9000_0000 || add & 0xFFC0_0000 != 0x9100_0000 {
        return None;
    }
    let rd = adrp & 31;
    if add & 31 != rd || (add >> 5) & 31 != rd {
        return None;
    }
    let pages = (((adrp >> 5) & 0x7_FFFF) << 2) | ((adrp >> 29) & 3);
    // Sign-extend the 21-bit page count.
    let pages = (i64::from(pages) << 43) >> 43;
    let page = (at & !0xFFF).checked_add_signed(isize::try_from(pages << 12).ok()?)?;
    page.checked_add(((add >> 10) & 0xFFF) as usize)
}

/// How far into the builder its closure's vtable is looked for.
const BUILD_REACH: usize = 0x200;

/// The target of the `lea r64, [rip + disp32]` at `at`.
fn lea_at(mem: &dyn Memory, at: usize) -> Option<usize> {
    let mut lea = [0u8; 7];
    if !mem.read(at, &mut lea) {
        return None;
    }
    let [rex, 0x8D, modrm, a, b, c, d] = lea else {
        return None;
    };
    if rex & 0xF8 != 0x48 || modrm & 0xC7 != 0x05 {
        return None;
    }
    let to = isize::try_from(i32::from_le_bytes([a, b, c, d])).ok()?;
    (at + lea.len()).checked_add_signed(to)
}

/// Whether `at` reads as a closure vtable: drop glue (null when there is none), a size up to
/// [`CLOSURE_BYTES`] and a power-of-two alignment up to 16.
fn looks_like_vtable(mem: &dyn Memory, at: usize) -> bool {
    let (Some(_), Some(size), Some(align)) = (mem.word(at), mem.word(at + 8), mem.word(at + 16))
    else {
        return false;
    };
    (1..=CLOSURE_BYTES).contains(&size) && align.is_power_of_two() && align <= 16
}

/// Whether a registration has been reported as failed.
pub static FAILED: OnceLock<()> = OnceLock::new();

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static GIVEN: Cell<usize> = const { Cell::new(0) };
        static TAKEN: Cell<usize> = const { Cell::new(0) };
    }

    struct Bytes(Vec<(usize, Vec<u8>)>);

    impl Memory for Bytes {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            self.0.iter().any(|(at, bytes)| {
                let Some(from) = addr.checked_sub(*at) else {
                    return false;
                };
                let Some(part) = bytes.get(from..from + buf.len()) else {
                    return false;
                };
                buf.copy_from_slice(part);
                true
            })
        }
    }

    const BUILD: usize = 0x1000;
    const THEIRS: usize = 0x9000;

    unsafe extern "C-unwind" fn build(out: usize, name: usize, len: usize, kind: usize, _: usize) {
        assert_eq!((len, kind), (NAME.len(), KIND));
        // SAFETY: the name the code under test passes.
        let given = unsafe { std::slice::from_raw_parts(name as *const u8, len) };
        assert_eq!(given, NAME.as_bytes());
        // SAFETY: the config the code under test passes.
        unsafe { (out as *mut usize).add(7).write(GIVEN.get()) };
    }

    unsafe extern "C-unwind" fn register(config: usize, window: usize, app: usize) {
        assert_eq!((window, app), (1, 2));
        // SAFETY: the same config.
        TAKEN.set(unsafe { (config as *const usize).add(7).read() });
    }

    unsafe extern "C-unwind" fn closed(_: usize, _: usize, _: usize) {}

    #[test]
    fn the_entry_is_registered_with_phoecords_closure_in_the_clients_place() {
        let mut lea = vec![0x48, 0x8D, 0x05];
        let to = i32::try_from(THEIRS - (BUILD + VTABLE_LEA + 7)).unwrap();
        lea.extend(to.to_le_bytes());
        let table: Vec<u8> = [0usize, 24, 8]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        let mem = Bytes(vec![(BUILD + VTABLE_LEA, lea), (THEIRS, table)]);
        assert_eq!(vtable_of(&mem, BUILD), Some(THEIRS));
        // SAFETY: stand-ins; the function addresses are replaced below.
        let found = unsafe {
            Dismiss::with_vtable(
                &mem,
                THEIRS,
                build as *const () as usize,
                register as *const () as usize,
                closed,
            )
        };
        let dismiss = found.unwrap();
        assert_eq!((dismiss.ours.size, dismiss.ours.align), (24, 8));
        GIVEN.set(THEIRS);
        // SAFETY: the stand-ins.
        assert!(unsafe { dismiss.register(1, 2) });
        assert_eq!(TAKEN.get(), std::ptr::from_ref(dismiss.ours) as usize);
        // A config without the client's vtable is not registered.
        GIVEN.set(5);
        TAKEN.set(0);
        // SAFETY: as above.
        assert!(!unsafe { dismiss.register(1, 2) });
        assert_eq!(TAKEN.get(), 0);
        // And no lea where it should be is no dismiss stack.
        assert!(vtable_of(&Bytes(Vec::new()), BUILD).is_none());
    }

    #[test]
    fn the_arm64_builders_vtable_is_its_last_adrp_add_before_its_tail_branch() {
        // From macOS 2.0.101321's builder at 0x1024de1dc: `adrp x8, 0x1137c4000; add x8, x8,
        // #0x9a8` at +0x64, then the outlined store and the tail `b`. A pair after the branch
        // (the next function's) is not read.
        const AT: usize = 0x1_024d_e1dc;
        const VTABLE: usize = 0x1_137c_49a8;
        let words: [u32; 8] = [
            0x9400_0000, // bl
            0x9000_8888, // adrp x8 (patched below)
            0x9126_a108, // add x8, x8, #0x9a8
            0x9400_0000, // bl
            0x1400_0000, // b (the tail branch)
            0x9000_0009, // adrp x9, (after the branch)
            0x9100_0129, // add x9, x9, #0
            0xD65F_03C0, // ret
        ];
        // `adrp x8` from AT + 4 to VTABLE's page.
        let pages = ((VTABLE & !0xFFF) - ((AT + 4) & !0xFFF)) >> 12;
        let pages = u32::try_from(pages).unwrap();
        let mut words = words;
        words[1] = 0x9000_0008 | ((pages & 3) << 29) | (((pages >> 2) & 0x7_FFFF) << 5);
        assert_eq!(adrp_add(AT + 4, words[1], words[2]), Some(VTABLE));
        let mut code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        code.resize(BUILD_REACH, 0);
        let table: Vec<u8> = [0usize, 0x10, 8]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        let mem = Bytes(vec![(AT, code), (VTABLE, table)]);
        assert_eq!(vtable_of_arm64(&mem, AT), Some(VTABLE));
        // An `add` into another register is no pair.
        assert_eq!(adrp_add(AT + 4, words[1], 0x9126_a109), None);
    }
}
