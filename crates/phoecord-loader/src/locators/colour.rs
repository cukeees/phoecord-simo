//! Locator for the client's colour builder (task 3.1.4): `fn(out: &mut Hsla, rgba: u32)`.
//!
//! Phoenix builds every colour it draws from a packed `0xRRGGBBAA` (red in the top byte) through
//! this one function: it byte-swaps the value, divides by 255 in a helper and converts to HSL.
//! Literal colours in the client's code and palette colours go through it alike (about 2730 call
//! sites on `0.1.0.2208`), so a detour at its entry ([`crate::hooks::colour_remap`]) can draw any
//! colour as another one (`theme.toml`'s `[remap]`).
//!
//! The compiler emitted **three copies** of it on `0.1.0.2208` (the main one and two with a
//! handful of callers each; `phoecord-recon`, "3.1.4 prep", 2026-12-04). Their bodies are the
//! same, but each calls its own RGBA -> float helper (three helpers, different code), so only the
//! bytes up to that call are shared. All of them are hooked: a colour built through a missed copy
//! would keep its own value. The masked AOB covers the prologue (stack size and save-slot offsets masked)
//! up to the call into the RGBA → float helper and the first loads of its result; it matches
//! exactly those three on that build.
//!
//! Every match must also start a function (`.pdata`) and its helper call must land in `.text`:
//! two facts on top of the bytes, so a lookalike elsewhere in the binary is refused rather than
//! hooked. The helpers are not compared: on `0.1.0.2208` each copy calls a different one. More
//! than [`MAX_COPIES`] matches is `Ambiguous`.
//!
//! Checked against Phoenix `0.1.0.2208` only: `phoecord check` finds the 3 copies, and the main one
//! was remapped live (3.1.4). The layout test reads the helpers' first bytes as read in that probe.

use super::{Found, Image, LocatorError};
use crate::aob::Pattern;

/// The builder's prologue through the call into its helper and the first loads of its result.
pub(crate) const BUILDER_AOB: &str = "56 57 48 83 EC ?? 44 0F 29 4C 24 ?? 44 0F 29 44 24 ?? \
     0F 29 7C 24 ?? 0F 29 74 24 ?? 48 89 CE 48 8D 7C 24 ?? 48 89 F9 E8 ?? ?? ?? ?? \
     F3 0F 10 0F F3 0F 10 47 04 F3 0F 10 57 08 0F 28 D8 F3 0F 5F";

/// Offset of the `call rel32` (`E8`) into the helper inside a match.
const HELPER_CALL: usize = 39;

/// Most copies the locator accepts (3 on `0.1.0.2208`).
pub const MAX_COPIES: usize = 8;

/// How a copy reads its `u32` colour, told by its helper's code ([`layout_of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// `0xRRGGBBAA`: the helper byte-swaps the value and unpacks it whole (the main copy).
    Rgba,
    /// `0x00RRGGBB`, alpha fixed at 1: the helper byte-swaps the value and takes the colour from
    /// its low three bytes; the top byte is ignored.
    Rgb24,
    /// `0xAABBGGRR`: the helper converts the lowest byte first, no byte swap.
    Abgr,
}

impl Layout {
    pub fn name(self) -> &'static str {
        match self {
            Layout::Rgba => "rgba",
            Layout::Rgb24 => "rgb",
            Layout::Abgr => "abgr",
        }
    }
}

/// How many bytes of a helper [`layout_of`] reads.
const HELPER_WINDOW: usize = 64;

/// Tells a helper's layout from its first bytes (read live on 0.1.0.2208, 3.1.4 probe):
/// `bswap edx` (`0F CA`) then `movd xmm, edx` (`66 0F 6E /r`, register form on `edx`) is
/// [`Layout::Rgba`]; `bswap edx` then `movzx esi, dh` (`0F B6 F6`) is [`Layout::Rgb24`]; no
/// `bswap edx` and a `cvtsi2ss` (`F3 0F 2A`) is [`Layout::Abgr`]. Anything else is `None`: that
/// copy is not hooked, since a colour read in an unknown layout cannot be remapped safely.
pub fn layout_of(code: &[u8]) -> Option<Layout> {
    let code = &code[..code.len().min(HELPER_WINDOW)];
    let find = |needle: &[u8]| code.windows(needle.len()).position(|w| w == needle);
    let movd_from_edx = code
        .windows(4)
        .position(|w| w[..3] == [0x66, 0x0F, 0x6E] && w[3] & 0xC7 == 0xC2);
    match find(&[0x0F, 0xCA]) {
        Some(swap) => {
            let after = |at: Option<usize>| at.is_some_and(|at| at > swap);
            if after(movd_from_edx) {
                Some(Layout::Rgba)
            } else if after(find(&[0x0F, 0xB6, 0xF6])) {
                Some(Layout::Rgb24)
            } else {
                None
            }
        }
        None => find(&[0xF3, 0x0F, 0x2A]).map(|_| Layout::Abgr),
    }
}

/// The colour builder's copies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColourBuilders {
    /// Entry RVAs of every copy, ascending.
    pub rvas: Vec<u32>,
    /// RVA of the RGBA → float helper each copy calls, in the order of `rvas`.
    pub helper_rvas: Vec<u32>,
    /// Each copy's layout, in the order of `rvas`; `None`: not told, not hooked.
    pub layouts: Vec<Option<Layout>>,
}

/// Locates every copy of the colour builder.
pub fn find(image: &Image<'_>) -> Result<Found<ColourBuilders>, LocatorError> {
    const WHAT: &str = "rgba -> Hsla colour builder";
    let pattern = Pattern::parse(BUILDER_AOB).expect("locator AOB is a fixed, valid pattern");
    let text = image.text.bytes;
    let mut rvas = Vec::new();
    let mut helper_rvas = Vec::new();
    let mut layouts = Vec::new();
    for off in pattern.find_all(text) {
        let rva = image.text.rva + off as u32;
        if image.functions.binary_search_by_key(&rva, |f| f.0).is_err() {
            return Err(LocatorError::Bad {
                what: WHAT.into(),
                why: format!("a match at {rva:#x} does not start a function"),
            });
        }
        let at = off + HELPER_CALL;
        let rel = i32::from_le_bytes(text[at + 1..at + 5].try_into().expect("4 bytes"));
        let helper = rva as i64 + HELPER_CALL as i64 + 5 + rel as i64;
        let text_end = image.text.rva as i64 + text.len() as i64;
        if helper < image.text.rva as i64 || helper >= text_end {
            return Err(LocatorError::Bad {
                what: WHAT.into(),
                why: format!("the match at {rva:#x} calls {helper:#x}, outside .text"),
            });
        }
        rvas.push(rva);
        helper_rvas.push(helper as u32);
        let start = (helper - image.text.rva as i64) as usize;
        layouts.push(layout_of(&text[start..]));
    }
    if rvas.is_empty() {
        return by_helper(image).ok_or(LocatorError::Missing { what: WHAT.into() });
    }
    if rvas.len() > MAX_COPIES {
        return Err(LocatorError::Ambiguous {
            what: WHAT.into(),
            count: rvas.len(),
        });
    }
    if layouts.iter().all(Option::is_none) {
        return Err(LocatorError::Bad {
            what: WHAT.into(),
            why: "no copy's colour layout could be told from its helper".into(),
        });
    }
    let named: Vec<&str> = layouts
        .iter()
        .map(|l| l.map_or("unknown, not hooked", Layout::name))
        .collect();
    let how = format!(
        "masked AOB on the builder's prologue, {} cop{} each starting a function and calling a \
         helper in .text, layouts by the helpers' code: {} (phoecord-recon, 2026-12-04)",
        rvas.len(),
        if rvas.len() == 1 { "y" } else { "ies" },
        named.join(", ")
    );
    Ok(Found::new(
        ColourBuilders {
            rvas,
            helper_rvas,
            layouts,
        },
        how,
    ))
}

/// The RGBA -> float helper's start: `mov rax, rcx; bswap edx; movd xmm0, edx` (a leaf, so it has
/// no `.pdata` entry).
const RGBA_HELPER: [u8; 9] = [0x48, 0x89, 0xC8, 0x0F, 0xCA, 0x66, 0x0F, 0x6E, 0xC2];
/// How far into the builder its call of the helper is (39 bytes on 0.1.0.2498 and 2.0.x, after
/// the prologue that saves four xmm registers).
const HELPER_REACH: u32 = 0x40;
/// The builder has thousands of callers (2205 on 0.1.0.2498, 2621 on 2.0.101321): at least this
/// many, and [`MANY`] times as many as any other candidate.
const MIN_CALLS: u32 = 256;
const MANY: u32 = 16;

/// Second route (Discord 2.0.x, whose builder's prologue the AOB no longer matches): the one RGBA
/// helper by its own first instructions, and the one function that calls it within its first
/// [`HELPER_REACH`] bytes and is called thousands of times. Every other caller of the helper (a
/// few dozen) calls it deep inside a larger function. On 0.1.0.2498 this gives the AOB's copy; on
/// 2.0.101321 (`0xd907623`) and 2.0.101329 (`0xc2f9299`) the builder has some 2600 callers.
fn by_helper(image: &Image<'_>) -> Option<Found<ColourBuilders>> {
    let text = image.text.bytes;
    let helpers: Vec<u32> = memchr::memmem::find_iter(text, &RGBA_HELPER)
        .map(|off| image.text.rva + off as u32)
        .collect();
    let [helper] = helpers[..] else {
        return None;
    };
    let mut builders: Vec<u32> = memchr::memchr_iter(0xE8, text)
        .filter_map(|off| {
            let rel = i32::from_le_bytes(text.get(off + 1..off + 5)?.try_into().ok()?);
            let site = image.text.rva.checked_add(off as u32)?;
            let to = (i64::from(site) + 5 + i64::from(rel)) as u32;
            (to == helper).then_some(site)
        })
        .filter_map(|site| {
            let (start, _) = image.function_of(site)?;
            (site - start < HELPER_REACH).then_some(start)
        })
        .collect();
    builders.sort_unstable();
    builders.dedup();
    // `.pdata` splits functions into chunks, so a few chunk starts also sit close to a helper call;
    // the builder is the one every colour goes through: thousands of calls, the others a few.
    let mut calls = vec![0u32; builders.len()];
    for off in memchr::memchr_iter(0xE8, text) {
        let Some(rel) = text.get(off + 1..off + 5) else {
            continue;
        };
        let rel = i32::from_le_bytes(rel.try_into().ok()?);
        let to = (i64::from(image.text.rva) + off as i64 + 5 + i64::from(rel)) as u32;
        if let Ok(at) = builders.binary_search(&to) {
            calls[at] += 1;
        }
    }
    let top = calls.iter().copied().max()?;
    let builder = match builders
        .iter()
        .zip(&calls)
        .filter(|&(_, &n)| n * MANY >= top)
        .collect::<Vec<_>>()[..]
    {
        [(&builder, &n)] if n >= MIN_CALLS => builder,
        _ => return None,
    };
    let layout = layout_of(image.text.at(helper)?)?;
    Some(Found::new(
        ColourBuilders {
            rvas: vec![builder],
            helper_rvas: vec![helper],
            layouts: vec![Some(layout)],
        },
        format!(
            "the one RGBA helper by its code, and the function calling it within its first \
             {HELPER_REACH:#x} bytes that has thousands of callers (Discord 2.0.x): {}",
            layout.name()
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locators::Region;

    fn pattern_bytes() -> Vec<u8> {
        BUILDER_AOB
            .split_whitespace()
            .map(|t| {
                if t == "??" {
                    0x28
                } else {
                    u8::from_str_radix(t, 16).unwrap()
                }
            })
            .collect()
    }

    const TEXT_RVA: u32 = 0x1000;
    const HELPER: u32 = 0x1F00;

    /// A copy of the builder at `at`, its call aimed at `helper`.
    fn put(text: &mut [u8], at: usize, helper: u32) {
        let bytes = pattern_bytes();
        text[at..at + bytes.len()].copy_from_slice(&bytes);
        let call = at + HELPER_CALL;
        let next = TEXT_RVA as i64 + call as i64 + 5;
        let rel = (helper as i64 - next) as i32;
        text[call + 1..call + 5].copy_from_slice(&rel.to_le_bytes());
    }

    fn image(copies: &[(usize, u32)], functions: &[usize]) -> Image<'static> {
        image_with(copies, functions, &[])
    }

    /// Stand-in helper code of each layout, as [`layout_of`] tells it.
    const RGBA_HELPER: &[u8] = &[0x0F, 0xCA, 0x66, 0x0F, 0x6E, 0xC2];
    const RGB_HELPER: &[u8] = &[0x0F, 0xCA, 0x0F, 0xB6, 0xF6, 0xC1, 0xEA, 0x18];
    const ABGR_HELPER: &[u8] = &[0x0F, 0xB6, 0xC2, 0xF3, 0x0F, 0x2A, 0xC0];

    /// As `image`; every helper in `.text` gets [`RGBA_HELPER`] unless `helpers` gives its code.
    fn image_with(
        copies: &[(usize, u32)],
        functions: &[usize],
        helpers: &[(u32, &[u8])],
    ) -> Image<'static> {
        let mut text = vec![0xCCu8; 0x1000];
        for &(at, helper) in copies {
            put(&mut text, at, helper);
            if (TEXT_RVA..TEXT_RVA + 0x1000 - 16).contains(&helper) {
                let code = helpers
                    .iter()
                    .find(|(h, _)| *h == helper)
                    .map_or(RGBA_HELPER, |(_, c)| *c);
                let off = (helper - TEXT_RVA) as usize;
                text[off..off + code.len()].copy_from_slice(code);
            }
        }
        Image {
            text: Region {
                rva: TEXT_RVA,
                bytes: Box::leak(text.into_boxed_slice()),
            },
            rdata: Region {
                rva: 0x8000,
                bytes: &[],
            },
            functions: functions
                .iter()
                .map(|&at| (TEXT_RVA + at as u32, TEXT_RVA + at as u32 + 0x80))
                .collect(),
            image_base: 0,
        }
    }

    #[test]
    fn finds_every_copy_like_the_three_on_the_real_build() {
        let at = [0x100, 0x400, 0x700];
        let img = image(&at.map(|a| (a, HELPER)), &at);
        let found = find(&img).unwrap().value;
        assert_eq!(found.rvas, at.map(|a| TEXT_RVA + a as u32).to_vec());
        assert_eq!(found.helper_rvas, vec![HELPER; 3]);
        assert_eq!(found.layouts, vec![Some(Layout::Rgba); 3]);
    }

    #[test]
    fn layouts_are_told_from_the_helpers_code() {
        assert_eq!(layout_of(RGBA_HELPER), Some(Layout::Rgba));
        assert_eq!(layout_of(RGB_HELPER), Some(Layout::Rgb24));
        assert_eq!(layout_of(ABGR_HELPER), Some(Layout::Abgr));
        assert_eq!(
            layout_of(&[0x0F, 0xCA, 0x90, 0x90]),
            None,
            "a swap, then neither"
        );
        assert_eq!(
            layout_of(&[0x66, 0x0F, 0x6E, 0xC2, 0x0F, 0xCA]),
            None,
            "movd before the swap"
        );
        assert_eq!(layout_of(&[0xCC; 80]), None);
        let mut far = vec![0x90; HELPER_WINDOW];
        far.extend_from_slice(ABGR_HELPER);
        assert_eq!(layout_of(&far), None, "only the first bytes count");
    }

    #[test]
    fn three_copies_in_three_layouts_like_on_the_real_build() {
        let (h1, h2, h3) = (0x1C00, 0x1D00, 0x1E00);
        let img = image_with(
            &[(0x100, h1), (0x400, h2), (0x700, h3)],
            &[0x100, 0x400, 0x700],
            &[(h1, RGB_HELPER), (h2, RGBA_HELPER), (h3, ABGR_HELPER)],
        );
        let found = find(&img).unwrap();
        assert_eq!(
            found.value.layouts,
            [Some(Layout::Rgb24), Some(Layout::Rgba), Some(Layout::Abgr)]
        );
        assert!(found.how.contains("rgb, rgba, abgr"), "{}", found.how);
    }

    #[test]
    fn an_unknown_layout_is_kept_unhooked_and_none_known_is_refused() {
        let (h1, h2) = (0x1C00, 0x1D00);
        let one = image_with(
            &[(0x100, h1), (0x400, h2)],
            &[0x100, 0x400],
            &[(h2, &[0x90, 0x90])],
        );
        assert_eq!(
            find(&one).unwrap().value.layouts,
            [Some(Layout::Rgba), None]
        );
        let none = image_with(&[(0x100, h1)], &[0x100], &[(h1, &[0x90, 0x90])]);
        assert!(matches!(find(&none), Err(LocatorError::Bad { .. })));
    }

    /// A `call rel32` at `at` to `to`, both offsets into `.text`.
    fn call(text: &mut [u8], at: usize, to: usize) {
        text[at] = 0xE8;
        let rel = to as i64 - (at as i64 + 5);
        text[at + 1..at + 5].copy_from_slice(&(rel as i32).to_le_bytes());
    }

    #[test]
    fn without_the_prologue_the_builder_is_the_helper_caller_with_thousands_of_calls() {
        let mut text = vec![0xCCu8; 0x2000];
        let helper = 0x40;
        text[helper..helper + super::RGBA_HELPER.len()].copy_from_slice(&super::RGBA_HELPER);
        // The builder at 0x100 calls the helper 0x27 bytes in; a chunk at 0x200 does too, 0x10 in.
        call(&mut text, 0x127, helper);
        call(&mut text, 0x210, helper);
        // 300 calls of the builder, 2 of the chunk.
        for i in 0..300 {
            call(&mut text, 0x400 + i * 5, 0x100);
        }
        call(&mut text, 0x1000, 0x200);
        call(&mut text, 0x1005, 0x200);
        let img = Image {
            text: Region {
                rva: TEXT_RVA,
                bytes: Box::leak(text.into_boxed_slice()),
            },
            rdata: Region {
                rva: 0x8000,
                bytes: &[],
            },
            functions: vec![
                (TEXT_RVA + 0x100, TEXT_RVA + 0x180),
                (TEXT_RVA + 0x200, TEXT_RVA + 0x280),
                (TEXT_RVA + 0x400, TEXT_RVA + 0x1100),
            ],
            image_base: 0,
        };
        let found = find(&img).unwrap().value;
        assert_eq!(found.rvas, [TEXT_RVA + 0x100]);
        assert_eq!(found.helper_rvas, [TEXT_RVA + 0x40]);
        assert_eq!(found.layouts, [Some(Layout::Rgba)]);
    }

    #[test]
    fn no_copy_is_missing() {
        let img = image(&[], &[]);
        assert!(matches!(find(&img), Err(LocatorError::Missing { .. })));
    }

    #[test]
    fn a_match_inside_a_function_is_refused() {
        let img = image(&[(0x100, HELPER), (0x404, HELPER)], &[0x100, 0x400]);
        assert!(matches!(find(&img), Err(LocatorError::Bad { .. })));
    }

    #[test]
    fn copies_may_call_different_helpers_like_on_the_real_build() {
        let img = image(&[(0x100, HELPER), (0x400, HELPER + 0x70)], &[0x100, 0x400]);
        let found = find(&img).unwrap().value;
        assert_eq!(found.helper_rvas, vec![HELPER, HELPER + 0x70]);
    }

    #[test]
    fn a_helper_call_out_of_text_is_refused() {
        let img = image(&[(0x100, HELPER), (0x400, 0x9000)], &[0x100, 0x400]);
        assert!(matches!(find(&img), Err(LocatorError::Bad { .. })));
    }

    #[test]
    fn too_many_copies_are_ambiguous() {
        let at: Vec<usize> = (0..=MAX_COPIES).map(|i| 0x80 + i * 0x100).collect();
        let copies: Vec<_> = at.iter().map(|&a| (a, HELPER)).collect();
        let img = image(&copies, &at);
        assert!(matches!(
            find(&img),
            Err(LocatorError::Ambiguous { count, .. }) if count == MAX_COPIES + 1
        ));
    }
}
