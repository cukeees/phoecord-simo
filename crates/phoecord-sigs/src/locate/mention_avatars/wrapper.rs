//! A custom emoji in a message is a live image inside a Clickable. Only the
//! image belongs in a mention: the wrapper opens an emoji inspector on hover.

use super::{chat::closure_table, matches_arity};
use crate::index::{Func, Index, Op, Value};
use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind, Register};

// Clickable embeds a Div. GPUI added fields to the Div and changed the
// containing arena element on 2.0.101989. Verify both sizes and offsets.
const LAYOUTS: [(isize, isize, u64, usize); 2] =
    [(0x330, 0x1c8, 0x290, 0x668), (0x338, 0x210, 0x2d8, 0x6b0)];
const CLICKABLE: &[u8] = b"mana_gpui::components::clickable::Clickable";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Wrapper {
    pub build: usize,
    /// Vtables for the returned Clickable and its image-bearing Div.
    pub clickable: usize,
    pub child: usize,
    pub children: usize,
}

pub(super) fn locate(ix: &Index<'_>, render: usize) -> Option<Wrapper> {
    let table = closure_table(ix, render, 40)?;
    let live = ix
        .loaders(table..table + 1)
        .and(&ix.source("media/live.rs"))
        .one("live emoji")
        .ok()?;
    let mut finishes = Vec::new();
    for f in ix
        .literal(CLICKABLE)
        .iter()
        .filter(|f| f.calls().len() == 1)
    {
        for (element, list, div, arena) in LAYOUTS {
            if f.head(10).windows(2).any(|w| {
                w[0].op
                    == (Op::Offset {
                        reg: 7,
                        base: 4,
                        offset: element,
                    })
                    && w[1].op == (Op::Imm { reg: 2, value: div })
            }) {
                finishes.push((f.start, element, list, div, arena));
            }
        }
    }
    let (finish, element, list, div, arena) =
        crate::only(finishes, "Clickable into AnyElement").ok()?;
    let finish = ix.func(finish).ok()?;
    let body = live
        .callers()
        .and(&ix.source("chat/row_body.rs"))
        .and(&finish.callers())
        .one("chat emoji wrapper")
        .ok()?;
    if !matches_arity(ix, &body, 6) || !takes_side(ix, &body) {
        return None;
    }
    let calls = body.calls();
    let i = calls.iter().position(|&f| f == finish.start)?;
    // Attach the image, then the two mouse handlers, then move into the arena.
    let add = ix.func(*calls.get(i.checked_sub(3)?)?).ok()?;
    if !adds_child(&add, list, div) {
        return None;
    }
    // Both image branches convert the Div through the same helper, immediately
    // before the live image branch and after its child was added, respectively.
    let mut divs = Vec::new();
    for &at in &calls[..i] {
        let Ok(f) = ix.func(at) else {
            continue;
        };
        if f.size() <= 8
            && calls[..i].iter().filter(|&&a| a == at).count() == 2
            && let Some(vtable) = arena_table(ix, &f, 0x110)
        {
            divs.push(vtable);
        }
    }
    Some(Wrapper {
        build: body.start,
        clickable: arena_table(ix, &finish, arena)?,
        children: (element + list) as usize,
        child: crate::only(divs, "emoji div").ok()?,
    })
}

fn takes_side(ix: &Index<'_>, body: &Func<'_>) -> bool {
    // In addition to the six integer arguments, the side arrives in xmm0.
    body.head(14).iter().any(|s| {
        let Some(bytes) = ix.image.read(s.at, s.len as usize) else {
            return false;
        };
        let ins = Decoder::new(64, bytes, DecoderOptions::NONE).decode();
        ins.mnemonic() == Mnemonic::Movss
            && ins.op0_kind() == OpKind::Memory
            && ins.memory_base() == Register::RSP
            && ins.op1_register() == Register::XMM0
    })
}

fn adds_child(add: &Func<'_>, list: isize, div: u64) -> bool {
    let Ok(push) = add.call(1) else {
        return false;
    };
    // A SmallVec with two inline 32-byte elements spills at three. Its last
    // word holds the capacity when spilled, and the second word the length.
    add.steps().windows(4).any(|w| {
        matches!(
            w[0].op,
            Op::Offset {
                reg: 7,
                offset,
                ..
            } if offset == list
        ) && w[2].op == Op::Call(push.start)
            && w[3].op == (Op::Imm { reg: 2, value: div })
    }) && push.steps().windows(3).any(|w| {
        matches!(
            w[0].op,
            Op::Load {
                reg: 0,
                base: 7,
                offset: 64,
                size: 8
            }
        ) && w[2].op == (Op::Cmp { reg: 0, value: 3 })
    })
}

fn arena_table(ix: &Index<'_>, into: &Func<'_>, size: usize) -> Option<usize> {
    let arena = into.call(0).ok()?;
    let tables = arena
        .steps()
        .windows(2)
        .filter_map(|w| {
            let Op::Addr { reg, target } = w[0].op else {
                return None;
            };
            (matches!(w[1].op,Op::Store{offset:16,size:8,value:Value::Reg(r),..} if r==reg)
                && ix.image.read_usize(target.checked_add(8)?)? == size
                && ix.image.read_usize(target.checked_add(16)?)? == 8)
                .then_some(target)
        })
        .collect::<Vec<_>>();
    crate::one("arena element vtable", &tables).ok()
}
