//! The quick switcher's search: the function that turns the typed text into the finished, ranked
//! list of rows, and how a row says what it stands for.
//!
//! `ops/quick_switcher.rs` has one small parser of the typed text, the only function there that
//! compares it with `!`, `$` and `*`. Of its callers one builds the rows: it hands back the text
//! without its prefix, the `Vec` of rows and the prefix as a byte, in one struct. The window's
//! model, the empty list's sections and the developer panel all take the rows from it, so a list
//! changed as it returns is what the window draws, selects in and steps through with the arrows.
//!
//! What a row stands for is read from the code that makes rows:
//! - a channel's row maker makes a direct message's row by calling the user's row maker and then
//!   putting the channel's id in as `Some(id)`; that is where a row keeps its channel;
//! - the user's row maker writes one constant `Some`, the user's id, and the kind of a user;
//! - the kind's own place is what the step that sets game profiles apart compares.
//!
//! The function that drops a row is called over the rows left out, in loops that step by one row.
//!
//! Read on Windows x86-64 only; elsewhere the locator misses.

use std::collections::{BTreeMap, BTreeSet};

use iced_x86::{Decoder, DecoderOptions, FlowControl, Instruction, Mnemonic, OpKind, Register};

use crate::{
    Found,
    index::{Func, Index},
    one, only,
};

/// Where the search's result keeps its parts and how its rows are laid out; `search` and
/// `drop_row` are addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QuickSwitcher {
    /// `search(out, client, text, text_len, ..)`: writes the result into `out`.
    pub search: usize,
    /// `drop_row(row)`: frees what a row that is no heading owns.
    pub drop_row: usize,
    /// The typed text without its prefix, in the result: its length.
    pub query_len: usize,
    /// The rows' `Vec` in the result: capacity, pointer and length, a word each.
    pub rows: usize,
    /// The typed prefix's byte in the result.
    pub prefix: usize,
    /// The prefix byte when none was typed.
    pub no_prefix: u8,
    /// One row's size.
    pub row_size: usize,
    /// The row's kind byte.
    pub kind: usize,
    /// The kind a user's row has, one with a direct message included.
    pub user: u8,
    /// The row's `Option<u64>` channel id: the tag's word, then the id. A heading has another
    /// value than 0 and 1 in the tag.
    pub channel: usize,
    /// The row's `Option<u64>` user id: the tag's word, then the id.
    pub user_id: usize,
}

/// The parts of the search's result and its row size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Out {
    prefix: usize,
    no_prefix: u8,
    row_size: usize,
}

/// The result's layout: the text's `String`, the rows' `Vec`, the prefix.
const QUERY_LEN: usize = 0x10;
const ROWS: usize = 0x18;
const PREFIX: usize = 0x30;

pub fn quick_switcher(ix: &Index<'_>) -> Found<QuickSwitcher> {
    let parse = ix
        .source("quick_switcher.rs")
        .filter(|func| {
            let code = decode(ix, func);
            b"!$*"
                .iter()
                .all(|&c| code.iter().any(|ins| compares(ins) == Some(u64::from(c))))
        })
        .one("quick switcher text parser")?;
    let searches = parse
        .callers()
        .into_iter()
        .filter_map(|func| result(&decode(ix, &func)).map(|out| (func, out)))
        .collect::<Vec<_>>();
    let (search, out) = one("quick switcher search", &searches)?;
    let mut callees = search.calls();
    callees.sort_unstable();
    callees.dedup();
    let callees = callees
        .into_iter()
        .filter_map(|at| ix.func(at).ok())
        .map(|func| (func.start, decode(ix, &func)))
        .collect::<Vec<_>>();
    let kinds = callees
        .iter()
        .filter_map(|(_, code)| kind_field(code, out.row_size))
        .collect();
    let kind = only(kinds, "quick switcher row kind")?;
    let made = callees
        .iter()
        .filter_map(|(_, code)| channel_row(code, out.row_size))
        // A server's row maker writes a `Some` too, its server's; what it calls makes no row.
        .filter_map(|(channel, user_row)| {
            let user_row = decode(ix, &ix.func(user_row).ok()?);
            let (user_id, user) = user_row_layout(&user_row, out.row_size, kind).ok()?;
            Some((channel, user_id, user))
        })
        .collect();
    let (channel, user_id, user) = only(made, "quick switcher channel row")?;
    let own = decode(ix, &search);
    let drops = callees
        .iter()
        .filter(|(at, code)| drops_row(code, out.row_size) && looped(&own, *at, out.row_size))
        .map(|&(at, _)| at)
        .collect::<Vec<_>>();
    let drop_row = one("quick switcher row drop", &drops)?;
    let words = [channel, user_id];
    if channel == user_id
        || words.iter().any(|&at| {
            !at.is_multiple_of(8) || at + 16 > out.row_size || (at..at + 16).contains(&kind)
        })
    {
        return Err("quick switcher row fields overlap".into());
    }
    Ok(QuickSwitcher {
        search: search.start,
        drop_row,
        query_len: QUERY_LEN,
        rows: ROWS,
        prefix: out.prefix,
        no_prefix: out.no_prefix,
        row_size: out.row_size,
        kind,
        user,
        channel,
        user_id,
    })
}

fn decode(ix: &Index<'_>, func: &Func<'_>) -> Vec<Instruction> {
    let Some(bytes) = ix.image.read(func.start, func.size()) else {
        return Vec::new();
    };
    Decoder::with_ip(64, bytes, func.start as u64, DecoderOptions::NONE)
        .into_iter()
        .collect()
}

/// The constant of a `cmp reg, imm`.
fn compares(ins: &Instruction) -> Option<u64> {
    (ins.mnemonic() == Mnemonic::Cmp && ins.op0_kind() == OpKind::Register)
        .then(|| imm(ins))
        .flatten()
}

/// The constant second operand.
fn imm(ins: &Instruction) -> Option<u64> {
    (ins.op_count() >= 2
        && matches!(
            ins.op1_kind(),
            OpKind::Immediate8
                | OpKind::Immediate16
                | OpKind::Immediate32
                | OpKind::Immediate64
                | OpKind::Immediate8to16
                | OpKind::Immediate8to32
                | OpKind::Immediate8to64
                | OpKind::Immediate32to64
        ))
    .then(|| ins.immediate(1))
}

/// A memory operand `[reg + disp]` with no index.
fn mem(ins: &Instruction) -> Option<(Register, i64)> {
    (ins.memory_index() == Register::None && ins.memory_base().is_gpr64())
        .then(|| (ins.memory_base(), ins.memory_displacement64() as i64))
}

fn is_move(ins: &Instruction) -> bool {
    matches!(
        ins.mnemonic(),
        Mnemonic::Mov
            | Mnemonic::Movups
            | Mnemonic::Movaps
            | Mnemonic::Movdqu
            | Mnemonic::Movdqa
            | Mnemonic::Movzx
    )
}

/// `mov [base + disp], ..`: base, disp and size.
fn store(ins: &Instruction) -> Option<(Register, i64, usize)> {
    (is_move(ins) && ins.op0_kind() == OpKind::Memory)
        .then(|| mem(ins).map(|(base, disp)| (base, disp, ins.memory_size().size())))
        .flatten()
}

/// `mov reg, [base + disp]`: reg, base and disp.
fn load(ins: &Instruction) -> Option<(Register, Register, i64)> {
    (is_move(ins) && ins.op0_kind() == OpKind::Register && ins.op1_kind() == OpKind::Memory)
        .then(|| mem(ins).map(|(base, disp)| (ins.op0_register().full_register(), base, disp)))
        .flatten()
}

/// `mov reg, reg`.
fn copy(ins: &Instruction) -> Option<(Register, Register)> {
    (ins.mnemonic() == Mnemonic::Mov
        && ins.op0_kind() == OpKind::Register
        && ins.op1_kind() == OpKind::Register)
        .then(|| {
            (
                ins.op0_register().full_register(),
                ins.op1_register().full_register(),
            )
        })
}

/// The size in `imul _, len, size`.
fn scaled(ins: &Instruction) -> Option<usize> {
    (ins.mnemonic() == Mnemonic::Imul && ins.op_count() == 3)
        .then(|| usize::try_from(ins.immediate(2)).ok())
        .flatten()
}

/// The result a function writes, when it is the search's: through the pointer it was given
/// first, a 24-byte `String` at 0, a 24-byte `Vec` after it and a byte after that. The `Vec`'s
/// length must be one the function multiplies by the row size, and the byte one it compares
/// with a constant: no prefix.
fn result(code: &[Instruction]) -> Option<Out> {
    // Where the first argument is kept.
    let saved = code.iter().take(40).find_map(|ins| {
        store(ins)
            .filter(|&(base, _, size)| {
                size == 8
                    && base == Register::RBP
                    && ins.op1_kind() == OpKind::Register
                    && ins.op1_register() == Register::RCX
            })
            .map(|(_, disp, _)| disp)
    })?;
    let mut found = BTreeSet::new();
    for (n, ins) in code.iter().enumerate() {
        let Some((out, Register::RBP, disp)) = load(ins) else {
            continue;
        };
        if disp != saved {
            continue;
        }
        // What each register was last loaded from in the frame, from a little before the pointer.
        let mut from = BTreeMap::new();
        for ins in &code[n.saturating_sub(4)..n] {
            if let Some((reg, Register::RBP, disp)) = load(ins) {
                from.insert(reg, disp);
            }
        }
        let mut stores = BTreeMap::new();
        for ins in code[n + 1..].iter().take(24) {
            if ins.flow_control() != FlowControl::Next {
                break;
            }
            if let Some((reg, base, disp)) = load(ins) {
                if reg == out {
                    break;
                }
                if base == Register::RBP {
                    from.insert(reg, disp);
                }
            } else if let Some((base, disp, size)) = store(ins)
                && base == out
                && ins.op1_kind() == OpKind::Register
            {
                stores.insert(
                    (disp, size),
                    from.get(&ins.op1_register().full_register()).copied(),
                );
            }
        }
        let at = |disp: usize, size| stores.get(&(disp as i64, size)).copied().flatten();
        let (Some(_), Some(_), Some(rows), Some(len), Some(prefix)) = (
            at(0, 16),
            at(QUERY_LEN, 8),
            at(ROWS, 16),
            at(ROWS + 0x10, 8),
            at(PREFIX, 1),
        ) else {
            continue;
        };
        if stores.len() != 5 || len != rows + 0x10 {
            continue;
        }
        let (Some(row_size), Some(no_prefix)) =
            (length_scale(code, len), compared_byte(code, prefix))
        else {
            continue;
        };
        found.insert((row_size, no_prefix));
    }
    match found.into_iter().collect::<Vec<_>>()[..] {
        [(row_size, no_prefix)] => Some(Out {
            prefix: PREFIX,
            no_prefix,
            row_size,
        }),
        _ => None,
    }
}

/// The size the length at `[rbp + len]` is multiplied by.
fn length_scale(code: &[Instruction], len: i64) -> Option<usize> {
    let mut sizes = BTreeSet::new();
    for (n, ins) in code.iter().enumerate() {
        let Some((reg, Register::RBP, disp)) = load(ins) else {
            continue;
        };
        if disp != len {
            continue;
        }
        for ins in code[n + 1..].iter().take(16) {
            if let Some(size) = scaled(ins)
                && ins.op1_kind() == OpKind::Register
                && ins.op1_register() == reg
            {
                sizes.insert(size);
            }
        }
    }
    match sizes.into_iter().collect::<Vec<_>>()[..] {
        [size] if size >= 32 && size.is_multiple_of(8) => Some(size),
        _ => None,
    }
}

/// The one constant the byte at `[rbp + at]` is compared with, directly or in a register.
fn compared_byte(code: &[Instruction], at: i64) -> Option<u8> {
    let mut values = BTreeSet::new();
    for ins in code {
        if ins.mnemonic() == Mnemonic::Cmp
            && ins.op0_kind() == OpKind::Memory
            && ins.memory_size().size() == 1
            && mem(ins) == Some((Register::RBP, at))
        {
            values.extend(imm(ins).map(|v| v as u8));
        }
    }
    match values.into_iter().collect::<Vec<_>>()[..] {
        [value] => Some(value),
        _ => None,
    }
}

/// The kind's offset, from a step that sorts rows by it: it copies a row up to the kind
/// (`mov r8d, K`), reads the byte there, compares it with a constant and writes the same constant
/// back into the row it moved, stepping by the row size.
fn kind_field(code: &[Instruction], row_size: usize) -> Option<usize> {
    let steps = code.iter().any(|ins| {
        ins.mnemonic() == Mnemonic::Add
            && ins.op0_kind() == OpKind::Register
            && imm(ins) == Some(row_size as u64)
    });
    if !steps {
        return None;
    }
    let sizes = code
        .iter()
        .filter(|ins| ins.mnemonic() == Mnemonic::Mov && ins.op0_register() == Register::R8D)
        .filter_map(imm)
        .collect::<BTreeSet<_>>();
    let compared = code.iter().filter_map(compares).collect::<BTreeSet<_>>();
    let written = code
        .iter()
        .filter(|ins| {
            ins.mnemonic() == Mnemonic::Mov
                && ins.op0_kind() == OpKind::Memory
                && ins.memory_size().size() == 1
                && ins.memory_index() != Register::None
                && imm(ins).is_some_and(|v| compared.contains(&v))
        })
        .map(|ins| ins.memory_displacement64())
        .collect::<BTreeSet<_>>();
    let read = code
        .iter()
        .filter(|ins| ins.mnemonic() == Mnemonic::Movzx && ins.memory_size().size() == 1)
        .filter_map(|ins| load(ins).and_then(|(.., disp)| u64::try_from(disp).ok()))
        .collect::<BTreeSet<_>>();
    let both = read
        .into_iter()
        .filter(|at| written.contains(at) && sizes.contains(at) && *at < row_size as u64)
        .collect::<Vec<_>>();
    match both[..] {
        [at] => usize::try_from(at).ok(),
        _ => None,
    }
}

/// Where in the frame the rows are that `code` copies out whole: the `lea rdx, [rbp + X]` of a
/// call with the row size in `r8d`.
fn copied_rows(code: &[Instruction], row_size: usize) -> BTreeSet<i64> {
    let mut rows = BTreeSet::new();
    for (n, _) in code
        .iter()
        .enumerate()
        .filter(|(_, ins)| ins.is_call_near())
    {
        let before = code[n.saturating_sub(5)..n]
            .iter()
            .rev()
            .take_while(|ins| ins.flow_control() == FlowControl::Next)
            .collect::<Vec<_>>();
        let whole = before.iter().any(|ins| {
            ins.mnemonic() == Mnemonic::Mov
                && ins.op0_register() == Register::R8D
                && imm(ins) == Some(row_size as u64)
        });
        if whole {
            rows.extend(before.iter().find_map(|ins| {
                (ins.mnemonic() == Mnemonic::Lea && ins.op0_register() == Register::RDX)
                    .then(|| mem(ins))
                    .flatten()
                    .filter(|&(base, _)| base == Register::RBP)
                    .map(|(_, disp)| disp)
            }));
        }
    }
    rows
}

/// `mov qword [rbp + disp], 1` followed closely by a register into the word after it: `Some(id)`.
fn somes(code: &[Instruction]) -> Vec<(usize, i64)> {
    code.iter()
        .enumerate()
        .filter_map(|(n, ins)| {
            let (Register::RBP, disp, 8) = store(ins).filter(|_| imm(ins) == Some(1))? else {
                return None;
            };
            code[n + 1..]
                .iter()
                .take(3)
                .any(|ins| {
                    store(ins) == Some((Register::RBP, disp + 8, 8))
                        && ins.op1_kind() == OpKind::Register
                })
                .then_some((n, disp))
        })
        .collect()
}

/// A channel's row maker: it has another function make a row in its frame, writes `Some(channel)`
/// into it and copies it out. The channel's offset in the row and the function that made it.
fn channel_row(code: &[Instruction], row_size: usize) -> Option<(usize, usize)> {
    let rows = copied_rows(code, row_size);
    let mut found = BTreeSet::new();
    for (n, disp) in somes(code) {
        let Some(&row) = rows
            .iter()
            .find(|&&row| (row..row + row_size as i64).contains(&disp))
        else {
            continue;
        };
        // The last call before it that was given the row to fill.
        let made = (0..n).rev().filter(|&c| code[c].is_call_near()).find(|&c| {
            code[c.saturating_sub(6)..c]
                .iter()
                .rev()
                .take_while(|ins| ins.flow_control() == FlowControl::Next)
                .any(|ins| {
                    ins.mnemonic() == Mnemonic::Lea
                        && ins.op0_register() == Register::RCX
                        && mem(ins) == Some((Register::RBP, row))
                })
        });
        if let Some(made) = made {
            found.insert((
                (disp - row) as usize,
                code[made].near_branch_target() as usize,
            ));
        }
    }
    match found.into_iter().collect::<Vec<_>>()[..] {
        [one] => Some(one),
        _ => None,
    }
}

/// The user's row maker: the user id's offset, the one constant `Some` it writes, and the kind it
/// gives the row.
fn user_row_layout(code: &[Instruction], row_size: usize, kind: usize) -> Found<(usize, u8)> {
    let rows = copied_rows(code, row_size).into_iter().collect::<Vec<_>>();
    let row = one("quick switcher user row", &rows)?;
    let end = row + row_size as i64;
    let ids = somes(code)
        .into_iter()
        .filter(|(_, disp)| (row..end).contains(disp))
        .map(|(_, disp)| (disp - row) as usize)
        .collect();
    let user_id = only(ids, "quick switcher user id")?;
    let at = row + kind as i64;
    let mut kinds = Vec::new();
    for ins in code {
        let Some((Register::RBP, disp, size)) = store(ins) else {
            continue;
        };
        if !(disp..disp + size as i64).contains(&at) {
            continue;
        }
        let Some(value) = imm(ins) else {
            return Err("a user row's kind is not a constant".into());
        };
        kinds.push((value >> ((at - disp) * 8)) as u8);
    }
    Ok((user_id, only(kinds, "quick switcher user kind")?))
}

/// Whether `code` drops a row: it lets go of an `Arc` and of several optional strings in the
/// row, each skipped when its first word is -1.
fn drops_row(code: &[Instruction], row_size: usize) -> bool {
    let optional = code
        .iter()
        .filter(|ins| {
            ins.mnemonic() == Mnemonic::Cmp
                && ins.op0_kind() == OpKind::Memory
                && ins.memory_size().size() == 8
                && imm(ins) == Some(u64::MAX)
        })
        .filter_map(mem)
        .map(|(_, disp)| disp)
        .collect::<BTreeSet<_>>();
    optional.len() >= 4
        && optional
            .iter()
            .all(|&at| at > 0 && at < row_size as i64 && at % 8 == 0)
        && code
            .iter()
            .any(|ins| ins.has_lock_prefix() && ins.mnemonic() == Mnemonic::Dec)
}

/// Whether `code` calls `callee` with a pointer it then steps by one row.
fn looped(code: &[Instruction], callee: usize, row_size: usize) -> bool {
    code.iter().enumerate().any(|(n, ins)| {
        ins.is_call_near()
            && ins.near_branch_target() as usize == callee
            && code[n.saturating_sub(1)..n]
                .iter()
                .filter_map(copy)
                .any(|(to, row)| {
                    to == Register::RCX
                        && code[n + 1..].iter().take(12).any(|ins| {
                            ins.mnemonic() == Mnemonic::Add
                                && ins.op0_kind() == OpKind::Register
                                && ins.op0_register() == row
                                && imm(ins) == Some(row_size as u64)
                        })
                })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: u32 = 0x220;
    const KIND: u32 = 0x219;
    /// Where the row makers' frames keep the row.
    const ROW: i32 = 0x1c0;

    fn read(bytes: &[u8]) -> Vec<Instruction> {
        Decoder::with_ip(64, bytes, 0x1000, DecoderOptions::NONE)
            .into_iter()
            .collect()
    }

    /// `op` with a 32-bit displacement and what follows it.
    fn at(op: &[u8], disp: i32, rest: &[u8]) -> Vec<u8> {
        [op, &disp.to_le_bytes(), rest].concat()
    }

    /// `mov qword [rbp + disp], 1`, then `mov [rbp + disp + 8], rax`.
    fn some(disp: i32) -> Vec<u8> {
        [
            at(&[0x48, 0xc7, 0x85], disp, &1u32.to_le_bytes()),
            at(&[0x48, 0x89, 0x85], disp + 8, &[]),
        ]
        .concat()
    }

    /// `mov r8d, size; lea rdx, [rbp + row]; call +0`.
    fn copy_out(row: i32) -> Vec<u8> {
        [
            at(&[0x41, 0xb8], SIZE as i32, &[]),
            at(&[0x48, 0x8d, 0x95], row, &[0xe8, 0, 0, 0, 0]),
        ]
        .concat()
    }

    #[test]
    fn a_direct_messages_row_gives_the_channel_and_the_users_row_maker() {
        // `lea rcx, [rbp + row]; call`, the channel, the row copied out.
        let made = at(&[0x48, 0x8d, 0x8d], ROW, &[0xe8, 0x00, 0x01, 0, 0]);
        let maker = 0x1000 + made.len() + 0x100;
        let code = [made, some(ROW), copy_out(ROW)].concat();
        assert_eq!(channel_row(&read(&code), 0x220), Some((0, maker)));
        // No call was given the row: it was not another's.
        let code = [some(ROW), copy_out(ROW)].concat();
        assert_eq!(channel_row(&read(&code), 0x220), None);
        // The `Some` is outside the row.
        let made = at(&[0x48, 0x8d, 0x8d], ROW, &[0xe8, 0, 0, 0, 0]);
        let code = [made, some(ROW - 0x20), copy_out(ROW)].concat();
        assert_eq!(channel_row(&read(&code), 0x220), None);
    }

    /// A user's row maker that writes `kind` in the last byte of a dword.
    fn user_row(kind: u8) -> Vec<u8> {
        let word = u32::from(kind) << 24;
        [
            at(
                &[0xc7, 0x85],
                ROW + KIND as i32 - 3,
                &(word | 0x11).to_le_bytes(),
            ),
            some(ROW + 0x20),
            copy_out(ROW),
        ]
        .concat()
    }

    #[test]
    fn a_users_row_gives_the_id_and_the_kind() {
        let layout = |code: &[u8]| user_row_layout(&read(code), 0x220, KIND as usize);
        assert_eq!(layout(&user_row(0)), Ok((0x20, 0)));
        assert_eq!(layout(&user_row(3)), Ok((0x20, 3)));
        // Two constant `Some`s: which is the user's is not known.
        assert!(layout(&[some(ROW + 0x40), user_row(0)].concat()).is_err());
        // `mov [rbp + kind], al`: not a kind of its own.
        let moved = at(&[0x88, 0x85], ROW + KIND as i32, &[]);
        assert!(layout(&[moved, user_row(0)].concat()).is_err());
    }

    /// `movzx r14d, byte [rbx + K]; cmp r14b, 7; mov r8d, K; mov byte [rsi + rbx + K], 7;
    /// add rbx, size`.
    fn set_apart(written: u32) -> Vec<u8> {
        let k = KIND as i32;
        [
            at(&[0x44, 0x0f, 0xb6, 0xb3], k, &[0x41, 0x80, 0xfe, 7]),
            at(&[0x41, 0xb8], k, &[]),
            at(&[0xc6, 0x84, 0x1e], written as i32, &[7]),
            at(&[0x48, 0x81, 0xc3], SIZE as i32, &[]),
        ]
        .concat()
    }

    #[test]
    fn the_step_that_sets_a_kind_apart_gives_its_place() {
        assert_eq!(kind_field(&read(&set_apart(KIND)), 0x220), Some(0x219));
        assert_eq!(kind_field(&read(&set_apart(KIND - 1)), 0x220), None);
        assert_eq!(kind_field(&read(&set_apart(KIND)), 0x228), None);
    }

    /// The search's end and the reads that give the row size and the missing prefix.
    fn search(len: i32) -> Vec<u8> {
        [
            at(&[0x48, 0x89, 0x8d], 0x590, &[]),       // mov [rbp+590h], rcx
            at(&[0x80, 0xbd], 0x6be, &[0xff]),         // cmp byte [rbp+6BEh], 0FFh
            at(&[0x48, 0x8b, 0xb5], 0x650, &[]),       // mov rsi, [rbp+650h]
            at(&[0x4c, 0x69, 0xc6], SIZE as i32, &[]), // imul r8, rsi, size
            at(&[0x48, 0x8b, 0x85], 0x550, &[]),       // mov rax, [rbp+550h]
            at(&[0x48, 0x8b, 0x8d], 0x590, &[]),       // mov rcx, [rbp+590h]
            vec![0x48, 0x89, 0x41, 0x10],              // mov [rcx+10h], rax
            at(&[0x0f, 0x28, 0x85], 0x540, &[]),       // movaps xmm0, [rbp+540h]
            vec![0x0f, 0x11, 0x01],                    // movups [rcx], xmm0
            at(&[0x0f, 0x28, 0x85], 0x640, &[]),       // movaps xmm0, [rbp+640h]
            vec![0x0f, 0x11, 0x41, 0x18],              // movups [rcx+18h], xmm0
            at(&[0x48, 0x8b, 0x85], len, &[]),         // mov rax, [rbp+len]
            vec![0x48, 0x89, 0x41, 0x28],              // mov [rcx+28h], rax
            at(&[0x0f, 0xb6, 0x85], 0x6be, &[]),       // movzx eax, byte [rbp+6BEh]
            vec![0x88, 0x41, 0x30],                    // mov [rcx+30h], al
            vec![0xc3],                                // ret
        ]
        .concat()
    }

    #[test]
    fn the_searchs_result_gives_the_row_size_and_no_prefix() {
        assert_eq!(
            result(&read(&search(0x650))),
            Some(Out {
                prefix: 0x30,
                no_prefix: 0xff,
                row_size: 0x220
            })
        );
        // The length of something else.
        assert_eq!(result(&read(&search(0x658))), None);
    }
}
