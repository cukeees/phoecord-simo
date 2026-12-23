//! Field offsets from the `Debug` impls 2.0.x derives where earlier builds
//! derived `Serialize`.
//!
//! Such a `fmt(&&T, f)` names the type and every field in one string,
//! `"Type a b c"`, whose length goes in the third argument, and hands the
//! formatter an array of `(&field, &dyn Debug vtable)` pairs in the fourth,
//! one per name and in the same order. The last field's address goes through
//! a frame slot of its own (`&&field`).

use std::collections::HashMap;

use crate::{
    Found,
    index::{Func, Index, Op, Reg, Value, flow::Val},
    locate,
};

/// One field: its name, offset and `Debug` vtable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub offset: usize,
    pub vtable: usize,
}

/// What one frame slot of the pair array holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Field(isize),
    Vtable(usize),
    Frame(isize),
}

/// The fields of `type_name` from the `Debug` that names them, which has each
/// of `required`. Copies in several crates must agree.
pub fn fields(ix: &Index<'_>, type_name: &[u8], required: &[&str]) -> Found<Vec<Field>> {
    let mut found = Vec::new();
    let mut prefix = type_name.to_vec();
    prefix.push(b' ');
    for hit in ix.text(&prefix) {
        for func in ix.loaders(hit..hit + 1).iter() {
            if let Some(fields) = decode(ix, func, hit)
                && required
                    .iter()
                    .all(|name| fields.iter().any(|field| field.name == *name))
            {
                found.push((func.start, fields));
            }
        }
    }
    // Each codegen unit has its own copy, with its own vtables.
    let mut found = found
        .into_iter()
        .map(|(_, fields)| fields)
        .collect::<Vec<_>>();
    let layout = |fields: &[Field]| {
        fields
            .iter()
            .map(|field| (field.name.clone(), field.offset))
            .collect::<Vec<_>>()
    };
    found.dedup_by(|a, b| layout(a) == layout(b));
    match <[_; 1]>::try_from(found) {
        Ok([fields]) => Ok(fields),
        Err(found) => Err(format!(
            "{} {} Debug field lists",
            found.len(),
            String::from_utf8_lossy(type_name)
        )),
    }
}

/// The offset of field `name` in `fields`.
pub fn offset(fields: &[Field], name: &str) -> Found<usize> {
    fields
        .iter()
        .find(|field| field.name == name)
        .map(|field| field.offset)
        .ok_or_else(|| format!("no Debug field {name}"))
}

/// The `fmt` function `fields` format `name` with: the vtable's fourth word,
/// after `drop`, size and alignment. Copies of one vtable share it.
pub fn formatter(ix: &Index<'_>, fields: &[Field], name: &str) -> Found<usize> {
    let vtable = fields
        .iter()
        .find(|field| field.name == name)
        .map(|field| field.vtable)
        .ok_or_else(|| format!("no Debug field {name}"))?;
    ix.image
        .read(vtable + 24, 8)
        .and_then(|word| usize::try_from(u64::from_le_bytes(word.try_into().ok()?)).ok())
        .ok_or_else(|| format!("the Debug vtable of {name} is unreadable"))
}

fn decode(ix: &Index<'_>, func: &Func<'_>, names_at: usize) -> Option<Vec<Field>> {
    let (this, len_reg, array_reg) = (ix.isa.arg(0)?, ix.isa.arg(2)?, ix.isa.arg(3)?);
    let steps = func.steps();
    let regs = locate::regs_of(ix, &steps);
    // `self` is `&&T`: the register loaded through the first argument holds
    // the value's address, offset 0.
    let mut held = HashMap::<Reg, isize>::new();
    let mut slots = HashMap::<isize, Slot>::new();
    let mut names = None;
    for (at, step) in steps.iter().enumerate() {
        let frame = |reg: Reg| match regs[at][usize::from(reg)] {
            Val::Stack(offset) => Some(offset),
            _ => None,
        };
        match step.op {
            Op::Addr { target, .. } if target == names_at => names = Some(at),
            Op::Store {
                value: Value::Reg(value),
                base,
                offset,
                size: 8,
            } => {
                if let Some(slot) = frame(base).map(|base| base + offset) {
                    let what = if let Some(&field) = held.get(&value) {
                        Some(Slot::Field(field))
                    } else {
                        match regs[at][usize::from(value)] {
                            Val::Addr(addr) => Some(Slot::Vtable(addr)),
                            Val::Stack(offset) => Some(Slot::Frame(offset)),
                            _ => None,
                        }
                    };
                    if let Some(what) = what {
                        slots.insert(slot, what);
                    }
                }
            }
            Op::Call(_) => {
                let start = names?;
                let len = steps[start..at]
                    .iter()
                    .rev()
                    .find_map(|step| match step.op {
                        Op::Imm { reg, value } if reg == len_reg => usize::try_from(value).ok(),
                        _ => None,
                    })?;
                let array = frame(array_reg)?;
                return pairs(ix, names_at, len, array, &slots);
            }
            _ => {}
        }
        // What this step leaves in the registers it writes.
        let derived = match step.op {
            Op::Load {
                reg,
                base,
                offset: 0,
                size: 8,
            } if base == this && at < 8 => Some((reg, 0)),
            Op::Offset { reg, base, offset } => held.get(&base).map(|&b| (reg, b + offset)),
            Op::Move { dst, src } => held.get(&src).map(|&b| (dst, b)),
            _ => None,
        };
        for reg in 0..32 {
            if step.writes & 1 << reg != 0 {
                held.remove(&reg);
            }
        }
        if let Some((reg, offset)) = derived {
            held.insert(reg, offset);
        }
    }
    None
}

fn pairs(
    ix: &Index<'_>,
    names_at: usize,
    len: usize,
    array: isize,
    slots: &HashMap<isize, Slot>,
) -> Option<Vec<Field>> {
    let text = std::str::from_utf8(ix.image.read(names_at, len)?).ok()?;
    let names = text.split(' ').skip(1).collect::<Vec<_>>();
    let mut fields = Vec::with_capacity(names.len());
    for (index, name) in names.into_iter().enumerate() {
        let at = array + 16 * isize::try_from(index).ok()?;
        let offset = match *slots.get(&at)? {
            Slot::Field(offset) => offset,
            Slot::Frame(slot) => match *slots.get(&slot)? {
                Slot::Field(offset) => offset,
                _ => return None,
            },
            Slot::Vtable(_) => return None,
        };
        let Slot::Vtable(vtable) = *slots.get(&(at + 8))? else {
            return None;
        };
        fields.push(Field {
            name: name.to_owned(),
            offset: usize::try_from(offset).ok()?,
            vtable,
        });
    }
    Some(fields)
}

/// The discriminant of variant `name` of a unit enum from its `Debug` formatter `fmt` (no unwind
/// entry of its own, so read straight from its address): it loads a byte table and indexes it
/// with the discriminant (`movzx r, byte [discriminant + table]`), then hands the string naming
/// every variant (`"A B C"`, its length an immediate) and that byte, the variant's offset in the
/// string, on. The table's first bytes are a permutation of the words' offsets.
pub fn variant(ix: &Index<'_>, fmt: usize, name: &str) -> Found<u8> {
    use iced_x86::{Code, Decoder, DecoderOptions, FlowControl, Mnemonic, OpKind};
    const REACH: usize = 0x40;
    let code = ix
        .image
        .read(fmt, REACH)
        .ok_or("the variant formatter is unreadable")?;
    let mut leas = Vec::new();
    let mut len = None;
    for insn in Decoder::with_ip(64, code, fmt as u64, DecoderOptions::NONE) {
        if insn.mnemonic() == Mnemonic::Lea && insn.is_ip_rel_memory_operand() {
            leas.push(usize::try_from(insn.ip_rel_memory_address()).map_err(|e| e.to_string())?);
        }
        if insn.code() == Code::Mov_r32_imm32 && insn.op1_kind() == OpKind::Immediate32 {
            len = usize::try_from(insn.immediate(1)).ok();
        }
        if matches!(
            insn.flow_control(),
            FlowControl::UnconditionalBranch | FlowControl::Return | FlowControl::Call
        ) {
            break;
        }
    }
    let (&[table, names], Some(len)) = (&leas[..], len) else {
        return Err(format!(
            "the variant formatter at {fmt:#x} has another shape"
        ));
    };
    let text = ix
        .image
        .read(names, len)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .ok_or("the variant names are unreadable")?;
    let mut starts = Vec::new();
    let mut at = 0;
    for word in text.split(' ') {
        starts.push(at);
        at += word.len() + 1;
    }
    let wanted = text
        .split(' ')
        .position(|word| word == name)
        .map(|n| starts[n])
        .ok_or_else(|| format!("no variant {name} in \"{text}\""))?;
    let bytes = ix
        .image
        .read(table, starts.len())
        .ok_or("the variant table is unreadable")?;
    let mut sorted = bytes.iter().map(|&b| usize::from(b)).collect::<Vec<_>>();
    sorted.sort_unstable();
    if sorted != starts {
        return Err(format!(
            "the variant table at {table:#x} is not the names' offsets"
        ));
    }
    let kind = bytes
        .iter()
        .position(|&b| usize::from(b) == wanted)
        .ok_or("no discriminant names the variant")?;
    u8::try_from(kind).map_err(|e| e.to_string())
}
