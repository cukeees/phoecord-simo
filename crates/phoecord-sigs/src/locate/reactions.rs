//! The message hover bar's quick reactions, which the `quick-reactions-<n>`
//! tweak raises past Phoenix's three, and the reaction futures the
//! `super-reactions` tweak sends as super reactions.

use std::collections::HashMap;

use crate::{
    Found,
    index::{
        Func, Index, Isa, Op, Reg, Step, Value,
        flow::{self, Val},
    },
    locate::{arg_offset, seeded_steps},
};

/// How many quick reactions Phoenix ships.
pub const SHIPPED: u8 = 3;
/// The steps the iterator's stores and the collect's call span.
const REACH: usize = 10;

/// The address of the four code bytes that hold the hover bar's quick
/// reaction count, an `imm32` on x86-64 and a `movz` on arm64.
///
/// libdiscord builds the reactions in a function the chat list calls:
/// frecent emojis, backfilled from three defaults when fewer than three are
/// left, then `take(3)` into the list. The take's 3 is written into the
/// iterator's `n` right before the collect, so changing it changes how many
/// emojis the next render keeps. Windows and macOS keep no
/// `composer_shortcodes.rs` location in that function, so it is found among
/// the chat list's callees.
pub fn quick_reaction_take(ix: &Index<'_>) -> Found<usize> {
    let takes = |mut callees: Vec<usize>| {
        callees.sort_unstable();
        callees.dedup();
        callees
            .into_iter()
            .filter_map(|callee| take_site(ix, &ix.func(callee).ok()?))
            .collect::<Vec<_>>()
    };
    let direct = takes(
        ix.source("chat/list.rs")
            .iter()
            .flat_map(Func::calls)
            .collect(),
    );
    if !direct.is_empty() {
        return crate::one("quick reaction take", &direct);
    }
    // Newer builds call the builder two calls down from the chat state.
    let deeper = takes(
        ix.source("chat/state.rs")
            .iter()
            .flat_map(Func::calls)
            .filter_map(|callee| ix.func(callee).ok())
            .flat_map(|func| func.calls())
            .collect(),
    );
    if !deeper.is_empty() {
        return crate::one("quick reaction take", &deeper);
    }
    // Windows since 2.0.3 reaches the chat state's call only through a
    // function table, and a `chat/modal.rs` function calls it directly.
    let modal = takes(
        ix.source("chat/modal.rs")
            .iter()
            .flat_map(Func::calls)
            .collect(),
    );
    crate::one("quick reaction take", &modal)
}

/// The count the take's code bytes hold.
#[must_use]
pub fn count(isa: Isa, code: [u8; 4]) -> Option<u8> {
    if isa != Isa::Aarch64 {
        return (code[1..] == [0, 0, 0]).then_some(code[0]);
    }
    let word = u32::from_le_bytes(code);
    // `movz` with no shift, either register width.
    if word & 0x7FE0_0000 != 0x5280_0000 {
        return None;
    }
    u8::try_from((word >> 5) & 0xFFFF).ok()
}

/// `code` with its count replaced by `count`.
#[must_use]
pub fn with_count(isa: Isa, code: [u8; 4], count: u8) -> [u8; 4] {
    if isa != Isa::Aarch64 {
        return u32::from(count).to_le_bytes();
    }
    let word = u32::from_le_bytes(code) & !(0xFFFF << 5);
    (word | u32::from(count) << 5).to_le_bytes()
}

/// The count's address in `func`'s only `take(3)`, when it also tests the
/// frecent count against 3 before the backfill.
fn take_site(ix: &Index<'_>, func: &Func<'_>) -> Option<usize> {
    let steps = func.steps();
    let tests = steps
        .windows(2)
        .filter(|pair| {
            matches!(pair[0].op, Op::Cmp { value, .. } if value == u64::from(SHIPPED))
                && matches!(pair[1].op, Op::Branch(_))
        })
        .count();
    if tests != 1 {
        return None;
    }
    let takes = (0..steps.len())
        .filter_map(|at| {
            let near = &steps[at.saturating_sub(REACH)..(at + REACH).min(steps.len())];
            take_store(ix.isa, near, at.min(REACH))
        })
        .collect::<Vec<_>>();
    let [take] = takes[..] else {
        return None;
    };
    let code = ix.image.read(take, 4)?.try_into().ok()?;
    (count(ix.isa, code) == Some(SHIPPED)).then_some(take)
}

/// The count's address when `steps[at]` writes `take(3)`'s `n`: an 8-byte
/// store of 3, directly or through a register, into the iterator the collect
/// right after takes. The stores just before lay the iterator out from its
/// start, with `n` as its last field.
fn take_store(isa: Isa, steps: &[Step], at: usize) -> Option<usize> {
    let three = u64::from(SHIPPED);
    let (store, code) = match steps[at].op {
        Op::Store {
            value: Value::Imm(value),
            ..
        } if value == three => {
            // `REX.W C7 /0 disp8 imm32`, the immediate in the last four bytes.
            (
                at,
                steps[at].at + usize::from(steps[at].len).checked_sub(4)?,
            )
        }
        Op::Imm { reg, value } if value == three => {
            let stored = steps[at + 1..].iter().position(|step| match step.op {
                Op::Store {
                    value: Value::Reg(from),
                    ..
                } => from == reg,
                Op::StorePair { values, .. } => values[1] == reg,
                _ => false,
            })?;
            if steps[at + 1..at + 1 + stored]
                .iter()
                .any(|step| step.writes & (1 << reg) != 0)
            {
                return None;
            }
            (at + 1 + stored, steps[at].at)
        }
        _ => return None,
    };
    // PE arm64 pairs the count with the iterator field before it, `stp x8,
    // x11`.
    let (base, field) = match steps[store].op {
        Op::Store {
            base,
            offset,
            size: 8,
            ..
        } => (base, offset),
        Op::StorePair {
            base,
            offset,
            size: 8,
            ..
        } => (base, offset + 8),
        _ => return None,
    };
    let call = store
        + steps[store..]
            .iter()
            .position(|step| matches!(step.op, Op::Call(_)))?;
    if steps[store + 1..call]
        .iter()
        .any(|step| step.writes & (1 << base) != 0)
    {
        return None;
    }
    // x86-64 stores through the argument register. arm64 points the argument
    // at the iterator, before or after the stores.
    let arg = isa.slot_arg(0)?;
    let start = if base == arg {
        0
    } else {
        let last = steps[..call]
            .iter()
            .rev()
            .find(|step| step.writes & (1 << arg) != 0)?;
        match last.op {
            Op::Offset {
                reg,
                base: from,
                offset,
            } if reg == arg && from == base => offset,
            _ => return None,
        }
    };
    if field <= start {
        return None;
    }
    // PE arm64 lays the iterator out between loading the count and storing
    // it, next to unrelated drop flags.
    let mut laid_out = steps[at..store].iter().any(|step| {
      matches!(step.op, Op::Store { base: to, offset, .. } | Op::StorePair { base: to, offset, .. }
         if to == base && offset == start)
   });
    for step in steps[..at].iter().rev() {
        let offset = match step.op {
            Op::Store {
                base: to, offset, ..
            }
            | Op::StorePair {
                base: to, offset, ..
            } if to == base => offset,
            _ => break,
        };
        if offset < start || offset >= field {
            return None;
        }
        laid_out |= offset == start;
    }
    (laid_out && (!matches!(isa, Isa::X86_64 { .. }) || fresh_iterator(&steps[..at], base, start)))
        .then_some(code)
}

/// Whether the stores that end `steps` lay out a `vec::IntoIter` nothing was taken from yet at
/// `base + start`: its buffer and its next item, the first two words, are one pointer.
///
/// A log record also stores a 3 (the level `Info`) behind a few words and hands them to a call.
/// Windows Canary since 2.0.102020 and Linux Canary 2.0.102037 have one two calls down from the
/// chat state, in a function that compares something with 3 as well, and its level was taken for
/// the count.
fn fresh_iterator(steps: &[Step], base: Reg, start: isize) -> bool {
    let word = |at: isize| {
        steps
            .iter()
            .rev()
            .map_while(|step| match step.op {
                Op::Store {
                    value,
                    base: to,
                    offset,
                    size,
                } if to == base => Some((value, offset, size)),
                _ => None,
            })
            .find_map(|(value, offset, size)| match value {
                Value::Reg(reg) if offset == at && size == 8 => Some(reg),
                _ => None,
            })
    };
    word(start).is_some_and(|buffer| word(start + 8) == Some(buffer))
}

/// The error a reaction future returns for a super reaction without Nitro.
const NEEDS_NITRO: &[u8] = b"super reactions need Nitro";
/// Steps a poll takes to read its state.
const STATE_REACH: usize = 32;

/// A poll of libdiscord's reaction future, which applies a reaction locally,
/// queues it, and sends it.
///
/// Its upvars hold the burst flag with the add flag right after, which every
/// step reads, so setting the burst flag while the future has not started
/// makes the whole future treat the reaction as a super reaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReactionPoll {
    pub poll: usize,
    /// The future's state byte, 0 before its first poll.
    pub state: isize,
    /// The upvar burst flag, with the add flag at the next byte.
    pub burst: isize,
}

/// Every reaction future poll whose upvars [`ReactionPoll`] reads.
///
/// They are the functions loading [`NEEDS_NITRO`] that read the two bytes
/// right after their state byte and never write them, where rustc lays out
/// the flag upvars (builds 2498 to 101209 on every platform). Copies inlined
/// into larger futures keep the flags elsewhere or write them, so they do not
/// qualify.
pub fn reaction_polls(ix: &Index<'_>) -> Found<Vec<ReactionPoll>> {
    let mut polls = ix
        .literal(NEEDS_NITRO)
        .iter()
        .filter_map(|func| reaction_poll(ix, func))
        .collect::<Vec<_>>();
    polls.sort_unstable_by_key(|poll| poll.poll);
    polls.dedup();
    if polls.is_empty() {
        return Err("no reaction future reads its burst flag".into());
    }
    Ok(polls)
}

fn reaction_poll(ix: &Index<'_>, func: &Func<'_>) -> Option<ReactionPoll> {
    let ops = through_future(ix, func.flat_steps(), ix.isa.slot_arg(0)?);
    let state = state_byte(&ops)?;
    let burst = state + 1;
    let reads = |at: isize| {
        ops.iter().any(|op| match *op {
            Op::Load {
                base: FUTURE,
                offset,
                size: size @ (1 | 2),
                ..
            } => (offset..offset + isize::from(size)).contains(&at),
            Op::CmpMem {
                base: FUTURE,
                offset,
                size: 1,
                ..
            }
            | Op::TestMem {
                base: FUTURE,
                offset,
                size: 1,
                ..
            } => offset == at,
            _ => false,
        })
    };
    (reads(burst) && reads(burst + 1) && !writes(&ops, burst..burst + 2)).then_some(ReactionPoll {
        poll: func.start,
        state,
        burst,
    })
}

/// The offset of the state byte a poll reads through its future before any
/// call or branch.
fn state_byte(ops: &[Op]) -> Option<isize> {
    for op in ops.iter().take(STATE_REACH) {
        match *op {
            Op::Load {
                base: FUTURE,
                offset,
                size: 1,
                ..
            } => return Some(offset),
            Op::Call(_) | Op::Jump(_) | Op::Branch(_) | Op::Ret => return None,
            _ => {}
        }
    }
    None
}

/// A base no register has, standing for the future a poll takes.
const FUTURE: Reg = 0xFF;

/// The ops of `steps` seeded with the future arriving in `entry`, each
/// access through a register holding the future made through [`FUTURE`] at the
/// future's offset. Windows spills the future and reloads it into another
/// register before the flags' reads.
fn through_future(ix: &Index<'_>, steps: Vec<Step>, entry: Reg) -> Vec<Op> {
    let steps = seeded_steps(ix, steps, &[(entry, 0)]);
    let mut spills = HashMap::<isize, isize>::new();
    let mut ops = Vec::with_capacity(steps.len());
    flow::walk(ix.isa, &steps, |_, step, regs| {
        let future = |reg: Reg| match regs.get(usize::from(reg)).copied()? {
            Val::Spilled { slot, bias } => spills.get(&slot).map(|by| by + bias),
            value => arg_offset(value),
        };
        let frame = |base: Reg, offset: isize| match regs.get(usize::from(base)).copied()? {
            value @ Val::Stack(at) if arg_offset(value).is_none() => Some(at + offset),
            _ => None,
        };
        let base = match step.op {
            Op::Offset { base, .. }
            | Op::Load { base, .. }
            | Op::LoadIndexed { base, .. }
            | Op::Store { base, .. }
            | Op::LoadPair { base, .. }
            | Op::StorePair { base, .. }
            | Op::CmpMem { base, .. }
            | Op::TestMem { base, .. }
            | Op::Atomic { base, .. } => Some(base),
            _ => None,
        };
        let spilled = match step.op {
            Op::Store {
                value,
                base,
                offset,
                size,
            } => {
                let held = match value {
                    Value::Reg(value) if size == 8 => future(value),
                    _ => None,
                };
                frame(base, offset).map(|slot| vec![(slot, held)])
            }
            Op::StorePair {
                values,
                base,
                offset,
                size,
            } => frame(base, offset).map(|slot| {
                let width = isize::from(size);
                let held = |value| if size == 8 { future(value) } else { None };
                vec![(slot, held(values[0])), (slot + width, held(values[1]))]
            }),
            _ => None,
        };
        ops.push(match base.and_then(|base| Some((base, future(base)?))) {
            Some((base, by)) => step.op.rebased(base, FUTURE, by),
            None => step.op,
        });
        for (slot, held) in spilled.into_iter().flatten() {
            match held {
                Some(by) => spills.insert(slot, by),
                None => spills.remove(&slot),
            };
        }
    });
    ops
}

/// Whether any op stores into `bytes` of the future.
fn writes(ops: &[Op], bytes: std::ops::Range<isize>) -> bool {
    ops.iter().any(|op| {
        let (offset, size) = match *op {
            Op::Store {
                base: FUTURE,
                offset,
                size,
                ..
            } => (offset, isize::from(size)),
            Op::StorePair {
                base: FUTURE,
                offset,
                size,
                ..
            } => (offset, 2 * isize::from(size)),
            _ => return false,
        };
        offset < bytes.end && bytes.start < offset + size
    })
}

/// The literal the picker's Super Reaction toggle passes for its first-use education.
const TOGGLE: &[u8] = b"super_reaction_toggle_education";

/// Where the reaction picker builds its Super Reaction toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BurstToggle {
    /// `fn(out, picker, ..) -> out`, run by each render of the toggle.
    pub model: usize,
    /// The picker's byte: whether the toggle is on.
    pub on: usize,
    /// The byte of `out` holding `on`.
    pub shown: usize,
    /// Another byte of `out` holding `on`, on builds that copy it twice.
    #[serde(default)]
    pub shown_too: Option<usize>,
    /// How `out` says the user has Nitro.
    pub nitro: BurstNitro,
    /// How the hook tells a new picker from one it already met.
    pub picker: BurstPicker,
}

/// Where the toggle's model says the user has Nitro.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BurstNitro {
    /// The byte right after [`BurstToggle::shown`] is 1 (2.0.101652 and earlier).
    Next,
    /// The `u32` of `out` at `offset` is `value`: the upsell's tag, which the model sets to a
    /// constant of its own for Nitro and copies from the picker otherwise (2.0.101989).
    Tag {
        /// Where `out` keeps the tag.
        offset: usize,
        /// The tag for Nitro.
        value: u32,
    },
}

/// How the hook tells a new picker apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BurstPicker {
    /// The picker's own `u64` at this offset, which the model copies into `out`
    /// (2.0.101652 and earlier).
    Id(usize),
    /// `fn(out, ..) -> out`, the picker's constructor: the next toggle render after it is the
    /// new picker's first (2.0.101989).
    New(usize),
}

/// The [`BurstToggle`] of the reaction picker.
///
/// Its model is the one function loading [`TOGGLE`]. It takes the picker as
/// its second argument and copies the picker's toggle byte into the result.
/// Older builds copy the Nitro byte right after it and the picker's id into
/// the same result. Since 2.0.101989 neither is copied: Nitro decides the
/// result's upsell tag, and a new picker is told by its constructor.
pub fn burst_toggle(ix: &Index<'_>) -> Found<BurstToggle> {
    let func = ix.literal(TOGGLE).one("super reaction toggle")?;
    let picker = ix
        .isa
        .arg(1)
        .ok_or("no second argument register on this ISA")?;
    let fields = toggle_fields(&through_future(ix, func.flat_steps(), picker))?;
    crate::locate::entry_hookable(ix, func.start)?;
    let offset = |at: isize| usize::try_from(at).map_err(|_| "a negative offset".to_owned());
    if let Ok((on, shown, id)) = fields.legacy() {
        return Ok(BurstToggle {
            model: func.start,
            on: offset(on)?,
            shown: offset(shown)?,
            shown_too: None,
            nitro: BurstNitro::Next,
            picker: BurstPicker::Id(offset(id)?),
        });
    }
    let (on, shown, shown_too, tag, value) = fields.tagged()?;
    let new = picker_new(ix, &func, on)?;
    crate::locate::entry_hookable(ix, new)?;
    Ok(BurstToggle {
        model: func.start,
        on: offset(on)?,
        shown: offset(shown)?,
        shown_too: shown_too.map(offset).transpose()?,
        nitro: BurstNitro::Tag {
            offset: offset(tag)?,
            value,
        },
        picker: BurstPicker::New(new),
    })
}

/// What a register last took, as the model's ops run in order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    /// A byte read from memory: the picker's, or state such as Nitro.
    Byte,
    /// A constant the model set itself, such as a flag it worked out.
    Constant,
    /// The picker's `u64` at this offset.
    Word(isize),
    /// The picker's `u32` at this offset.
    Dword(isize),
}

/// What the toggle's model copies from the picker into its result.
struct ToggleFields {
    /// `(on, result base, result offset)`: each copy of the picker's toggle byte.
    copies: Vec<(isize, Reg, isize)>,
    /// What each byte of the result took, by `(base, offset)`.
    stored: HashMap<(Reg, isize), Option<Held>>,
    /// `(result base, picker offset)`: each picker `u64` copied into a result.
    words: Vec<(Reg, isize)>,
    /// `(result base, result offset, constant, picker offset)`: each `u32` of a result that
    /// takes a picker `u32` on one path and a constant on another.
    tags: Vec<(Reg, isize, u64, isize)>,
}

/// The ops of the toggle's model with the picker as [`FUTURE`], read once.
fn toggle_fields(ops: &[Op]) -> Found<ToggleFields> {
    let mut held = HashMap::<Reg, Held>::new();
    // The last constant each register took, kept past later loads: the model
    // joins its Nitro and non-Nitro paths in one register before the store.
    let mut constant = HashMap::<Reg, u64>::new();
    let mut bytes = Vec::new();
    let mut fields = ToggleFields {
        copies: Vec::new(),
        stored: HashMap::new(),
        words: Vec::new(),
        tags: Vec::new(),
    };
    for op in ops {
        match *op {
            Op::Load {
                reg,
                base,
                offset,
                size,
            } => match (size, base == FUTURE) {
                (1, from_picker) => {
                    if from_picker {
                        bytes.push((reg, offset));
                    }
                    held.insert(reg, Held::Byte);
                }
                (8, true) => {
                    held.insert(reg, Held::Word(offset));
                }
                (4, true) => {
                    held.insert(reg, Held::Dword(offset));
                }
                _ => {
                    held.remove(&reg);
                }
            },
            Op::Imm { reg, value } => {
                held.insert(reg, Held::Constant);
                constant.insert(reg, value);
            }
            Op::Move { dst, src } => match held.get(&src).copied() {
                Some(value) => {
                    held.insert(dst, value);
                }
                None => {
                    held.remove(&dst);
                }
            },
            Op::Store {
                value: Value::Reg(value),
                base,
                offset,
                size: 1,
            } if base != FUTURE => {
                fields
                    .stored
                    .insert((base, offset), held.get(&value).copied());
                fields.copies.extend(
                    bytes
                        .iter()
                        .filter(|&&(reg, _)| reg == value)
                        .map(|&(_, on)| (on, base, offset)),
                );
            }
            Op::Store {
                value: Value::Reg(value),
                base,
                offset,
                size,
            } if base != FUTURE => match (size, held.get(&value).copied()) {
                (8, Some(Held::Word(id))) => fields.words.push((base, id)),
                (4, Some(Held::Dword(from))) => {
                    if let Some(&tag) = constant.get(&value) {
                        fields.tags.push((base, offset, tag, from));
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    Ok(fields)
}

impl ToggleFields {
    /// `(on, shown, id)` on 2.0.101652 and earlier: the copy of `on` whose
    /// neighbour is a byte the model read (Nitro), and the picker id copied into
    /// the same result.
    fn legacy(&self) -> Found<(isize, isize, isize)> {
        let mut fields = self
            .copies
            .iter()
            .copied()
            .filter(|&(_, base, offset)| {
                self.stored.get(&(base, offset + 1)) == Some(&Some(Held::Byte))
            })
            .collect::<Vec<_>>();
        fields.sort_unstable();
        fields.dedup();
        let (on, base, shown) = crate::one("super reaction toggle byte", &fields)?;
        let mut ids = self
            .words
            .iter()
            .filter(|&&(into, _)| into == base)
            .map(|&(_, id)| id)
            .collect::<Vec<_>>();
        ids.sort_unstable();
        ids.dedup();
        let id = crate::one("picker id copied into the toggle's result", &ids)?;
        Ok((on, shown, id))
    }

    /// `(on, shown, shown_too, tag, value)` on 2.0.101989: every copy of `on`,
    /// all into one result, and the result's upsell tag, a `u32` that takes the
    /// picker's own tag (0 or 1) without Nitro and a constant past those with it.
    fn tagged(&self) -> Found<(isize, isize, Option<isize>, isize, u32)> {
        let mut ons = self
            .copies
            .iter()
            .map(|&(on, base, _)| (on, base))
            .collect::<Vec<_>>();
        ons.sort_unstable();
        ons.dedup();
        let (on, base) = crate::one("super reaction toggle byte", &ons)?;
        let mut shown = self
            .copies
            .iter()
            .map(|&(_, _, offset)| offset)
            .collect::<Vec<_>>();
        shown.sort_unstable();
        shown.dedup();
        let (first, too) = match shown[..] {
            [one] => (one, None),
            [one, two] => (one, Some(two)),
            _ => {
                return Err(format!(
                    "super reaction toggle byte copied {} times",
                    shown.len()
                ));
            }
        };
        let mut tags = self
            .tags
            .iter()
            .filter(|&&(into, _, value, _)| into == base && value > 1)
            .map(|&(_, offset, value, _)| (offset, value))
            .collect::<Vec<_>>();
        tags.sort_unstable();
        tags.dedup();
        let (tag, value) = crate::one("upsell tag set for Nitro", &tags)?;
        let value = u32::try_from(value).map_err(|_| "a tag past u32".to_owned())?;
        Ok((on, first, too, tag, value))
    }
}

/// The picker's constructor: the one function sharing a callee with the
/// toggle's model that ends by copying a whole picker into its result, a block
/// copy just past the toggle byte (the picker's last fields). Linux calls libc's `memcpy` for
/// it, through a GOT slot the file leaves empty, where Windows calls its linked copy.
fn picker_new(ix: &Index<'_>, model: &Func<'_>, on: isize) -> Found<usize> {
    /// A callee with more callers is a shared helper, not the picker's.
    const CALLERS_MOST: usize = 300;
    let size = ix
        .isa
        .arg(2)
        .ok_or("no third argument register on this ISA")?;
    let on = usize::try_from(on).map_err(|_| "a negative offset".to_owned())?;
    let mut callees = model.calls();
    callees.sort_unstable();
    callees.dedup();
    let mut news = Vec::new();
    for callee in callees {
        let sites = ix.call_sites(callee);
        if sites.len() > CALLERS_MOST || ix.is_block_copy(callee) {
            continue;
        }
        for func in ix.funcs(sites).iter() {
            if func.start == model.start {
                continue;
            }
            let mut length = None;
            let copies_picker = func.flat_steps().iter().any(|step| match step.op {
                Op::Imm { reg, value } if reg == size => {
                    length = usize::try_from(value).ok();
                    false
                }
                Op::Call(target) => {
                    let whole = length.is_some_and(|n| on < n && n <= on + 0x10);
                    length = None;
                    whole && ix.is_block_copy(target)
                }
                _ if flow::calls(step) => {
                    let whole = length.is_some_and(|n| on < n && n <= on + 0x10);
                    length = None;
                    whole && calls_import(ix, step)
                }
                _ => false,
            });
            if copies_picker {
                news.push(func.start);
            }
        }
    }
    news.sort_unstable();
    news.dedup();
    crate::one("reaction picker constructor", &news)
}

/// Whether a Linux x86-64 build's `step` is `call [rip + slot]` through a GOT slot holding no code
/// in the file: an import the dynamic linker binds, such as `memcpy`.
fn calls_import(ix: &Index<'_>, step: &Step) -> bool {
    if ix.isa != (Isa::X86_64 { win64: false }) || ix.image.format != crate::image::Format::Elf {
        return false;
    }
    let Some(code) = ix.image.read(step.at, usize::from(step.len)) else {
        return false;
    };
    let insn = iced_x86::Decoder::with_ip(64, code, step.at as u64, 0).decode();
    insn.is_call_near_indirect()
        && insn.is_ip_rel_memory_operand()
        && usize::try_from(insn.ip_rel_memory_address())
            .ok()
            .and_then(|slot| ix.image.read_usize(slot))
            .is_some_and(|callee| !ix.image.is_code(callee))
}

/// The chat pane's source, whose reaction entry starts Discord's own super
/// reaction path.
const PANE_REACTIONS: &str = "chat/pane_reactions.rs";
/// The source of the burst color fetch a super reaction awaits.
const BURST_COLORS: &str = "burst_colors.rs";
/// The entry's arguments: the pane, channel, message, emoji, burst flag,
/// location, add-only flag and window context.
const ENTRY_ARGS: usize = 8;
/// The has-reacted check is a lock and one store query.
const CHECK_MOST: usize = 0x100;

/// Where the chat pane turns a reaction click into Discord's own super
/// reaction path, and how a toggle there asks whether it removes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BurstEntry {
    /// `fn(pane, channel, message, &emoji, burst, location, add_only, cx)`.
    /// With `burst` set it fetches the emoji's burst colors before reacting,
    /// so the local reaction draws with them. With `add_only` clear the pane
    /// task toggles: it removes when [`Self::has_reacted`] says so.
    pub entry: usize,
    /// `fn(client, &(&channel, &message, &emoji, &burst), caller) -> bool`, whether
    /// the user has the reaction of that kind. The pane task asks it right
    /// before it polls the reaction future once, on the same thread.
    pub has_reacted: usize,
}

/// The [`BurstEntry`] of the chat pane whose reaction futures are `polls`.
///
/// The entry is the pane reactions function calling the burst color fetch
/// and taking [`ENTRY_ARGS`]. The check is the only small callee of a pane
/// task polling a reaction future that reads its burst flag through the
/// fourth pointer of its second argument and calls what a callee of the
/// reaction future calls, the store query its already-reacted check shares.
pub fn burst_entry(ix: &Index<'_>, polls: &[ReactionPoll]) -> Found<BurstEntry> {
    let colors = ix.source(BURST_COLORS);
    let pane = ix.source(PANE_REACTIONS);
    let mut entries = pane
        .iter()
        .filter(|func| {
            func.calls()
                .iter()
                .any(|&callee| colors.iter().any(|fetch| fetch.start == callee))
        })
        .filter(|func| {
            crate::locate::stack_arity(ix, func).map_or_else(
                || ix.isa.arg(ENTRY_ARGS - 1).is_some(),
                |args| args == ENTRY_ARGS,
            )
        })
        .map(|func| func.start)
        .collect::<Vec<_>>();
    entries.sort_unstable();
    entries.dedup();
    let entry = crate::one("pane reaction entry", &entries)?;

    let mut queries = Vec::new();
    let mut checks = Vec::new();
    for poll in polls {
        let poll = ix.func(poll.poll)?;
        for check in poll.calls() {
            if let Ok(func) = ix.func(check) {
                queries.extend(func.calls());
            }
        }
        let tasks = poll
            .callers()
            .filter(|task| pane.iter().any(|func| func.start == task.start));
        for task in tasks.iter() {
            checks.extend(task.calls().into_iter().filter(|&callee| {
                callee != poll.start
                    && ix.func(callee).is_ok_and(|func| {
                        func.end - func.start <= CHECK_MOST
                            && reads_burst_arg(ix, &func.steps())
                            && func.calls().iter().any(|query| queries.contains(query))
                    })
            }));
        }
    }
    checks.sort_unstable();
    checks.dedup();
    let has_reacted = crate::one("has-reacted check", &checks)?;
    Ok(BurstEntry { entry, has_reacted })
}

/// Whether `steps` load the channel and message pointers from the first two
/// words of their second argument and the burst byte through its fourth.
fn reads_burst_arg(ix: &Index<'_>, steps: &[Step]) -> bool {
    let Some(args) = ix.isa.arg(1) else {
        return false;
    };
    let word_at = |at: isize| {
        steps.iter().find_map(|step| match step.op {
            Op::Load {
                reg,
                base,
                offset,
                size: 8,
            } if base == args && offset == at => Some(reg),
            Op::LoadPair {
                regs,
                base,
                offset,
                size: 8,
            } if base == args && (offset == at || offset + 8 == at) => {
                Some(regs[usize::from(offset != at)])
            }
            _ => None,
        })
    };
    let (Some(_), Some(_), Some(burst)) = (word_at(0), word_at(8), word_at(0x18)) else {
        return false;
    };
    steps
        .iter()
        .any(|step| matches!(step.op, Op::Load { base, offset: 0, size: 1, .. } if base == burst))
}

#[cfg(all(test, desktop_locators))]
mod picker_new_tests {
    use super::picker_new;
    use crate::{
        Found,
        image::{Format, Segment, test_eh_frame},
        index::{Index, Isa, test_image},
    };

    const TEXT: usize = test_image::BASE;
    const NEW: usize = TEXT + 0x80;
    const HELPER: usize = TEXT + 0x100;
    const GOT: usize = 0x8000;
    const EH: usize = 0xA000;
    /// Where the made-up picker keeps its toggle byte.
    const ON: isize = 0x15A2;

    /// What [`picker_new`] finds in a made-up Linux image: the model and the constructor share a
    /// helper, and the constructor calls through a GOT slot holding `bound` with `size` as the
    /// third argument.
    fn found(size: u32, bound: usize) -> Found<usize> {
        let mut code = vec![0xCC_u8; 0x180];
        let rel = |next: usize, to: usize| (to as i32 - next as i32).to_le_bytes();
        let helper = |at: usize| {
            let mut body = vec![0xE8];
            body.extend(rel(at + 5, HELPER));
            body
        };
        let mut model = helper(TEXT);
        model.push(0xC3);
        code[..model.len()].copy_from_slice(&model);
        // call HELPER; mov edx, size; call [GOT]; ret
        let mut new = helper(NEW);
        new.push(0xBA);
        new.extend(size.to_le_bytes());
        new.extend([0xFF, 0x15]);
        new.extend(rel(NEW + new.len() + 4, GOT));
        new.push(0xC3);
        code[0x80..][..new.len()].copy_from_slice(&new);
        code[0x100] = 0xC3;
        let funcs = [
            (TEXT, TEXT + 0x20, None),
            (NEW, NEW + 0x20, None),
            (HELPER, HELPER + 1, None),
        ];
        let mut image = test_image::image(Format::Elf, code);
        for (addr, bytes) in [
            (GOT, bound.to_le_bytes().to_vec()),
            (EH, test_eh_frame(EH, &funcs)),
        ] {
            image.segments.push(Segment {
                addr,
                bytes: bytes.into(),
                executable: false,
                writable: false,
            });
        }
        image.eh_frame_hdr = Some(EH);
        let ix = Index::new(&image, Isa::X86_64 { win64: false });
        picker_new(&ix, &ix.func(TEXT)?, ON)
    }

    #[test]
    fn a_linux_constructor_copies_the_picker_through_the_got() {
        assert_eq!(found(0x15A8, 0), Ok(NEW));
    }

    #[test]
    fn another_length_or_a_call_into_the_client_is_not_the_copy() {
        assert!(found(0x1508, 0).is_err());
        assert!(found(0x1600, 0).is_err());
        assert!(found(0x15A8, HELPER).is_err());
    }
}

#[cfg(test)]
mod take_tests {
    use super::*;
    use crate::{
        image::Format,
        index::{op, test_image},
    };

    const WIN64: Isa = Isa::X86_64 { win64: true };
    const SYSV: Isa = Isa::X86_64 { win64: false };

    fn count_at(isa: Isa, stores: &[&[u8]]) -> Option<usize> {
        let mut code = stores.concat();
        // `call rel32`, which ends both shapes, to the image's own start.
        let back = i32::try_from(code.len() + 5).unwrap();
        code.push(0xE8);
        code.extend((-back).to_le_bytes());
        let end = test_image::BASE + code.len();
        let format = if isa == WIN64 {
            Format::Pe
        } else {
            Format::Elf
        };
        let image = test_image::image(format, code);
        let steps = op::decode(&image, isa, test_image::BASE, end);
        (0..steps.len()).find_map(|at| take_store(isa, &steps, at))
    }

    #[test]
    fn the_count_behind_a_fresh_iterator_is_the_take() {
        // `mov [rdx], rcx; mov [rdx+8], rcx; mov [rdx+16], rax; mov [rdx+24], r8;
        // mov qword [rdx+32], 3`, as in Canary 2.0.102113.
        let found = count_at(
            WIN64,
            &[
                &[0x48, 0x89, 0x0A],
                &[0x48, 0x89, 0x4A, 0x08],
                &[0x48, 0x89, 0x42, 0x10],
                &[0x4C, 0x89, 0x42, 0x18],
                &[0x48, 0xC7, 0x42, 0x20, 3, 0, 0, 0],
            ],
        );
        assert_eq!(found, Some(test_image::BASE + 3 + 4 * 3 + 4));
    }

    #[test]
    fn the_level_of_a_log_record_is_not_the_take() {
        // `mov qword [rdx], 1; mov [rdx+8], r9; mov qword [rdx+16], 3; mov [rdx+24], rax`, as in
        // Canary 2.0.102113's "call for an ended sign-in" line.
        let found = count_at(
            WIN64,
            &[
                &[0x48, 0xC7, 0x02, 1, 0, 0, 0],
                &[0x4C, 0x89, 0x4A, 0x08],
                &[0x48, 0xC7, 0x42, 0x10, 3, 0, 0, 0],
                &[0x48, 0x89, 0x42, 0x18],
            ],
        );
        assert_eq!(found, None);
    }

    #[test]
    fn a_linux_log_record_is_not_the_take_either() {
        // The same two shapes with `self` in `rsi`: `mov [rsi], rcx; mov [rsi+8], rcx` before the
        // count, and a record's `mov qword [rsi], 1; mov [rsi+8], r9`.
        let count: &[u8] = &[0x48, 0xC7, 0x46, 0x10, 3, 0, 0, 0];
        let fresh: [&[u8]; 3] = [&[0x48, 0x89, 0x0E], &[0x48, 0x89, 0x4E, 0x08], count];
        let record: [&[u8]; 3] = [
            &[0x48, 0xC7, 0x06, 1, 0, 0, 0],
            &[0x4C, 0x89, 0x4E, 0x08],
            count,
        ];
        assert_eq!(count_at(SYSV, &fresh), Some(test_image::BASE + 3 + 4 + 4));
        assert_eq!(count_at(SYSV, &record), None);
    }
}
