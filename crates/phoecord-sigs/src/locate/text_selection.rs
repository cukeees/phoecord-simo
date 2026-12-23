//! Where a rich-text editor keeps its selection (ComposerSelect, P.88): the fields of
//! `mana_gpui::components::rich_text::state::RichTextState` the editor's
//! `InputHandler::selected_text_range` reads.
//!
//! The handler's closure (Stable 2.0.101321: image+0x94f62d0, reached from the
//! `ElementInputHandler` vtable's first method through `App::update_entity`) converts both ends
//! of the selection from byte offsets to UTF-16 with one helper and then reads the "reversed"
//! flag:
//!
//! ```text
//! mov rdx, [rdi + START] ; mov rcx, rdi ; call to_utf16 ; nop ; mov rbx, rax
//! mov rdx, [rdi + END]   ; mov rcx, rdi ; call to_utf16 ; nop ; mov r14, rax
//! movzx edi, byte [rdi + REVERSED]
//! ```
//!
//! The Linux build's closure (Stable 2.0.101989: 0x154560e0) is the same code with System V's
//! registers, the state in a saved register and no landing-pad `nop`s:
//!
//! ```text
//! mov rsi, [r14 + START] ; mov rdi, r14 ; call to_utf16 ; mov r15, rax
//! mov rsi, [r14 + END]   ; mov rdi, r14 ; call to_utf16 ; mov r12, rax
//! movzx ebp, byte [r14 + REVERSED]
//! ```
//!
//! The offsets are read from those bytes; the two calls must reach the same helper and the end
//! must be the word after the start (a `Range<usize>`). The selection is in bytes of the text
//! the editor keeps at `state+0x38`/`+0x40` (the extend-selection actions clamp the moving end to
//! that length); the moving end (the caret) is `END` unless `REVERSED` is set.

use crate::Found;
use crate::image::{Format, Image};
use crate::pattern::Pattern;

/// The selection's fields in a `RichTextState`, as offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TextSelection {
    /// `Range<usize>` of byte offsets: its start, and its end at `start + 8`.
    pub start: usize,
    pub end: usize,
    /// A byte, 1 when the caret is at the start of the range.
    pub reversed: usize,
}

/// The closure's two conversions and the flag's load in one build's code (see the module docs),
/// with where its operands sit.
struct Read {
    pattern: Pattern,
    start_disp: usize,
    first_call: usize,
    end_disp: usize,
    second_call: usize,
    reversed_disp: usize,
    len: usize,
}

const WIN64: Read = Read {
    pattern: Pattern::new(
        "48 8B 97 ?? ?? 00 00 48 89 F9 E8 ?? ?? ?? ?? 90 48 89 C3 \
         48 8B 97 ?? ?? 00 00 48 89 F9 E8 ?? ?? ?? ?? 90 49 89 C6 \
         0F B6 BF ?? ?? 00 00",
    ),
    start_disp: 3,
    first_call: 10,
    end_disp: 22,
    second_call: 29,
    reversed_disp: 41,
    len: 45,
};

const SYSV: Read = Read {
    pattern: Pattern::new(
        "49 8B B6 ?? ?? 00 00 4C 89 F7 E8 ?? ?? ?? ?? 49 89 C7 \
         49 8B B6 ?? ?? 00 00 4C 89 F7 E8 ?? ?? ?? ?? 49 89 C4 \
         41 0F B6 AE ?? ?? 00 00",
    ),
    start_disp: 3,
    first_call: 10,
    end_disp: 21,
    second_call: 28,
    reversed_disp: 40,
    len: 44,
};

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// The target of the `call rel32` at `at` of `bytes`, which start at `base`.
fn call_target(base: usize, bytes: &[u8], at: usize) -> Option<usize> {
    let rel = u32_at(bytes, at + 1) as i32;
    (base + at + 5).checked_add_signed(rel as isize)
}

/// The selection's offsets, from the one place in the code that reads them as above.
pub fn text_selection(image: &Image<'_>) -> Found<TextSelection> {
    let read = match image.format {
        Format::Elf => &SYSV,
        _ => &WIN64,
    };
    let mut found = Vec::new();
    for at in image.scan(read.pattern) {
        let Some(bytes) = image.read(at, read.len) else {
            continue;
        };
        let start = u32_at(bytes, read.start_disp) as usize;
        let end = u32_at(bytes, read.end_disp) as usize;
        let reversed = u32_at(bytes, read.reversed_disp) as usize;
        let helper = call_target(at, bytes, read.first_call);
        let same_helper = helper.is_some() && helper == call_target(at, bytes, read.second_call);
        if same_helper && end == start + 8 && reversed > end {
            found.push(TextSelection {
                start,
                end,
                reversed,
            });
        }
    }
    found.sort_unstable_by_key(|s| (s.start, s.reversed));
    found.dedup();
    match found.as_slice() {
        [one] => Ok(*one),
        [] => Err("the rich-text selection read was not found".to_owned()),
        many => Err(format!(
            "the rich-text selection read is ambiguous ({} layouts)",
            many.len()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{DataHits, Segment};
    use std::borrow::Cow;

    const TEXT: usize = 0x1_4000_1000;

    /// The closure's bytes at `at` of a code segment, with the given offsets and call targets.
    fn read(code: &mut [u8], at: usize, (start, end, rev): (u32, u32, u32), calls: (usize, usize)) {
        let mut b = Vec::new();
        b.extend([0x48, 0x8B, 0x97]);
        b.extend(start.to_le_bytes());
        b.extend([0x48, 0x89, 0xF9, 0xE8]);
        let rel = |from: usize, to: usize| (to as i64 - from as i64) as i32;
        b.extend(rel(TEXT + at + WIN64.first_call + 5, calls.0).to_le_bytes());
        b.extend([0x90, 0x48, 0x89, 0xC3, 0x48, 0x8B, 0x97]);
        b.extend(end.to_le_bytes());
        b.extend([0x48, 0x89, 0xF9, 0xE8]);
        b.extend(rel(TEXT + at + WIN64.second_call + 5, calls.1).to_le_bytes());
        b.extend([0x90, 0x49, 0x89, 0xC6, 0x0F, 0xB6, 0xBF]);
        b.extend(rev.to_le_bytes());
        assert_eq!(b.len(), WIN64.len);
        code[at..at + WIN64.len].copy_from_slice(&b);
    }

    /// The Linux closure's bytes, as [`read`].
    fn read_sysv(
        code: &mut [u8],
        at: usize,
        (start, end, rev): (u32, u32, u32),
        calls: (usize, usize),
    ) {
        let mut b = Vec::new();
        for (disp, call, to, saved) in [
            (start, SYSV.first_call, calls.0, 0xC7),
            (end, SYSV.second_call, calls.1, 0xC4),
        ] {
            b.extend([0x49, 0x8B, 0xB6]);
            b.extend(disp.to_le_bytes());
            b.extend([0x4C, 0x89, 0xF7, 0xE8]);
            let next = TEXT + at + call + 5;
            b.extend(((to as i64 - next as i64) as i32).to_le_bytes());
            b.extend([0x49, 0x89, saved]);
        }
        b.extend([0x41, 0x0F, 0xB6, 0xAE]);
        b.extend(rev.to_le_bytes());
        assert_eq!(b.len(), SYSV.len);
        code[at..at + SYSV.len].copy_from_slice(&b);
    }

    fn image(code: Vec<u8>) -> Image<'static> {
        image_of(Format::Pe, code)
    }

    fn image_of(format: Format, code: Vec<u8>) -> Image<'static> {
        Image {
            path: "mock.exe".into(),
            format,
            build_id: None,
            segments: vec![Segment {
                addr: TEXT,
                bytes: Cow::Owned(code),
                executable: true,
                writable: false,
            }],
            eh_frame_hdr: None,
            arm_exidx: None,
            pdata: None,
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        }
    }

    #[test]
    fn the_offsets_come_from_the_handlers_read() {
        let mut code = vec![0xCC; 0x200];
        let helper = TEXT + 0x180;
        read(&mut code, 0x20, (0x1c0, 0x1c8, 0x5ba), (helper, helper));
        assert_eq!(
            text_selection(&image(code)),
            Ok(TextSelection {
                start: 0x1c0,
                end: 0x1c8,
                reversed: 0x5ba
            })
        );
    }

    #[test]
    fn the_linux_handler_reads_the_same_fields() {
        let helper = TEXT + 0x180;
        let offsets = (0x1c0, 0x1c8, 0x5ca);
        let mut code = vec![0xCC; 0x200];
        read_sysv(&mut code, 0x20, offsets, (helper, helper));
        assert_eq!(
            text_selection(&image_of(Format::Elf, code.clone())),
            Ok(TextSelection {
                start: 0x1c0,
                end: 0x1c8,
                reversed: 0x5ca
            })
        );
        // Each build is read with its own registers only.
        assert!(text_selection(&image(code)).is_err());
        // Two helpers: not one conversion of both ends.
        let mut code = vec![0xCC; 0x200];
        read_sysv(&mut code, 0x20, offsets, (helper, helper + 0x10));
        assert!(text_selection(&image_of(Format::Elf, code)).is_err());
    }

    #[test]
    fn a_read_of_another_shape_is_not_taken() {
        let helper = TEXT + 0x180;
        // Two helpers: not one conversion of both ends.
        let mut code = vec![0xCC; 0x200];
        read(
            &mut code,
            0x20,
            (0x1c0, 0x1c8, 0x5ba),
            (helper, helper + 0x10),
        );
        assert!(text_selection(&image(code)).is_err());
        // The end is not the word after the start.
        let mut code = vec![0xCC; 0x200];
        read(&mut code, 0x20, (0x1c0, 0x1d0, 0x5ba), (helper, helper));
        assert!(text_selection(&image(code)).is_err());
        // Two different layouts: ambiguous.
        let mut code = vec![0xCC; 0x200];
        read(&mut code, 0x20, (0x1c0, 0x1c8, 0x5ba), (helper, helper));
        read(&mut code, 0x100, (0x100, 0x108, 0x300), (helper, helper));
        let err = text_selection(&image(code)).unwrap_err();
        assert!(err.contains("ambiguous"), "{err}");
    }
}
