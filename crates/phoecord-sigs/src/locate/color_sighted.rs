//! What picks the shape of an avatar's status mark, which ColorSighted makes the online one.
//!
//! The shape comes from two functions, one for a mark at rest and one for a mark on the move, and
//! both have to see "online".
//!
//! **At rest** (every mark, nearly all the time): the avatar asks one function for the hole cut
//! out of the round mark. It takes the status in `dl`, the size in `xmm2` and in `r9b` whether an
//! online mark is the "online via VR" one, and jumps through a table on the status: a circle off centre
//! for idle (the moon), a bar for do not disturb, a circle in the middle for offline (the ring), a
//! triangle for streaming, nothing for online. `movzx eax, dl`, the table's index, becomes
//! `xor eax, eax`. A mobile or typing mark never gets here. Located by code flow: a callee of a
//! callee of the functions that load the "status-morph" id (the avatar's body asks a function that
//! picks the mark's kind, which asks this one), with that opening and a table whose five statuses
//! differ and whose first one reads `r9b`.
//!
//! **On the move**: while a mark changes from one status to another, the avatar animates between
//! two sets of rectangles from a geometry function (`mana_gpui::components::avatar_status`): it
//! takes the avatar size in `dl` and the status in `r8` (0 online, 1 idle, 2 do not disturb, 3
//! offline, 4 streaming; seen live on 2.0.101321 with the member list and with the account's own
//! status changed through each of the first four) and answers the rectangles and radii of the
//! mark's cutout, which differ per status (the moon of idle, the bar of do not disturb, the hollow
//! ring of offline). Patched alone it changes only that animation, and the mark then settles in
//! its own shape: seen on Stable 2.0.101989. The colour comes from elsewhere, so a mark drawn as
//! if the status were online keeps its colour and loses only its shape, which is what Vencord's
//! ColorSighted does with the web client's masks.
//!
//! The function opens on `mov ebx, r8d; mov rsi, rcx; test r8b, r8b; sete dil; movzx eax, dl`
//! (the status is kept in `bl` for a jump table further on, and `dil` marks "online" for a
//! variant). Two patches make the status zero before either use: `mov ebx, r8d` becomes
//! `xor ebx, ebx` and `test r8b, r8b` becomes `xor r8d, r8d` (which also sets the zero flag
//! that `sete` reads), so the table and the variant both see "online".
//!
//! Located from code flow: among the functions that can panic in `components/avatar_status.rs`,
//! the one with that opening and the jump table on `bl`.
//!
//! On arm64 (macOS 2.0.101321) the function takes the status in `w2` (`x0` is the result slot, `w1`
//! the size): it opens on `tst w2, #0xff` (the "online" test) and keeps the status with `mov xN,
//! x2` for a jump table read later. The patches are the same two: `tst w2, #0xff` becomes `tst wzr,
//! #0xff` (the flags of an online mark) and `mov xN, x2` becomes `mov xN, xzr`. The function of a
//! mark at rest is not located on arm64 yet, so only the animation is known to change there.

use crate::{
    Found,
    index::{Index, Isa},
    locate::CodePatch,
};

/// The source file of the status mark.
const SOURCE: &str = "components/avatar_status.rs";

/// `mov ebx, r8d; mov rsi, rcx; test r8b, r8b; sete dil; movzx eax, dl`.
const OPENING: [u8; 16] = [
    0x44, 0x89, 0xC3, 0x48, 0x89, 0xCE, 0x45, 0x84, 0xC0, 0x40, 0x0F, 0x94, 0xC7, 0x0F, 0xB6, 0xC2,
];
/// Where the opening starts, at the latest: after the pushes, the frame and the xmm spills.
const OPENS_WITHIN: usize = 0x80;
/// `movzx eax, bl; lea rcx, [rip + rel32]`: the jump table of the shapes, indexed by the status.
const TABLE: [u8; 6] = [0x0F, 0xB6, 0xC3, 0x48, 0x8D, 0x0D];
/// The largest geometry function (0x804 bytes on 2.0.101321).
const MAX_SIZE: usize = 0x1000;

/// `xor ebx, ebx; nop`, and the byte after it as the build has it: the loader writes a patch with
/// one store, which is 1, 2 or 4 bytes wide on Windows, never 3.
const STATUS_KEPT: [u8; 4] = [0x31, 0xDB, 0x90, OPENING[3]];
/// `xor r8d, r8d`, and the unchanged byte after it.
const STATUS_TESTED: [u8; 4] = [0x45, 0x31, 0xC0, OPENING[9]];

/// The string only the avatar's body and its render load: the id of the mark's animation.
const MORPH_ID: &[u8] = b"status-morph";
/// `mulss xmm7, xmm2`: the size of the mark, in eighths, before the table.
const EIGHTHS: [u8; 4] = [0xF3, 0x0F, 0x59, 0xFA];
/// `movzx eax, dl; lea rcx, [rip + rel32]`: the table of the holes, indexed by the status.
const HOLE_INDEX: [u8; 6] = [0x0F, 0xB6, 0xC2, 0x48, 0x8D, 0x0D];
/// `movsxd rax, [rcx + rax*4]; add rax, rcx; jmp rax`, after the `lea`'s displacement.
const HOLE_JUMP: [u8; 9] = [0x48, 0x63, 0x04, 0x81, 0x48, 0x01, 0xC8, 0xFF, 0xE0];
/// `test r9b, r9b`: what the online case opens on.
const VR_TESTED: [u8; 3] = [0x45, 0x84, 0xC9];
/// Online, idle, do not disturb, offline, streaming.
const STATUSES: usize = 5;
/// `xor eax, eax; nop`, and the unchanged first byte of the `lea`.
const STATUS_INDEXED: [u8; 4] = [0x31, 0xC0, 0x90, HOLE_INDEX[3]];

/// The patches that make every status mark the online one, all or none: on x86-64 the hole of a
/// mark at rest and the two of the animation's geometry, on arm64 the geometry's two.
pub fn shape_patches(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
    if ix.isa == Isa::Aarch64 {
        return shape_patches_arm64(ix).map(Vec::from);
    }
    if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
        return Err("the status shape is patched on Windows x86-64 only".into());
    }
    let mut sites = Vec::new();
    for func in ix.source(SOURCE).iter() {
        if func.end - func.start > MAX_SIZE {
            continue;
        }
        let Some(code) = ix.image.read(func.start, func.end - func.start) else {
            continue;
        };
        if let Some(at) = geometry_opening(code) {
            sites.push(func.start + at);
        }
    }
    sites.sort_unstable();
    sites.dedup();
    let [site] = sites[..] else {
        return Err(format!(
            "avatar status: {} geometry functions, not 1",
            sites.len()
        ));
    };
    Ok(vec![
        CodePatch::at(ix, hole_index(ix)?, &STATUS_INDEXED)?,
        CodePatch::at(ix, site, &STATUS_KEPT)?,
        CodePatch::at(ix, site + 6, &STATUS_TESTED)?,
    ])
}

/// The `movzx eax, dl` of the function that cuts the hole of a mark at rest.
fn hole_index(ix: &Index<'_>) -> Found<usize> {
    let callees = |starts: Vec<usize>| {
        let mut all: Vec<usize> = starts
            .into_iter()
            .filter_map(|start| ix.func(start).ok())
            .flat_map(|func| func.calls())
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    let avatar = ix.literal(MORPH_ID).iter().map(|f| f.start).collect();
    let sites: Vec<usize> = callees(callees(avatar))
        .into_iter()
        .filter_map(|start| {
            let func = ix.func(start).ok()?;
            let code = ix.image.read(func.start, func.size())?;
            hole_opening(code, func.start, |at| ix.image.read_u32(at)).map(|at| func.start + at)
        })
        .collect();
    match sites[..] {
        [site] => Ok(site),
        _ => Err(format!(
            "avatar status: {} functions cut the mark at rest, not 1",
            sites.len()
        )),
    }
}

/// Where the status indexes the table of the holes in `code`, the whole function at `start`:
/// after the size is taken in eighths, with a case inside the function for every status, no two
/// the same, and the online one reading the VR flag. `word` reads the table.
fn hole_opening(code: &[u8], start: usize, word: impl Fn(usize) -> Option<u32>) -> Option<usize> {
    let head = code.get(..OPENS_WITHIN.min(code.len()))?;
    let sized = memchr::memmem::find(head, &EIGHTHS)?;
    let at = sized + memchr::memmem::find(&head[sized..], &HOLE_INDEX)?;
    let next = at + HOLE_INDEX.len() + 4;
    let rel = i32::from_le_bytes(code.get(next - 4..next)?.try_into().ok()?);
    if !code.get(next..)?.starts_with(&HOLE_JUMP) {
        return None;
    }
    let table = (start + next).checked_add_signed(isize::try_from(rel).ok()?)?;
    let mut cases = Vec::with_capacity(STATUSES);
    for status in 0..STATUSES {
        let offset = word(table + 4 * status)?.cast_signed();
        let case = table
            .checked_add_signed(isize::try_from(offset).ok()?)?
            .checked_sub(start)
            .filter(|&case| case < code.len() && !cases.contains(&case))?;
        cases.push(case);
    }
    code[cases[0]..].starts_with(&VR_TESTED).then_some(at)
}

/// `tst w2, #0xff`: the status argument tested against online (0).
const TST_STATUS: u32 = 0x7200_1C5F;
/// `tst wzr, #0xff`: the same test of a status that is always online.
const TST_ONLINE: u32 = 0x7200_1FFF;
/// `mov xN, x2` is `0xAA0203E0 | N`.
const KEEP_STATUS: u32 = 0xAA02_03E0;
/// `mov xN, xzr` is `0xAA1F03E0 | N`.
const KEEP_ONLINE: u32 = 0xAA1F_03E0;
/// Where the opening starts on arm64, at the latest: after the stack frame and the register saves.
const ARM64_OPENS_WITHIN: usize = 0x40;
/// How far after the test the status is moved into a callee-saved register.
const ARM64_KEPT_WITHIN: usize = 0x40;

/// [`shape_patches`] on arm64: the geometry function is the one in `components/avatar_status.rs`
/// that tests `w2` against zero near its start, keeps `x2` in a callee-saved register and reads it
/// back through a jump table (`br`).
fn shape_patches_arm64(ix: &Index<'_>) -> Found<[CodePatch; 2]> {
    let mut sites = Vec::new();
    for func in ix.source(SOURCE).iter() {
        if func.end - func.start > MAX_SIZE {
            continue;
        }
        let Some(code) = ix.image.read(func.start, func.end - func.start) else {
            continue;
        };
        if let Some(at) = arm64_opening(code) {
            sites.push((func.start + at.0, func.start + at.1));
        }
    }
    sites.sort_unstable();
    sites.dedup();
    let [(test, keep)] = sites[..] else {
        return Err(format!(
            "avatar status: {} geometry functions, not 1",
            sites.len()
        ));
    };
    let kept = ix
        .image
        .read_u32(keep)
        .ok_or_else(|| format!("{keep:#x} is unmapped"))?;
    let reg = kept & 0x1F;
    Ok([
        CodePatch::at(ix, test, &TST_ONLINE.to_le_bytes())?,
        CodePatch::at(ix, keep, &(KEEP_ONLINE | reg).to_le_bytes())?,
    ])
}

/// The offsets of the `tst w2, #0xff` and of the `mov xN, x2` after it in `code` (a whole
/// function), when it also holds an indirect `br` (the shape table's jump).
fn arm64_opening(code: &[u8]) -> Option<(usize, usize)> {
    let word = |at: usize| {
        code.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let test = (0..ARM64_OPENS_WITHIN)
        .step_by(4)
        .find(|&at| word(at) == Some(TST_STATUS))?;
    let keep = (test + 4..test + 4 + ARM64_KEPT_WITHIN)
        .step_by(4)
        .find(|&at| word(at).is_some_and(|w| w & !0x1F == KEEP_STATUS))?;
    // `br xN`: 0xD61F0000 | N << 5.
    (0..code.len())
        .step_by(4)
        .any(|at| word(at).is_some_and(|w| w & 0xFFFF_FC1F == 0xD61F_0000))
        .then_some((test, keep))
}

/// Where the status mark's geometry function opens in `code`, which holds the whole function:
/// the opening within [`OPENS_WITHIN`] and the shape table's index somewhere after it.
fn geometry_opening(code: &[u8]) -> Option<usize> {
    let head = code.get(..OPENS_WITHIN + OPENING.len())?;
    let at = memchr::memmem::find(head, &OPENING)?;
    memchr::memmem::find(&code[at + OPENING.len()..], &TABLE)?;
    Some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn function(pad: usize, table: bool) -> Vec<u8> {
        let mut code = vec![0x56; pad];
        code.extend(OPENING);
        code.extend([0x90; 40]);
        if table {
            code.extend(TABLE);
            code.extend([0, 0, 0, 0]);
        }
        code.extend([0x90; OPENS_WITHIN]);
        code
    }

    #[test]
    fn the_opening_is_found_with_its_table() {
        assert_eq!(geometry_opening(&function(0x60, true)), Some(0x60));
        assert_eq!(geometry_opening(&function(0, true)), Some(0));
    }

    #[test]
    fn a_function_without_the_table_or_with_a_late_opening_is_not_it() {
        assert_eq!(geometry_opening(&function(0x60, false)), None);
        assert_eq!(geometry_opening(&function(OPENS_WITHIN + 1, true)), None);
        assert_eq!(geometry_opening(&[]), None);
    }

    /// A function at 0x1000 that cuts the holes, and its table at 0x3000: `cases` are the offsets
    /// in the function each status goes to.
    fn hole(cases: [usize; STATUSES]) -> (Vec<u8>, impl Fn(usize) -> Option<u32>) {
        let mut code = vec![0x56; 0x40];
        code.extend(EIGHTHS);
        code.extend(HOLE_INDEX);
        let next = code.len() + 4;
        code.extend((0x3000 - (0x1000 + next) as i32).to_le_bytes());
        code.extend(HOLE_JUMP);
        code.extend(VR_TESTED);
        code.resize(0x100, 0x90);
        let word = move |at: usize| {
            let case = cases.get(at.checked_sub(0x3000)? / 4)?;
            Some((0x1000 + *case as i32 - 0x3000).cast_unsigned())
        };
        (code, word)
    }

    #[test]
    fn the_hole_of_a_mark_at_rest_is_found_by_its_table() {
        let online = 0x40 + 4 + 6 + 4 + 9;
        let (code, word) = hole([online, 0x80, 0x90, 0xA0, 0xB0]);
        let at = hole_opening(&code, 0x1000, word).unwrap();
        assert_eq!(at, 0x44);
        // What the patch rewrites, and the byte it writes back.
        assert_eq!(code[at..at + 3], [0x0F, 0xB6, 0xC2]);
        assert_eq!(STATUS_INDEXED[3], code[at + 3]);
        assert_eq!(STATUS_INDEXED.len(), 4);
    }

    #[test]
    fn another_table_on_dl_is_not_the_hole() {
        let online = 0x40 + 4 + 6 + 4 + 9;
        for cases in [
            // The first case does not read the flag; two statuses alike; a case outside.
            [0x70, 0x80, 0x90, 0xA0, 0xB0],
            [online, 0x80, 0x80, 0xA0, 0xB0],
            [online, 0x80, 0x90, 0xA0, 0x100],
        ] {
            let (code, word) = hole(cases);
            assert_eq!(hole_opening(&code, 0x1000, word), None, "{cases:x?}");
        }
        // No table, no size before it, or no code.
        let (mut code, _) = hole([online, 0x80, 0x90, 0xA0, 0xB0]);
        assert_eq!(hole_opening(&code, 0x1000, |_| None), None);
        code[0x40] = 0x90;
        let (_, word) = hole([online, 0x80, 0x90, 0xA0, 0xB0]);
        assert_eq!(hole_opening(&code, 0x1000, word), None);
        assert_eq!(hole_opening(&[], 0x1000, |_| None), None);
    }

    fn words(ws: &[u32]) -> Vec<u8> {
        ws.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn the_arm64_opening_is_the_test_and_the_move_with_a_jump_table() {
        let nop = 0xD503_201F;
        let code = words(&[nop, TST_STATUS, nop, KEEP_STATUS | 20, nop, 0xD61F_0140]);
        assert_eq!(arm64_opening(&code), Some((4, 12)));
        // No jump table, or no test: not the geometry function.
        assert_eq!(arm64_opening(&code[..20]), None);
        assert_eq!(
            arm64_opening(&words(&[nop, KEEP_STATUS | 20, 0xD61F_0140])),
            None
        );
    }

    #[test]
    fn the_patches_read_the_shipped_instructions() {
        // `mov ebx, r8d` and `test r8b, r8b`, six bytes apart, are what the patches rewrite.
        assert_eq!(&OPENING[..3], [0x44, 0x89, 0xC3]);
        assert_eq!(&OPENING[6..9], [0x45, 0x84, 0xC0]);
        // The fourth byte is the next instruction's first, written back unchanged, so each patch
        // is a width the loader can store at once.
        assert_eq!(STATUS_KEPT[3], OPENING[3]);
        assert_eq!(STATUS_TESTED[3], OPENING[9]);
        assert!(matches!(STATUS_KEPT.len(), 1 | 2 | 4));
        assert!(matches!(STATUS_TESTED.len(), 1 | 2 | 4));
    }
}
