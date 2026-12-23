//! Locator for `ClientAccessGate`'s reader (task 2.4.26).
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! The function that loads the blocked
//! sign-in page's string, `"desktop_access_gate_blocked"` (`"access gate shown blocked"` from
//! 2.0.101917 on, [`BLOCKED_PAGE`]), calls a short chain two calls deep — a
//! stub of at most 64 bytes whose own first call is the reader itself.
//!
//! Unlike every other locator in this module, this one is not a masked AOB entry in
//! `signatures/phoenix.toml`: it runs the reference mod search live, against whatever image is loaded,
//! using only the facts [`Image`] and [`CallIndex`] already give every locator here (a string
//! anchor, who calls what, a function's own size). That is also why it needs no signature at
//! all — the reference mod chose this shape for the same reason this task has no AOB entry to put in the
//! table: deriving one needs a real Phoenix dump, which is not available (`docs/AGENTS.md`'s rule
//! against committing or guessing raw bytes). The search below has none of that: it decodes
//! nothing, reads no dump, and finds the answer afresh from whatever `.text`/`.rdata` the running
//! process actually has mapped.
//!
//! **A second, independent port of the same function exists**, `phoecord_sigs::locate::
//! access_gate` (the `phoecord-sigs` crate, task 2.4.22), a closer line-for-line port that decodes
//! through `Index`/`Op`/`flow` rather than a byte-level `call rel32` scan. It is not wired into
//! `phoecord_sigs::targets::Targets` and nothing in `phoecord-loader` calls it yet, so it finds
//! nothing live today. This locator is the one actually driving `hooks::access_gate`; folding the
//! two into one is natural follow-up work (`docs/phase-2/README.md`, task 2.4.26's row), not done
//! here to keep this change small and isolated from the `Targets`/`structural` machinery.
//!
//! **Live-verified** against real Phoenix 0.1.0.2498 (not in `signatures/phoenix.toml` at all, so
//! every AOB-based hook stays off there): found at rva `0x737cd8d`, the same address with and
//! without the reference mod also injected, owner-confirmed on the account (ledger, 2026-12-05).

use super::{CallIndex, Found, Image, LocatorError, exactly_one};

/// What the blocked sign-in page names, in the order tried: the event it tracked up to
/// 2.0.101828, then the log line it writes from Canary 2.0.101917 (and Stable 2.0.101989, #1135),
/// which dropped the event. Same pair as `phoecord_sigs::locate::access_gate`'s `GATE_PAGE`.
const BLOCKED_PAGE: [&str; 2] = ["desktop_access_gate_blocked", "access gate shown blocked"];

/// The first of [`BLOCKED_PAGE`] this image has exactly once. With neither, the first error that
/// is not a plain miss (a string seen twice says more than "not found"), else `Missing` naming
/// both strings. With it, whether it is the log line: such a page also asks for the state it logs.
fn blocked_page_string(image: &Image<'_>) -> Result<(u32, bool), LocatorError> {
    let mut errors = Vec::new();
    for anchor in BLOCKED_PAGE {
        match image.find_str(anchor) {
            Ok(rva) => return Ok((rva, anchor == BLOCKED_PAGE[1])),
            Err(e) => errors.push(e),
        }
    }
    Err(errors
        .into_iter()
        .find(|e| !matches!(e, LocatorError::Missing { .. }))
        .unwrap_or_else(|| LocatorError::Missing {
            what: format!("strings {:?} and {:?}", BLOCKED_PAGE[0], BLOCKED_PAGE[1]),
        }))
}

/// A stub this small is a thin wrapper, not logic of its own (the reference mod's own threshold).
const STUB_MAX: u32 = 64;

/// `ClientAccessGate`'s reader entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessGateRead {
    pub rva: u32,
}

/// Whether `rva` is a function's own start, by the function table, or (none built) by only
/// being inside `.text`.
pub(crate) fn is_function_start(image: &Image<'_>, rva: u32) -> bool {
    if image.functions.is_empty() {
        image.text.contains(rva)
    } else {
        image
            .functions
            .binary_search_by_key(&rva, |(b, _)| *b)
            .is_ok()
    }
}

/// `call rel32` targets inside `[begin, end)`, each with the code right after the call (as far as
/// `[begin, end)` reaches), in address order, duplicates kept: one function's own list of calls,
/// the direction [`CallIndex`] does not keep (it maps a target to its callers, not a caller to
/// its targets in order) and this locator's two shapes both need.
fn calls_with_tail<'img>(image: &'img Image<'_>, begin: u32, end: u32) -> Vec<(u32, &'img [u8])> {
    let Some(code) = image.text.at(begin) else {
        return Vec::new();
    };
    let code = &code[..((end - begin) as usize).min(code.len())];
    let disp = |at: usize| {
        code.get(at..at + 4)
            .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let mut out = Vec::new();
    for (i, &byte) in code.iter().enumerate() {
        let here = begin + i as u32;
        if byte == 0xE8
            && let Some(rel) = disp(i + 1)
            && let Some(t) = u32::try_from(i64::from(here + 5) + i64::from(rel)).ok()
            && is_function_start(image, t)
        {
            out.push((t, &code[i + 5..]));
        }
    }
    out
}

/// Every `call rel32` target inside `[begin, end)`, in address order, duplicates kept.
fn calls_in(image: &Image<'_>, begin: u32, end: u32) -> Vec<u32> {
    calls_with_tail(image, begin, end)
        .into_iter()
        .map(|(t, _)| t)
        .collect()
}

/// `cmp al, 2`: the page's own `!= 2` check, right after the call, when the compiler inlines the
/// stub into the page (see [`inlined_reads`]).
const CMP_AL_2: [u8; 2] = [0x3C, 0x02];
/// `cmp eax, 2`, the same check when the call's result stayed in the wider register.
const CMP_EAX_2: [u8; 3] = [0x83, 0xF8, 0x02];

/// `call rel32` targets inside `[begin, end)` whose very next bytes are [`CMP_AL_2`] or
/// [`CMP_EAX_2`] (2.4.32, first needed on Canary 2.0.101405): a build whose compiler inlines the
/// `signed_in && access(..) != 2` stub into the page itself loses [`calls_in`]'s two-call shape,
/// because the page then calls the reader directly — more than once, for more than one check, so
/// only the call next to the page's own `!= 2` compare is picked. No general decoder is added for
/// this (module doc): both patterns are checked by their exact bytes, which only a compare of the
/// call's own return register (`al`/`eax`, not some other value merely read nearby) can produce.
///
/// From Canary 2.0.101917 (Stable 2.0.101989, #1135) the page also compares another function's
/// answer with 2, the state it writes to the log. The page asks that one once and the gate's
/// reader twice (`!= 2`, then `test al, 1`), which tells them apart: with more than one
/// candidate, or on such a page (`logs_state`), only those the page calls more than once stay.
fn inlined_reads(image: &Image<'_>, begin: u32, end: u32, logs_state: bool) -> Vec<u32> {
    let calls = calls_with_tail(image, begin, end);
    let mut reads: Vec<u32> = calls
        .iter()
        .filter(|(_, tail)| tail.starts_with(&CMP_AL_2) || tail.starts_with(&CMP_EAX_2))
        .map(|(t, _)| *t)
        .collect();
    reads.sort_unstable();
    reads.dedup();
    if reads.len() > 1 || logs_state {
        reads.retain(|read| calls.iter().filter(|(t, _)| t == read).count() > 1);
    }
    reads
}

/// Locates `ClientAccessGate`'s reader by the reference mod's own shape (module doc): the function loading
/// [`BLOCKED_PAGE`]'s calls, taken two at a time, where the first of a pair is a
/// stub of at most 64 bytes whose own first call is the second of the pair. A build whose compiler
/// inlines that stub away ([`inlined_reads`]) takes over when the shape above finds nothing.
pub fn find(image: &Image<'_>) -> Result<Found<AccessGateRead>, LocatorError> {
    let (string_rva, logs_state) = blocked_page_string(image)?;
    let index = CallIndex::build(image);
    let page = exactly_one(
        "function loading the blocked-page string",
        index.loaders(image, string_rva),
    )?;
    let (page_begin, page_end) = image.function_of(page).ok_or_else(|| LocatorError::Bad {
        what: "blocked-page function".into(),
        why: "its own start has no .pdata entry".into(),
    })?;
    let mut reads: Vec<u32> = calls_in(image, page_begin, page_end)
        .windows(2)
        .filter_map(|pair| {
            let (stub_begin, stub_end) = image.function_of(pair[0])?;
            if stub_end - stub_begin > STUB_MAX {
                return None;
            }
            let first = *calls_in(image, stub_begin, stub_end).first()?;
            (first == pair[1]).then_some(pair[1])
        })
        .collect();
    if reads.is_empty() {
        reads = inlined_reads(image, page_begin, page_end, logs_state);
    }
    // The same stub → reader chain can legitimately show up at more than one adjacent pair of
    // calls (the blocked-page function calling the same stub more than once); that is one
    // candidate seen twice, not two candidates.
    reads.sort_unstable();
    reads.dedup();
    let rva = exactly_one("ClientAccessGate reader", reads)?;
    Ok(Found::new(
        AccessGateRead { rva },
        "blocked-page string's loader's own calls, a <=64-byte stub whose first call is the next \
         call in that list (the reference mod shape, ported; no AOB signature involved), or, with that \
         stub inlined away, the one call the page's own code compares against 2 right after",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locators::Region;

    /// `page` @0x1000 loads the string then calls `stub` (small) then `reader` (also `stub`'s own
    /// first call); `other` @0x1090 is never called by anything above and must not be picked.
    fn image() -> Image<'static> {
        let mut text = vec![0x90u8; 0x100];
        // page @0x1000: lea rcx, [rip + disp] -> the string ; call stub ; call reader ; ret
        // (the shape: `page`'s second call also happens to be `stub`'s own first call)
        text[0x00..0x03].copy_from_slice(&[0x48, 0x8D, 0x0D]);
        text[0x03..0x07].copy_from_slice(&((0x8002i64 - 0x1007) as i32).to_le_bytes());
        text[0x07] = 0xE8;
        text[0x08..0x0C].copy_from_slice(&((0x1030i64 - 0x100C) as i32).to_le_bytes());
        text[0x0C] = 0xE8;
        text[0x0D..0x11].copy_from_slice(&((0x1060i64 - 0x1011) as i32).to_le_bytes());
        text[0x11] = 0xC3;
        // stub @0x1030: call reader ; ret (small; its own first call is also `page`'s next call)
        text[0x30] = 0xE8;
        text[0x31..0x35].copy_from_slice(&((0x1060i64 - 0x1035) as i32).to_le_bytes());
        text[0x35] = 0xC3;
        // reader @0x1060: mov al, 1 ; ret
        text[0x60] = 0xC3;
        // other @0x1090: a function nothing above calls; must not be picked
        text[0x90] = 0xC3;
        let rdata = b"..desktop_access_gate_blocked..";
        Image {
            text: Region {
                rva: 0x1000,
                bytes: Box::leak(text.into_boxed_slice()),
            },
            rdata: Region {
                rva: 0x8000,
                bytes: Box::leak(rdata.to_vec().into_boxed_slice()),
            },
            functions: vec![
                (0x1000, 0x1020),
                (0x1030, 0x1036),
                (0x1060, 0x1061),
                (0x1090, 0x1091),
            ],
            image_base: 0,
        }
    }

    #[test]
    fn finds_the_reader_two_calls_deep_through_a_small_stub() {
        let found = find(&image()).unwrap();
        assert_eq!(found.value.rva, 0x1060);
    }

    #[test]
    fn missing_string_is_not_guessed() {
        let mut img = image();
        img.rdata = Region {
            rva: 0x8000,
            bytes: b"",
        };
        assert!(matches!(find(&img), Err(LocatorError::Missing { .. })));
    }

    #[test]
    fn a_stub_too_big_is_not_the_shape() {
        let mut img = image();
        // Widen `stub`'s own function bounds past STUB_MAX.
        img.functions[1] = (0x1030, 0x1030 + STUB_MAX + 1);
        assert!(matches!(find(&img), Err(LocatorError::Missing { .. })));
    }

    /// `page` @0x1000 with its stub inlined away (2.4.32): it calls `reader` directly, twice —
    /// once right before `cmp al, 2` (what `find` must pick), once right before `test al, 1` for
    /// an unrelated check (what it must not pick, nor count as a second candidate).
    fn inlined_image() -> Image<'static> {
        let mut text = vec![0x90u8; 0x100];
        text[0x00..0x03].copy_from_slice(&[0x48, 0x8D, 0x15]);
        text[0x03..0x07].copy_from_slice(&((0x8002i64 - 0x1007) as i32).to_le_bytes());
        text[0x07] = 0xE8;
        text[0x08..0x0C].copy_from_slice(&((0x1060i64 - 0x100C) as i32).to_le_bytes());
        text[0x0C..0x0E].copy_from_slice(&[0x3C, 0x02]);
        text[0x0E] = 0xE8;
        text[0x0F..0x13].copy_from_slice(&((0x1060i64 - 0x1013) as i32).to_le_bytes());
        text[0x13..0x15].copy_from_slice(&[0xA8, 0x01]);
        text[0x15] = 0xC3;
        text[0x60] = 0xC3;
        let rdata = b"..desktop_access_gate_blocked..";
        Image {
            text: Region {
                rva: 0x1000,
                bytes: Box::leak(text.into_boxed_slice()),
            },
            rdata: Region {
                rva: 0x8000,
                bytes: Box::leak(rdata.to_vec().into_boxed_slice()),
            },
            functions: vec![(0x1000, 0x1020), (0x1060, 0x1061)],
            image_base: 0,
        }
    }

    #[test]
    fn an_inlined_stub_is_found_by_the_call_a_compare_with_two_follows() {
        let found = find(&inlined_image()).unwrap();
        assert_eq!(found.value.rva, 0x1060);
    }

    /// Stable 2.0.101989's page (#1135): the old event string is gone, the log line names it
    /// instead, and a second function's answer (`state` @0x1080, asked once) is also compared
    /// with 2 right after its call. The reader is the one asked twice.
    fn logged_image() -> Image<'static> {
        let mut text = vec![0x90u8; 0x100];
        // page @0x1000: call reader ; cmp al, 2 ; call reader ; test al, 1 ;
        // call state ; cmp al, 2 ; lea rdx, [rip + string] ; ret
        text[0x00] = 0xE8;
        text[0x01..0x05].copy_from_slice(&((0x1060i64 - 0x1005) as i32).to_le_bytes());
        text[0x05..0x07].copy_from_slice(&[0x3C, 0x02]);
        text[0x07] = 0xE8;
        text[0x08..0x0C].copy_from_slice(&((0x1060i64 - 0x100C) as i32).to_le_bytes());
        text[0x0C..0x0E].copy_from_slice(&[0xA8, 0x01]);
        text[0x0E] = 0xE8;
        text[0x0F..0x13].copy_from_slice(&((0x1080i64 - 0x1013) as i32).to_le_bytes());
        text[0x13..0x15].copy_from_slice(&[0x3C, 0x02]);
        text[0x15..0x18].copy_from_slice(&[0x48, 0x8D, 0x15]);
        text[0x18..0x1C].copy_from_slice(&((0x8002i64 - 0x101C) as i32).to_le_bytes());
        text[0x1C] = 0xC3;
        text[0x60] = 0xC3;
        text[0x80] = 0xC3;
        let rdata = b"..access gate shown blocked..";
        Image {
            text: Region {
                rva: 0x1000,
                bytes: Box::leak(text.into_boxed_slice()),
            },
            rdata: Region {
                rva: 0x8000,
                bytes: Box::leak(rdata.to_vec().into_boxed_slice()),
            },
            functions: vec![(0x1000, 0x1020), (0x1060, 0x1061), (0x1080, 0x1081)],
            image_base: 0,
        }
    }

    #[test]
    fn the_log_line_anchors_the_page_and_the_reader_is_the_call_asked_twice() {
        let found = find(&logged_image()).unwrap();
        assert_eq!(found.value.rva, 0x1060);
    }

    #[test]
    fn the_logged_state_is_not_the_reader_when_the_readers_compare_changes() {
        let mut img = logged_image();
        let mut text = img.text.bytes.to_vec();
        // The first `cmp al, 2` becomes `test al, al`: only the state's compare is left.
        text[0x05..0x07].copy_from_slice(&[0x84, 0xC0]);
        img.text.bytes = Box::leak(text.into_boxed_slice());
        assert!(matches!(find(&img), Err(LocatorError::Missing { .. })));
    }

    #[test]
    fn neither_page_string_is_a_miss_naming_both() {
        let mut img = logged_image();
        img.rdata = Region {
            rva: 0x8000,
            bytes: b"",
        };
        let err = find(&img).unwrap_err();
        assert!(matches!(err, LocatorError::Missing { .. }));
        assert!(
            err.to_string().contains("access gate shown blocked"),
            "{err}"
        );
    }

    /// The reader this search finds on real builds, next to what the structural locator
    /// (`phoecord_sigs::locate::access_gate`, the one the worker runs later) finds on the same
    /// file: the two must agree, or the early hook would patch something else. Runs only when
    /// `PHOECORD_PHOENIX_EXE` names local `Discord.exe` files (separated like `PATH`): client
    /// binaries never go into the repository.
    #[test]
    fn finds_the_structural_read_on_the_given_builds() {
        let Some(paths) = std::env::var_os("PHOECORD_PHOENIX_EXE") else {
            eprintln!("PHOECORD_PHOENIX_EXE is not set: nothing to check");
            return;
        };
        for path in std::env::split_paths(&paths) {
            let name = path.display().to_string();
            let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
            let pe = crate::pe::Pe::parse(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
            let image = Image::from_pe(&pe).unwrap_or_else(|| panic!("{name}: no .text"));
            let started = std::time::Instant::now();
            let found = find(&image).unwrap_or_else(|e| panic!("{name}: {e}"));
            eprintln!(
                "{name}: early read at {:#x} in {} ms",
                found.value.rva,
                started.elapsed().as_millis()
            );
            let targets = crate::structural::locate(&pe, pe.image_base as usize, None)
                .unwrap_or_else(|| panic!("{name}: no function table"));
            assert_eq!(
                targets.access_gate.as_ref().ok().copied(),
                Some(found.value.rva as usize),
                "{name}: the structural read is {:?}",
                targets.access_gate
            );
        }
    }
}
