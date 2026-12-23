//! What LoadingQuotes hooks (P.78): the function that gives the connecting screen its tip. Read on
//! Stable 2.0.101652 (Windows x64, probe v29).
//!
//! While the client connects it draws "Did you know" with one of its tips under it. The function
//! that builds that text is the one loading `LOADING_DID_YOU_KNOW`; for the tip it calls
//! `pick(out, index)`, the one function loading the tips' keys, which has no other caller. Then it
//! calls the function that draws what `pick` wrote.
//!
//! `out` is a [`TIP_SIZE`]-byte enum: a tag, [`PLAIN`] or [`KEYBINDS`], then at [`TEXT_AT`] the
//! text, a `SharedString`. Each of these is checked in the client's code, since the hook writes
//! `out` itself: `pick` stores the tag at 0 and the last word of the text at `+0x18`, and the
//! drawing function compares the tag with [`KEYBINDS`] and drops a text only when its own tag is
//! [`ARC`] or more, so a `'static` one is left alone.

use crate::{
    Found,
    index::{Index, Isa, Op, Reg, Step},
};

/// The key of the line above the tip.
const DID_YOU_KNOW: &[u8] = b"LOADING_DID_YOU_KNOW";
/// The key of one of the tips.
const A_TIP: &[u8] = b"ACCESSIBILITY_LOADING_TIP_13";

/// The tag of a tip with key bindings in it.
pub const KEYBINDS: u64 = 1;
/// The tag of a tip that is only a text.
pub const PLAIN: u64 = 0;
/// Where the text is, after the tag.
pub const TEXT_AT: usize = 8;
/// The size of what `pick` writes.
pub const TIP_SIZE: usize = 0x20;
/// The first tag byte of a `SharedString` that owns memory.
const ARC: u64 = 0x19;

/// How far into `pick` its arguments are saved and the index is compared.
const HEAD: usize = 24;
/// More tips than this is not a count of tips.
const TIPS_MAX: u64 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoadingTip {
    /// `pick(out: *mut Tip, index) -> out`.
    pub pick: usize,
    /// How many tips the client has; a larger index gives one more, about its polls.
    pub count: usize,
}

/// Locates [`LoadingTip`].
pub fn loading_tip(ix: &Index<'_>) -> Found<LoadingTip> {
    let isa = ix.isa;
    if isa != (Isa::X86_64 { win64: true }) {
        return Err("read on Windows x86-64 only".to_owned());
    }
    let screen = ix.literal(DID_YOU_KNOW).one("connecting screen's text")?;
    let pick = ix.literal(A_TIP).one("connecting screen's tips")?;
    let callers = pick.callers();
    if !callers.iter().all(|f| f.start == screen.start) {
        return Err(format!(
            "the tips {:#x} are asked for outside the connecting screen {:#x}",
            pick.start, screen.start
        ));
    }
    let draw = after(&screen.calls(), pick.start).ok_or_else(|| {
        format!(
            "the connecting screen {:#x} does not ask {:#x} for one tip and draw it",
            screen.start, pick.start
        )
    })?;
    let (out, index) = isa.arg(0).zip(isa.arg(1)).ok_or("no argument registers")?;
    let count = tips(&pick.steps(), out, index)
        .ok_or_else(|| format!("the tips {:#x} are not written as expected", pick.start))?;
    if !draws(&ix.func(draw)?.steps(), out) {
        return Err(format!("{draw:#x} does not draw a tip as expected"));
    }
    crate::locate::entry_hookable(ix, pick.start)?;
    Ok(LoadingTip {
        pick: pick.start,
        count,
    })
}

/// The callee after the only call of `callee`.
fn after(calls: &[usize], callee: usize) -> Option<usize> {
    let mut at = calls.iter().enumerate().filter(|&(_, &c)| c == callee);
    let (first, _) = at.next()?;
    if at.next().is_some() {
        return None;
    }
    calls.get(first + 1).copied()
}

/// How many tips the function with `steps` knows, when it writes a tip through its argument `out`:
/// it compares `index` with the last one, and stores a tag and the text's last word.
fn tips(steps: &[Step], out: Reg, index: Reg) -> Option<usize> {
    let head = &steps[..steps.len().min(HEAD)];
    let last = head.iter().find_map(|s| match s.op {
        Op::Cmp { reg, value } if reg == index && value < TIPS_MAX => Some(value),
        _ => None,
    })?;
    let kept = head.iter().find_map(|s| match s.op {
        Op::Move { dst, src } if src == out => Some(dst),
        _ => None,
    })?;
    let words = |at: usize| {
        steps.iter().any(|s| {
            matches!(s.op, Op::Store { base, offset, size: 8, .. }
                if base == kept && usize::try_from(offset) == Ok(at))
        })
    };
    let past = steps.iter().any(|s| {
        matches!(s.op, Op::Store { base, offset, .. }
            if base == kept && usize::try_from(offset).is_ok_and(|at| at >= TIP_SIZE))
    });
    (words(0) && words(TIP_SIZE - 8) && !past).then_some(last as usize + 1)
}

/// Whether the function with `steps` tells a tip with key bindings from a plain one by the tag its
/// argument `tip` points at, and drops a text only when it owns memory.
fn draws(steps: &[Step], tip: Reg) -> bool {
    let tag = steps[..steps.len().min(HEAD)].iter().any(
        |s| matches!(s.op, Op::CmpMem { base, offset: 0, value: KEYBINDS, .. } if base == tip),
    );
    let drops = steps.iter().any(|s| {
        matches!(
            s.op,
            Op::CmpMem {
                size: 1,
                value: ARC,
                ..
            }
        )
    });
    tag && drops
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{DataHits, Format, Image, Segment};
    use std::borrow::Cow;

    const TEXT: usize = 0x10_0000;
    /// `mov rsi, rcx`, `cmp rdx, 39h`: how `pick` opens on 2.0.101652.
    const OPENS: &[u8] = &[0x48, 0x89, 0xCE, 0x48, 0x83, 0xFA, 0x39];
    /// `mov [rsi+18h], rax`, `movups [rsi+8], xmm0`, `mov [rsi], rbx`: how it ends.
    const WRITES: &[u8] = &[
        0x48, 0x89, 0x46, 0x18, 0x0F, 0x11, 0x46, 0x08, 0x48, 0x89, 0x1E,
    ];
    /// `cmp dword ptr [rcx], 1`, `cmp byte ptr [rbp-50h], 19h`: what the drawing function checks.
    const DRAWS: &[u8] = &[0x83, 0x39, 0x01, 0x80, 0x7D, 0xB0, 0x19];

    fn steps(code: &[&[u8]]) -> Vec<Step> {
        let code = code.concat();
        let end = TEXT + code.len();
        let image = Image {
            path: "mock.exe".into(),
            format: Format::Pe,
            build_id: None,
            segments: vec![Segment {
                addr: TEXT,
                bytes: Cow::Owned(code),
                executable: true,
                writable: false,
            }],
            eh_frame_hdr: None,
            arm_exidx: None,
            pdata: None,
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        };
        crate::index::op::decode_head(&image, Isa::X86_64 { win64: true }, TEXT, end, 100)
    }

    fn args() -> (Reg, Reg) {
        let isa = Isa::X86_64 { win64: true };
        (isa.arg(0).unwrap(), isa.arg(1).unwrap())
    }

    #[test]
    fn the_tips_are_counted_where_the_index_is_compared() {
        let (out, index) = args();
        assert_eq!(tips(&steps(&[OPENS, WRITES]), out, index), Some(58));
    }

    #[test]
    fn a_tip_of_another_shape_is_refused() {
        let (out, index) = args();
        assert_eq!(tips(&steps(&[OPENS]), out, index), None, "nothing written");
        assert_eq!(tips(&steps(&[WRITES]), out, index), None, "no index");
        // `mov [rsi+20h], rax`: a longer tip than the hook would write.
        let longer: &[u8] = &[0x48, 0x89, 0x46, 0x20];
        assert_eq!(tips(&steps(&[OPENS, WRITES, longer]), out, index), None);
    }

    #[test]
    fn the_drawing_function_checks_both_tags() {
        let (tip, _) = args();
        assert!(draws(&steps(&[DRAWS]), tip));
        assert!(!draws(&steps(&[&DRAWS[..3]]), tip));
        assert!(!draws(&steps(&[&DRAWS[3..]]), tip));
    }

    #[test]
    fn the_drawing_function_follows_the_one_question_for_a_tip() {
        assert_eq!(after(&[1, 7, 2, 3], 7), Some(2));
        assert_eq!(after(&[1, 7], 7), None);
        assert_eq!(after(&[7, 2, 7, 3], 7), None);
    }
}
