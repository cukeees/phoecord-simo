//! The message arrival and deletion fades NoAnimations turns off.
//!
//! `features_ui::message_arrival::MessageArrival` animates new rows in and `chat::row_motion`
//! fades deleted rows out. Both call Mana's instant-motion check (`fn(&App) -> bool`) first and
//! skip their spring when it returns true (as in an unfocused window). Making only those two
//! call sites answer true skips the message fades without touching the renders themselves or the
//! check's other callers.

use crate::{
    Found,
    index::{Func, Index, Isa, Op},
    locate::CodePatch,
};

/// Upper bound on the instant-motion check's size (22 bytes on Linux x86-64, 30 bytes on
/// Windows x86-64).
const MOST: usize = 0x30;

/// `mov al, 1` and `jmp +1`: four bytes over the call's opcode and the first three of its
/// displacement, the jump skipping the displacement's last byte.
const TRUE_X86: [u8; 4] = [0xB0, 0x01, 0xEB, 0x01];

/// A near call's length, and what the client does with the answer next: `test al, al`.
const CALL_X86: usize = 5;
const TEST_AL: [u8; 2] = [0x84, 0xC0];
const NOP: u8 = 0x90;
/// `or al, 1` over that test.
const TRUE_AFTER_X86: [u8; 2] = [0x0C, 0x01];

/// `mov w0, #1` over the `bl`: the check answers true without being called.
const TRUE_ARM64: [u8; 4] = 0x5280_0020_u32.to_le_bytes();

/// Upper bound on the instant-motion check's size on arm64, where the global's lookup is inlined
/// (0x168 bytes on macOS 2.0.101321).
const MOST_ARM64: usize = 0x200;

/// The two call sites to Mana's instant-motion check (`fn(&App) -> bool`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MessageFade {
    /// Call site in `MessageArrival::render`.
    pub arrival: usize,
    /// Call site in `chat::row_motion`'s deleted row render.
    pub deletion: usize,
}

pub fn message_fade(ix: &Index<'_>) -> Found<MessageFade> {
    let arrival = ix
        .source("features_ui/message_arrival.rs")
        .one("MessageArrival::render")?;
    let instant = crate::only(
        arrival
            .calls()
            .into_iter()
            .filter(|&target| is_instant_check(ix, target))
            .collect(),
        "message arrival's instant motion check",
    )?;
    let deletion = ix
        .source("chat/row_motion.rs")
        .filter(|func| func.calls().contains(&instant))
        .one("deleted message row render")?;
    Ok(MessageFade {
        arrival: call_site(ix, &arrival, instant, "message arrival")?,
        deletion: call_site(ix, &deletion, instant, "deleted message row")?,
    })
}

/// The patches that make both call sites answer true, in the order to write them.
pub fn fade_patches(ix: &Index<'_>) -> Found<[CodePatch; 2]> {
    let found = message_fade(ix)?;
    let patch = |site: usize| -> Found<CodePatch> {
        if ix.isa == Isa::Aarch64 {
            // Four aligned bytes never cross a line.
            return CodePatch::at(ix, site, &TRUE_ARM64);
        }
        let after = ix
            .image
            .read(site + CALL_X86, 1 + TEST_AL.len())
            .unwrap_or_default();
        let (at, answer) = answer_x86(site, after)?;
        CodePatch::at(ix, at, answer)
    };
    Ok([patch(found.arrival)?, patch(found.deletion)?])
}

/// Where the x86-64 call at `site` is made to answer true, and with which bytes. The writer takes
/// a patch inside one cache line only: a call that crosses one is left alone, and the `test al, al`
/// right after it (`after`) made `or al, 1` instead, which sets the flags as for true and leaves
/// `al` at 1 (the arrival's call on Canary 2.0.102155).
fn answer_x86(site: usize, after: &[u8]) -> Found<(usize, &'static [u8])> {
    let inside = |at: usize, len: usize| at / 64 == (at + len - 1) / 64;
    if inside(site, TRUE_X86.len()) {
        return Ok((site, &TRUE_X86));
    }
    // The compiler may put a `nop` between the call and the test.
    let gap = usize::from(after.first() == Some(&NOP));
    let test = site + CALL_X86 + gap;
    if !after[gap..].starts_with(&TEST_AL) {
        return Err(format!(
            "the call at {site:#x} crosses a cache line and no test of its answer follows ({after:02x?})"
        ));
    }
    if !inside(test, TRUE_AFTER_X86.len()) {
        return Err(format!(
            "the call and the test at {site:#x} cross a cache line"
        ));
    }
    Ok((test, &TRUE_AFTER_X86))
}

/// The one hookable call to `target` in `func` whose boolean result is branched on right after.
fn call_site(ix: &Index<'_>, func: &Func<'_>, target: usize, what: &str) -> Found<usize> {
    let steps = func.steps();
    let sites = steps
        .iter()
        .enumerate()
        .filter_map(|(at, step)| {
            (step.op == Op::Call(target)
                && super::rows::hookable(ix, step)
                && steps[at + 1..]
                    .iter()
                    .take(4)
                    .any(|next| matches!(next.op, Op::Branch(_))))
            .then_some(step.at)
        })
        .collect();
    crate::only(sites, &format!("{what} instant motion call"))
}

/// Matches a small function that makes one call and returns a byte loaded from its return
/// value. Rejecting memory comparisons and tests excludes Reduced Motion's check, which reads a
/// flag from the window first.
fn is_instant_check(ix: &Index<'_>, start: usize) -> bool {
    if ix.isa == Isa::Aarch64 {
        return is_instant_check_arm64(ix, start);
    }
    let Some(func) = ix.function(start) else {
        return false;
    };
    if func.start != start || func.size() > MOST {
        return false;
    }
    let steps = func.steps();
    let mut call = None;
    for (at, step) in steps.iter().enumerate() {
        match step.op {
            Op::Call(_) if call.is_none() => call = Some(at),
            Op::CmpMem { .. } | Op::TestMem { .. } | Op::Call(_) => return false,
            _ => {}
        }
    }
    let Some(call) = call else {
        return false;
    };
    let ret = ix.isa.ret();
    steps[call + 1..].iter().any(|step| {
        matches!(
            step.op,
            Op::Load { reg, base, size: 1, .. } if reg == ret && base == ret
        )
    })
}

/// [`is_instant_check`] on arm64, where `cx.try_global::<T>()` is inlined (macOS 2.0.101321):
/// the check opens by reading the app's globals map through `x0` (`ldr x8, [x0, #0x4d0]`) and
/// answers with the global's byte at 8 (`ldrb w8, [x19, #0x8]`) once its type id compares equal.
/// Reduced Motion's check takes the window, not the app, and reads no global's byte.
fn is_instant_check_arm64(ix: &Index<'_>, start: usize) -> bool {
    /// The app's globals sit past its first fields; a getter on a small struct reads lower.
    const GLOBALS_FROM: isize = 0x100;
    let Some(func) = ix.function(start) else {
        return false;
    };
    if func.start != start || func.size() > MOST_ARM64 {
        return false;
    }
    let steps = func.steps();
    let app = ix.isa.arg(0);
    let reads_globals = steps.iter().take(16).any(|step| {
        matches!(step.op, Op::Load { base, offset, size: 8, .. }
            if Some(base) == app && offset >= GLOBALS_FROM)
    });
    let answers_byte = steps.iter().any(|step| {
        matches!(
            step.op,
            Op::Load {
                offset: 8,
                size: 1,
                ..
            }
        )
    });
    reads_globals && answers_byte
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_across_a_cache_line_is_answered_at_the_test_after_it() {
        let test = [0x84, 0xC0, 0x74];
        assert_eq!(answer_x86(0x1000, &test), Ok((0x1000, &TRUE_X86[..])));
        assert_eq!(answer_x86(0x103C, &[]), Ok((0x103C, &TRUE_X86[..])));
        // Three bytes before the line's end, as Canary 2.0.102155's, which has a `nop` after it.
        let at = 0x1_4810_7EBD;
        assert_eq!(answer_x86(at, &test), Ok((at + 5, &TRUE_AFTER_X86[..])));
        assert_eq!(
            answer_x86(at, &[0x90, 0x84, 0xC0]),
            Ok((at + 6, &TRUE_AFTER_X86[..]))
        );
        assert!(answer_x86(at, &[0x89, 0xC3, 0x90]).is_err());
        assert!(answer_x86(at, &[0x90]).is_err());
        assert!(answer_x86(at, &[]).is_err());
    }
}
