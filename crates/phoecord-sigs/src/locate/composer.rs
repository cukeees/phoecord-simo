//! The chat bar's button row, where `phoenix.ui.addComposerButton` draws.

use crate::{
    Found,
    index::{
        Index, Isa, Op, Step, Value,
        flow::{Regs, Val, walk},
    },
    locate::{CodePatch, clears},
    one,
};

/// The chat bar's button row render, the one function loading the gift
/// button wrapper's `gift-button.wrap` element id.
///
/// It takes five arguments and returns its `AnyElement` through the return
/// slot on every desktop.
pub fn composer_buttons(ix: &Index<'_>) -> Found<usize> {
    ix.literal(b"gift-button.wrap")
        .one("composer buttons")
        .map(|func| func.start)
}

/// The render of the box a message is edited in
/// (`discord_desktop_chat_editor_view::edit_field::EditField`), the one
/// function naming its text `edit-field-text`.
///
/// `(out, &mut field, window, app)`: GPUI's component closures move the field
/// into their own frame and call this with it. What goes right of the text
/// comes with the field, as an `AnyElement`.
pub fn edit_field(ix: &Index<'_>) -> Found<usize> {
    ix.literal(b"edit-field-text")
        .one("edit field render")
        .map(|func| func.start)
}

/// The branch that leaves the composer's Nitro gift button out, and the
/// patch jumping there unconditionally.
///
/// After the `gift-button.wrap` id, the button's block stores `Some` (`1`) in
/// an `Option` and jumps past the `None` store, a zero stored to the stack
/// (build 2383 reloads a register between the store and the jump; Stable
/// 2.0.101652 reloads two registers and zeroes an unrelated field there
/// instead). The first branch to just before that store skips the button. On
/// x86 it is a `jne rel32`, patched to `nop; jmp` with the same displacement,
/// its two opcode bytes in one word so the rewrite is one atomic store.
pub fn composer_gift(ix: &Index<'_>) -> Found<CodePatch> {
    /// How many steps after the id the `Some` store comes.
    const BLOCK: usize = 128;
    /// How far before the `None` store the skipped button may end.
    const SKIP: usize = 0x20;
    /// How many steps after the `Some` store its jump may come: Stable
    /// 2.0.101652 reloads two registers and zeroes an unrelated field between
    /// the store and the jump, one more step than build 2383's single reload.
    const GAP: usize = 6;
    // Windows build gb71ec80 pools the id without a NUL, so `literal` misses it.
    let ids = ix
        .text(b"gift-button.wrap")
        .into_iter()
        .flat_map(|text| ix.loads_of(text..text + 1))
        .map(|(site, _)| site)
        .collect::<Vec<_>>();
    let id = one("gift button id", &ids)?;
    let func = ix
        .function(id)
        .ok_or("gift button has no function bounds")?;
    let steps = func.steps();
    let mut regs = Vec::<Regs>::with_capacity(steps.len());
    walk(ix.isa, &steps, |_, _, before| regs.push(*before));
    let at = steps
        .iter()
        .position(|step| step.at == id)
        .ok_or("gift button id not decoded")?;
    let stores_one = |index: usize| match steps[index].op {
        Op::Store {
            value: Value::Imm(1),
            size: 8,
            ..
        } => true,
        Op::Store {
            value: Value::Reg(reg),
            size: 8,
            ..
        } => regs[index][usize::from(reg)] == Val::Imm(1),
        _ => false,
    };
    let after = (at..steps.len().min(at + BLOCK).saturating_sub(1))
        .find_map(|index| {
            let next = steps[index + 1..]
                .iter()
                .take(GAP)
                .find(|step| matches!(step.op, Op::Jump(_) | Op::Call(_) | Op::Branch(_)))?;
            match next.op {
                Op::Jump(after) if stores_one(index) => Some(after),
                _ => None,
            }
        })
        .ok_or("gift button stores no Some")?;
    let none = none_store(ix, &steps, &regs, after)?;
    let (site, target) = steps
        .iter()
        .take_while(|step| step.at < none)
        .find_map(|step| match step.op {
            Op::Branch(target) if (none.saturating_sub(SKIP)..=none).contains(&target) => {
                Some((step.at, target))
            }
            _ => None,
        })
        .ok_or_else(|| format!("no branch skips the gift button before {none:#x}"))?;
    if let Isa::X86_64 { .. } = ix.isa {
        if ix.image.read(site, 2) != Some(&[0x0F, 0x85][..]) || site % 8 == 7 {
            return Err(format!(
                "the gift button branch at {site:#x} is no patchable jne"
            ));
        }
        return CodePatch::at(ix, site, &[0x90, 0xE9]);
    }
    let delta = target.cast_signed() - site.cast_signed();
    if delta % 4 != 0 || !(-(1 << 27)..(1 << 27)).contains(&delta) {
        return Err(format!("gift button branch at {site:#x} out of B range"));
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked 26-bit signed word offset"
    )]
    let jump = 0x1400_0000 | (((delta >> 2) as u32) & 0x03FF_FFFF);
    CodePatch::at(ix, site, &jump.to_le_bytes())
}

/// The `None` store, a zero stored to the stack, that ends just before the
/// `Some` branch's jump target `after`.
fn none_store(ix: &Index<'_>, steps: &[Step], regs: &[Regs], after: usize) -> Found<usize> {
    /// How many loads, immediates or unrelated stores may sit between the
    /// store and the jump's target, where Windows 2.0.100825 reloads a
    /// register (2.0.101321 zeroes one there), Canary 2.0.101441 sets an
    /// unrelated register to a flag value between the store and the zeroing
    /// of another one it also reloads, and Stable 2.0.101652 reloads one
    /// register, stores it to an unrelated field (`size != 8`, so the store
    /// match below still only picks the real `None` store), then zeroes a
    /// second register for something past the jump.
    const RELOADS: usize = 3;
    let end = steps
        .iter()
        .position(|step| step.at + usize::from(step.len) == after)
        .ok_or_else(|| format!("gift button jumps to {after:#x}, between steps"))?;
    (end.saturating_sub(RELOADS)..=end)
        .rev()
        .take_while(|&index| {
            index == end
                || steps[index + 1..=end].iter().all(|step| {
                    matches!(step.op, Op::Load { .. } | Op::Imm { .. })
                        || matches!(step.op, Op::Store { size, .. } if size != 8)
                })
        })
        .find(|&index| {
            let (base, size) = match steps[index].op {
                Op::Store {
                    value, base, size, ..
                } if value == Value::Imm(0) || Some(value) == ix.isa.zero().map(Value::Reg) => {
                    (base, size)
                }
                _ => {
                    let Some((base, _, size)) = clears(ix, &steps[index]) else {
                        return false;
                    };
                    (base, size)
                }
            };
            size == 8 && matches!(regs[index][usize::from(base)], Val::Stack(_))
        })
        .map(|index| steps[index].at)
        .ok_or_else(|| format!("gift button jumps to {after:#x}, after no None store"))
}
