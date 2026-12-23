//! Calling the client's functions from code written for x86-64's convention, on arm64 (P.89).
//!
//! The hooks call Phoenix's functions with the return slot of a large return as their first
//! argument, as x86-64 passes it (`rdi`/`rcx`). arm64 passes that slot in `x8` instead, and the
//! arguments start at `x0`. A thunk from [`sret_thunk`] takes the x86-64 shape and calls the
//! function the arm64 way (`phoecord_sigs::arm64::sret_caller`): the slot moves to `x8`, every
//! argument one register down, and the slot comes back in `x0`. Functions that return nothing
//! large are called directly; which ones need a thunk is what their locators know.

use super::detour::{DetourError, place_code};

/// An executable thunk that calls `target` with its first argument as the arm64 return slot.
/// Never freed: a caller may hold it for the life of the process.
pub fn sret_thunk(target: usize) -> Result<usize, DetourError> {
    place_code(&phoecord_sigs::arm64::sret_caller(target))
}

/// [`sret_thunk`] of `target`, one per target for the life of the process. Panics when no page
/// can be mapped for it: the loader's worker runs under `catch_unwind`, so that turns off what
/// was being set up, not the client.
pub fn x86_shaped(target: usize) -> usize {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static THUNKS: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();
    let mut thunks = THUNKS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *thunks
        .entry(target)
        .or_insert_with(|| sret_thunk(target).expect("a page for a thunk of the client's function"))
}

/// An executable stub that takes an arm64 call returning through `x8` and jumps to `detour`
/// with the slot as its first argument and the others one register on, as x86-64 passes them
/// (`phoecord_sigs::arm64::sret_callee`). The caller's return address is untouched, so `detour`
/// returns to it. Seven arguments at most reach `detour`.
pub fn sret_entry(detour: usize) -> Result<usize, DetourError> {
    place_code(&phoecord_sigs::arm64::sret_callee(detour, None))
}

/// [`sret_entry`] for a function with stack arguments: `detour` takes sixteen words
/// (`phoecord_sigs::arm64::sret_callee_wide`).
pub fn sret_entry_wide(detour: usize) -> Result<usize, DetourError> {
    place_code(&phoecord_sigs::arm64::sret_callee_wide(detour))
}

/// [`sret_thunk`] for [`sret_entry_wide`]'s sixteen words.
pub fn sret_thunk_wide(target: usize) -> Result<usize, DetourError> {
    place_code(&phoecord_sigs::arm64::sret_caller_wide(target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C)]
    #[derive(Debug, PartialEq, Eq, Clone, Copy)]
    struct Big {
        a: u64,
        b: u64,
        c: u64,
        d: u64,
    }

    /// Returned through `x8` on arm64: larger than 16 bytes.
    #[inline(never)]
    extern "C" fn make(a: u64, b: u64, c: u64) -> Big {
        Big {
            a,
            b,
            c,
            d: a + b + c,
        }
    }

    /// The x86-64-shaped detour an [`sret_entry`] stub hands `make`'s call to.
    extern "C" fn shaped(out: *mut Big, a: u64, b: u64, c: u64) -> *mut Big {
        // SAFETY: `out` is the caller's return slot, writable for a `Big`.
        unsafe {
            out.write(Big {
                a: a * 10,
                b: b * 10,
                c: c * 10,
                d: 0,
            });
        }
        out
    }

    /// Ten arguments: eight in registers, two on the stack, as the reference mod row render has.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    extern "C" fn wide(
        a: u64,
        b: u64,
        c: u64,
        d: u64,
        e: u64,
        f: u64,
        g: u64,
        h: u64,
        i: u64,
        j: u64,
    ) -> Big {
        Big {
            a: a + 10 * b + 100 * c + 1000 * d,
            b: e + 10 * f + 100 * g,
            c: h + 10 * i,
            d: j,
        }
    }

    static WIDE_ORIGINAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    type Wide = extern "C" fn(
        *mut Big,
        u64,
        u64,
        u64,
        u64,
        u64,
        u64,
        u64,
        u64,
        u64,
        u64,
        u64,
        u64,
        u64,
        u64,
        u64,
    ) -> *mut Big;

    #[allow(clippy::too_many_arguments)]
    extern "C" fn passes_on(
        out: *mut Big,
        a1: u64,
        a2: u64,
        a3: u64,
        a4: u64,
        a5: u64,
        a6: u64,
        a7: u64,
        a8: u64,
        a9: u64,
        a10: u64,
        a11: u64,
        a12: u64,
        a13: u64,
        a14: u64,
        a15: u64,
    ) -> *mut Big {
        // SAFETY: the thunk of `wide`, stored before the call, has `Wide`'s shape.
        let original: Wide = unsafe {
            std::mem::transmute(WIDE_ORIGINAL.load(std::sync::atomic::Ordering::Acquire))
        };
        original(
            out, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13, a14, a15,
        )
    }

    #[test]
    fn the_wide_stubs_carry_stack_arguments_both_ways() {
        WIDE_ORIGINAL.store(
            sret_thunk_wide(wide as *const () as usize).unwrap(),
            std::sync::atomic::Ordering::Release,
        );
        let stub = sret_entry_wide(passes_on as *const () as usize).unwrap();
        // SAFETY: the stub has `wide`'s arm64 signature.
        let call: extern "C" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> Big =
            unsafe { std::mem::transmute(stub) };
        assert_eq!(
            call(1, 2, 3, 4, 5, 6, 7, 8, 9, 10),
            Big {
                a: 4321,
                b: 765,
                c: 98,
                d: 10
            }
        );
    }

    #[test]
    fn an_entry_takes_an_arm64_sret_call_the_x86_64_way() {
        let stub = sret_entry(shaped as *const () as usize).unwrap();
        // SAFETY: the stub has `make`'s arm64 signature: it returns a `Big` through `x8`.
        let call: extern "C" fn(u64, u64, u64) -> Big = unsafe { std::mem::transmute(stub) };
        assert_eq!(
            call(1, 2, 3),
            Big {
                a: 10,
                b: 20,
                c: 30,
                d: 0
            }
        );
    }

    #[test]
    fn a_thunk_calls_an_sret_function_the_x86_64_way() {
        let thunk = sret_thunk(make as *const () as usize).unwrap();
        // SAFETY: the thunk takes the slot first, then `make`'s three arguments, and returns
        // the slot.
        let call: extern "C" fn(*mut Big, u64, u64, u64) -> *mut Big =
            unsafe { std::mem::transmute(thunk) };
        let mut out = Big {
            a: 0,
            b: 0,
            c: 0,
            d: 0,
        };
        let back = call(&mut out, 1, 2, 3);
        assert_eq!(back, std::ptr::from_mut(&mut out));
        assert_eq!(
            out,
            Big {
                a: 1,
                b: 2,
                c: 3,
                d: 6
            }
        );
    }
}
