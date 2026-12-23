//! Where a middle click pastes the primary selection on Linux (NoMiddleClickPaste, P.38).
//!
//! A middle click in a rich-text field is `rich_text::PastePrimary`: the press arms a flag in the
//! field's `RichTextState`, the release takes the flag and dispatches the action, and every
//! handler of it reads `gpui::App::read_from_primary` and pastes only what that returns. Two
//! targets, one per `pasteScope`:
//!
//! - [`read_from_primary`]: `App::read_from_primary`, a 39-byte wrapper that tail-calls the
//!   platform's `read_from_primary` through its `Rc<dyn Platform>` vtable. Overwritten with
//!   [`X86_NO_PRIMARY`], every caller sees an empty primary selection.
//! - [`middle_press`]: the press, a closure `App::update_entity` runs on the field's state. Its
//!   own code tells where the state keeps its focus handle and the paste flag, and where its
//!   captures hold the window; `Window::focus`, which it calls, tells where the window keeps the
//!   focused id. At its entry the window still has the focus it had before the press.
//!
//! Both read from their code on Linux Stable 2.0.101989 (x86-64); not checked on older builds.

use crate::Found;
use crate::image::Image;
use crate::index::Index;
use crate::pattern::Pattern;

/// What GPUI's `LinuxPlatform::read_from_primary` logs when the X11 read fails: the one function
/// that loads it is the platform's read, the `Platform` vtable's slot the `App` wrapper calls.
pub const PRIMARY_LOG: &[u8] = b"X11: Failed to read from clipboard (primary)";

/// `mov qword [rdi], -1; mov rax, rdi; ret`: `Option<ClipboardItem>` returned through the slot in
/// `rdi` as `None`, whose first word is `-1` on this build (the platform's own `None`s and every
/// caller's check).
pub const X86_NO_PRIMARY: [u8; 11] = [
    0x48, 0xC7, 0x07, 0xFF, 0xFF, 0xFF, 0xFF, 0x48, 0x89, 0xF8, 0xC3,
];

/// `App::read_from_*`: `self.platform` is an `Rc<dyn Platform>` at `App+P` (data, vtable); the
/// value's offset in its `RcBox` is computed from the vtable's alignment, and the platform method
/// is tail-called through the vtable slot `S`.
///
/// ```text
/// mov rax, [rsi+P] ; mov rcx, [rsi+P+8] ; mov rdx, [rcx+10h] ; dec rdx ; and rdx, -16
/// lea rsi, [rax+rdx] ; add rsi, 10h ; jmp [rcx+S]
/// ```
const APP_READ: Pattern = Pattern::new(
    "48 8B 86 ?? ?? 00 00 48 8B 8E ?? ?? 00 00 48 8B 51 10 48 FF CA 48 83 E2 F0 \
     48 8D 34 10 48 83 C6 10 FF A1 ?? ?? 00 00",
);
const APP_READ_SLOT: usize = 35;
const APP_READ_LEN: usize = 39;

/// The press's body: stop the event, clear the flag, skip a read-only field, focus the field.
///
/// ```text
/// mov byte [r15+propagate], 0 ; mov byte [r14+ARMED], 0
/// cmp byte [r14+..], 0 ; jne skip ; cmp byte [r14+..], 0 ; jne skip
/// movss [rsp+..], xmm1 ; movss [rsp+..], xmm0
/// lea rsi, [r14+HANDLE] ; mov rdi, r12 ; mov rdx, r15 ; call [Window::focus]
/// ```
const PRESS: Pattern = Pattern::new(
    "41 C6 87 ?? ?? 00 00 00 41 C6 86 ?? ?? 00 00 00 \
     41 80 BE ?? ?? 00 00 00 75 ?? 41 80 BE ?? ?? 00 00 00 75 ?? \
     F3 0F 11 4C 24 ?? F3 0F 11 44 24 ?? \
     49 8D B6 ?? ?? 00 00 4C 89 E7 4C 89 FA FF 15 ?? ?? ?? ??",
);
const PRESS_ARMED: usize = 11;
const PRESS_HANDLE: usize = 51;
const PRESS_CALL: usize = 61;
const PRESS_LEN: usize = 67;

/// The press's head, past its prologue: the captures, then the window they hold in `r12`.
///
/// ```text
/// mov rax, [rdi] ; mov r13, [rax+..] ; mov r12, [rax+WINDOW]
/// ```
const PRESS_HEAD: Pattern = Pattern::new("48 8B 07 4C 8B 68 ?? 4C 8B 60 ??");
const PRESS_HEAD_WINDOW: usize = 10;
/// How far into the press its head may start (a prologue of pushes and a `sub rsp`).
const PRESS_HEAD_REACH: usize = 0x20;
/// How far past the body the press arms the flag.
const ARM_REACH: usize = 0x100;

/// `Window::focus(&mut self, handle: &FocusHandle, cx)`'s head: the focus switch, the handle's
/// `FocusId` (its first 8 bytes), the window's `Option<FocusId>` as two halves.
///
/// ```text
/// cmp byte [rdi+..], 1 ; jne out ; mov rbx, rdi
/// mov r12d, [rsi] ; mov r13d, [rsi+4] ; mov ebp, [rdi+FOCUS] ; mov r14d, [rdi+FOCUS+4]
/// ```
const FOCUS: Pattern = Pattern::new(
    "80 BF ?? ?? 00 00 01 0F 85 ?? ?? ?? ?? 48 89 FB 44 8B 26 44 8B 6E 04 \
     8B AF ?? ?? 00 00 44 8B B7 ?? ?? 00 00",
);
const FOCUS_LOW: usize = 25;
const FOCUS_HIGH: usize = 32;
/// How far into `Window::focus` its head may start.
const FOCUS_REACH: usize = 0x40;

/// The press closure and the offsets the hook reads around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MiddlePress {
    /// The closure's entry: `(closure, state: &mut RichTextState, state's Any vtable, cx)`.
    pub press: usize,
    /// Where the closure's captures (`[closure]`) hold `&mut Window`.
    pub captures_window: usize,
    /// The state's `FocusHandle`, whose first 8 bytes are its `FocusId`.
    pub focus_handle: usize,
    /// The state's flag the press sets and the release takes: a paste only when it is 1.
    pub armed: usize,
    /// The window's `Option<FocusId>`: two `u32`s, `None` when the first is 0.
    pub window_focus: usize,
}

fn u32_at(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap_or_default()) as usize
}

/// `App::read_from_primary` (see the module docs).
pub fn read_from_primary(ix: &Index<'_>) -> Found<usize> {
    let platform_read = ix
        .literal(PRIMARY_LOG)
        .one("the platform's read_from_primary")?
        .start;
    app_read(ix.image, platform_read)
}

/// The `App` wrapper whose vtable slot holds `platform_read`: the slot is the one pointer to it
/// between two code pointers, and the wrapper's slot offset back from there must land on the
/// vtable's header (drop glue or null, size, alignment).
pub fn app_read(image: &Image<'_>, platform_read: usize) -> Found<usize> {
    let code = |at: usize| image.read_usize(at).filter(|&f| image.is_code(f));
    let slots = image
        .pointers_to(platform_read)
        .into_iter()
        .filter(|&at| at >= 8 && code(at - 8).is_some() && code(at + 8).is_some())
        .collect::<Vec<_>>();
    let slot = crate::one("the platform's read_from_primary vtable slot", &slots)?;
    let header = |table: usize| {
        let drop = image.read_usize(table)?;
        let size = image.read_usize(table + 8)?;
        let align = image.read_usize(table + 16)?;
        ((drop == 0 || image.is_code(drop))
            && (1..=0x1_0000).contains(&size)
            && align.is_power_of_two()
            && align <= 64)
            .then_some(())
    };
    let mut found = image
        .scan(APP_READ)
        .into_iter()
        .filter(|&at| image.is_function(at))
        .filter(|&at| {
            image.read(at, APP_READ_LEN).is_some_and(|bytes| {
                let offset = u32_at(bytes, APP_READ_SLOT);
                offset.is_multiple_of(8) && slot.checked_sub(offset).and_then(header).is_some()
            })
        })
        .collect::<Vec<_>>();
    found.dedup();
    crate::one("App::read_from_primary", &found)
}

/// The press closure and its offsets (see the module docs).
pub fn middle_press(image: &Image<'_>) -> Found<MiddlePress> {
    let mut found = Vec::new();
    for at in image.scan(PRESS) {
        if let Some(press) = press_at(image, at) {
            found.push(press);
        }
    }
    found.sort_unstable_by_key(|p| p.press);
    found.dedup();
    crate::one("the rich-text middle press", &found)
}

fn press_at(image: &Image<'_>, at: usize) -> Option<MiddlePress> {
    let bytes = image.read(at, PRESS_LEN)?;
    let armed = u32_at(bytes, PRESS_ARMED);
    let focus_handle = u32_at(bytes, PRESS_HANDLE);
    let (start, end) = image.function_bounds(at)?;
    // The same flag set to 1 later in the same function: `mov byte [r14+ARMED], 1`.
    let mut arm = vec![0x41, 0xC6, 0x86];
    arm.extend((armed as u32).to_le_bytes());
    arm.push(0x01);
    let after = image.read(at + PRESS_LEN, (end - at - PRESS_LEN).min(ARM_REACH))?;
    if !after.windows(arm.len()).any(|w| w == arm.as_slice()) {
        return None;
    }
    let head = image.read(start, (at - start).min(PRESS_HEAD_REACH + 11))?;
    let window = PRESS_HEAD
        .find_in(head)
        .into_iter()
        .find(|&off| off <= PRESS_HEAD_REACH)
        .map(|off| head[off + PRESS_HEAD_WINDOW] as usize)?;
    // `call [rip+disp]`: the GOT slot holds `Window::focus`.
    let disp = i32::from_le_bytes(bytes[PRESS_CALL + 2..PRESS_CALL + 6].try_into().ok()?);
    let got = (at + PRESS_CALL + 6).checked_add_signed(disp as isize)?;
    let focus = image.read_usize(got).filter(|&f| image.is_code(f))?;
    let window_focus = window_focus(image, focus)?;
    Some(MiddlePress {
        press: start,
        captures_window: window,
        focus_handle,
        armed,
        window_focus,
    })
}

/// The window's focus offset, from `Window::focus`'s head; its second half must be the next word.
fn window_focus(image: &Image<'_>, focus: usize) -> Option<usize> {
    let head = image.read(focus, FOCUS_REACH + FOCUS_HIGH + 4)?;
    let off = FOCUS
        .find_in(head)
        .into_iter()
        .find(|&off| off <= FOCUS_REACH)?;
    let low = u32_at(head, off + FOCUS_LOW);
    (u32_at(head, off + FOCUS_HIGH) == low + 4).then_some(low)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{DataHits, Format, Segment};
    use std::borrow::Cow;

    const TEXT: usize = 0x10_0000;
    const DATA: usize = 0x40_0000;

    fn image(code: Vec<u8>, data: Vec<u8>) -> Image<'static> {
        Image {
            path: "mock.elf".into(),
            format: Format::Elf,
            build_id: None,
            segments: vec![
                Segment {
                    addr: TEXT,
                    bytes: Cow::Owned(code),
                    executable: true,
                    writable: false,
                },
                Segment {
                    addr: DATA,
                    bytes: Cow::Owned(data),
                    executable: false,
                    writable: false,
                },
            ],
            eh_frame_hdr: None,
            arm_exidx: None,
            pdata: None,
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        }
    }

    fn app_read_bytes(app: u32, slot: u32) -> Vec<u8> {
        let mut b = vec![0x48, 0x8B, 0x86];
        b.extend(app.to_le_bytes());
        b.extend([0x48, 0x8B, 0x8E]);
        b.extend((app + 8).to_le_bytes());
        b.extend([
            0x48, 0x8B, 0x51, 0x10, 0x48, 0xFF, 0xCA, 0x48, 0x83, 0xE2, 0xF0, 0x48, 0x8D, 0x34,
            0x10, 0x48, 0x83, 0xC6, 0x10, 0xFF, 0xA1,
        ]);
        b.extend(slot.to_le_bytes());
        assert_eq!(b.len(), APP_READ_LEN);
        b
    }

    /// A `Platform` vtable at `DATA + 0x100` with `read` at `slot`, and two wrappers: one through
    /// that slot, one through `other` (the clipboard read's).
    fn platform(slot: usize, other: usize) -> (Image<'static>, usize, usize) {
        let mut code = vec![0xCC; 0x1000];
        let read = TEXT + 0x300;
        let ours = 0x40;
        code[ours..ours + APP_READ_LEN].copy_from_slice(&app_read_bytes(0x300, slot as u32));
        code[0x80..0x80 + APP_READ_LEN].copy_from_slice(&app_read_bytes(0x300, other as u32));
        let mut data = vec![0u8; 0x800];
        let table = 0x100;
        let put = |data: &mut Vec<u8>, at: usize, v: usize| {
            data[at..at + 8].copy_from_slice(&v.to_le_bytes());
        };
        put(&mut data, table, TEXT + 0x200);
        put(&mut data, table + 8, 0x90);
        put(&mut data, table + 16, 8);
        for i in (24..slot + 0x40).step_by(8) {
            put(&mut data, table + i, TEXT + 0x600 + i);
        }
        put(&mut data, table + slot, read);
        (image(code, data), read, TEXT + ours)
    }

    #[test]
    fn the_app_read_is_the_wrapper_through_the_platform_read_slot() {
        let (img, read, ours) = platform(0x1c0, 0x1b0);
        assert_eq!(app_read(&img, read), Ok(ours));
    }

    #[test]
    fn a_wrapper_whose_slot_lands_off_the_header_is_refused() {
        // Both wrappers point at slots whose distance back from the read's slot is no header.
        let (img, read, _) = platform(0x1c0, 0x1b0);
        let mut code = img.segments[0].bytes.to_vec();
        code[0x40 + APP_READ_SLOT..0x40 + APP_READ_SLOT + 4]
            .copy_from_slice(&0x1b8u32.to_le_bytes());
        let data = img.segments[1].bytes.to_vec();
        let img = image(code, data);
        assert!(app_read(&img, read).is_err());
    }

    #[test]
    fn the_patch_returns_none_through_the_slot() {
        // `mov qword [rdi], -1` with a sign-extended imm32, then the slot back in rax.
        assert_eq!(&X86_NO_PRIMARY[..3], &[0x48, 0xC7, 0x07]);
        assert_eq!(
            i32::from_le_bytes(X86_NO_PRIMARY[3..7].try_into().unwrap()),
            -1
        );
        assert_eq!(&X86_NO_PRIMARY[7..], &[0x48, 0x89, 0xF8, 0xC3]);
        assert!(X86_NO_PRIMARY.len() <= APP_READ_LEN);
    }

    /// The press at `TEXT + 0x100` (head, body, arm) and `Window::focus` at `TEXT + 0x400`
    /// through a GOT slot at `DATA`.
    fn press_image(armed: u32, arm_again: u32, high: u32) -> Image<'static> {
        let mut code = vec![0xCC; 0x800];
        let start = 0x100;
        let mut b = vec![
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48,
            0x8B, 0x07, 0x4C, 0x8B, 0x68, 0x08, 0x4C, 0x8B, 0x60, 0x18,
        ];
        b.resize(0x77, 0x90);
        let body = start + b.len();
        b.extend([0x41, 0xC6, 0x87, 0x10, 0x03, 0, 0, 0, 0x41, 0xC6, 0x86]);
        b.extend(armed.to_le_bytes());
        b.push(0);
        b.extend([0x41, 0x80, 0xBE, 0x02, 0x03, 0, 0, 0, 0x75, 0x40]);
        b.extend([0x41, 0x80, 0xBE, 0x06, 0x03, 0, 0, 0, 0x75, 0x38]);
        b.extend([
            0xF3, 0x0F, 0x11, 0x4C, 0x24, 0x08, 0xF3, 0x0F, 0x11, 0x44, 0x24, 0x0C,
        ]);
        b.extend([
            0x49, 0x8D, 0xB6, 0xA8, 0x00, 0, 0, 0x4C, 0x89, 0xE7, 0x4C, 0x89, 0xFA,
        ]);
        let call = start + b.len();
        let rel = (DATA as i64 - (TEXT + call + 6) as i64) as i32;
        b.extend([0xFF, 0x15]);
        b.extend(rel.to_le_bytes());
        assert_eq!(start + b.len() - body, PRESS_LEN);
        b.extend([0x90; 0x40]);
        b.extend([0x41, 0xC6, 0x86]);
        b.extend(arm_again.to_le_bytes());
        b.extend([0x01, 0xC3]);
        code[start..start + b.len()].copy_from_slice(&b);
        let focus = 0x400;
        let mut f = vec![0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x53];
        f.extend([0x48, 0x81, 0xEC, 0x60, 0, 0, 0]);
        f.extend([
            0x80, 0xBF, 0x09, 0x22, 0, 0, 0x01, 0x0F, 0x85, 0x00, 0x01, 0, 0,
        ]);
        f.extend([0x48, 0x89, 0xFB, 0x44, 0x8B, 0x26, 0x44, 0x8B, 0x6E, 0x04]);
        f.extend([0x8B, 0xAF, 0x00, 0x22, 0, 0, 0x44, 0x8B, 0xB7]);
        f.extend(high.to_le_bytes());
        f.push(0xC3);
        code[focus..focus + f.len()].copy_from_slice(&f);
        let mut data = vec![0u8; 0x100];
        data[..8].copy_from_slice(&(TEXT + focus).to_le_bytes());
        // `LC_FUNCTION_STARTS`-style bounds: the press at +0x100, `Window::focus` at +0x400.
        data[0x80..0x84].copy_from_slice(&[0x80, 0x02, 0x80, 0x06]);
        Image {
            function_starts: Some(crate::image::FunctionStarts::new(DATA + 0x80, 4, TEXT)),
            ..image(code, data)
        }
    }

    #[test]
    fn the_press_and_its_offsets_come_from_its_code() {
        let img = press_image(0x300, 0x300, 0x2204);
        assert_eq!(
            middle_press(&img),
            Ok(MiddlePress {
                press: TEXT + 0x100,
                captures_window: 0x18,
                focus_handle: 0xa8,
                armed: 0x300,
                window_focus: 0x2200,
            })
        );
    }

    #[test]
    fn a_press_that_never_arms_its_flag_is_refused() {
        let img = press_image(0x300, 0x304, 0x2204);
        assert!(middle_press(&img).is_err());
    }

    #[test]
    fn a_focus_whose_halves_are_not_one_word_is_refused() {
        let img = press_image(0x300, 0x300, 0x2208);
        assert!(middle_press(&img).is_err());
    }
}
