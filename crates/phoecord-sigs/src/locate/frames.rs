//! What keeps GPUI presenting every display refresh, for libraries that draw
//! under its frames and animate: Phoenix's damage switch and
//! `gpui::Window::present` with its `needs_present` cell.

use serde::{Deserialize, Serialize};

use crate::{
    Found,
    index::{Func, Index, Isa, Op, Reg, Step, Value, flow},
    locate::mana_theme::scene_draw,
    one,
};

/// Where GPUI decides whether a window draws again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowFrames {
    /// The byte holding Phoenix's `DISCORD_GPUI_DAMAGE` setting (see
    /// [`damage_switch`]).
    pub damage_switch: usize,
    /// `gpui::Window::present(&self)`, which hands the window's last scene to
    /// the renderer again without laying anything out.
    pub present: usize,
    /// Byte offset in `Window` of the `Rc<Cell<bool>>` that `present` clears.
    /// GPUI presents again on its next frame request while it is set.
    pub needs_present: usize,
}

/// rax, rcx, rdx and r8 to r11, which a Win64 call may change.
const WIN64_VOLATILE: u32 = 0b1111_0000_0111;
/// The same plus rsi and rdi for System V.
const SYSV_VOLATILE: u32 = 0b1111_1100_0111;
const RCX: Reg = 1;
const RDX: Reg = 2;
const RSI: Reg = 6;
const RDI: Reg = 7;
/// Where an `Rc`'s value starts, after its strong and weak counts.
const RC_VALUE: isize = 16;

/// Locates [`WindowFrames`], on x86-64 Windows and Linux.
pub fn window_frames(ix: &Index<'_>) -> Found<WindowFrames> {
    let Isa::X86_64 { win64 } = ix.isa else {
        return Err("window frames are located on x86-64 only".to_owned());
    };
    if ix.image.format == crate::image::Format::MachO {
        return Err("window frames are located on Windows and Linux only".to_owned());
    }
    let draw = ix.func(scene_draw(ix)?.draw)?;
    let (present, needs_present) = window_present(ix, &draw, CallConv::of(win64))?;
    Ok(WindowFrames {
        damage_switch: damage_switch(ix)?,
        present,
        needs_present,
    })
}

/// What `gpui::Window::refresh` does, which Phoenix inlines: set the window's
/// `refreshing` flag and mark its invalidator dirty. A draw with `refreshing`
/// set renders every view again, the cached `AnyView`s too, where a plain
/// redraw or `cx.notify()` reuses what a cached view drew last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WindowRefresh {
    /// `WindowInvalidator::set_dirty`, called with the invalidator's `Rc`
    /// (its `RefCell` borrow flag at +0x10, which it takes mutably) and a
    /// bool.
    pub set_dirty: usize,
    /// Byte offset in `Window` of the invalidator's `Rc`.
    pub invalidator: usize,
    /// Byte offset in `Window` of `refreshing: bool`.
    pub refreshing: usize,
    /// Whether `set_dirty` takes the address of the window's field holding the `Rc` rather than
    /// the `Rc` itself (Canary 2.0.102037: `WindowInvalidator::set_dirty(&self, bool)` called
    /// with `&window.invalidator`).
    #[serde(default)]
    pub by_ref: bool,
}

/// How far apart the steps of the inlined `Window::refresh` may be.
const REFRESH_REACH: usize = 12;
/// How far after `refreshing = false` the end of `Window::draw` reads the
/// invalidator.
const CLEAR_REACH: usize = 6;
/// How many direct calls before `present` may be `Window::draw`. Up to Stable
/// 2.0.101652 it is the last one. Canary 2.0.101722 runs another step with the
/// window and the app in between, inlined with four calls of its own; Canary
/// 2.0.101828 calls it as one function. Only the draw clears `refreshing` and
/// then reads the invalidator, so a wider window finds nothing else.
const DRAW_CALLS: usize = 8;
/// Where an `Rc<RefCell<_>>`'s borrow flag sits, after the two counts.
const RC_BORROW: isize = 16;

/// Locates [`WindowRefresh`], on x86-64 Windows and Linux.
///
/// The window's frame closure (the caller of `Window::present`) refreshes the
/// window when the platform asks for a forced render, then calls
/// `Window::draw` and `present`: `refresh` is inlined there as a load of the
/// invalidator's `Rc` from `self`, a store of 1 to a byte of `self`, and a
/// call with that `Rc` and 1. `Window::draw`, one of the last [`DRAW_CALLS`]
/// calls before `present`, ends by clearing the same byte and reading the same
/// invalidator (`self.refreshing = false; self.invalidator.set_phase(None)`),
/// and the callee takes the `RefCell` mutably first; all three must hold.
pub fn window_refresh(ix: &Index<'_>) -> Found<WindowRefresh> {
    let Isa::X86_64 { win64 } = ix.isa else {
        return Err("the window refresh is located on x86-64 only".to_owned());
    };
    if ix.image.format == crate::image::Format::MachO {
        return Err("the window refresh is located on Windows and Linux only".to_owned());
    }
    let conv = CallConv::of(win64);
    let draw = ix.func(scene_draw(ix)?.draw)?;
    let (present, _) = window_present(ix, &draw, conv)?;
    let mut found = Vec::new();
    for caller in ix.func(present)?.callers().iter() {
        let steps = caller.steps();
        let Some(at) = steps
            .iter()
            .position(|step| matches!(step.op, Op::Call(t) | Op::Jump(t) if t == present))
        else {
            continue;
        };
        let near = calls_before(&steps[..at], DRAW_CALLS);
        let draws = near
            .iter()
            .filter_map(|&target| Some(ix.func(target).ok()?.steps()))
            .collect::<Vec<_>>();
        // Canary 2.0.102037 calls `Window::draw` from a step of its own (which refreshes the
        // window again when the draw asks for it), so the draw is one call further.
        let deeper = || {
            near.iter()
                .filter_map(|&target| ix.func(target).ok())
                .flat_map(|step| step.calls())
                .filter_map(|target| Some(ix.func(target).ok()?.steps()))
                .collect::<Vec<_>>()
        };
        for refresh in inlined_refreshes(&steps[..at], conv) {
            let takes_borrow = ix.func(refresh.set_dirty).is_ok_and(|f| {
                let head = f.head(16);
                if refresh.by_ref {
                    borrows_mutably_through(&head, conv.this)
                } else {
                    borrows_mutably(&head, conv.this)
                }
            });
            let draws_it =
                |draws: &[Vec<Step>]| draws.iter().any(|draw| clears_refreshing(draw, refresh));
            if takes_borrow && (draws_it(&draws) || draws_it(&deeper())) {
                found.push(refresh);
            }
        }
    }
    crate::only(found, "Window::refresh")
}

/// The targets of the last `count` direct calls in `steps`, the nearest first.
fn calls_before(steps: &[Step], count: usize) -> Vec<usize> {
    steps
        .iter()
        .rev()
        .filter_map(|step| match step.op {
            Op::Call(target) => Some(target),
            _ => None,
        })
        .take(count)
        .collect()
}

/// Each inlined `Window::refresh` in `steps`: `inv = [w + invalidator]`,
/// `[w + refreshing] = 1` (one byte), then a call with `inv` in the first
/// argument and 1 in the second, neither changed on the way. Where no load of
/// the `Rc` stays in a register up to the store, `inv = &w.invalidator` taken
/// the same way, [`WindowRefresh::by_ref`] (Canary 2.0.102037).
fn inlined_refreshes(steps: &[Step], conv: CallConv) -> Vec<WindowRefresh> {
    let mut found = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        let Op::Store {
            value: Value::Imm(1),
            base: window,
            offset: refreshing,
            size: 1,
        } = step.op
        else {
            continue;
        };
        // The invalidator's `Rc`, loaded from the same base before the store.
        let back = &steps[i.saturating_sub(REFRESH_REACH)..i];
        let taken = |by_ref: bool| {
            back.iter().enumerate().rev().find_map(|(j, s)| {
                let (reg, offset) = match s.op {
                    Op::Load {
                        reg,
                        base,
                        offset,
                        size: 8,
                    } if !by_ref && base == window => (reg, offset),
                    Op::Offset { reg, base, offset } if by_ref && base == window => (reg, offset),
                    _ => return None,
                };
                if reg == window || offset == refreshing {
                    return None;
                }
                let after = &back[j + 1..];
                let kept = after
                    .iter()
                    .all(|t| t.writes & (1 << reg | 1 << window) == 0);
                kept.then_some((reg, offset, by_ref))
            })
        };
        for (inv, invalidator, by_ref) in [taken(false), taken(true)].into_iter().flatten() {
            if let Some(refresh) =
                refresh_call(steps, i, back, conv, (inv, invalidator, refreshing, by_ref))
            {
                found.push(refresh);
                break;
            }
        }
    }
    found
}

/// The refresh whose `set_dirty` call follows the store of `refreshing` at `steps[i]`, with
/// `inv` (the invalidator's `Rc`, or its field's address when `by_ref`) still in the first
/// argument and 1 in the second.
fn refresh_call(
    steps: &[Step],
    i: usize,
    back: &[Step],
    conv: CallConv,
    (inv, invalidator, refreshing, by_ref): (Reg, isize, isize, bool),
) -> Option<WindowRefresh> {
    let (Ok(invalidator), Ok(refreshing)) =
        (usize::try_from(invalidator), usize::try_from(refreshing))
    else {
        return None;
    };
    // Up to the call: the `Rc` reaches the first argument, 1 the second.
    let mut holders = 1u32 << inv;
    let mut one = back
        .iter()
        .rev()
        .find(|t| t.writes & 1 << conv.second != 0)
        .is_some_and(|t| matches!(t.op, Op::Imm { reg, value: 1 } if reg == conv.second));
    for next in steps.iter().skip(i + 1).take(REFRESH_REACH) {
        if let Op::Call(set_dirty) = next.op {
            return (holders & 1 << conv.this != 0 && one).then_some(WindowRefresh {
                set_dirty,
                invalidator,
                refreshing,
                by_ref,
            });
        }
        if flow::calls(next) {
            return None;
        }
        let mut kept = holders & !next.writes;
        if let Op::Move { dst, src } = next.op
            && holders & 1 << src != 0
        {
            kept |= 1 << dst;
        }
        holders = kept;
        if next.writes & 1 << conv.second != 0 {
            one = matches!(next.op, Op::Imm { reg, value: 1 } if reg == conv.second);
        }
    }
    None
}

/// Whether `steps` (`Window::draw`) clear `refreshing` as a byte and read the
/// invalidator from the same base right after: the end of a draw.
fn clears_refreshing(steps: &[Step], refresh: WindowRefresh) -> bool {
    let (Ok(refreshing), Ok(invalidator)) = (
        isize::try_from(refresh.refreshing),
        isize::try_from(refresh.invalidator),
    ) else {
        return false;
    };
    steps.iter().enumerate().any(|(i, step)| {
        let Op::Store {
            value: Value::Imm(0),
            base,
            offset,
            size: 1,
        } = step.op
        else {
            return false;
        };
        offset == refreshing
            && steps.iter().skip(i + 1).take(CLEAR_REACH).any(|next| {
                matches!(next.op, Op::Load { base: b, offset: o, size: 8, .. }
                    if b == base && o == invalidator)
            })
    })
}

/// Whether `head` checks that the `RefCell` behind the `Rc` in `this` is not
/// borrowed (`cmp qword [this + 0x10], 0`), as `borrow_mut` does first.
fn borrows_mutably(head: &[Step], this: Reg) -> bool {
    head.iter().any(|step| {
        matches!(
            step.op,
            Op::CmpMem {
                base,
                offset: RC_BORROW,
                size: 8,
                value: 0,
            } if base == this
        )
    })
}

/// Whether `head` loads the `Rc` behind the reference in `this` and checks that its `RefCell` is
/// not borrowed (`mov r, [this]; cmp qword [r + 0x10], 0`): `set_dirty(&self, _)`.
fn borrows_mutably_through(head: &[Step], this: Reg) -> bool {
    let mut rc = None::<Reg>;
    for step in head {
        match step.op {
            Op::CmpMem {
                base,
                offset: RC_BORROW,
                size: 8,
                value: 0,
            } if Some(base) == rc => return true,
            Op::Load {
                reg,
                base,
                offset: 0,
                size: 8,
            } if base == this => rc = Some(reg),
            _ if rc.is_some_and(|reg| step.writes & 1 << reg != 0) => rc = None,
            _ => {}
        }
        if step.writes & 1 << this != 0 && rc.is_none() {
            return false;
        }
    }
    false
}

/// The registers `Window::present` gets `self` and passes a field in, and
/// those a call may change.
#[derive(Clone, Copy)]
struct CallConv {
    this: Reg,
    second: Reg,
    volatile: u32,
}

impl CallConv {
    const fn of(win64: bool) -> Self {
        if win64 {
            Self {
                this: RCX,
                second: RDX,
                volatile: WIN64_VOLATILE,
            }
        } else {
            Self {
                this: RDI,
                second: RSI,
                volatile: SYSV_VOLATILE,
            }
        }
    }
}

/// The byte where Phoenix keeps its `DISCORD_GPUI_DAMAGE` variable once read:
/// 0 until then, 1 for `off`, 2 for on and 3 for `verify`. With damage
/// tracking on, GPUI redraws only what changed and skips frames where nothing
/// did; `off` redraws every frame in full. The function reading the variable
/// loads that byte and no other global, and touches it only as a byte.
fn damage_switch(ix: &Index<'_>) -> Found<usize> {
    use iced_x86::{Decoder, DecoderOptions};

    let reader = ix
        .literal(b"DISCORD_GPUI_DAMAGE")
        .one("damage switch reader")?;
    let steps = reader.steps();
    let mut globals = steps
        .iter()
        .filter_map(|step| match step.op {
            Op::Global {
                target,
                store: false,
            } => Some(target),
            _ => None,
        })
        .collect::<Vec<_>>();
    globals.sort_unstable();
    globals.dedup();
    let switch = one("damage switch", &globals)?;
    // The draw hook writes it as a `u8`.
    let byte = |step: &Step| {
        ix.image
            .read(step.at, usize::from(step.len))
            .is_some_and(|code| {
                let access =
                    Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
                access.memory_size().size() == 1
            })
    };
    let wide = steps.iter().any(|step| {
        matches!(step.op, Op::Global { target, .. } if target == switch) && !byte(step)
    });
    if wide {
        return Err(format!(
            "the damage switch at {switch:#x} isn't accessed as a byte"
        ));
    }
    Ok(switch)
}

/// `Window::present` reaches the renderer `draw` through `dyn PlatformWindow`:
/// the window's `draw` method calls the function that calls `draw` on
/// Windows, and a few more on Linux, where the X11 and Wayland windows go
/// through Discord's own renderer layers first. `present` is the function
/// that loads that method from a vtable, with the scene in the second
/// argument, and then clears a `Cell<bool>` behind a field of the window,
/// which is `needs_present`.
fn window_present(ix: &Index<'_>, draw: &Func<'_>, conv: CallConv) -> Found<(usize, usize)> {
    /// How far above `draw` the window's method may be.
    const LEVELS: usize = 4;
    let mut up = Vec::new();
    let mut level = draw.callers();
    for _ in 0..LEVELS {
        up.extend(level.iter().map(|func| func.start));
        level = level.callers();
    }
    let slots = vtable_slots(ix, up);
    if slots.is_empty() {
        return Err("no vtable holds a method that reaches the renderer draw".to_owned());
    }
    let found = presents(ix, &slots, conv, Cleared::False);
    if !found.is_empty() {
        return one("Window::present", &found);
    }
    // Canary 2.0.102037 sets the cell to a flag of the window instead of clearing it.
    one("Window::present", &presents(ix, &slots, conv, Cleared::Set))
}

/// What `Window::present` writes into its `Rc<Cell<bool>>` after drawing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cleared {
    /// `false`, up to Stable 2.0.101989.
    False,
    /// A byte held in a register: a flag of the window (Canary 2.0.102037).
    Set,
}

impl Cleared {
    /// Whether `value` is what this writes.
    const fn takes(self, value: Value) -> bool {
        match self {
            Self::False => matches!(value, Value::Imm(0)),
            Self::Set => matches!(value, Value::Reg(_)),
        }
    }
}

/// The offsets in their vtables of the methods starting at `starts`.
fn vtable_slots(ix: &Index<'_>, starts: impl IntoIterator<Item = usize>) -> Vec<isize> {
    let mut slots = starts
        .into_iter()
        .flat_map(|start| ix.image.pointers_to(start))
        .filter_map(|slot| vtable_offset(ix, slot))
        .collect::<Vec<_>>();
    slots.sort_unstable();
    slots.dedup();
    slots
}

/// The vtable offset `step` reads a method from: a load the call then goes
/// through, as on Windows, or `call [reg + slot]` itself, as on Linux.
fn slot_call(ix: &Index<'_>, step: &Step) -> Option<isize> {
    use iced_x86::{Decoder, DecoderOptions, FlowControl, OpKind, Register};

    if let Some(slot) = loaded_slot(step) {
        return Some(slot);
    }
    if step.op != Op::Other || !flow::calls(step) {
        return None;
    }
    let code = ix.image.read(step.at, usize::from(step.len))?;
    let call = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
    let through_field = call.flow_control() == FlowControl::IndirectCall
        && call.op0_kind() == OpKind::Memory
        && call.memory_base() != Register::None
        && call.memory_base() != Register::RIP
        && call.memory_index() == Register::None;
    if !through_field {
        return None;
    }
    isize::try_from(call.memory_displacement64().cast_signed()).ok()
}

/// The offset of an 8-byte load, the vtable slot when a call follows.
const fn loaded_slot(step: &Step) -> Option<isize> {
    match step.op {
        Op::Load {
            offset, size: 8, ..
        } => Some(offset),
        _ => None,
    }
}

/// Functions that call a `slots` method with a field of `self` and then
/// clear (or, with [`Cleared::Set`], set) an `Rc<Cell<bool>>` field, with that field's offset.
fn presents(
    ix: &Index<'_>,
    slots: &[isize],
    conv: CallConv,
    cleared: Cleared,
) -> Vec<(usize, usize)> {
    // Build 2498 clears `needs_present` about 80 steps in.
    const HEAD: usize = 128;
    let shaped = |head: &[Step]| {
        head.iter()
            .any(|step| slot_call(ix, step).is_some_and(|slot| slots.contains(&slot)))
            && head.iter().any(|step| {
                matches!(
                    step.op,
                    Op::Store {
                        value,
                        offset: RC_VALUE,
                        size: 1,
                        ..
                    } if cleared.takes(value)
                )
            })
    };
    let mut found = ix
        .heads(HEAD, shaped)
        .iter()
        .filter_map(|func| {
            let needs_present = cleared_cell(&func.steps(), slots, conv, cleared, |step| {
                slot_call(ix, step)
            })?;
            Some((func.start, needs_present))
        })
        .collect::<Vec<_>>();
    found.sort_unstable();
    found.dedup();
    found
}

/// The field of `self` holding the `Rc<Cell<bool>>` that `steps` set to
/// false after calling a `slots` method with a field of `self` still in its
/// second argument. The call goes through the slot itself or through the
/// register the slot was loaded into.
fn cleared_cell(
    steps: &[Step],
    slots: &[isize],
    conv: CallConv,
    cleared: Cleared,
    slot_of: impl Fn(&Step) -> Option<isize>,
) -> Option<usize> {
    let mut holders = 1u32 << conv.this;
    let mut argument = false;
    // The register holding a `slots` method, until it is written.
    let mut method = None::<Reg>;
    let mut called = false;
    // The field of `self` each register was loaded from.
    let mut fields = [None::<isize>; 16];
    for step in steps {
        let held = |reg: Reg| holders & 1 << reg != 0;
        let calls = flow::calls(step);
        let slot = slot_of(step).is_some_and(|slot| slots.contains(&slot));
        called |= calls && argument && (slot || method.is_some());
        let method_in = match step.op {
            Op::Load { reg, .. } if slot => Some(reg),
            _ => None,
        };
        let mut passes = false;
        let mut loaded = None;
        match step.op {
            Op::Offset { reg, base, .. } if reg == conv.second && held(base) => passes = true,
            Op::Load {
                reg,
                base,
                offset,
                size: 8,
            } if called && held(base) => loaded = Some((reg, offset)),
            Op::Store {
                value,
                base,
                offset: RC_VALUE,
                size: 1,
            } if called && cleared.takes(value) => {
                if let Some(field) = fields.get(usize::from(base)).copied().flatten() {
                    return usize::try_from(field).ok();
                }
            }
            _ => {}
        }
        let clobbered = step.writes | if calls { conv.volatile } else { 0 };
        for (reg, field) in fields.iter_mut().enumerate() {
            if clobbered & 1 << reg != 0 {
                *field = None;
            }
        }
        argument = passes || (argument && clobbered & 1 << conv.second == 0);
        if method.is_some_and(|reg| clobbered & 1 << reg != 0) {
            method = None;
        }
        method = method_in.or(method);
        if let Some((reg, offset)) = loaded
            && let Some(field) = fields.get_mut(usize::from(reg))
        {
            *field = Some(offset);
        }
        let mut next = holders & !clobbered;
        if let Op::Move { dst, src } = step.op
            && held(src)
        {
            next |= 1 << dst;
        }
        holders = next;
    }
    None
}

/// Offset of `slot` in the Rust vtable holding it: the distance to its
/// `[drop, size, align]` header. Between the two sit methods, nulls for those
/// a trait object can't call and the vtables of supertraits, none of which is
/// an alignment. So going back from `slot`, the first word that could be one
/// ends the only possible header, and a word that is neither means `slot`
/// isn't in a vtable.
fn vtable_offset(ix: &Index<'_>, slot: usize) -> Option<isize> {
    const WORDS: usize = 256;
    let image = &ix.image;
    let entry =
        |word: usize| word == 0 || image.segments.iter().any(|segment| segment.contains(word));
    let mut start = None;
    for back in 1..WORDS {
        let word = image.read_usize(slot.checked_sub(back * 8)?)?;
        if word.is_power_of_two() && word <= 64 {
            start = slot.checked_sub((back + 2) * 8);
            break;
        }
        if !entry(word) {
            return None;
        }
    }
    let start = start?;
    let size = image.read_usize(start + 8)?;
    let header = size < 1 << 20
        && image
            .read_usize(start)
            .is_some_and(|drop| image.is_code(drop));
    header.then(|| isize::try_from(slot - start).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Native;

    const RAX: Reg = 0;
    const RBX: Reg = 3;
    const R8: Reg = 8;

    const fn step(op: Op, writes: u32) -> Step {
        Step {
            at: 0,
            len: 1,
            op,
            writeback: None,
            writes,
            native: Native::X86(iced_x86::Mnemonic::Nop),
        }
    }

    const fn load(reg: Reg, base: Reg, offset: isize) -> Step {
        step(
            Op::Load {
                reg,
                base,
                offset,
                size: 8,
            },
            1 << reg,
        )
    }

    const fn call() -> Step {
        Step {
            native: Native::X86(iced_x86::Mnemonic::Call),
            ..step(Op::Other, 1 << RAX)
        }
    }
    const PRESENT_SLOT: isize = 0x28;

    fn present_steps() -> Vec<Step> {
        vec![
            step(Op::Move { dst: RBX, src: RCX }, 1 << RBX),
            step(
                Op::Offset {
                    reg: RDX,
                    base: RBX,
                    offset: 0x100,
                },
                1 << RDX,
            ),
            load(RAX, R8, PRESENT_SLOT),
            call(),
            load(RSI, RBX, 0x2F0),
            step(
                Op::Store {
                    value: Value::Imm(0),
                    base: RSI,
                    offset: RC_VALUE,
                    size: 1,
                },
                0,
            ),
        ]
    }

    #[test]
    fn finds_the_cell_present_clears_after_drawing() {
        let win64 = CallConv::of(true);
        let steps = present_steps();
        assert_eq!(
            cleared_cell(&steps, &[PRESENT_SLOT], win64, Cleared::False, loaded_slot),
            Some(0x2F0)
        );
        assert_eq!(
            cleared_cell(
                &steps,
                &[PRESENT_SLOT + 8],
                win64,
                Cleared::False,
                loaded_slot
            ),
            None
        );
    }

    const SET_DIRTY: usize = 0x5000;
    const INVALIDATOR: isize = 0x37A8;
    const REFRESHING: isize = 0x4146;

    /// The frame closure's inlined `Window::refresh`, as on Stable 2.0.101321.
    fn refresh_steps() -> Vec<Step> {
        vec![
            load(RCX, RBX, INVALIDATOR),
            step(
                Op::Imm {
                    reg: RAX,
                    value: 0x7FFF_FFFF_FFFF_FFFF,
                },
                1 << RAX,
            ),
            step(Op::Other, 0),
            step(Op::Branch(0x9000), 0),
            step(
                Op::Load {
                    reg: RAX,
                    base: RCX,
                    offset: 0x70,
                    size: 1,
                },
                1 << RAX,
            ),
            step(Op::Other, 1 << RAX),
            step(Op::Branch(0x9000), 0),
            step(
                Op::Store {
                    value: Value::Imm(1),
                    base: RBX,
                    offset: REFRESHING,
                    size: 1,
                },
                0,
            ),
            step(Op::Imm { reg: RDX, value: 1 }, 1 << RDX),
            Step {
                native: Native::X86(iced_x86::Mnemonic::Call),
                ..step(Op::Call(SET_DIRTY), 1 << RAX)
            },
        ]
    }

    #[test]
    fn finds_the_inlined_refresh_of_the_frame_closure() {
        let found = inlined_refreshes(&refresh_steps(), CallConv::of(true));
        assert_eq!(
            found,
            [WindowRefresh {
                set_dirty: SET_DIRTY,
                invalidator: 0x37A8,
                refreshing: 0x4146,
                by_ref: false,
            }]
        );
    }

    #[test]
    fn a_refresh_needs_the_invalidator_and_true_in_the_call() {
        let win64 = CallConv::of(true);
        let mut cleared = refresh_steps();
        cleared[8] = step(Op::Imm { reg: RDX, value: 0 }, 1 << RDX);
        assert!(inlined_refreshes(&cleared, win64).is_empty());
        let mut overwritten = refresh_steps();
        overwritten.insert(8, load(RCX, RBX, 0x10));
        assert!(inlined_refreshes(&overwritten, win64).is_empty());
        let mut other_base = refresh_steps();
        other_base[0] = load(RCX, R8, INVALIDATOR);
        assert!(inlined_refreshes(&other_base, win64).is_empty());
    }

    #[test]
    fn the_draw_clears_refreshing_and_then_reads_the_invalidator() {
        let refresh = WindowRefresh {
            set_dirty: SET_DIRTY,
            invalidator: 0x37A8,
            refreshing: 0x4146,
            by_ref: false,
        };
        let clear = |offset| {
            step(
                Op::Store {
                    value: Value::Imm(0),
                    base: RSI,
                    offset,
                    size: 1,
                },
                0,
            )
        };
        let end = [clear(REFRESHING), load(RAX, RSI, INVALIDATOR)];
        assert!(clears_refreshing(&end, refresh));
        let elsewhere = [clear(REFRESHING + 1), load(RAX, RSI, INVALIDATOR)];
        assert!(!clears_refreshing(&elsewhere, refresh));
        let unread = [clear(REFRESHING), load(RAX, RSI, 0x10)];
        assert!(!clears_refreshing(&unread, refresh));
    }

    #[test]
    fn the_draw_may_be_followed_by_one_more_call() {
        let direct = |target| step(Op::Call(target), 1 << RAX);
        let steps = [
            direct(SET_DIRTY),
            direct(0x6000),
            step(Op::Move { dst: RCX, src: RBX }, 1 << RCX),
            direct(0x7000),
        ];
        assert_eq!(calls_before(&steps, 2), [0x7000, 0x6000]);
        assert_eq!(
            calls_before(&steps, DRAW_CALLS),
            [0x7000, 0x6000, SET_DIRTY]
        );
        assert_eq!(calls_before(&steps[..2], 1), [0x6000]);
        assert!(calls_before(&steps[2..3], DRAW_CALLS).is_empty());
    }

    #[test]
    fn set_dirty_takes_the_cell_mutably_first() {
        let check = |base| {
            step(
                Op::CmpMem {
                    base,
                    offset: RC_BORROW,
                    size: 8,
                    value: 0,
                },
                0,
            )
        };
        assert!(borrows_mutably(&[check(RCX)], RCX));
        assert!(!borrows_mutably(&[check(RDX)], RCX));
    }

    /// Canary 2.0.102037's frame closure: the `Rc` is loaded for a check and then overwritten,
    /// and `set_dirty` gets the field's address.
    fn by_ref_refresh_steps() -> Vec<Step> {
        let mut steps = refresh_steps();
        steps[0] = load(RAX, RBX, INVALIDATOR);
        steps[4] = step(
            Op::Load {
                reg: RAX,
                base: RAX,
                offset: 0x70,
                size: 1,
            },
            1 << RAX,
        );
        steps.insert(
            7,
            step(
                Op::Offset {
                    reg: RCX,
                    base: RBX,
                    offset: INVALIDATOR,
                },
                1 << RCX,
            ),
        );
        steps
    }

    #[test]
    fn a_refresh_may_pass_the_invalidator_field_by_reference() {
        let found = inlined_refreshes(&by_ref_refresh_steps(), CallConv::of(true));
        assert_eq!(
            found,
            [WindowRefresh {
                set_dirty: SET_DIRTY,
                invalidator: 0x37A8,
                refreshing: 0x4146,
                by_ref: true,
            }]
        );
        // The load route still wins where the `Rc` itself reaches the call.
        assert!(!inlined_refreshes(&refresh_steps(), CallConv::of(true))[0].by_ref);
    }

    #[test]
    fn set_dirty_by_reference_loads_the_rc_and_takes_its_cell() {
        let check = step(
            Op::CmpMem {
                base: R8,
                offset: RC_BORROW,
                size: 8,
                value: 0,
            },
            0,
        );
        assert!(borrows_mutably_through(&[load(R8, RCX, 0), check], RCX));
        assert!(!borrows_mutably_through(&[load(R8, RDX, 0), check], RCX));
        assert!(!borrows_mutably_through(&[load(R8, RCX, 8), check], RCX));
        assert!(!borrows_mutably_through(
            &[load(R8, RCX, 0), step(Op::Other, 1 << R8), check],
            RCX
        ));
    }

    #[test]
    fn present_calls_the_method_with_the_argument_still_in_place() {
        let win64 = CallConv::of(true);
        let mut uncalled = present_steps();
        uncalled.remove(3);
        assert_eq!(
            cleared_cell(
                &uncalled,
                &[PRESENT_SLOT],
                win64,
                Cleared::False,
                loaded_slot
            ),
            None
        );
        let mut overwritten = present_steps();
        overwritten.insert(3, load(RDX, R8, 0));
        assert_eq!(
            cleared_cell(
                &overwritten,
                &[PRESENT_SLOT],
                win64,
                Cleared::False,
                loaded_slot
            ),
            None
        );
    }
}
