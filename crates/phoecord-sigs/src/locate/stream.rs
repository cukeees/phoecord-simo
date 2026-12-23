//! Go Live quality gates for `phoenix.ui.unlockStreamQuality`.

use std::collections::BTreeSet;

use crate::arm64::Insn;

use crate::{
    Found,
    index::{Func, Index, Isa, Native, Op, Reg},
    locate::CodePatch,
};

/// The first 3 rows (Source at 60, 30 and 15 FPS) of Phoenix's static
/// `ApplicationStreamSettingRequirements` table.
const TABLE_HEAD: [u8; 48] = {
    let mut head = [0; 48];
    let mut row = 0;
    while row < 3 {
        head[row * 16 + 4] = [60, 30, 15][row];
        head[row * 16 + 8] = 0xFF;
        head[row * 16 + 11] = 1;
        row += 1;
    }
    head
};
/// 18 rows of 16 bytes.
const TABLE_LEN: usize = 18 * 16;

/// A row of that table is 16 bytes: `width: u32` (0 is Source), `fps: u32`, a
/// byte at +8 (`0xFF`: any, else it must equal the caller's), then the gates
/// `meetsApplicationStreamRequirements` reads: +9 and +10 are an `Option` of
/// the premium type the row asks for (1, then the type), +11 is 1 on a row
/// that only a high-tier account gets (Source), +12 is 1 on a row that asks
/// for a premium feature. A row whose +9, +11 and +12 are all 0 is allowed
/// to any account (the 720p and 480p rows below 60 FPS ship that way).
const ROW: usize = 16;
/// Offset in a row of the four bytes `[tag, tier, source, feature]`.
const GATES: usize = 9;

/// The four gate bytes of `row`, opened: no required tier, not Source-only, no
/// premium feature. `None` when the row is not shaped as read from Stable
/// 2.0.101321, so a layout change turns the unlock off instead of writing at
/// a guess.
fn open_row(row: &[u8]) -> Option<[u8; 4]> {
    let fps = u32::from_le_bytes(row[4..8].try_into().ok()?);
    let shaped = [5, 15, 30, 60].contains(&fps)
        && matches!(row[8], 0 | 1 | 0xFF)
        && row[GATES] <= 1
        && row[GATES + 1] <= 2
        && row[GATES + 2] <= 1
        && row[GATES + 3] <= 1
        && row[ROW - 3..].iter().all(|&b| b == 0);
    shaped.then_some([0, row[GATES + 1], 0, 0])
}

/// `(offset in the table, shipped bytes, patched bytes)` of one row's gates.
pub type RowPatch = (usize, [u8; 4], [u8; 4]);

/// Where in `table` (the bytes of the whole table) to write what, to open
/// every row: `(offset, shipped, patched)` for each row that is not open
/// already. An error when a row is not shaped as expected or none needs it.
pub fn open_rows(table: &[u8]) -> Result<Vec<RowPatch>, String> {
    if table.len() != TABLE_LEN {
        return Err(format!("the table is {} bytes", table.len()));
    }
    let mut rows = Vec::new();
    for (n, row) in table.as_chunks::<ROW>().0.iter().enumerate() {
        let open = open_row(row).ok_or_else(|| format!("row {n} is {row:02x?}"))?;
        let shipped: [u8; 4] = row[GATES..GATES + 4].try_into().map_err(|_| "row")?;
        if shipped != open {
            rows.push((n * ROW + GATES, shipped, open));
        }
    }
    if rows.is_empty() {
        return Err("every row is open already".into());
    }
    Ok(rows)
}

/// The patches that open every row of every copy of the requirements table
/// (Windows Stable and Canary link two, one per crate using it) that some
/// function loads: four bytes per row, each inside the row's 16 bytes, so a
/// store of one patch is indivisible. Writing all of them lets any account
/// pass `meetsApplicationStreamRequirements` for every preset.
pub fn requirement_gates(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
    let mut patches = Vec::new();
    for table in ix.image.find_data(&TABLE_HEAD) {
        if ix.loads_of(table..table + TABLE_LEN).is_empty() {
            continue;
        }
        let bytes = ix
            .image
            .read(table, TABLE_LEN)
            .ok_or_else(|| format!("{table:#x} is unmapped"))?;
        for (offset, _, open) in open_rows(bytes).map_err(|e| format!("table {table:#x}: {e}"))? {
            patches.push(CodePatch::at(ix, table + offset, &open)?);
        }
    }
    if patches.is_empty() {
        return Err("stream requirements table matched 0 times".into());
    }
    Ok(patches)
}

/// `push 1; pop rax; ret`: a `bool` check that answers true (`rax` is 1 whole, not only `al`).
/// Four bytes, so the writer stores them in one go.
const ALLOWED_X86: [u8; 4] = [0x6A, 0x01, 0x58, 0xC3];

/// `mov w0, #1; ret`: the arm64 `bool` check that answers true (`w0` is 1, `x0`'s top half zeroed
/// by the 32-bit move). Eight bytes, two instructions.
const ALLOWED_ARM64: [u8; 8] = [0x20, 0x00, 0x80, 0x52, 0xC0, 0x03, 0x5F, 0xD6];

/// The bytes that make a `bool` check at a function entry answer true on this image's ISA.
fn allowed(ix: &Index<'_>) -> &'static [u8] {
    if ix.isa == Isa::Aarch64 {
        &ALLOWED_ARM64
    } else {
        &ALLOWED_X86
    }
}

/// Whether the first `len` bytes of a function at `start` can be replaced: no branch or jump of the
/// function lands inside them (past its first byte), so nothing runs the bytes left behind.
fn entry_is_free(start: usize, len: usize, targets: impl IntoIterator<Item = usize>) -> bool {
    targets
        .into_iter()
        .all(|target| !(start + 1..start + len).contains(&target))
}

/// The patch that makes the premium check `can_use_hd_stream(store, high_quality) -> bool` answer
/// true at its entry (FakeNitro `enableStreamQualityBypass`).
///
/// The tables `requirement_gates` opens are read when a stream starts. The viewer tile and its
/// popout (the "SD | HD" buttons) take their lock from this check instead: the state built by the
/// tile's quality function sets its "show the upsell" flag unless the account has Nitro or this
/// check allows it, and a locked "HD" is greyed. The client calls it with the mid (`0`) and the
/// high (`1`) quality, which differ only in the premium feature they ask for. Only the
/// [`HdGate::Check`] shape is patched: a build where the locator found the bare feature check
/// (`HdGate::Feature`) would open every premium feature, which is not what this is for.
pub fn hd_gate_patch(ix: &Index<'_>) -> Found<CodePatch> {
    let answer = allowed(ix);
    let at = match locate_hd(ix)? {
        HdGate::Check(at) => at,
        HdGate::Feature(at) => {
            return Err(format!(
                "the HD stream check is the bare premium feature check {at:#x}, shared by every feature"
            ));
        }
    };
    let func = ix.func(at)?;
    if func.size() < 16 {
        return Err(format!(
            "the HD stream check at {at:#x} is {} bytes",
            func.size()
        ));
    }
    let targets = func.steps().into_iter().filter_map(|step| match step.op {
        Op::Branch(target) | Op::Jump(target) => Some(target),
        _ => None,
    });
    if !entry_is_free(at, answer.len(), targets) {
        return Err(format!(
            "a branch of the HD stream check at {at:#x} lands in its first {} bytes",
            answer.len()
        ));
    }
    CodePatch::at(ix, at, answer)
}

/// The premium features for Go Live's mid (720p 60 FPS, 1080p) and high
/// (1440p, Source) tiers.
pub const STREAM_FEATURES: [u8; 2] = [0x0D, 0x0E];

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub enum HdGate {
    /// `store.can_use_hd_stream(store, high_quality) -> bool`, which also
    /// requires a Nitro tier besides the feature check.
    Check(usize),
    /// The premium feature check `(ctx, feature) -> bool`, which builds that
    /// inline `can_use_hd_stream` into its callers.
    Feature(usize),
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct StreamQuality {
    pub hd: HdGate,
    /// `perks(out, store) -> out`, which fills the account's `Perks` struct.
    pub perks: usize,
    /// Byte offsets of the two stream quality booleans in `Perks`.
    pub stream_mid: u8,
    pub stream_high: u8,
}

pub fn stream_quality(ix: &Index<'_>) -> Found<StreamQuality> {
    let (perks, stream_mid, stream_high) = locate_perks(ix)?;
    Ok(StreamQuality {
        hd: locate_hd(ix)?,
        perks,
        stream_mid,
        stream_high,
    })
}

fn has_imms(func: Func<'_>, imms: &[u64]) -> bool {
    let steps = func.steps();
    imms.iter().all(|&imm| {
        steps
            .iter()
            .any(|step| matches!(step.op, Op::Imm { value, .. } if value == imm))
    })
}

/// Within three calls of the `"Stream in HD resolution"` banner (past
/// Windows' `__chkstk` probe), either the function calling one feature check
/// for both stream features (build 2383 makes one call with `high_quality +
/// 0x0D`), or the feature check called with the high one. macOS reaches the
/// store through two more calls of the entity read wrappers.
fn locate_hd(ix: &Index<'_>) -> Found<HdGate> {
    let banner = ix
        .literal(b"Stream in HD resolution")
        .one("HD stream banner")?;
    let mut near: BTreeSet<usize> = banner.calls().into_iter().take(3).collect();
    let imms = STREAM_FEATURES.map(u64::from);
    let arg = ix.isa.arg(1).ok_or("no second argument register")?;
    for depth in 1..=4 {
        let inner: Vec<usize> = near
            .iter()
            .flat_map(|&at| ix.func(at).map(|func| func.calls()).unwrap_or_default())
            .collect();
        near.extend(inner);
        if depth < 2 {
            continue;
        }
        let checks: Vec<usize> = near
            .iter()
            .copied()
            .filter(|&at| {
                ix.func(at).is_ok_and(|func| {
                    let calls = func.calls();
                    calls
                        .iter()
                        .any(|call| calls.iter().filter(|&other| other == call).count() >= 2)
                        && has_imms(func, &imms)
                        || offsets_feature(func, arg)
                })
            })
            .collect();
        if !checks.is_empty() {
            return crate::one("stream HD check", &checks).map(HdGate::Check);
        }
        let features: Vec<usize> = near
            .iter()
            .filter_map(|&at| {
                let mut high = false;
                for step in ix.func(at).ok()?.steps() {
                    match step.op {
                        Op::Imm { reg, value } if reg == arg => high = value == imms[1],
                        Op::Call(target) if high => return Some(target),
                        Op::Call(_) => high = false,
                        _ => {}
                    }
                }
                None
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if !features.is_empty() {
            return crate::one("stream feature check", &features).map(HdGate::Feature);
        }
    }
    Err("stream feature check matched 0 times".into())
}

/// Whether `func` calls with `arg` set to a register plus the mid stream
/// feature (arm64's `csinc` off a register holding it), which near the banner
/// only `can_use_hd_stream` does.
fn offsets_feature(func: Func<'_>, arg: Reg) -> bool {
    let mut feature = false;
    let mut mid = None;
    for step in func.steps() {
        match (step.op, step.native) {
            (Op::Offset { reg, offset, .. }, _) if reg == arg => {
                feature = offset == isize::from(STREAM_FEATURES[0]);
            }
            (Op::Imm { reg, value }, _) if value == u64::from(STREAM_FEATURES[0]) => {
                mid = Some(reg)
            }
            (_, Native::Arm64(Insn::Csinc { rd, rn, rm, .. })) if rd == arg => {
                feature = rn == rm && mid == Some(rn);
            }
            (Op::Call(_), _) if feature => return true,
            (Op::Call(_), _) => feature = false,
            _ => {}
        }
    }
    false
}

/// Every function reading the requirements table (arm64 unrolls its loops, so
/// they point anywhere inside it). `meetsApplicationStreamRequirements` is the
/// one opening with two byte reads off `&Perks`, and `perks(out, store)` is
/// the one of their callees holding the 10 MiB and 1 GiB upload limits.
fn locate_perks(ix: &Index<'_>) -> Found<(usize, u8, u8)> {
    let users: BTreeSet<usize> = ix
        .image
        .find_data(&TABLE_HEAD)
        .into_iter()
        .flat_map(|table| ix.loads_of(table..table + TABLE_LEN))
        .filter_map(|(site, _)| Some(ix.function(site)?.start))
        .collect();
    let meets: Vec<(usize, u8, u8)> = users
        .iter()
        .filter_map(|&at| {
            let (mid, high) = perk_offsets(ix, ix.func(at).ok()?)?;
            Some((at, mid, high))
        })
        .collect();
    let (check, mid, high) = crate::one("stream quality check", &meets)?;
    let limits = |at: &usize| {
        ix.func(*at)
            .is_ok_and(|func| has_imms(func, &[0x00A0_0000, 0x4000_0000]))
    };
    let mut builders: BTreeSet<usize> = users
        .iter()
        .filter_map(|&at| ix.func(at).ok())
        .flat_map(|func| func.calls())
        .filter(limits)
        .collect();
    if builders.is_empty() {
        // 2.0.x no longer loads the table beside the perks call: the caller of
        // `meetsApplicationStreamRequirements` builds the perks it passes.
        // A small wrapper also builds another account's limits for it: the
        // account's own `perks` is the one most of the client calls.
        let mut called = ix
            .func(check)?
            .callers()
            .iter()
            .flat_map(Func::calls)
            .filter(limits)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|at| (ix.call_sites(at).len(), at))
            .collect::<Vec<_>>();
        called.sort_unstable_by(|a, b| b.cmp(a));
        builders = match called[..] {
            [(_, only)] => BTreeSet::from([only]),
            [(most, top), (next, _), ..] if most >= 2 * next => BTreeSet::from([top]),
            _ => called.iter().map(|&(_, at)| at).collect(),
        };
    }
    Ok((
        crate::one("perks builder", &builders.into_iter().collect::<Vec<_>>())?,
        mid,
        high,
    ))
}

/// The two byte offsets `func` reads off its first argument in its opening
/// instructions.
fn perk_offsets(ix: &Index<'_>, func: Func<'_>) -> Option<(u8, u8)> {
    let arg = ix.isa.arg(0)?;
    let mut offsets = Vec::new();
    for step in func.head(12) {
        if let Op::Load {
            base,
            offset,
            size: 1,
            ..
        }
        | Op::CmpMem {
            base,
            offset,
            size: 1,
            ..
        }
        | Op::TestMem {
            base,
            offset,
            size: 1,
            ..
        } = step.op
            && base == arg
            && let Ok(offset) = u8::try_from(offset)
            && !offsets.contains(&offset)
        {
            offsets.push(offset);
        }
    }
    match offsets[..] {
        [mid, high] => Some((mid, high)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stable 2.0.101321's table, as read from its image.
    fn shipped() -> Vec<u8> {
        let rows: [(u32, u32, [u8; 8]); 18] = [
            (0, 60, [0xff, 0, 0, 1, 0, 0, 0, 0]),
            (0, 30, [0xff, 0, 0, 1, 0, 0, 0, 0]),
            (0, 15, [0xff, 0, 0, 1, 0, 0, 0, 0]),
            (0, 5, [1, 0, 0, 0, 0, 0, 0, 0]),
            (1440, 60, [0xff, 1, 2, 0, 1, 0, 0, 0]),
            (1440, 30, [0xff, 1, 2, 0, 1, 0, 0, 0]),
            (1440, 15, [0xff, 1, 2, 0, 1, 0, 0, 0]),
            (1080, 60, [0xff, 1, 2, 0, 1, 0, 0, 0]),
            (1080, 30, [0xff, 1, 2, 0, 1, 0, 0, 0]),
            (1080, 15, [0xff, 1, 2, 0, 1, 0, 0, 0]),
            (720, 60, [0xff, 1, 1, 0, 1, 0, 0, 0]),
            (720, 30, [0xff, 0, 0, 0, 0, 0, 0, 0]),
            (720, 15, [0xff, 0, 0, 0, 0, 0, 0, 0]),
            (720, 5, [0xff, 0, 0, 0, 0, 0, 0, 0]),
            (480, 60, [0xff, 1, 1, 0, 1, 0, 0, 0]),
            (480, 30, [0xff, 0, 0, 0, 0, 0, 0, 0]),
            (480, 15, [0xff, 0, 0, 0, 0, 0, 0, 0]),
            (480, 5, [0xff, 0, 0, 0, 0, 0, 0, 0]),
        ];
        rows.iter()
            .flat_map(|(w, f, tail)| {
                [w.to_le_bytes(), f.to_le_bytes()]
                    .concat()
                    .into_iter()
                    .chain(tail.iter().copied())
            })
            .collect()
    }

    #[test]
    fn the_shipped_table_starts_with_the_search_head() {
        assert_eq!(shipped().len(), TABLE_LEN);
        assert_eq!(shipped()[..48], TABLE_HEAD);
    }

    #[test]
    fn every_gated_row_is_opened_and_the_free_ones_are_left() {
        let rows = open_rows(&shipped()).unwrap();
        // Source at 60, 30 and 15 FPS, 1440p and 1080p (6 rows), 720p and 480p at 60 FPS.
        let at: Vec<usize> = rows.iter().map(|r| r.0 / ROW).collect();
        assert_eq!(at, [0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 14]);
        assert!(rows.iter().all(|r| r.0 % ROW == GATES));
        let (_, shipped, open) = rows[3];
        assert_eq!((shipped, open), ([1, 2, 0, 1], [0, 2, 0, 0]));
        let (_, shipped, open) = rows[0];
        assert_eq!((shipped, open), ([0, 0, 1, 0], [0, 0, 0, 0]));
    }

    #[test]
    fn applying_the_patches_opens_every_gate_the_check_reads() {
        let mut table = shipped();
        for (at, _, open) in open_rows(&table).unwrap() {
            table[at..at + 4].copy_from_slice(&open);
        }
        for row in table.as_chunks::<ROW>().0.iter() {
            assert_eq!((row[9], row[11], row[12]), (0, 0, 0), "{row:02x?}");
        }
        // Width, FPS and the any-tier byte are never touched.
        assert_eq!(table[..9], shipped()[..9]);
        assert_eq!(open_rows(&table), Err("every row is open already".into()));
    }

    #[test]
    fn a_table_of_another_shape_is_refused() {
        let mut table = shipped();
        table[3 * ROW + 13] = 9;
        assert!(open_rows(&table).unwrap_err().starts_with("row 3 is"));
        let mut table = shipped();
        table[4 * ROW + 10] = 7;
        assert!(open_rows(&table).is_err());
        let mut table = shipped();
        table[ROW + 4] = 61;
        assert!(open_rows(&table).is_err());
        assert!(open_rows(&shipped()[..TABLE_LEN - 1]).is_err());
    }

    #[test]
    fn the_allowed_check_is_push_pop_ret_in_four_bytes() {
        use iced_x86::{Decoder, DecoderOptions, Mnemonic, Register};
        let mut decoder = Decoder::new(64, &ALLOWED_X86, DecoderOptions::NONE);
        let seen: Vec<_> = decoder.iter().collect();
        let mnemonics: Vec<_> = seen.iter().map(|insn| insn.mnemonic()).collect();
        assert_eq!(mnemonics, [Mnemonic::Push, Mnemonic::Pop, Mnemonic::Ret]);
        assert_eq!(
            seen.iter().map(|insn| insn.len()).sum::<usize>(),
            ALLOWED_X86.len()
        );
        assert_eq!(seen[1].op0_register(), Register::RAX);
        assert_eq!(seen[0].immediate8(), 1);
        // Within one cache line wherever a 16-aligned function starts.
        assert!(ALLOWED_X86.len() <= 16);
    }

    #[test]
    fn an_entry_is_free_unless_a_branch_lands_in_its_first_bytes() {
        let start = 0x1000;
        let len = ALLOWED_X86.len();
        // Loops back to the entry itself or into the body are fine.
        assert!(entry_is_free(start, len, [start, start + 4, start + 0x30]));
        assert!(entry_is_free(start, len, []));
        for inside in 1..len {
            assert!(
                !entry_is_free(start, len, [start + 0x30, start + inside]),
                "{inside}"
            );
        }
    }
}
