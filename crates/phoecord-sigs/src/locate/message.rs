//! The chat's message rows: `MessageRow::render`, the body builder it calls,
//! and the fields their arguments keep the message in.

use std::{cmp::Reverse, ops::Range};

use crate::arm64::{self, Insn};

use crate::{
    Found,
    index::{Func, Index, Isa, Native, Op, Reg, Step, Value, flow},
};

/// Where a row or a message keeps a field the locators read.
const FIELD: Range<isize> = 0x100..0x2000;

/// How far before a `message-content-` load its id argument is formed. The
/// `&message.id` helper on Linux branches between two templates in between.
const ARG_REACH: usize = 32;

/// `MessageRow::render`, and both paths from its row to the message id.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct MessageRow {
    pub func: usize,
    /// `row + id` holds the row's own copy of the id.
    pub id: usize,
    /// `row + rc` holds the message's `Rc`.
    pub rc: usize,
    /// The message inside the `Rc` allocation.
    pub value: usize,
    /// `message + message_id` holds the id.
    pub message_id: usize,
    /// Whether `func` hands back an `AnyElement`, which the runtime may wrap.
    /// The row's helper, which `func` falls back to when no render is found,
    /// builds the row's own 0x260-byte element in place instead.
    pub any_element: bool,
    pub redraw: Option<super::gpui::RenderArgs>,
}

/// The one caller of every helper formatting `message-content-{id}`. One
/// helper takes the row, opens with `message = row.rc + value` and formats
/// `&row.id`. The others take the message and format `&message.id`.
pub fn message_row(ix: &Index<'_>) -> Found<MessageRow> {
    const NEEDLE: &[u8] = b"\x10message-content-";
    let templates = ix.text(NEEDLE);
    let helpers = ix.literal(NEEDLE);
    if helpers.len() < 2 {
        return Err(format!("{} message-content helpers", helpers.len()));
    }
    let common = helpers
        .iter()
        .map(Func::callers)
        .reduce(|common, parents| common.and(&parents))
        .ok_or("no message-content helper")?;

    let (mut row, mut message, mut inlined) = (None, None, None);
    let mut unformatted = Vec::new();
    for helper in helpers.iter() {
        // Flattened: arm64 ELF builds form the field address inside outlined
        // stubs.
        let steps = helper.flat_steps();
        // Canary 2.0.101584 adds a third helper that formats a copy of its
        // row's id, not a field: it is not the chat's row.
        let Some(id) = formatted(ix, &steps, &templates) else {
            unformatted.push(helper.start);
            continue;
        };
        match (rc_deref(ix, &steps), row) {
            (Some(path), None) => {
                row = Some((id, path));
                inlined = Some(*helper);
            }
            (Some(_), Some(_)) => return Err("two helpers take the row".to_owned()),
            (None, _) if message.is_some_and(|known| known != id) => {
                return Err("the message helpers format different fields".to_owned());
            }
            (None, _) => message = Some(id),
        }
    }
    if helpers.len() - unformatted.len() < 2 {
        return Err(format!(
            "message-content helpers {unformatted:#x?} format no field"
        ));
    }
    let (id, (rc, value)) = row.ok_or("no message-content helper takes the row")?;
    // The render alone loads the visit id template. Build 2383 reaches the
    // helpers only through a function pointer, and 2.0.3 through a closure
    // that becomes their one common caller, so that caller is a fallback.
    let render = ix
        .literal(b"chat-visit-")
        .one("MessageRow::render")
        .or_else(|err| common.one("MessageRow::render").map_err(|_| err));
    let (func, any_element, redraw) = match render {
        Ok(func) => (func.start, true, super::gpui::render_args(ix, &func)),
        // Then only a table of renderers reaches the row's helper.
        Err(err) => {
            let helper = inlined
                .filter(|helper| helper.callers().is_empty() && takes_row(ix, helper, rc))
                .ok_or(err)?;
            (helper.start, false, None)
        }
    };
    Ok(MessageRow {
        func,
        id,
        rc,
        value,
        message_id: message.ok_or("no message-content helper takes the message")?,
        any_element,
        redraw,
    })
}

/// Whether `render` reads `row.rc` straight off the row, its first argument
/// besides the hidden return pointer, as `MessageRow::render` does.
fn takes_row(ix: &Index<'_>, render: &Func<'_>, rc: usize) -> bool {
    const HEAD: usize = 64;
    let (Some(row), Ok(rc)) = (ix.isa.slot_arg(0), isize::try_from(rc)) else {
        return false;
    };
    render.flat_steps().iter().take(HEAD).any(|step| {
      matches!(step.op, Op::Load { base, offset, size: 8, .. } if base == row && offset == rc)
   })
}

/// The stack pointer and the frame pointers the prologue sets from it, like
/// Win64's `lea rbp, [rsp + n]` and arm64's `add x29, sp, #n`.
pub(crate) fn frame(ix: &Index<'_>, steps: &[Step]) -> Vec<Reg> {
    const PROLOGUE: usize = 16;
    let sp = ix.isa.sp();
    let mut regs = vec![sp];
    regs.extend(
        steps
            .iter()
            .take(PROLOGUE)
            .filter_map(|step| match step.op {
                Op::Offset { reg, base, .. }
                | Op::Move {
                    dst: reg,
                    src: base,
                } if base == sp => Some(reg),
                _ => None,
            }),
    );
    regs
}

/// The field whose address is formed last before a load of `templates`.
fn formatted(ix: &Index<'_>, steps: &[Step], templates: &[usize]) -> Option<usize> {
    let frame = frame(ix, steps);
    steps
        .iter()
        .enumerate()
        .filter(
            |(_, step)| matches!(step.op, Op::Addr { target, .. } if templates.contains(&target)),
        )
        .find_map(|(at, _)| {
            steps[at.saturating_sub(ARG_REACH)..at]
                .iter()
                .rev()
                .find_map(|step| match step.op {
                    Op::Offset { base, offset, .. }
                        if !frame.contains(&base) && FIELD.contains(&offset) =>
                    {
                        usize::try_from(offset).ok()
                    }
                    _ => None,
                })
        })
}

/// `(rc, value)` from a head that loads `row.rc` and takes `value` past the
/// pointer within twelve instructions (arm64 ELF builds put an outlined
/// stub's register moves in between, and Windows arm64 2.0.100825 nine steps
/// spilling its arguments and setting drop flags).
fn rc_deref(ix: &Index<'_>, steps: &[Step]) -> Option<(usize, usize)> {
    const HEAD: usize = 64;
    const NEXT: usize = 12;
    let frame = frame(ix, steps);
    let head = &steps[..steps.len().min(HEAD)];
    head.iter().enumerate().find_map(|(at, step)| {
        let Op::Load {
            reg,
            base,
            offset: rc,
            size: 8,
        } = step.op
        else {
            return None;
        };
        if frame.contains(&base) || !FIELD.contains(&rc) {
            return None;
        }
        // macOS inlines a thunk that loads `[[x0] + rc]`, a field of another
        // object than the row.
        let chased = head[..at]
            .iter()
            .rev()
            .find(|prev| prev.writes & (1 << base) != 0)
            .is_some_and(|prev| matches!(prev.op, Op::Load { .. }));
        if chased {
            return None;
        }
        // Up to the first step that writes `reg` or calls out.
        let mut value = None;
        for next in &head[at + 1..head.len().min(at + 1 + NEXT)] {
            match next.op {
                Op::Offset { base, offset, .. } if base == reg && (1..0x40).contains(&offset) => {
                    value = Some(offset);
                    break;
                }
                Op::Call(_) | Op::Jump(_) | Op::Ret => break,
                _ if next.writes & (1 << reg) != 0 => break,
                _ => {}
            }
        }
        let value = value?;
        Some((usize::try_from(rc).ok()?, usize::try_from(value).ok()?))
    })
}

/// `build_message_body(&MessageViewData, &mut config, ..)`, and where the
/// message keeps its id and the config its text colors.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct MessageBody {
    pub func: usize,
    pub message_id: usize,
    /// `&config.row_colors`, a block of `u32` colors.
    pub row_colors: usize,
}

/// The function `render_row` calls that loads the `message-edited-` template.
///
/// Its head loads the id off the first argument, and the colors' address is
/// taken off the second, or a copy of it reloaded from the stack.
pub fn message_body(ix: &Index<'_>, render_row: usize) -> Found<MessageBody> {
    const HEAD: usize = 0x80;
    const BLOCK: usize = 0x100;
    // 2498 keeps the colors at +0x1e8, 2.0.101321 at +0xd0.
    const COLORS: Range<u64> = 0x80..0x400;
    let (message, config) = (
        ix.isa.arg(0).ok_or("no first argument register")?,
        ix.isa.arg(1).ok_or("no second argument register")?,
    );
    let called = |func: &Func<'_>| {
        func.callers()
            .iter()
            .any(|caller| caller.start == render_row)
    };
    let loaders = ix.literal(b"\x0fmessage-edited-");
    // Build 2383 reaches the builder only through its dispatch table, like the
    // render itself, and 2.0.3 through a wrapper. The builder's helper loads
    // the template too, so the builder is the loader no other loader calls;
    // Canary 2.0.101329 outlines the builder's body, which calls the helper,
    // so a loader reached through one callee of another loader is its helper.
    let func = if loaders.iter().any(called) {
        loaders.filter(called).one("message body builder")?
    } else {
        let starts = loaders.iter().map(|func| func.start).collect::<Vec<_>>();
        let reached = |func: &Func<'_>| {
            func.callers().iter().any(|caller| {
                starts.contains(&caller.start)
                    || caller
                        .callers()
                        .iter()
                        .any(|outer| outer.start != func.start && starts.contains(&outer.start))
            })
        };
        loaders
            .filter(|func| !reached(func))
            .one("message body builder")?
    };
    // 2.0.101321 returns early before the id load: the epilogue's restores
    // would end the copy the body keeps of the message.
    let flat = without_restores(ix.isa, &func.flat_steps());
    let head = &flat[..flat.len().min(HEAD)];

    // Canary 2.0.101584 renders the body in a closure: the message and the
    // config are its first two captures, behind the second argument.
    let captured = |at: isize| {
        let mut found = None;
        flow::follow(ix.isa, head, config, |step, holds| {
            if let Op::Load {
                reg,
                base,
                offset,
                size: 8,
            } = step.op
                && found.is_none()
                && holds(base)
                && offset == at
            {
                found = head.iter().position(|s| s.at == step.at).map(|i| (i, reg));
            }
        });
        found
    };
    let closure = |at: isize| captured(at).filter(|_| id_load(ix.isa, head, message).is_none());
    if let (Some((after, held)), Some((config_at, config_reg))) = (closure(0), closure(8)) {
        let message_id =
            id_load(ix.isa, &head[after + 1..], held).ok_or("message body id load not found")?;
        let mut row_colors = None;
        let block = &flat[..flat.len().min(BLOCK)];
        flow::follow(
            ix.isa,
            &block[config_at + 1..],
            config_reg,
            |step, holds| {
                if let Op::Offset { base, offset, .. } = step.op
                    && row_colors.is_none()
                    && holds(base)
                {
                    row_colors = u64::try_from(offset)
                        .ok()
                        .filter(|offset| COLORS.contains(offset))
                        .and_then(|offset| usize::try_from(offset).ok());
                }
            },
        );
        return Ok(MessageBody {
            func: func.start,
            message_id,
            row_colors: row_colors.ok_or("message body colors not found")?,
        });
    }

    let message_id = id_load(ix.isa, head, message).ok_or("message body id load not found")?;

    let mut row_colors = None;
    flow::follow(
        ix.isa,
        &flat[..flat.len().min(BLOCK)],
        config,
        |step, holds| {
            if let Op::Offset { base, offset, .. } = step.op
                && row_colors.is_none()
                && holds(base)
            {
                row_colors = u64::try_from(offset)
                    .ok()
                    .filter(|offset| COLORS.contains(offset))
                    .and_then(|offset| usize::try_from(offset).ok());
            }
        },
    );
    Ok(MessageBody {
        func: func.start,
        message_id,
        row_colors: row_colors.ok_or("message body colors not found")?,
    })
}

/// How many steps after a field's load its register is looked at for a use as
/// a pointer ([`id_load`]).
const DEREF_REACH: usize = 8;

/// The offset of the message id in the body builder's message (`from` holds
/// it): the first 8-byte load off it in `0x100..0x800` that is not a pointer.
/// A load whose register is the base of a load or an address in the next few
/// steps is a pointer, and so is the word before such a one (a fat pointer's
/// data half: an `Arc<dyn _>` keeps its vtable right after it). Stable
/// 2.0.101652's builder first loads an `Option<Arc<dyn _>>` at `+0x228`
/// (null-tested, its vtable at `+0x230` read at once), then the id at
/// `+0x1f8`: taken as the id, `+0x228` never named a deleted message and
/// MessageLogger's text stayed white. With no load left as a candidate, the
/// first load is the answer, as before.
fn id_load(isa: Isa, steps: &[Step], from: Reg) -> Option<usize> {
    let mut loads = Vec::<(usize, Reg, isize)>::new();
    flow::follow(isa, steps, from, |step, holds| {
        if let Op::Load {
            reg,
            base,
            offset,
            size: 8,
        } = step.op
            && holds(base)
            && (0x100..0x800).contains(&offset)
            && let Some(at) = steps.iter().position(|s| s.at == step.at)
        {
            loads.push((at, reg, offset));
        }
    });
    let deref = |at: usize, reg: Reg| {
        for next in steps.iter().skip(at + 1).take(DEREF_REACH) {
            match next.op {
                Op::Load { base, .. }
                | Op::LoadIndexed { base, .. }
                | Op::LoadPair { base, .. }
                | Op::Offset { base, .. }
                | Op::CmpMem { base, .. }
                | Op::TestMem { base, .. }
                | Op::Store { base, .. }
                    if base == reg =>
                {
                    return true;
                }
                Op::Call(_) | Op::Jump(_) | Op::Ret => return false,
                _ if next.writes & (1 << reg) != 0 => return false,
                _ => {}
            }
        }
        false
    };
    let pointers: Vec<isize> = loads
        .iter()
        .filter(|&&(at, reg, _)| deref(at, reg))
        .map(|&(_, _, offset)| offset)
        .collect();
    let pointer = |offset: isize| pointers.contains(&offset) || pointers.contains(&(offset + 8));
    loads
        .iter()
        .find(|&&(_, _, offset)| !pointer(offset))
        .or(loads.first())
        .and_then(|&(_, _, offset)| usize::try_from(offset).ok())
}

/// `steps` without the loads that put a register back from the slot the
/// prologue saved it in. macOS 100825 returns early before taking the colors'
/// address, and its epilogue would otherwise end the copy the body keeps of
/// an argument in a callee-saved register. x86-64's epilogue `pop`s (decoded
/// as no operation; a `push imm; pop` pair decodes as the immediate) go too:
/// Windows 2.0.101321 returns early before the id load.
fn without_restores(isa: Isa, steps: &[Step]) -> Vec<Step> {
    const PROLOGUE: usize = 16;
    let sp = isa.sp();
    let mut saves = Vec::<(Reg, isize)>::new();
    for step in steps.iter().take(PROLOGUE) {
        match step.op {
            Op::Store {
                value: Value::Reg(reg),
                base,
                offset,
                size: 8,
            } if base == sp => saves.push((reg, offset)),
            Op::StorePair {
                values: [first, second],
                base,
                offset,
                size: 8,
            } if base == sp => saves.extend([(first, offset), (second, offset + 8)]),
            _ => {}
        }
    }
    let restores = |step: &Step| match step.op {
        Op::Load {
            reg,
            base,
            offset,
            size: 8,
        } => base == sp && saves.contains(&(reg, offset)),
        Op::LoadPair {
            regs: [first, second],
            base,
            offset,
            size: 8,
        } => {
            base == sp && saves.contains(&(first, offset)) && saves.contains(&(second, offset + 8))
        }
        Op::Other => matches!(step.native, Native::X86(iced_x86::Mnemonic::Pop)),
        _ => false,
    };
    steps
        .iter()
        .filter(|step| !restores(step))
        .copied()
        .collect()
}

/// `serde_json::to_value::<Message>`, which Phoenix runs to store a message,
/// and `drop_in_place::<serde_json::Value>`, which frees what it returns.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct MessageJson {
    /// `fn(out: *mut Result<Value, Error>, message: *const Message)`.
    pub to_value: usize,
    /// `fn(value: *mut Value)`.
    pub drop_value: usize,
}

/// Whether the build has no `serde_json::to_value::<Message>` at all: the pool of its struct and
/// field names (`Message`, `id`, `channel_id`, ...), which 0.1.0.2498 has once, is gone (2.0.x).
pub fn message_json_absent(ix: &Index<'_>) -> bool {
    ix.text(b"Messageidchannel_id").is_empty()
}

/// Locates [`MessageJson`].
///
/// `to_value` is the one function loading `"mention_everyone"` whose first string is
/// the struct name `Message` and whose next are the fields `id`, `channel_id`
/// and `guild_id`, with a `type` key and no `kind` (another `Message` model's).
pub fn message_json(ix: &Index<'_>) -> Found<MessageJson> {
    let to_value = ix
        .literal(b"mention_everyone")
        .filter(|func| {
            // An arm64 `adrp` is the page of the `add` after it: only the pair's
            // address counts.
            let strings = func
                .flat_steps()
                .windows(2)
                .filter_map(|pair| match (pair[0].op, pair[1].op) {
                    (Op::Addr { reg, .. }, Op::Addr { reg: next, .. }) if next == reg => None,
                    (Op::Addr { target, .. }, _) => ix.image.read(target, 16),
                    _ => None,
                })
                .collect::<Vec<&[u8]>>();
            let [first, id, channel, guild, ..] = strings.as_slice() else {
                return false;
            };
            first.starts_with(b"Message")
                && id.starts_with(b"id")
                && channel.starts_with(b"channel_id")
                && guild.starts_with(b"guild_id")
                && strings.iter().any(|s| s.starts_with(b"type"))
                && !strings.iter().any(|s| s.starts_with(b"kind"))
        })
        .one("Message to_value")?;
    Ok(MessageJson {
        to_value: entry(ix, &to_value)?,
        drop_value: value_drop(ix, &to_value)?,
    })
}

/// Where callers enter `serialize`. 100825 serializes with a third argument,
/// a flag its one wrapper computes from the message before tail-jumping in
/// with the other two untouched, so that wrapper takes the two arguments
/// [`MessageJson::to_value`] and [`MessageWriter::serialize`] are called with.
fn entry(ix: &Index<'_>, serialize: &Func<'_>) -> Found<usize> {
    const WRAPPER: usize = 0x20;
    let (Some(first), Some(second), Some(flag)) = (ix.isa.arg(0), ix.isa.arg(1), ix.isa.arg(2))
    else {
        return Err("no argument registers".to_owned());
    };
    let wrappers = serialize
        .callers()
        .filter(|func| {
            let steps = func.steps();
            let Some((last, body)) = steps.split_last() else {
                return false;
            };
            let writes = body.iter().fold(0_u32, |mask, step| mask | step.writes);
            func.size() <= WRAPPER
                && last.op == Op::Jump(serialize.start)
                && !body.iter().any(flow::calls)
                && writes & 1 << flag != 0
                && writes & (1 << first | 1 << second) == 0
        })
        .iter()
        .map(|func| func.start)
        .collect::<Vec<_>>();
    match wrappers.as_slice() {
        [] => Ok(serialize.start),
        [wrapper] => Ok(*wrapper),
        _ => Err(format!(
            "the Message serializer has {} flag wrappers",
            wrappers.len()
        )),
    }
}

/// `<Message as Serialize>::serialize` into a `serde_json` writer, and the
/// allocator's free for the bytes it writes, which arm64 builds call in place
/// of [`MessageJson`].
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct MessageWriter {
    /// `fn(x0 &Message, x1 &mut Serializer<&mut Vec<u8>>) -> x0
    /// Option<Box<Error>>`.
    pub serialize: usize,
    /// `__rust_dealloc(x0 ptr, x1 size, x2 align)`.
    pub dealloc: usize,
    /// The message's id, the first field it writes.
    pub message_id: usize,
}

/// Locates [`MessageWriter`].
///
/// The serializer is the one function loading `"mention_everyone"` whose
/// first strings are `{` and the `id` key, with `channel_id` and `guild_id`
/// keys and no `kind`. It moves its base once (`ldr xT, [xB, #w]!`)
/// and passes `&message.id` as `add x3, xB, #id`.
pub fn message_writer(ix: &Index<'_>) -> Found<MessageWriter> {
    let mut loaders = ix
        .text(b"mention_everyone")
        .into_iter()
        .flat_map(|hit| ix.flat_loaders(hit..hit + 1))
        .collect::<Vec<_>>();
    loaders.sort_unstable_by_key(|func| func.start);
    loaders.dedup_by_key(|func| func.start);
    let found = loaders
        .iter()
        .filter_map(|func| serializer(ix, func))
        .collect::<Vec<_>>();
    let &[(serialize, message_id)] = found.as_slice() else {
        return Err(format!("{} Message serializers", found.len()));
    };
    Ok(MessageWriter {
        serialize: entry(ix, &ix.func(serialize)?)?,
        dealloc: dealloc(ix).or_else(|err| {
            // Newer macOS builds' string drops don't single it out.
            let gpui = super::gpui::gpui(ix).map_err(|_| err)?;
            super::http::host_allocator(ix, gpui.alloc_or_oom).map(|(_, dealloc)| dealloc)
        })?,
        message_id,
    })
}

/// `(func, message_id)` when `func` is the serializer.
fn serializer(ix: &Index<'_>, func: &Func<'_>) -> Option<(usize, usize)> {
    let code = func.flat_steps();
    let loads = code
        .iter()
        .enumerate()
        .filter_map(|(at, step)| match (step.op, step.native) {
            (Op::Addr { target, .. }, Native::Arm64(Insn::AddImm { .. })) => Some((at, target)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let strings = loads
        .iter()
        .filter_map(|&(at, target)| Some((at, ix.image.read(target, 16)?)))
        .collect::<Vec<_>>();
    let [(_, open), (id_at, id), ..] = strings.as_slice() else {
        return None;
    };
    let has = |key: &[u8]| strings.iter().any(|(_, text)| text.starts_with(key));
    if !(open.starts_with(b"{")
        && id.starts_with(b"id")
        && has(b"channel_id")
        && has(b"guild_id")
        && !has(b"kind"))
    {
        return None;
    }
    let (moved, base) = code.iter().take(16).find_map(|step| match step.native {
        Native::Arm64(Insn::Writeback {
            rn,
            imm,
            load: true,
            ..
        }) => Some((usize::try_from(imm).ok()?, rn)),
        _ => None,
    })?;
    let field = code[*id_at..]
        .iter()
        .take(6)
        .find_map(|step| match step.op {
            Op::Offset {
                reg: 3,
                base: from,
                offset,
            } if from == base => usize::try_from(offset).ok(),
            _ => None,
        })?;
    Some((func.start, moved.checked_add(field)?))
}

/// `__rust_dealloc`, the call `String` drops end in, `mov w2, #1; b dealloc`,
/// some through a `b dealloc` thunk.
fn dealloc(ix: &Index<'_>) -> Found<usize> {
    let insn = |at: usize| ix.image.read_u32(at).map(|word| arm64::decode(word, at));
    let mut targets = ix
        .all_calls()
        .filter(|&(site, _)| {
            matches!(insn(site), Some(Insn::B { .. }))
                && matches!(
                    site.checked_sub(4).and_then(insn),
                    Some(Insn::MovZ { rd: 2, imm: 1, .. })
                )
        })
        .map(|(_, target)| match insn(target) {
            Some(Insn::B { target: tail }) => tail,
            _ => target,
        })
        .collect::<Vec<_>>();
    targets.sort_unstable();
    let mut ranked = targets
        .chunk_by(|left, right| left == right)
        .map(|run| (run[0], run.len()))
        .collect::<Vec<_>>();
    ranked.sort_unstable_by_key(|&(_, count)| Reverse(count));
    // 613 against 60 for the runner-up on 2233, but 53 against 28 on 100825,
    // where the winner has to free like the host's allocator.
    let frees = |func: usize| {
        ix.image
            .function_bounds(func)
            .is_some_and(|(start, end)| start == func && super::http::frees(ix, start, end))
    };
    match ranked[..] {
        [(dealloc, most), (_, next), ..] if most >= next * 4 || frees(dealloc) => Ok(dealloc),
        _ => Err("__rust_dealloc not found".to_owned()),
    }
}

/// `drop_in_place::<serde_json::Value>`, which the field serializers
/// `to_value` calls (or the ones their wrappers call) run on the value a map
/// insert replaces, and its callers on what it returns.
///
/// It loads the tag word from its argument, decodes the niche (`word ^ 1 <<
/// 63` when negative, `5` for an object otherwise), compares it with only `3`
/// and `4` (`String` and `Array`), and frees an object's index table of 8-byte
/// slots aligned to 16. ELF builds fold no identical functions, so every match
/// must be a copy of the same code.
fn value_drop(ix: &Index<'_>, to_value: &Func<'_>) -> Found<usize> {
    const NICHE: u64 = 1 << 63;
    const OBJECT: u64 = 5;
    const LONGEST: usize = 0x200;
    let (Some(value), Some(slot), Some(align)) = (ix.isa.arg(0), ix.isa.arg(2), ix.isa.arg(3))
    else {
        return Err("no argument registers".to_owned());
    };
    let calls_of = |func: usize| {
        ix.function(func)
            .map(|func| func.calls())
            .unwrap_or_default()
    };
    let serializers = to_value.calls();
    let fields = serializers
        .iter()
        .copied()
        .flat_map(calls_of)
        .collect::<Vec<usize>>();
    // 100825 serializes each field through a wrapper, a level further down.
    let mut near = fields
        .iter()
        .copied()
        .flat_map(calls_of)
        .collect::<Vec<usize>>();
    near.extend(fields);
    near.extend(serializers);
    near.extend(to_value.callers().iter().flat_map(Func::calls));
    near.sort_unstable();
    near.dedup();

    let is_drop = |func: &Func<'_>| {
        let steps = func.steps();
        let mut tag = false;
        flow::follow(ix.isa, &steps, value, |step, holds| {
            tag |= matches!(step.op, Op::Load { base, offset: 0, size: 8, .. } if holds(base));
        });
        let imm = |want: u64| {
            steps
                .iter()
                .any(|step| matches!(step.op, Op::Imm { value, .. } if value == want))
        };
        // `Option<Value>`'s drop glue tests its own niche (`-1`) first.
        let mut cmps = steps
            .iter()
            .filter_map(|step| match step.op {
                Op::Cmp { value, .. } => Some(value),
                _ => None,
            })
            .collect::<Vec<u64>>();
        cmps.sort_unstable();
        cmps.dedup();
        let mut table = false;
        flow::walk(ix.isa, &steps, |_, step, regs| {
            table |= flow::calls(step)
                && regs[usize::from(slot)] == flow::Val::Imm(8)
                && regs[usize::from(align)] == flow::Val::Imm(16);
        });
        tag && imm(NICHE) && imm(OBJECT) && cmps == [3, 4] && table
    };
    let drops = near
        .into_iter()
        .filter_map(|start| ix.function(start).filter(|func| func.start == start))
        .filter(|func| func.size() <= LONGEST && is_drop(func))
        .collect::<Vec<Func<'_>>>();
    let (first, rest) = drops
        .split_first()
        .ok_or_else(|| format!("serde_json::Value drop glue not found near {to_value:?}"))?;
    if let Some(other) = rest.iter().find(|other| shape(other) != shape(first)) {
        return Err(format!(
            "serde_json::Value drop glue is ambiguous ({first:?}, {other:?})"
        ));
    }
    Ok(first.start)
}

/// `func`'s instructions with branches inside it relative to its start and
/// calls out of it masked, equal for two copies of the same code. Windows
/// keeps copies apart that tail-call different but identical `String` drops.
fn shape(func: &Func<'_>) -> Vec<(u8, Op)> {
    let local = func.start..func.end;
    func.steps()
        .iter()
        .map(|step| {
            let op = match step.op {
                Op::Branch(target) | Op::Jump(target) if local.contains(&target) => {
                    Op::Branch(target - func.start)
                }
                Op::Call(_) | Op::Jump(_) => Op::Call(0),
                op => op,
            };
            (step.len, op)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        image::Format,
        index::{
            op,
            test_image::{BASE, image},
        },
    };

    fn steps(bytes: &[u8]) -> Vec<Step> {
        let img = image(Format::Pe, bytes.to_vec());
        op::decode(&img, Isa::X86_64 { win64: true }, BASE, BASE + bytes.len())
    }

    const WIN64: Isa = Isa::X86_64 { win64: true };

    /// The head of Stable 2.0.101652's body builder (0x14718af7b on): the message
    /// is kept in r15, an `Option<Arc<dyn _>>` is loaded at `+0x228` (its vtable
    /// at `+0x230` read at once), and the id at `+0x1f8` after.
    const HEAD_101652: [u8; 31] = [
        0x49, 0x89, 0xcf, // mov r15, rcx
        0x4d, 0x8b, 0xa7, 0x28, 0x02, 0x00, 0x00, // mov r12, [r15+228h]
        0x4d, 0x85, 0xe4, // test r12, r12
        0x49, 0x8b, 0x87, 0x30, 0x02, 0x00, 0x00, // mov rax, [r15+230h]
        0x4c, 0x8b, 0x68, 0x10, // mov r13, [rax+10h]
        0x49, 0x8b, 0x87, 0xf8, 0x01, 0x00, 0x00, // mov rax, [r15+1F8h]
    ];

    #[test]
    fn a_fat_pointer_loaded_before_the_id_is_not_the_id() {
        let rcx = WIN64.arg(0).unwrap();
        assert_eq!(id_load(WIN64, &steps(&HEAD_101652), rcx), Some(0x1f8));
    }

    #[test]
    fn the_first_load_is_the_id_when_it_is_no_pointer() {
        let rcx = WIN64.arg(0).unwrap();
        // 2.0.101321's shape: the id first; a word next to it read as a value.
        let plain = [
            0x48, 0x8b, 0x81, 0xf8, 0x01, 0x00, 0x00, // mov rax, [rcx+1F8h]
            0x48, 0x8b, 0x91, 0x00, 0x02, 0x00, 0x00, // mov rdx, [rcx+200h]
            0x48, 0x89, 0x45, 0x10, // mov [rbp+10h], rax
        ];
        assert_eq!(id_load(WIN64, &steps(&plain), rcx), Some(0x1f8));
        // Only pointers: the first load, as before.
        assert_eq!(id_load(WIN64, &steps(&HEAD_101652[..24]), rcx), Some(0x228));
    }
}
