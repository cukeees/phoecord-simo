//! What RoleColorEverywhere's `voiceUsers` hooks (P.97): the builder of one user's row under a
//! voice channel in the channel list on Discord 2.0.x (`discord-desktop-voice`'s
//! `ui/sidebar_voice/rows.rs`). Read on Stable 2.0.101652 (probe v26, 2026-12-21):
//!
//! - the builder is the one function loading both `voice-user-name-leaf` (the name's text
//!   element) and `voice-user-name-box`. On Stable 2.0.101989 and Canary 2.0.102113 a second
//!   function loads the leaf without the box: the new channel list's [`super::voice_name_view`];
//! - its first call is the client's theme lookup, with the context its last argument points to
//!   (the one `member_header`'s builder calls first too, thousands of callers);
//! - the name's text style is made by a closure it calls right before it loads
//!   `voice-user-name-leaf` (`0x05b3a43b`, probe v28, 2026-12-22): unless a captured flag is set,
//!   it picks the palette from the builder's copy of the theme by its tag as the member header
//!   builder does (`0` the inner pointer, `1` it plus `0x70`, else plus `0x10`) and reads the
//!   name's colour with one 4-byte load from it (`+0x1fc`, `channels-default`, on 2.0.101652);
//!   with the flag set it takes the colour the builder read itself (`+0x6ac`, a highlight). So
//!   the colour is read while the row is built;
//! - its third argument is a flag and, when it is set, its fourth is the server's id; the user's
//!   id is behind its fifth (seen live by CallTimer's hook).
//!
//! All addresses are image addresses; [`crate::targets::Targets`] turns them into RVAs.

use crate::{
    Found,
    index::{Func, Index, Isa, Op, Step},
    locate::stack_arity,
};

/// The name's text element id, loaded by the builder and, from 2.0.101989 on, by a second function.
pub(crate) const NAME_LEAF: &[u8] = b"voice-user-name-leaf";
/// The name's box element id, loaded by the builder only.
pub(crate) const NAME_BOX: &[u8] = b"voice-user-name-box";

/// How many call sites the theme lookup has at least (5380 on 2.0.101652).
const THEME_CALLERS: usize = 500;

/// Where the palette sits from the inner pointer for the theme tag the builder adds it for.
const PALETTE_BY: isize = 0x70;
/// How far before the colour's load the palette's `add` may be.
const PICK_REACH: usize = 6;
/// The palette's size in bytes at most: four bytes a token, fewer than 1024 tokens.
const PALETTE_BYTES: isize = 0x1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceUserRow {
    /// `row(out, _, flag, user, ..stack, cx) -> out`: one voice user's row.
    pub builder: usize,
    /// Integer arguments the builder takes, from the highest stack slot it reads.
    pub args: usize,
    /// `theme(cx) -> &Theme`: the builder's first call.
    pub theme: usize,
    /// The byte offset in the palette of the name's colour.
    pub name_at: usize,
}

/// The voice user row builder, its theme lookup and the palette offset of the name's colour (read
/// in the name style closure, [`name_style`]).
///
/// x86-64 Windows only: the arguments are read as Win64 passes them.
pub fn voice_user_row(ix: &Index<'_>) -> Found<VoiceUserRow> {
    if ix.isa != (Isa::X86_64 { win64: true }) {
        return Err("read on Windows x86-64 only".into());
    }
    let func = ix
        .literal(NAME_LEAF)
        .and(&ix.literal(NAME_BOX))
        .one("voice user row builder (voice-user-name-leaf and voice-user-name-box)")?;
    let builder = func.start;
    let args = stack_arity(ix, &func).ok_or_else(|| {
        format!("the voice user row builder {builder:#x} reads no stack argument")
    })?;
    let theme = func
        .calls()
        .first()
        .copied()
        .ok_or_else(|| format!("the voice user row builder {builder:#x} calls nothing"))?;
    let callers = ix.call_sites(theme).len();
    if callers < THEME_CALLERS {
        return Err(format!(
            "the voice user row builder's first callee {theme:#x} has {callers} callers, not a theme lookup"
        ));
    }
    let style = name_style(ix, &func)?;
    let name_at = name_colour(&ix.func(style)?)?;
    Ok(VoiceUserRow {
        builder,
        args,
        theme,
        name_at,
    })
}

/// The function the builder calls last before it loads the name leaf's id: the name's style.
fn name_style(ix: &Index<'_>, func: &Func<'_>) -> Found<usize> {
    let leaf = ix
        .literal_bases(NAME_LEAF)
        .into_iter()
        .flat_map(|base| ix.loads_of(base..base + 1))
        .map(|(site, _)| site)
        .filter(|site| (func.start..func.end).contains(site))
        .min()
        .ok_or_else(|| {
            format!(
                "the voice user row builder {:#x} does not load voice-user-name-leaf",
                func.start
            )
        })?;
    last_call_before(&func.calls_at(), leaf).ok_or_else(|| {
        format!(
            "the voice user row builder {:#x} calls nothing before the name leaf",
            func.start
        )
    })
}

/// The callee of the last of `calls` (`(site, callee)`) whose site comes before `at`.
fn last_call_before(calls: &[(usize, usize)], at: usize) -> Option<usize> {
    calls
        .iter()
        .filter(|&&(site, _)| site < at)
        .max_by_key(|&&(site, _)| site)
        .map(|&(_, callee)| callee)
}

/// The palette offset of the one colour `func` reads right after picking the palette.
fn name_colour(func: &Func<'_>) -> Found<usize> {
    let mut found = palette_reads(&func.steps());
    found.sort_unstable();
    found.dedup();
    match found.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!(
            "the voice user name style {:#x} reads no colour from a palette it picks",
            func.start
        )),
        many => Err(format!(
            "the voice user name style {:#x} reads {} palette colours: {many:#x?}",
            func.start,
            many.len()
        )),
    }
}

/// The offsets of the 4-byte loads from a register that one of the [`PICK_REACH`] steps before
/// moved to the palette (`add reg, 0x70`).
pub(crate) fn palette_reads(steps: &[Step]) -> Vec<usize> {
    steps
        .iter()
        .enumerate()
        .filter_map(|(i, s)| match s.op {
            Op::Load {
                base,
                offset,
                size: 4,
                ..
            } if (0..PALETTE_BYTES).contains(&offset) && offset % 4 == 0 => {
                let picked = steps[i.saturating_sub(PICK_REACH)..i].iter().any(|p| {
                    matches!(p.op, Op::Offset { reg, base: from, offset: PALETTE_BY }
                        if reg == base && from == base)
                });
                picked.then_some(offset as usize)
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{Native, Reg};

    const RAX: Reg = 0;
    const RCX: Reg = 1;

    fn step(at: usize, op: Op) -> Step {
        Step {
            at,
            len: 4,
            op,
            writeback: None,
            writes: 0,
            native: Native::X86(iced_x86::Mnemonic::Nop),
        }
    }

    fn pick(at: usize, reg: Reg) -> Step {
        step(
            at,
            Op::Offset {
                reg,
                base: reg,
                offset: PALETTE_BY,
            },
        )
    }

    fn load(at: usize, base: Reg, offset: isize, size: u8) -> Step {
        step(
            at,
            Op::Load {
                reg: RAX,
                base,
                offset,
                size,
            },
        )
    }

    #[test]
    fn the_colour_is_the_load_right_after_the_palette_pick() {
        // 2.0.101652: `add rax,70h` then `mov eax,[rax+6ACh]`.
        let steps = [
            step(0, Op::Other),
            pick(4, RAX),
            step(8, Op::Other),
            load(12, RAX, 0x1fc, 4),
        ];
        assert_eq!(palette_reads(&steps), vec![0x1fc]);
    }

    #[test]
    fn other_loads_are_not_the_colour() {
        let mut steps = vec![pick(0, RAX)];
        // Another register, another size, a misaligned or negative offset.
        steps.push(load(4, RCX, 0x1fc, 4));
        steps.push(load(8, RAX, 0x1fc, 8));
        steps.push(load(12, RAX, 0x6ad, 4));
        steps.push(load(16, RAX, -4, 4));
        assert!(palette_reads(&steps).is_empty());
        // Too far after the pick.
        let mut far = vec![pick(0, RAX)];
        far.extend((1..=PICK_REACH).map(|k| step(4 * k, Op::Other)));
        far.push(load(100, RAX, 0x1fc, 4));
        assert!(palette_reads(&far).is_empty());
    }

    #[test]
    fn the_name_style_is_the_last_call_before_the_leaf() {
        let calls = [(0x10, 0xa), (0x30, 0xc), (0x20, 0xb), (0x50, 0xd)];
        assert_eq!(last_call_before(&calls, 0x40), Some(0xc));
        assert_eq!(last_call_before(&calls, 0x10), None);
    }
}
