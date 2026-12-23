//! The message's media mosaic (NoMosaic, task 2.4.15): the function that lays a message's
//! pictures and videos out as one grid, and what a detour needs to call it once per item.
//!
//! `phoecord-recon` (`re-2-4-15-theme-plugins-2026-12-07.md`, a live probe on 0.1.0.2498) reads
//! the chain from the chat model's `mosaic.rs`, innermost first:
//!
//! ```text
//! height:  the one function with a panic location in `mosaic.rs` (a row's height)
//! caller:  its one caller
//! rows:    its one caller, the grid's rows: `imul r, len, STRIDE` over the items
//! mosaic:  `fn(this, model, cx) -> *Div`, null for no element: the caller of `rows` that loads
//!          the model's item count from its second argument and compares it with 1 (one item
//!          has a path of its own, the item at its natural size)
//! child:   the callee `mosaic` calls most, `fn(parent: *Div, child: *Div) -> *Div`, which adds
//!          each tile and row to the mosaic's own column
//! ```
//!
//! The stride is checked against the item: it must be larger than the farthest field `mosaic`
//! reads through the item pointer it loads from the model ([`item_reach`]). On Stable 2.0.101652
//! the one callee with a stride walks another list of the model (`+0x80`, items of 0x238 bytes),
//! while the items are 0x2d8 bytes (the one-item path reads `+0x2d2`): the detour then handed
//! the client a pointer into the middle of an item, and Discord aborted on the garbage there
//! (crash 0xC0000409 when a message with several pictures was drawn, 2026-12-16). The items'
//! own stride is the one in their slice's end, `ptr + len * STRIDE`, two calls down from
//! `mosaic` ([`slice_stride`]).

use crate::{
    Found,
    index::{Func, Index, Native, Op},
};
use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind};

/// What the NoMosaic detour reads and calls, as addresses (the caller makes them RVAs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Mosaic {
    /// `mosaic(this, model: &MosaicModel, cx) -> *mut Div`.
    pub func: usize,
    /// `child(parent: *mut Div, child: *mut Div) -> *mut Div`.
    pub child: usize,
    /// In the model: the items' pointer and count (a `Vec`'s second and third words).
    pub items_ptr: usize,
    pub items_len: usize,
    /// Bytes per item.
    pub stride: usize,
}

/// The most steps of `mosaic`'s head searched for the count's load and its compare with 1.
const HEAD: usize = 80;

pub fn mosaic(ix: &Index<'_>) -> Found<Mosaic> {
    let model = ix.isa.arg(1).ok_or("no second argument register")?;
    let (func, items_len, strides) = match by_height(ix, model) {
        Ok((func, items_len, stride)) => (func, items_len, vec![stride]),
        Err(why) => by_tile(ix, model).map_err(|tile| format!("{why}; {tile}"))?,
    };
    let items_ptr = items_len - 8;
    let reach = item_reach(ix, &func, items_ptr)?;
    let stride = match strides
        .iter()
        .filter(|&&stride| stride > reach)
        .collect::<Vec<_>>()[..]
    {
        [&stride] => stride,
        _ => slice_stride(ix, &func, reach).map_err(|why| {
            format!(
                "the strides {strides:x?} do not cover the item's fields (up to {reach:#x}) once; \
                 {why}"
            )
        })?,
    };
    let child = child(ix, &func)?;
    Ok(Mosaic {
        func: func.start,
        child,
        items_ptr,
        items_len,
        stride,
    })
}

/// Up from the row height, the one function with a panic location in `mosaic.rs`.
fn by_height<'ix>(ix: &'ix Index<'ix>, model: u8) -> Found<(Func<'ix>, usize, usize)> {
    let height = ix.source("mosaic.rs").one("mosaic.rs height")?;
    let caller = height.callers().one("caller of the mosaic height")?;
    let rows = caller.callers().one("mosaic rows")?;
    let stride = stride(ix, &rows)?;
    let found = rows
        .callers()
        .iter()
        .filter_map(|func| count_field(func, model).map(|len| (*func, len)))
        .collect::<Vec<_>>();
    let [(func, items_len)] = found.as_slice() else {
        return Err(format!(
            "mosaic elements among the rows' callers: {found:x?}"
        ));
    };
    Ok((*func, *items_len, stride))
}

/// 2.0.x has no bounds check left in `mosaic.rs`: the mosaic is the caller of a
/// `media-tile-{}-{}` tile (the one item at its natural size) that loads the count and compares
/// it with 1, and whose callees with an item stride include the rows. Up to Stable 2.0.101652
/// one callee had a stride, of another list of the model; since Canary 2.0.101828 a second
/// callee walks the items themselves (0x2d8 bytes there), so every stride is handed on and
/// [`mosaic`] keeps the one that covers the item.
fn by_tile<'ix>(ix: &'ix Index<'ix>, model: u8) -> Found<(Func<'ix>, usize, Vec<usize>)> {
    let mut found = ix
        .text(b"media-tile-")
        .into_iter()
        .flat_map(|hit| ix.loaders(hit..hit + 1).iter().copied().collect::<Vec<_>>())
        .flat_map(|tile| tile.callers().iter().copied().collect::<Vec<_>>())
        .filter_map(|func| {
            let len = count_field(&func, model)?;
            let mut strides = func
                .calls()
                .into_iter()
                .filter_map(|callee| stride(ix, &ix.func(callee).ok()?).ok())
                .collect::<Vec<_>>();
            strides.sort_unstable();
            strides.dedup();
            (!strides.is_empty()).then_some((func, len, strides))
        })
        .collect::<Vec<_>>();
    found.sort_unstable_by_key(|(func, ..)| func.start);
    found.dedup_by_key(|(func, ..)| func.start);
    match <[_; 1]>::try_from(found) {
        Ok([only]) => Ok(only),
        Err(found) => Err(format!(
            "media tile callers that are a mosaic matched {} times",
            found.len()
        )),
    }
}

/// The `imul r, r, STRIDE` of the rows' function: one stride, of an item larger than 0x100 bytes.
fn stride(ix: &Index<'_>, rows: &Func<'_>) -> Found<usize> {
    let mut found = Vec::new();
    for step in rows.steps() {
        if !matches!(step.native, Native::X86(Mnemonic::Imul)) {
            continue;
        }
        let Some(code) = ix.image.read(step.at, usize::from(step.len)) else {
            continue;
        };
        let insn = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
        if insn.op_count() == 3
            && matches!(
                insn.op2_kind(),
                OpKind::Immediate32 | OpKind::Immediate32to64 | OpKind::Immediate8to64
            )
        {
            let imm = insn.immediate(2) as usize;
            if (0x100..0x10_000).contains(&imm) && !found.contains(&imm) {
                found.push(imm);
            }
        }
    }
    match found[..] {
        [stride] => Ok(stride),
        _ => Err(format!("mosaic item strides in {rows:?}: {found:x?}")),
    }
}

/// How far into an item `func` reads: the end of the farthest memory operand based on a register
/// loaded from `[model + items_ptr]` (the item pointer), while that register holds it. A straight
/// pass over the body, which is enough for the one-item path's field reads.
fn item_reach(ix: &Index<'_>, func: &Func<'_>, items_ptr: usize) -> Found<usize> {
    let code = ix
        .image
        .read(func.start, func.size())
        .ok_or_else(|| format!("mosaic {func:?} is not readable"))?;
    let mut decoder = Decoder::with_ip(64, code, func.start as u64, DecoderOptions::NONE);
    let mut items: Vec<iced_x86::Register> = Vec::new();
    let mut reach = 0usize;
    while decoder.can_decode() {
        let insn = decoder.decode();
        let has_memory = (0..insn.op_count()).any(|i| insn.op_kind(i) == OpKind::Memory);
        let loads_items = insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Memory
            && insn.memory_size().size() == 8
            && insn.memory_base() != iced_x86::Register::None
            && insn.memory_index() == iced_x86::Register::None
            && insn.memory_displacement64() == items_ptr as u64;
        if has_memory && items.contains(&insn.memory_base().full_register()) {
            let end = insn.memory_displacement64() as usize + insn.memory_size().size();
            if end < 0x10_000 {
                reach = reach.max(end);
            }
        }
        if insn.op0_kind() == OpKind::Register
            && !matches!(
                insn.mnemonic(),
                Mnemonic::Cmp | Mnemonic::Test | Mnemonic::Push
            )
        {
            let written = insn.op0_register().full_register();
            items.retain(|&r| r != written);
            if loads_items {
                items.push(written);
            }
        }
    }
    if reach == 0 {
        return Err(format!("mosaic {func:?} reads no field of its items"));
    }
    Ok(reach)
}

/// The items' stride from their slice's end, `imul r, len, STRIDE; add r, ptr`, at the head of a
/// function `func`'s callees call (or of a callee itself): the one stride larger than `reach`.
fn slice_stride(ix: &Index<'_>, func: &Func<'_>, reach: usize) -> Found<usize> {
    let mut targets: Vec<usize> = Vec::new();
    for callee in func.calls() {
        targets.push(callee);
        if let Ok(f) = ix.func(callee) {
            targets.extend(f.calls());
        }
    }
    let mut found: Vec<usize> = targets
        .into_iter()
        .filter_map(|target| {
            let code = ix.image.read(target, 16)?;
            let mut decoder = Decoder::with_ip(64, code, target as u64, DecoderOptions::NONE);
            let imul = decoder.decode();
            let add = decoder.decode();
            let len = imul.op0_register();
            (imul.mnemonic() == Mnemonic::Imul
                && imul.op_count() == 3
                && imul.op0_kind() == OpKind::Register
                && imul.op1_kind() == OpKind::Register
                && imul.op1_register() == len
                && add.mnemonic() == Mnemonic::Add
                && add.op0_kind() == OpKind::Register
                && add.op0_register() == len
                && add.op1_kind() == OpKind::Register)
                .then(|| imul.immediate(2) as usize)
        })
        .filter(|&stride| stride > reach && stride < 0x10_000)
        .collect();
    found.sort_unstable();
    found.dedup();
    match found[..] {
        [stride] => Ok(stride),
        _ => Err(format!("item slice strides past {reach:#x}: {found:x?}")),
    }
}

/// The offset of the item count `func` loads from its `model` argument and compares with 1 in its
/// head, when it does; its pointer is the word before it (a `Vec`'s `ptr, len`).
fn count_field(func: &Func<'_>, model: u8) -> Option<usize> {
    let head = func.head(HEAD);
    let (reg, offset) = head.iter().find_map(|step| match step.op {
        Op::Load {
            reg,
            base,
            offset,
            size: 8,
        } if base == model && offset >= 8 => Some((reg, offset)),
        _ => None,
    })?;
    let compares = head
        .iter()
        .any(|step| matches!(step.op, Op::Cmp { reg: r, value: 1 } if r == reg));
    let loads_ptr = head
        .iter()
        .any(|step| matches!(step.op, Op::Load { offset: o, size: 8, .. } if o == offset - 8));
    (compares && loads_ptr).then_some(offset.unsigned_abs())
}

/// The callee `func` calls most often (at least three times) among the short ones that box their
/// second argument as a child element: `[slot] = 0; [slot + 8] = arg 1; r8 = &vtable; call push`.
/// Thunks (`jmp`) to the builders `func` also calls a lot have no body of their own and are
/// skipped.
///
/// 101441 shares this helper between two pushes in one call (an element and its sibling it adds
/// together), so it is twice the size and makes two calls, not one, and it never reloads the
/// vtable itself: it only forwards its own third argument untouched into both inner calls.
/// Either sign of the vtable still counts: a fresh load (the older pattern) or the register
/// simply never written in the helper's own body (passed straight through).
///
/// A Linux build keeps the helper's cleanup after a panic (its landing pads: drops,
/// `_Unwind_Resume`) inside its range, after the body, where Windows has separate funclets. Only
/// the body before the first pad is measured and read, so the same helper passes on both.
fn child(ix: &Index<'_>, func: &Func<'_>) -> Found<usize> {
    /// Twice the one-push helper's old limit, since 101441 folds two pushes into one body.
    const MAX_SIZE: usize = 0x80;
    let arg = ix.isa.arg(1).ok_or("no second argument register")?;
    let vtable = ix.isa.arg(2).ok_or("no third argument register")?;
    let boxes = |callee: usize| {
        let Some(f) = ix.function(callee) else {
            return false;
        };
        let pads = ix.image.landing_pads(callee);
        let end = pads.first().map_or(f.end, |&pad| pad.min(f.end));
        if f.start != callee || end - f.start > MAX_SIZE {
            return false;
        }
        let mut steps = f.steps();
        steps.retain(|step| step.at < end);
        let stores_arg = steps.iter().any(|s| {
            matches!(s.op, Op::Store { value: crate::index::Value::Reg(r), offset: 8, size: 8, .. } if r == arg)
        });
        let loads_vtable = steps
            .iter()
            .any(|s| matches!(s.op, Op::Addr { reg, .. } if reg == vtable));
        let forwards_vtable = steps.iter().all(|s| s.writes & (1 << vtable) == 0);
        let calls = steps.iter().filter(|s| matches!(s.op, Op::Call(_))).count();
        stores_arg && (loads_vtable || forwards_vtable) && (1..=2).contains(&calls)
    };
    let mut counted: Vec<(usize, usize)> = Vec::new();
    for callee in func.calls() {
        match counted.iter_mut().find(|(c, _)| *c == callee) {
            Some((_, n)) => *n += 1,
            None => counted.push((callee, 1)),
        }
    }
    counted.retain(|&(callee, n)| n >= 3 && boxes(callee));
    counted.sort_by_key(|a| std::cmp::Reverse(a.1));
    match counted[..] {
        [(callee, n), ..] if counted.get(1).is_none_or(|&(_, next)| next < n) => Ok(callee),
        _ => Err(format!("child functions in {func:?}: {counted:x?}")),
    }
}

#[cfg(all(test, desktop_locators))]
mod tests {
    use super::*;
    use crate::{
        image::{DataHits, Format, Image, Segment},
        index::Isa,
    };

    const TEXT: usize = 0x1000;
    const EH: usize = 0x4000;
    const HELPER: usize = TEXT + 0x100;
    const PUSH: usize = TEXT + 0x200;

    fn call(code: &mut Vec<u8>, base: usize, to: usize) {
        let next = base + code.len() + 5;
        code.push(0xE8);
        code.extend((to as i32 - next as i32).to_le_bytes());
    }

    /// A made-up Linux image: a function calling [`HELPER`] three times, and the helper, whose
    /// body boxes its second argument and whose cleanup lands `pad` bytes in.
    fn found(pad: usize) -> Found<usize> {
        let mut text = vec![0x90_u8; 0x300];
        let mut func = Vec::new();
        for _ in 0..3 {
            call(&mut func, TEXT, HELPER);
        }
        func.push(0xC3);
        text[..func.len()].copy_from_slice(&func);
        // mov [rax+8], rsi; call PUSH; call PUSH; nops; ret
        let mut helper = vec![0x48, 0x89, 0x70, 0x08];
        call(&mut helper, HELPER, PUSH);
        call(&mut helper, HELPER, PUSH);
        helper.resize(pad - 1, 0x90);
        helper.push(0xC3);
        // The pad: two drops and a resume, three more calls than the body may make.
        for _ in 0..3 {
            call(&mut helper, HELPER, PUSH);
        }
        text[0x100..0x100 + helper.len()].copy_from_slice(&helper);
        text[0x200] = 0xC3;
        let funcs = [
            (TEXT, TEXT + 0x20, None),
            (HELPER, HELPER + pad.max(0x60) + 0x30, Some(HELPER + pad)),
            (PUSH, PUSH + 1, None),
        ];
        let seg = |addr, bytes: Vec<u8>, executable| Segment {
            addr,
            bytes: std::borrow::Cow::Owned(bytes),
            executable,
            writable: false,
        };
        let image = Image {
            path: String::new(),
            format: Format::Elf,
            build_id: None,
            segments: vec![
                seg(TEXT, text, true),
                seg(EH, crate::image::test_eh_frame(EH, &funcs), false),
            ],
            eh_frame_hdr: Some(EH),
            arm_exidx: None,
            pdata: None,
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        };
        let ix = Index::new(&image, Isa::X86_64 { win64: false });
        child(&ix, &ix.func(TEXT)?)
    }

    #[test]
    fn the_child_helper_is_measured_without_its_landing_pads() {
        assert_eq!(found(0x54), Ok(HELPER));
        // A body past the limit is still not the helper.
        assert!(found(0x90).is_err());
    }
}
