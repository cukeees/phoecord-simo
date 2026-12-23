//! The two 3-second waits of a server's onboarding page, which NoOnboardingDelay
//! cuts to nothing.
//!
//! Each is an async block in `nav/member/onboarding.rs` (from Canary 2.0.101722
//! on in the view crate's `onboarding_flow.rs`) that awaits a
//! `Duration::from_secs(3)` timer and then updates the page (Vencord's
//! NoOnboardingDelay turns the web client's `3e3` delay into `0`). The timer
//! helper answers ready at once for a zero duration. The patch changes just
//! the low byte of the seconds argument: `push 3` or, since Stable 2.0.101652,
//! `mov r8d, 3` on Win64, and `mov edx, 3` on Linux x86-64.

use crate::{
    Found,
    image::Format,
    index::{Index, Isa, Op, Step, Value},
    locate::CodePatch,
};

/// The page's file, older and newer. `Index::source` matches `/` against either
/// path separator.
const SOURCES: [&str; 2] = [
    "nav/member/onboarding.rs",
    "discord-desktop-onboarding-view/src/onboarding_flow.rs",
];

/// A 3-second `Duration` handed to the timer helper on Win64, up to the call's
/// `rel32`, and where the `3` is in it.
const WAITS: [(&[u8], usize); 2] = [
    // `push 3; pop r8; xor r9d, r9d; call rel32`.
    (&[0x6A, 0x03, 0x41, 0x58, 0x45, 0x31, 0xC9, 0xE8], 1),
    // `mov r8d, 3; xor r9d, r9d; call rel32`.
    (&[0x41, 0xB8, 0x03, 0, 0, 0, 0x45, 0x31, 0xC9, 0xE8], 2),
];

/// `test r8, r8`.
const TESTS_SECS: [u8; 3] = [0x4D, 0x85, 0xC0];

/// `test rdx, rdx; sete al; test ecx, ecx; sete dil; test al, dil; je ...`:
/// the helper skips scheduling only when both seconds and nanos are zero.
const SYSV_ZERO: &[u8] = &[
    0x48, 0x85, 0xd2, 0x0f, 0x94, 0xc0, 0x85, 0xc9, 0x40, 0x0f, 0x94, 0xc7, 0x40, 0x84, 0xf8, 0x74,
];

/// Both three-second waits made immediate, in address order.
pub fn delay_patches(ix: &Index<'_>) -> Found<[CodePatch; 2]> {
    let (head_len, zero_test): (usize, &[u8]) = match (ix.isa, ix.image.format) {
        (Isa::X86_64 { win64: true }, _) => (16, &TESTS_SECS),
        (Isa::X86_64 { win64: false }, Format::Elf) => (32, SYSV_ZERO),
        _ => return Err("the onboarding delay needs Windows or Linux x86-64".into()),
    };
    let mut sites = Vec::new();
    for source in SOURCES {
        for func in ix.source(source).iter() {
            if ix.isa == (Isa::X86_64 { win64: false }) {
                sites.extend(sysv_waits(ix, &func.steps()));
            } else if let Some(code) = ix.image.read(func.start, func.end - func.start) {
                sites.extend(waits(code, func.start));
            }
        }
    }
    patches(ix, sites, head_len, zero_test)
}

/// The patches of `sites`: where each wait's seconds byte is and the helper it calls.
fn patches(
    ix: &Index<'_>,
    mut sites: Vec<(usize, usize)>,
    head_len: usize,
    zero_test: &[u8],
) -> Found<[CodePatch; 2]> {
    sites.sort_unstable();
    sites.dedup();
    let [(first, timer), (second, other)] = sites[..] else {
        return Err(format!(
            "onboarding page: {} 3-second waits, not 2",
            sites.len()
        ));
    };
    if timer != other {
        return Err(format!(
            "onboarding waits call two helpers ({timer:#x}, {other:#x})"
        ));
    }
    let head = ix
        .image
        .read(timer, head_len)
        .ok_or_else(|| format!("timer helper {timer:#x} is unmapped"))?;
    if memchr::memmem::find(head, zero_test).is_none() {
        return Err(format!(
            "timer helper {timer:#x} does not test the duration first"
        ));
    }
    Ok([
        CodePatch::at(ix, first, &[0])?,
        CodePatch::at(ix, second, &[0])?,
    ])
}

/// Linux Stable 2.0.101652: `mov edx, 3; xor ecx, ecx`, two spills, then the
/// timer via the GOT. Only accept stack stores between the arguments and
/// the resolved call. Check the encoding as the patch writes its second byte.
fn sysv_waits(ix: &Index<'_>, steps: &[Step]) -> Vec<(usize, usize)> {
    steps
        .windows(5)
        .filter_map(|w| {
            let Op::Call(timer) = w[4].op else {
                return None;
            };
            let spill = |s: &Step| {
                matches!(
                    s.op,
                    Op::Store {
                        base: 4,
                        value: Value::Reg(_),
                        size: 8,
                        ..
                    }
                )
            };
            (ix.image.read(w[0].at, 5)? == [0xba, 3, 0, 0, 0]
                && w[0].len == 5
                && w[1].op == Op::Imm { reg: 1, value: 0 }
                && w[2..4].iter().all(spill))
            .then_some((w[0].at + 1, timer))
        })
        .collect()
}

/// Each 3-second wait in `code`, which starts at `start`: the address of its seconds byte and the
/// helper it calls.
fn waits(code: &[u8], start: usize) -> Vec<(usize, usize)> {
    WAITS
        .iter()
        .flat_map(|&(wait, secs)| {
            memchr::memmem::find_iter(code, wait).filter_map(move |at| {
                let rel = code.get(at + wait.len()..at + wait.len() + 4)?;
                let rel = i32::from_le_bytes(rel.try_into().ok()?);
                let next = start + at + wait.len() + 4;
                Some((start + at + secs, next.wrapping_add_signed(rel as isize)))
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(rel: i32) -> Vec<u8> {
        let mut code = WAITS[0].0.to_vec();
        code.extend(rel.to_le_bytes());
        code
    }

    #[test]
    fn a_wait_is_found_with_the_helper_it_calls() {
        let mut code = vec![0x90; 4];
        code.extend(wait(0x100));
        code.extend([0x90; 3]);
        code.extend(wait(-0x20));
        let start = 0x1000;
        let first = start + 4;
        let second = first + 12 + 3;
        assert_eq!(
            waits(&code, start),
            vec![
                (first + 1, first + 12 + 0x100),
                (second + 1, second + 12 - 0x20)
            ]
        );
    }

    #[test]
    fn a_wait_moved_into_r8d_is_found_at_its_seconds_byte() {
        // Stable 2.0.101652's first wait, at 0x1425c4e42.
        let code = [
            0x41, 0xB8, 0x03, 0, 0, 0, 0x45, 0x31, 0xC9, 0xE8, 0x80, 0x74, 0x0C, 0x08,
        ];
        assert_eq!(
            waits(&code, 0x1425_C4E42),
            vec![(0x1425_C4E44, 0x14A6_8C2D0)]
        );
    }

    #[test]
    fn other_durations_and_a_cut_call_are_no_wait() {
        let mut two = wait(0);
        two[1] = 2;
        assert!(waits(&two, 0).is_empty());
        let mut nanos = wait(0);
        nanos[5] = 0x33;
        assert!(waits(&nanos, 0).is_empty());
        let cut = &wait(0)[..10];
        assert!(waits(cut, 0).is_empty());
    }

    #[test]
    fn linux_requires_both_waits_and_the_same_zero_duration_helper() {
        use crate::index::{
            op,
            test_image::{BASE, image},
        };
        let mut code = Vec::new();
        let timer = BASE + 0x80;
        for offset in [0x18, 0x10] {
            code.extend([0xba, 3, 0, 0, 0, 0x31, 0xc9]); // seconds and nanos
            code.extend([0x4c, 0x89, 0x6c, 0x24, 8, 0x48, 0x89, 0x6c, 0x24, offset]);
            code.push(0xe8);
            code.extend(((timer - BASE - code.len() - 4) as i32).to_le_bytes());
        }
        let end = BASE + code.len();
        code.resize(0x80, 0x90);
        code.extend(SYSV_ZERO);
        code.resize(0xa0, 0x90);
        let check = |bytes: Vec<u8>| {
            let img = image(Format::Elf, bytes);
            let isa = Isa::X86_64 { win64: false };
            let ix = Index::new(&img, isa);
            let steps = op::decode(&img, isa, BASE, end);
            patches(&ix, sysv_waits(&ix, &steps), 32, SYSV_ZERO)
        };
        let pair = check(code.clone()).unwrap();
        assert_eq!(pair.map(|p| p.site), [BASE + 1, BASE + 23]);
        assert!(
            pair.iter()
                .all(|p| p.len == 1 && p.shipped[0] == 3 && p.patched[0] == 0)
        );
        for at in [1, 6, 9, 18, 0x80] {
            let mut wrong = code.clone();
            wrong[at] ^= 1;
            assert!(check(wrong).is_err(), "byte {at}");
        }
    }
}
