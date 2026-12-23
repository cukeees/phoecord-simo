//! Ordinary chat emoji resolve their image source at layout time. Find the renderer
//! and the one deferred source whose captured snowflake feeds the emoji URL builder.
//! Neither is needed for the eager, URL-based renderer used in reply previews.

use crate::{
    image::Format,
    index::{Func, Funcs, Index, Isa, Op, Reg, Step, Value},
};

/// The dynamic image source is `(tag, Rc allocation, Fn vtable)`.
pub const SOURCE_TAG: u64 = 4;
/// Offset in the closure, after the allocation's two reference counts.
pub const EMOJI_ID: usize = 0x90;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatImage {
    pub render: usize,
    pub source_vtable: usize,
    /// Cross-check both against the independently located GPUI `Img` before hooking.
    pub size: usize,
    pub style_box: usize,
}

pub(super) fn locate(ix: &Index<'_>, url: usize) -> Option<ChatImage> {
    if ix.isa != (Isa::X86_64 { win64: false }) || ix.image.format != Format::Elf {
        return None;
    }
    let media = ix.source("media.rs");
    let source = ix
        .func(url)
        .ok()?
        .callers()
        .and(&media)
        .filter(|f| deferred_source(&f.steps(), url))
        .one("deferred emoji URL")
        .ok()?;
    // Fn::call_mut and Fn::call have the same entry. Check the closure's size and
    // alignment before treating the Rc data as that particular capture.
    let source_vtable = closure_table(ix, source.start, 0xd8)?;
    let candidates = ix
        .literal(b"img")
        .iter()
        .filter_map(|f| {
            let (size, style_box) = renderer(ix, f, &media)?;
            Some(ChatImage {
                render: f.start,
                source_vtable,
                size,
                style_box,
            })
        })
        .collect::<Vec<_>>();
    crate::one("chat emoji image", &candidates).ok()
}

pub(super) fn closure_table(ix: &Index<'_>, method: usize, size: usize) -> Option<usize> {
    let tables = ix
        .image
        .pointers_to(method)
        .into_iter()
        .filter_map(|slot| {
            let table = slot.checked_sub(40)?;
            (ix.image.read_usize(table + 8)? == size
                && ix.image.read_usize(table + 16)? == 8
                && ix.image.read_usize(table + 32)? == method)
                .then_some(table)
        })
        .collect::<Vec<_>>();
    crate::one("emoji closure vtable", &tables).ok()
}

fn saved_state(steps: &[Step]) -> Option<(usize, Reg)> {
    steps
        .iter()
        .enumerate()
        .take_while(|(_, s)| !matches!(s.op, Op::Call(_)))
        .find_map(|(i, s)| match s.op {
            Op::Move { src: 6, dst } => Some((i, dst)),
            _ => None,
        })
}

fn deferred_source(steps: &[Step], url: usize) -> bool {
    // The static and animated calls must both get the same ID, loaded from
    // the saved second argument. Don't accept a register reused in between.
    let Some((save, capture)) = saved_state(steps) else {
        return false;
    };
    let Some((load, id)) = steps
        .iter()
        .enumerate()
        .skip(save + 1)
        .find_map(|(i, s)| match s.op {
            Op::Load {
                reg,
                base,
                offset,
                size: 8,
            } if base == capture && offset == EMOJI_ID as isize => Some((i, reg)),
            _ => None,
        })
    else {
        return false;
    };
    let mut calls = steps
        .iter()
        .enumerate()
        .filter_map(|(i, s)| (s.op == Op::Call(url)).then_some(i));
    let (Some(first), Some(last), None) = (calls.next(), calls.next(), calls.next()) else {
        return false;
    };
    let passes = |i: usize, value| {
        let [env, user, flag] = &steps[i.saturating_sub(3)..i] else {
            return false;
        };
        env.op
            == (Op::Move {
                src: capture,
                dst: 6,
            })
            && user.op == (Op::Move { src: id, dst: 2 })
            && flag.op == (Op::Imm { reg: 1, value })
    };
    load < first
        && passes(first, 0)
        && passes(last, 1)
        && steps[save + 1..last]
            .iter()
            .all(|s| s.writes & (1 << capture) == 0)
        && steps[load + 1..last]
            .iter()
            .all(|s| s.writes & (1 << id) == 0)
}

fn renderer(ix: &Index<'_>, f: &Func<'_>, media: &Funcs<'_>) -> Option<(usize, usize)> {
    // The body renderer clones the source, builds a media Img, gives it the
    // element id "img", scales the side, sizes the square and converts it to AnyElement.
    if f.size() > 0x400 {
        return None;
    }
    let calls = f.calls();
    let &[build, _, _, scale, again, square, finish, ..] = calls.as_slice() else {
        return None;
    };
    if scale != again || !media.iter().any(|m| m.start == build) || !super::matches_arity(ix, f, 4)
    {
        return None;
    }
    let steps = f.steps();
    if !copies_source(&steps)
        || !steps.windows(3).any(|w| {
            matches!(w[0].op, Op::Addr {reg:2, target} if ix.image.read(target,3)==Some(b"img"))
                && w[2].op == (Op::Imm { reg: 1, value: 3 })
        })
    {
        return None;
    }
    // This monomorphization gets the style through a one-load getter, then
    // stores the same length in width and height and moves the Img into `out`.
    let setter = ix.func(square).ok()?;
    let getter = setter.call(0).ok()?;
    let [load, ret] = getter.steps()[..] else {
        return None;
    };
    let Op::Load {
        reg: 0,
        base: 7,
        offset,
        size: 8,
    } = load.op
    else {
        return None;
    };
    if ret.op != Op::Ret {
        return None;
    }
    let size = setter
        .steps()
        .windows(3)
        .find_map(|w| match (w[0].op, w[1].op, w[2].op) {
            (
                Op::Store {
                    base: 0,
                    offset: 0x1e8,
                    size: 8,
                    value: Value::Reg(x),
                },
                Op::Store {
                    base: 0,
                    offset: 0x1f0,
                    size: 8,
                    value: Value::Reg(y),
                },
                Op::Imm { reg: 2, value },
            ) if x == y => usize::try_from(value).ok(),
            _ => None,
        })?;
    let into = ix.func(finish).ok()?;
    if into.calls().len() != 1
        || !into.head(12).iter().any(|s| {
            s.op == (Op::Imm {
                reg: 2,
                value: size as u64,
            })
        })
    {
        return None;
    }
    Some((size, usize::try_from(offset).ok()?))
}

fn copies_source(steps: &[Step]) -> bool {
    let Some((_, state)) = saved_state(steps) else {
        return false;
    };
    // Retain the Rc and copy both it and its vtable immediately after the tag.
    steps.windows(7).any(|w| {
        let Op::Load {
            reg: rc,
            base,
            offset: 8,
            size: 8,
        } = w[0].op
        else {
            return false;
        };
        let Op::Load {
            reg: vt,
            base: from,
            offset: 16,
            size: 8,
        } = w[3].op
        else {
            return false;
        };
        let Op::Store {
            value: Value::Imm(SOURCE_TAG),
            base: 4,
            offset,
            size: 8,
        } = w[6].op
        else {
            return false;
        };
        let copied = |at, reg| Op::Store {
            base: 4,
            offset: at,
            size: 8,
            value: Value::Reg(reg),
        };
        base == state
            && from == state
            && w[1].op
                == (Op::Atomic {
                    base: rc,
                    offset: 0,
                })
            && w[4].op == copied(offset + 8, rc)
            && w[5].op == copied(offset + 16, vt)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Native;

    fn step(op: Op) -> Step {
        Step {
            at: 0,
            len: 1,
            op,
            writeback: None,
            writes: 0,
            native: Native::X86(iced_x86::Mnemonic::Nop),
        }
    }

    #[test]
    fn both_emoji_urls_need_the_captured_id() {
        let mut steps = vec![
            step(Op::Move { src: 6, dst: 12 }),
            step(Op::Load {
                reg: 13,
                base: 12,
                offset: EMOJI_ID as isize,
                size: 8,
            }),
        ];
        for value in [0, 1] {
            steps.extend(
                [
                    Op::Move { src: 12, dst: 6 },
                    Op::Move { src: 13, dst: 2 },
                    Op::Imm { reg: 1, value },
                    Op::Call(42),
                ]
                .map(step),
            );
        }
        assert!(deferred_source(&steps, 42));
        assert!(!deferred_source(&steps[..6], 42));
        steps[6].writes = 1 << 13;
        assert!(!deferred_source(&steps, 42));
        steps[6].writes = 0;
        steps[7].op = Op::Move { src: 3, dst: 2 };
        assert!(!deferred_source(&steps, 42));
    }

    #[test]
    fn a_dynamic_source_copies_the_matching_vtable() {
        let mut steps = [
            Op::Move { src: 6, dst: 12 },
            Op::Load {
                reg: 3,
                base: 12,
                offset: 8,
                size: 8,
            },
            Op::Atomic { base: 3, offset: 0 },
            Op::Other,
            Op::Load {
                reg: 5,
                base: 12,
                offset: 16,
                size: 8,
            },
            Op::Store {
                base: 4,
                offset: 40,
                size: 8,
                value: Value::Reg(3),
            },
            Op::Store {
                base: 4,
                offset: 48,
                size: 8,
                value: Value::Reg(5),
            },
            Op::Store {
                base: 4,
                offset: 32,
                size: 8,
                value: Value::Imm(SOURCE_TAG),
            },
        ]
        .map(step);
        assert!(copies_source(&steps));
        steps[4].op = Op::Load {
            reg: 5,
            base: 12,
            offset: 24,
            size: 8,
        };
        assert!(!copies_source(&steps));
    }
}
