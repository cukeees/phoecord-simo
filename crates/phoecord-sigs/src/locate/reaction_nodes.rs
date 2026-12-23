//! Chat reactions on Linux are cached views. The bar captures an ID in each button's
//! render closure. That closure builds a tree of UI nodes, NOT the ordinary GPUI
//! reaction element. Find the helper that finishes the emoji/count row, before the
//! outer node gets its listeners. All addresses returned here are RVAs.

use super::{header, mention_avatars::matches_arity};
use crate::{
    Found,
    image::Format,
    index::{Func, Index, Isa, Native, Op, Step, Value},
    only,
};
use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind, Register};

/// The client's image leaf for node-based UI (not GPUI `Img` or `ImageElement`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NodeImage {
    /// `SmolStr::from(out, ptr, len)`, also used for the SVG path.
    pub string: usize,
    /// `new(out, &url, side: f32, round: bool)` moves the string into the leaf.
    pub new: usize,
    /// `push(node, &leaf) -> node`, consuming the leaf.
    pub push: usize,
}

/// Maximum checked leaf size, used for the loader’s aligned buffer.
pub const IMAGE_BYTES: usize = 168;

/// Verified capture/parts/leaf layouts for the two native reaction shapes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Layout {
    Original,
    Expanded,
}

impl Layout {
    pub const fn key(self) -> usize {
        match self {
            Self::Original => 0x270,
            Self::Expanded => 0x2a0,
        }
    }

    pub const fn message(self) -> usize {
        self.key() + 0x68
    }

    pub const fn parts_state(self) -> usize {
        2 * match self {
            Self::Original => 0x160,
            Self::Expanded => 0x168,
        }
    }

    const fn image_bytes(self) -> usize {
        match self {
            Self::Original => 160,
            Self::Expanded => IMAGE_BYTES,
        }
    }
}

/// Offsets into the cached view and its boxed `Fn` (after the two Rc counts).
pub const DRAW: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReactionNodes {
    /// `render(out, view, window, cx) -> out` of the hosted button.
    pub render: usize,
    /// Only the normal chat renderer's closure is supported, never other buttons.
    pub vtable: usize,
    pub layout: Layout,
    /// `contents(row, &parts) -> row`.
    pub contents: usize,
    pub image: NodeImage,
}

pub fn locate(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Found<ReactionNodes> {
    if ix.isa != (Isa::X86_64 { win64: false }) || ix.image.format != Format::Elf {
        return Err("reaction nodes need Linux x86-64".into());
    }
    let bar = ix
        .literal(b"reaction-count-{}-{}")
        .and(&ix.literal(b"reaction-bar"))
        .and(&ix.source("chat/accessories/reactions.rs"))
        .one("chat reaction bar")?;
    let header = header::message_header(ix)?;
    let svg = header.svg?;
    let render = ix
        .source("burst.rs")
        .filter(|f| hosted(ix, f))
        .one("hosted reaction button")?;
    let (vtable, contents, layout) = only(
        bar.loads()
            .into_iter()
            .filter_map(|table| {
                let (callback, layout) = closure(ix, table)?;
                let inner = callback
                    .calls()
                    .into_iter()
                    .filter_map(|target| {
                        let f = ix.func(target).ok()?;
                        contents(ix, &f, header.child_node, layout)
                    })
                    .collect();
                Some((table, only(inner, "reaction contents").ok()?, layout))
            })
            .collect(),
        "chat reaction closure",
    )?;
    Ok(ReactionNodes {
        render: rva(render.start),
        vtable: rva(vtable),
        contents: rva(contents),
        layout,
        image: node_image(ix, &svg, layout, rva)?,
    })
}

fn hosted(ix: &Index<'_>, f: &Func<'_>) -> bool {
    let steps = f.steps();
    // The saved view owns a RefCell: load the render environment and its vtable
    // together after the borrow word. The virtual call is Fn::call, not FnOnce.
    let Some(cell) = steps.iter().take(12).find_map(|s| match s.op {
        Op::Load {
            reg,
            base: 6,
            offset: 0,
            size: 8,
        } => Some(reg),
        _ => None,
    }) else {
        return false;
    };
    let pair = steps.windows(2).take(24).any(|w| {
        matches!((w[0].op, w[1].op), (
            Op::Load { base: a, offset: x, size: 8, .. },
            Op::Load { base: b, offset: y, size: 8, .. }
        ) if a == cell && b == cell && x == DRAW as isize && y == x + 8)
    });
    pair && matches_arity(ix, f, 4)
        && steps.iter().any(|s| {
            if !matches!(s.native, Native::X86(Mnemonic::Call)) || !matches!(s.op, Op::Other) {
                return false;
            }
            let Some(bytes) = ix.image.read(s.at, s.len as usize) else {
                return false;
            };
            let i = Decoder::new(64, bytes, DecoderOptions::NONE).decode();
            i.op0_kind() == OpKind::Memory
                && i.memory_base() == Register::R8
                && i.memory_displacement64() == 40
        })
}

fn closure<'a>(ix: &'a Index<'a>, table: usize) -> Option<(Func<'a>, Layout)> {
    // The vtable holds drop, size, alignment, call_once, call_mut and call.
    let word = |n| ix.image.read_usize(table.checked_add(n)?);
    let layout = match word(8)? {
        0x2f0 => Layout::Original,
        0x320 => Layout::Expanded,
        _ => return None,
    };
    if word(16)? != 8 || word(32)? != word(40)? {
        return None;
    }
    let f = ix.func(word(40)?).ok()?;
    let steps = f.steps();
    let saved = steps.iter().take(20).find_map(|s| match s.op {
        Op::Move { dst, src: 6 } => Some(dst),
        _ => None,
    })?;
    // Two consecutive SmolStr fields (the element key and emoji label) use
    // the Arc tag. The same closure separately reads the message snowflake.
    let reads = |offset| {
        steps.iter().any(|s| {
            matches!(s.op,
            Op::CmpMem { base, offset: o, size: 1, value: 25 } if base == saved && o == offset)
        })
    };
    let message = steps.iter().any(|s| {
        matches!(s.op,
        Op::Load { base, offset, size: 8, .. } if base == saved && offset == layout.message() as isize)
    });
    (reads(layout.key() as isize)
        && reads((layout.key() + 24) as isize)
        && message
        && matches_arity(ix, &f, 4))
    .then_some((f, layout))
}

fn contents(ix: &Index<'_>, f: &Func<'_>, child: usize, layout: Layout) -> Option<usize> {
    let calls = f.calls();
    // A run of decorations, emoji and count, another run, the outer wrapper,
    // then a final run. The same vector consumer handles all three runs.
    let [.., before, inner, after, _, _, wrap, last, _] = calls.as_slice() else {
        return None;
    };
    if before != after || before != last || *wrap != child {
        return None;
    }
    let row = ix.func(*inner).ok()?;
    let parts = row.calls();
    let [_, emoji, count, alternative, _, _, nested, append] = parts.as_slice() else {
        return None;
    };
    if *append != child || emoji != count || emoji != alternative || emoji != nested {
        return None;
    }
    let state = row
        .head(16)
        .iter()
        .any(|s| matches!(s.op,Op::Load{base:6,offset,size:8,..} if offset==layout.parts_state() as isize));
    (state && matches_arity(ix, &row, 2) && matches_arity(ix, f, 3)).then_some(*inner)
}

/// Find the image node through the same push used by reaction emoji. A different
/// widget supplies the square, roundable constructor. Verify the whole leaf size
/// again in its boxing helper; matching a shape setter alone is not sufficient.
fn node_image(
    ix: &Index<'_>,
    svg: &header::NodeSvg,
    layout: Layout,
    rva: &dyn Fn(usize) -> usize,
) -> Found<NodeImage> {
    let calls = ix.func(svg.new)?.calls();
    let [string] = calls.as_slice() else {
        return Err("node string constructor changed".into());
    };
    let candidates = ix.literal(b"reaction-emoji").filter(|f| {
        // Forum upsells also use that name. The actual reaction widget
        // distinguishes normal reactions from bursts in the same function.
        let loads = f.loads();
        let has = |s: &[u8]| {
            loads
                .iter()
                .any(|&at| ix.image.read(at, s.len()) == Some(s))
        };
        has(b"burst") && has(b"normal")
    });
    let mut pairs = Vec::new();
    for f in candidates.iter() {
        for push in f.calls() {
            let Ok(p) = ix.func(push) else { continue };
            if p.size() > 192 {
                continue;
            }
            let callees = p.calls();
            let [boxed, _] = callees.as_slice() else {
                continue;
            };
            let Ok(boxed) = ix.func(*boxed) else { continue };
            // The push forwards the second argument untouched to the boxing
            // helper. It is not read before that call, unlike matches_arity's case.
            let head = p.head(12);
            let Some(first) = head.iter().position(|s| matches!(s.op, Op::Call(_))) else {
                continue;
            };
            if boxed.size() > 256
                || !boxes_image(&boxed.steps(), layout.image_bytes())
                || head[..first].iter().any(|s| s.writes & (1 << 6) != 0)
                || !matches!(head[first].op, Op::Call(target) if target == boxed.start)
                || !head[..first]
                    .iter()
                    .any(|s| matches!(s.op, Op::Move { src: 7, .. }))
            {
                continue;
            }
            for caller in p.callers().iter() {
                for w in caller.calls().windows(2) {
                    if w[1] == push
                        && ix
                            .func(w[0])
                            .is_ok_and(|new| square_image(ix, &new, layout))
                    {
                        pairs.push((w[0], push));
                    }
                }
            }
        }
    }
    let (new, push) = only(pairs, "square image node and push")?;
    Ok(NodeImage {
        string: rva(*string),
        new: rva(new),
        push: rva(push),
    })
}

fn boxes_image(steps: &[Step], bytes: usize) -> bool {
    let imm = |n| {
        steps
            .iter()
            .any(|s| matches!(s.op,Op::Imm{reg:2,value} if value==n))
    };
    imm(bytes as u64)
        && imm((bytes + 16) as u64)
        && steps.iter().any(|s| {
            matches!(
                s.op,
                Op::Store {
                    value: Value::Imm(7),
                    offset: 0,
                    size: 4,
                    ..
                }
            )
        })
}

fn square_image(ix: &Index<'_>, f: &Func<'_>, layout: Layout) -> bool {
    if f.size() > 192 {
        return false;
    }
    let steps = f.steps();
    let (round, tail, tail_size) = match layout {
        Layout::Original => (0x97, 0x9c, 4),
        Layout::Expanded => (0x99, 0x9c, 8),
    };
    let flag = steps.iter().any(|s| {
        matches!(
            s.op,
            Op::Store {
                value: Value::Reg(2),
                base: 7,
                offset,
                size: 1
            } if offset == round
        )
    });
    let end = steps.iter().any(|s| {
        matches!(
            s.op,
            Op::Store {
                value: Value::Imm(0),
                base: 7,
                offset,
                size
            } if offset == tail && size == tail_size
        )
    });
    if !flag || !end || !matches_arity(ix, f, 3) || !f.calls().is_empty() {
        return false;
    }
    let Some(bytes) = ix.image.read(f.start, f.size()) else {
        return false;
    };
    square_fields(bytes, layout.image_bytes())
}

fn square_fields(bytes: &[u8], capacity: usize) -> bool {
    let mut decoder = Decoder::new(64, bytes, DecoderOptions::NONE);
    let mut sides = Vec::new();
    for i in decoder.iter() {
        if i.is_invalid() || i.mnemonic() == Mnemonic::Call {
            return false;
        }
        if i.op0_kind() != OpKind::Memory {
            continue;
        }
        // The leaf is built in our buffer. No indexed writes, and no extension
        // of the constructor past the last field we have room for.
        let end = i
            .memory_displacement64()
            .checked_add(i.memory_size().size() as u64);
        if i.memory_base() != Register::RDI
            || i.memory_index() != Register::None
            || end.is_none_or(|end| end > capacity as u64)
        {
            return false;
        }
        if i.mnemonic() == Mnemonic::Movss && i.op1_register() == Register::XMM0 {
            sides.push(i.memory_displacement64());
        }
    }
    sides == [0x88, 0x8c]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leaf_needs_one_side_for_both_axes_and_must_fit() {
        // Synthetic movss stores into the output buffer, not client code.
        let store = |src: u8, at: u32| {
            let mut bytes = vec![0xf3, 0x0f, 0x11, 0x87 | (src << 3)];
            bytes.extend(at.to_le_bytes());
            bytes
        };
        for layout in [Layout::Original, Layout::Expanded] {
            let cap = layout.image_bytes();
            let width = store(0, 0x88);
            let mut square = [width.clone(), store(0, 0x8c)].concat();
            assert!(square_fields(&square, cap));
            assert!(!square_fields(&[width, store(1, 0x8c)].concat(), cap));
            square.extend(store(1, cap as u32 - 2));
            assert!(!square_fields(&square, cap));
        }
    }
}
