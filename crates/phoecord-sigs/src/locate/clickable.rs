//! Mana's `Clickable`, the hoverable wrapper Discord's toolbar buttons are,
//! with the tooltip it draws from its label.

use std::collections::{BTreeMap, HashMap};

use crate::{
    Found,
    image::Format,
    index::{Func, Index, Isa, Op, Reg, Step, Value, flow},
    locate::{channel, gpui, gpui_layout},
};

/// How many steps a field's length `Imm` may sit before the call it feeds,
/// where the compiler calls the statically linked `memcpy` for a struct
/// field instead of inlining `rep movsb` (Canary 2.0.101441's channel
/// toolbar button: [`Index::is_block_copy`]).
const CALL_REACH: usize = 8;

/// How many steps `placement()` looks back for the call that builds the
/// value, not counting whole block-copy chains ([`skip_copy_chains`]), which
/// are free. Measured on Canary 2.0.101441: the real call sits 16 such steps
/// behind the tooltip field's own copy, past two sibling fields' chains.
const WINDOW: usize = 20;

/// Whether `step` calls a block copy: the statically linked `memcpy`
/// ([`Index::is_block_copy`]), or on Linux x86-64 an import, `call
/// [rip + slot]` through a GOT slot only the dynamic linker fills. Which
/// import it is stays unknown, so a caller has to match the arguments too.
fn copies_block(ix: &Index<'_>, step: &Step) -> bool {
    match step.op {
        Op::Call(callee) => ix.is_block_copy(callee),
        // A slot that points at the client's own code gives an `Op::Call`.
        Op::Other => {
            ix.isa == (Isa::X86_64 { win64: false })
                && ix.image.format == Format::Elf
                && ix.image.read(step.at, 2) == Some(&[0xFF, 0x15][..])
        }
        _ => false,
    }
}

/// Steps back past zero or more contiguous block-copy calls (`memcpy`, see
/// [`Index::is_block_copy`]) and their own destination/source/length setup,
/// each one sibling struct-update field's copy on a build like Canary
/// 2.0.101441's channel toolbar button, where several such calls chain
/// between the real constructing call and one field's own. Returns the
/// index right past the earliest one found, or `at` unchanged if `steps[at
/// - 1]` is not such a call.
fn skip_copy_chains(ix: &Index<'_>, isa: Isa, steps: &[Step], mut at: usize) -> usize {
    let args = [isa.arg(0), isa.arg(1)];
    let length = isa.arg(2);
    loop {
        let Some(call) = at.checked_sub(1) else {
            return at;
        };
        if !copies_block(ix, &steps[call]) {
            return at;
        }
        at = call;
        // The call's own up-to-3 destination/source/length setup steps,
        // immediately before it.
        for _ in 0..3 {
            let Some(setup) = at.checked_sub(1) else {
                break;
            };
            let is_setup = match steps[setup].op {
                Op::Imm { reg, .. } => Some(reg) == length,
                Op::Offset { reg, .. } => args.contains(&Some(reg)),
                Op::Move { dst, .. } => args.contains(&Some(dst)),
                _ => false,
            };
            if !is_setup {
                break;
            }
            at = setup;
        }
    }
}

/// `(destination, length)` registers of a block copy: `rep movsb` on x86-64,
/// `memcpy(x0, x1, x2)` on arm64.
fn copy_regs(isa: Isa) -> Option<(Reg, Reg)> {
    const RDI: Reg = 7;
    const RCX: Reg = 1;
    match isa {
        Isa::X86_64 { .. } => Some((RDI, RCX)),
        _ => Some((isa.arg(0)?, isa.arg(2)?)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Clickable {
    /// `new(out, id, id_len, label: &mut SharedString) -> out`, whose label
    /// the tooltip shows.
    pub new: usize,
    /// `into_any(out: &mut AnyElement, clickable) -> out`.
    pub into_any: usize,
    pub size: usize,
    /// Where the `Div` the content goes in sits, and the bytes `new` copies
    /// there.
    pub inner: usize,
    pub inner_size: usize,
    /// The tooltip placement byte: none while `0xFF`, 0 above, 1 below.
    pub tooltip: usize,
}

const TYPE_NAME: &[u8] = b"mana_gpui::components::clickable::Clickable";

/// The channel toolbar's button builder makes a `Clickable` and sets its
/// tooltip placement with struct update syntax right after:
///
/// ```text
/// call Clickable::new; ..; mov ecx, tooltip; rep movsb; mov [rdx + tooltip], cl
/// ```
///
/// where the copy before the field is as long as the field's offset. On
/// Canary 2.0.101441 the compiler calls the statically linked `memcpy`
/// instead of inlining `rep movsb` for every sibling struct-update field
/// (`mov r8, tooltip; mov rcx, out; call memcpy; mov [out + tooltip], cl`),
/// chaining one such call per field between `Clickable::new`'s own call and
/// this one's ([`skip_copy_chains`]). `Clickable::new` copies the inner
/// `Div` it built into place the same way (`lea rdi, [out + inner]; mov ecx,
/// size; rep movsb`), and `into_any` is the busiest function naming the type.
pub fn clickable(ix: &Index<'_>) -> Found<Clickable> {
    let into_any = ix
        .literal(TYPE_NAME)
        .iter()
        .max_by_key(|func| func.callers().iter().count())
        .map(|func| func.start)
        .ok_or("Clickable is never named in code")?;
    let (new, size, tooltip) = toolbar_placement(ix).or_else(|err| {
        element_placement(ix, &ix.func(into_any)?).map_err(|later| format!("{err}, and {later}"))
    })?;
    let (inner, inner_size) = inner_copy(ix, &ix.func(new)?)
        .ok_or_else(|| format!("Clickable::new {new:#x} copies no inner Div"))?;
    Ok(Clickable {
        new,
        into_any,
        size,
        inner,
        inner_size,
        tooltip,
    })
}

/// `(new, size, tooltip)` from the channel toolbar's button builder.
///
/// The builder sets a second byte the same way, the selected state, which
/// `new` leaves 2. On Linux x86-64 only a byte `new` leaves `0xFF` counts.
fn toolbar_placement(ix: &Index<'_>) -> Found<(usize, usize, usize)> {
    let toolbar = channel::channel_toolbar(ix)?;
    let builder = ix.func(toolbar.button)?;
    let mut works = vec![builder];
    works.extend(
        builder
            .calls()
            .into_iter()
            .filter_map(|callee| ix.function(callee)),
    );
    let linux = ix.isa == (Isa::X86_64 { win64: false }) && ix.image.format == Format::Elf;
    let unset = |new: usize, field: usize| {
        !linux
            || ix
                .func(new)
                .is_ok_and(|new| unset_bytes(ix.isa, &new).contains(&field))
    };
    let found = works
        .iter()
        .filter_map(|func| placement(ix, func, unset).map(|(new, field, _)| (new, field)))
        .collect::<Vec<_>>();
    let (new, tooltip) = match found.as_slice() {
        [found] => *found,
        found => return Err(format!("toolbar button tooltip placements: {found:x?}")),
    };
    if tooltip >= toolbar.button_size {
        return Err(format!(
            "the tooltip placement +{tooltip:#x} sits past the {:#x}-byte Clickable",
            toolbar.button_size
        ));
    }
    Ok((new, toolbar.button_size, tooltip))
}

/// `(new, size, tooltip)` for builds whose toolbar buttons are no longer
/// `Clickable`s: `new` is the function building an inner `Div` that the most
/// callers of `into_any` call, the placement is the byte `new` leaves `0xFF`
/// that its callers set, and the size is what `into_any` moves the value in.
fn element_placement(ix: &Index<'_>, into_any: &Func<'_>) -> Found<(usize, usize, usize)> {
    let div = gpui_layout::gpui_layouts(ix, &gpui::gpui(ix)?)?.div.size;
    let mut built = BTreeMap::<usize, usize>::new();
    for caller in into_any.callers() {
        let mut calls = caller.calls();
        calls.sort_unstable();
        calls.dedup();
        for callee in calls {
            *built.entry(callee).or_default() += 1;
        }
    }
    let new = built
        .into_iter()
        .filter_map(|(callee, count)| Some((ix.function(callee)?, count)))
        // A plain `Div` builder copies one too, but sets no byte past it.
        .filter(|(func, _)| {
            inner_copy(ix, func).is_some_and(|(inner, size)| {
                size == div
                    && unset_bytes(ix.isa, func)
                        .iter()
                        .any(|&byte| byte >= inner + size)
            })
        })
        .max_by_key(|&(_, count)| count)
        .map(|(func, _)| func)
        .ok_or("no caller of Clickable::into_any builds one")?;
    let unset = unset_bytes(ix.isa, &new);
    // Each placement, and whether a caller stores a constant there.
    let mut placements = BTreeMap::<usize, bool>::new();
    // arm64 builds reach `new` through outlined stubs that end in a jump to it.
    let stubs = new
        .callers()
        .iter()
        .filter(|caller| {
            ix.outlined(caller.start, 12)
                .is_some_and(|steps| steps.last().map(|step| step.op) == Some(Op::Jump(new.start)))
        })
        .map(|stub| stub.start)
        .collect::<Vec<_>>();
    for caller in new.flat_callers().iter() {
        if let Some((_, tooltip, value)) =
            placement(ix, caller, |_, _| true).filter(|&(called, tooltip, _)| {
                (called == new.start || stubs.contains(&called)) && unset.contains(&tooltip)
            })
        {
            *placements.entry(tooltip).or_default() |= matches!(value, Value::Imm(_));
        }
    }
    // arm64 callers also set the byte before the placement this way, from a
    // flag they computed. Only the placement is ever set to a constant side.
    let constant = placements
        .iter()
        .filter_map(|(&tooltip, &constant)| constant.then_some(tooltip))
        .collect::<Vec<_>>();
    let tooltip = match (
        placements.keys().collect::<Vec<_>>().as_slice(),
        constant.as_slice(),
    ) {
        ([tooltip], _) => **tooltip,
        (_, [tooltip]) => *tooltip,
        _ => {
            return Err(format!(
                "Clickable::new {:#x} callers' tooltip placements: {placements:x?}",
                new.start
            ));
        }
    };
    let new = new.start;
    let length = ix.isa.arg(2).ok_or("no third argument register")?;
    let copied = |steps: &[Step]| {
        steps.iter().enumerate().find_map(|(at, step)| {
            let Op::Imm { reg, value } = step.op else {
                return None;
            };
            let call = steps[at + 1..].iter().take(3).position(flow::calls)?;
            (reg == length
                && !steps[at + 1..=at + call]
                    .iter()
                    .any(|step| matches!(step.op, Op::Imm { reg, .. } if reg == length)))
            .then(|| usize::try_from(value).ok())?
        })
    };
    // Flattening turns an ELF `memcpy` PLT stub's `br` into plain steps, so
    // its call is only seen unflattened.
    let size = copied(&into_any.flat_steps())
        .or_else(|| copied(&into_any.steps()))
        .ok_or_else(|| format!("Clickable::into_any {:#x} copies no value", into_any.start))?;
    if tooltip >= size {
        return Err(format!(
            "the tooltip placement +{tooltip:#x} sits past the {size:#x}-byte Clickable"
        ));
    }
    Ok((new, size, tooltip))
}

/// `(new, field, value)`: a copy as long as a byte field's offset, the field
/// stored right after, and the call building the value before them. The first
/// one whose `new` and `field` `accept` takes.
fn placement(
    ix: &Index<'_>,
    func: &Func<'_>,
    accept: impl Fn(usize, usize) -> bool,
) -> Option<(usize, usize, Value)> {
    let isa = ix.isa;
    let (destination, length) = copy_regs(isa)?;
    let call_length = isa.arg(2);
    let steps = func.steps();
    steps.iter().enumerate().find_map(|(at, step)| {
        let Op::Imm { reg, value } = step.op else {
            return None;
        };
        let via_call = call_length == Some(reg)
            && steps[at + 1..]
                .iter()
                .take(CALL_REACH)
                .any(|step| copies_block(ix, step));
        if reg != length && !via_call {
            return None;
        }
        let field = isize::try_from(value).ok().filter(|&field| field > 0x100)?;
        // arm64 copies to a value in the frame (`add x0, sp, #n`), so the byte
        // goes to `sp + n + field`.
        let (base, start) = match isa {
            Isa::Aarch64 => steps[..at]
                .iter()
                .rev()
                .take(4)
                .find_map(|step| match step.op {
                    Op::Offset { reg, base, offset } if reg == destination => {
                        Some((Some(base), offset))
                    }
                    _ => None,
                })?,
            _ => (None, 0),
        };
        let byte = start.checked_add(field)?;
        let (store, stored) =
            steps
                .iter()
                .enumerate()
                .skip(at + 1)
                .take(8)
                .find_map(|(index, step)| match step.op {
                    Op::Store {
                        value,
                        base: b,
                        offset,
                        size: 1,
                    } if offset == byte && base.is_none_or(|base| base == b) => {
                        Some((index, value))
                    }
                    _ => None,
                })?;
        // arm64 stores a constant through a register it set just before, or
        // the zero register.
        let stored = match stored {
            _ if isa.is_zero(stored) => Value::Imm(0),
            Value::Reg(held) => steps[at + 1..store]
                .iter()
                .rev()
                .find_map(|step| match step.op {
                    Op::Imm { reg, value } if reg == held => Some(Value::Imm(value)),
                    _ => None,
                })
                .unwrap_or(stored),
            Value::Imm(_) => stored,
        };
        // The nearest preceding call that builds the value. Canary
        // 2.0.101441's builder chains one block-copy call per sibling
        // struct-update field between the real constructing call and this
        // field's own copy; each whole chain link (the call and its own
        // destination/source/length setup) is skipped for free, since it can
        // never be `new` itself, while anything else still counts against
        // the window.
        let mut budget = WINDOW;
        let mut pos = at;
        let new = loop {
            pos = skip_copy_chains(ix, isa, &steps, pos);
            if pos == 0 || budget == 0 {
                break None;
            }
            pos -= 1;
            match steps[pos].op {
                Op::Call(callee) => break Some(callee),
                _ => budget -= 1,
            }
        }?;
        let field = usize::try_from(field).ok()?;
        accept(new, field).then_some((new, field, stored))
    })
}

/// The offsets `new` writes `0xFF` to, the `None` of a byte `Option` such as
/// the tooltip placement.
fn unset_bytes(isa: Isa, new: &Func<'_>) -> Vec<usize> {
    let mut held = HashMap::new();
    let mut moved = HashMap::new();
    let mut unset = Vec::new();
    for step in new.flat_steps() {
        match step.op {
            Op::Imm { reg, value } => {
                held.insert(reg, value);
            }
            // arm64 reaches unaligned fields through `add x9, x19, #n`.
            Op::Offset { reg, base, offset } if base != isa.sp() => {
                moved.insert(reg, offset);
            }
            Op::Store {
                value,
                base,
                offset,
                size,
            } => {
                let Some(offset) = offset.checked_add(moved.get(&base).copied().unwrap_or(0))
                else {
                    continue;
                };
                let value = match value {
                    Value::Imm(value) => Some(value),
                    Value::Reg(reg) => held.get(&reg).copied(),
                };
                let Some(value) = value else {
                    continue;
                };
                unset.extend((0..usize::from(size)).filter_map(|byte| {
                    let shifted = value.checked_shr(u32::try_from(byte * 8).ok()?)?;
                    (shifted & 0xFF == 0xFF)
                        .then(|| usize::try_from(offset).ok()?.checked_add(byte))?
                }));
            }
            _ => {}
        }
    }
    unset
}

/// `(offset, bytes)` of the largest block `new` copies into its return slot.
/// macOS also copies a smaller one with `rep movsb` before it.
fn inner_copy(ix: &Index<'_>, new: &Func<'_>) -> Option<(usize, usize)> {
    let isa = ix.isa;
    let (destination, length) = copy_regs(isa)?;
    let arg0 = isa.arg(0);
    let call_length = isa.arg(2);
    // arm64 builds make the copy in an outlined stub.
    let steps = new.flat_steps();
    let movsb = steps.iter().enumerate().filter_map(|(at, step)| {
        let Op::Offset { reg, offset, .. } = step.op else {
            return None;
        };
        if reg != destination {
            return None;
        }
        let size = steps[at + 1..]
            .iter()
            .take(4)
            .find_map(|step| match step.op {
                Op::Imm { reg, value } if reg == length => usize::try_from(value).ok(),
                _ => None,
            })?;
        Some((usize::try_from(offset).ok()?, size))
    });
    // Where `new` itself calls `memcpy` for the inner `Div` instead of
    // inlining `rep movsb` (Canary 2.0.101441, Linux x86-64): the
    // destination is `new`'s own return slot, right at its start (`inner`
    // 0, a plain `mov`) or past it (`lea`), and the length its own `Imm`,
    // both within reach of the call.
    let memcpy = steps.iter().enumerate().filter_map(|(at, step)| {
        if !copies_block(ix, step) {
            return None;
        }
        let mut before = steps[..at].iter().rev().take(CALL_REACH);
        let size = before.clone().find_map(|step| match step.op {
            Op::Imm { reg, value } if Some(reg) == call_length => usize::try_from(value).ok(),
            _ => None,
        })?;
        let offset = before.find_map(|step| match step.op {
            Op::Offset { reg, offset, .. } if Some(reg) == arg0 => Some(offset),
            Op::Move { dst, .. } if Some(dst) == arg0 => Some(0),
            _ => None,
        })?;
        Some((usize::try_from(offset).ok()?, size))
    });
    movsb.chain(memcpy).max_by_key(|&(_, size)| size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locate::channel::tests::{TEXT, call_import, linux_image};

    fn index_of(code: &[u8]) -> Index<'static> {
        let image = Box::leak(Box::new(linux_image(code)));
        Index::new(image, Isa::X86_64 { win64: false })
    }

    /// Linux 2.0.101989: the builder calls `new`, copies the value up to a
    /// field with the imported `memcpy`, then up to the tooltip placement,
    /// and stores the placement.
    #[test]
    fn a_placement_after_copies_through_the_got() {
        let mut code = vec![0x49, 0x89, 0xFD]; // mov r13, rdi
        // call new, here the function itself
        code.extend([0xE8, 0xF8, 0xFF, 0xFF, 0xFF]);
        // lea rdi, [rsp + 0x70]; mov edx, 0x125; mov rsi, r13
        code.extend([0x48, 0x8D, 0x7C, 0x24, 0x70, 0xBA, 0x25, 0x01, 0, 0]);
        code.extend([0x4C, 0x89, 0xEE]);
        call_import(&mut code);
        // mov edx, 0x121; mov rdi, r13
        code.extend([0xBA, 0x21, 0x01, 0, 0, 0x4C, 0x89, 0xEF]);
        call_import(&mut code);
        // mov [r13 + 0x121], r12b; ret
        code.extend([0x45, 0x88, 0xA5, 0x21, 0x01, 0, 0, 0xC3]);
        let ix = index_of(&code);
        let func = ix.func(TEXT).unwrap();
        assert_eq!(
            placement(&ix, &func, |_, _| true),
            Some((TEXT, 0x121, Value::Reg(12)))
        );

        // A field `accept` refuses is passed over.
        assert_eq!(placement(&ix, &func, |_, field| field != 0x121), None);

        // The byte stored next to where the copy ends is no placement.
        let at = code.len() - 5;
        code[at] = 0x22;
        let ix = index_of(&code);
        assert_eq!(placement(&ix, &ix.func(TEXT).unwrap(), |_, _| true), None);
    }

    /// `new` copies the inner `Div` to the start of its return slot.
    #[test]
    fn an_inner_div_copied_through_the_got() {
        // mov rbx, rdi; lea rsi, [rsp + 8]; mov edx, 0x280; mov rdi, rbx
        let mut code = vec![0x48, 0x89, 0xFB, 0x48, 0x8D, 0x74, 0x24, 0x08];
        code.extend([0xBA, 0x80, 0x02, 0, 0, 0x48, 0x89, 0xDF]);
        call_import(&mut code);
        code.push(0xC3);
        let ix = index_of(&code);
        let new = ix.func(TEXT).unwrap();
        assert_eq!(inner_copy(&ix, &new), Some((0, 0x280)));
    }

    /// A vtable call is not a copy, whatever its arguments.
    #[test]
    fn a_call_through_a_register_copies_no_block() {
        // mov edx, 0x280; mov rdi, rbx; call [rax + 0x18]; ret
        let code = [
            0xBA, 0x80, 0x02, 0, 0, 0x48, 0x89, 0xDF, 0xFF, 0x50, 0x18, 0xC3,
        ];
        let ix = index_of(&code);
        let func = ix.func(TEXT).unwrap();
        assert!(!func.steps().iter().any(|step| copies_block(&ix, step)));
        assert_eq!(inner_copy(&ix, &func), None);
    }
}
