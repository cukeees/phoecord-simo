//! The chat box's "+" (attach) button click, for BetterUploadButton (P.28).
//!
//! Vencord's BetterUploadButton makes a plain click on "+" open the file dialog and keeps the
//! menu for another click. In Phoenix the button's click handler (a listener on the chat pane,
//! reached only through its closure's vtable) returns unless the pane may attach (a check in
//! `composer.rs`), sends an analytics event, then opens the pane's menu as the attach menu: it
//! clears the menu's slot (`[pane + menu]` and the kind at `[pane + menu + 0x10]`, kind 0 being
//! the attach menu in `pane_menu.rs`'s jump table), marks it shown (`byte [pane + menu + 0x38] =
//! 0xFF`) and stores the button's position after it. Its first test is `cmp dword [rcx], 1`.
//! Seen on Stable 2.0.101652 at RVA `0x07263af1` with the menu at `+0xF00` (phoecord-recon
//! probes v15, v16). A detour on it can skip the menu; Shift+click keeps it (owner's ruling,
//! 2026-12-17).
//!
//! Found as the one function whose head has that test, which stores those three fields and calls
//! a function of `composer.rs`. Its unwind copy stores the same fields but calls nothing.

use crate::{
    Found,
    index::{Isa, Op, Step, Value},
};

/// The menu field's offsets relative to the slot: the kind, and the shown byte.
const KIND: isize = 0x10;
const SHOWN: isize = 0x38;
/// Where the slot may be in the pane (`+0xF00` on 2.0.101652).
const SLOT: std::ops::Range<isize> = 0x100..0x1_0000;
/// The instructions of the head searched for `cmp dword [rcx], 1` (the 12th on 2.0.101652).
const HEAD: usize = 32;

/// The click handler and where its pane keeps the open menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AttachButton {
    /// The "+" click listener: `fn(pane, event, window, cx)`.
    pub click: usize,
    /// The pane's open-menu slot: `[pane + menu]`, the kind at `+0x10`, the shown byte at `+0x38`.
    pub menu: usize,
}

/// Locates [`AttachButton`].
pub fn attach_button(ix: &crate::index::Index<'_>) -> Found<AttachButton> {
    if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
        return Err("only Windows x86-64 is supported".to_owned());
    }
    let composer = ix
        .source("composer.rs")
        .iter()
        .map(|f| f.start)
        .collect::<std::collections::BTreeSet<_>>();
    if composer.is_empty() {
        return Err("no function of composer.rs".to_owned());
    }
    let found = ix
        .heads(HEAD, |head| head.iter().any(tests_first_word))
        .iter()
        .filter_map(|func| {
            let menu = opens_menu(&func.flat_steps())?;
            func.calls()
                .iter()
                .any(|c| composer.contains(c))
                .then_some((func.start, menu))
        })
        .collect::<Vec<_>>();
    let (click, menu) = crate::only(found, "\"+\" button click")?;
    crate::locate::entry_hookable(ix, click)?;
    let menu = usize::try_from(menu).map_err(|_| "menu slot is negative")?;
    Ok(AttachButton { click, menu })
}

/// `cmp dword [reg], 1`.
fn tests_first_word(step: &Step) -> bool {
    matches!(
        step.op,
        Op::CmpMem {
            offset: 0,
            size: 4,
            value: 1,
            ..
        }
    )
}

/// The slot offset when `steps` clear a menu slot's word and kind and set its shown byte to
/// 0xFF, all on one base register.
fn opens_menu(steps: &[Step]) -> Option<isize> {
    let stores = steps
        .iter()
        .filter_map(|s| match s.op {
            Op::Store {
                value,
                base,
                offset,
                size,
            } => Some((value, base, offset, size)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let found = stores
        .iter()
        .filter(|&&(_, _, offset, size)| size == 8 && SLOT.contains(&offset))
        .filter(|&&(_, base, offset, _)| {
            stores
                .iter()
                .any(|&(_, b, o, s)| b == base && o == offset + KIND && s == 8)
                && stores.iter().any(|&(v, b, o, s)| {
                    b == base && o == offset + SHOWN && s == 1 && v == Value::Imm(0xFF)
                })
        })
        .map(|&(_, _, offset, _)| offset)
        .collect::<std::collections::BTreeSet<_>>();
    match found.len() {
        1 => found.first().copied(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        image::Format,
        index::{
            op,
            test_image::{BASE, image},
        },
    };

    fn steps(bytes: &[u8]) -> Vec<Step> {
        let img = image(Format::Pe, bytes.to_vec());
        op::decode(&img, Isa::X86_64 { win64: true }, BASE, BASE + bytes.len())
    }

    /// The stores of the click on 2.0.101652: `xor eax, eax; mov [rcx+0F00h], rax;
    /// mov [rcx+0F10h], rax; mov byte [rcx+0F38h], 0FFh`.
    const OPEN: [u8; 23] = [
        0x31, 0xc0, // xor eax, eax
        0x48, 0x89, 0x81, 0x00, 0x0f, 0x00, 0x00, // mov [rcx+0F00h], rax
        0x48, 0x89, 0x81, 0x10, 0x0f, 0x00, 0x00, // mov [rcx+0F10h], rax
        0xc6, 0x81, 0x38, 0x0f, 0x00, 0x00, 0xff, // mov byte [rcx+0F38h], 0FFh
    ];

    #[test]
    fn the_menu_slot_comes_from_the_three_stores() {
        assert_eq!(opens_menu(&steps(&OPEN)), Some(0xF00));
    }

    #[test]
    fn a_missing_or_other_store_is_no_match() {
        // Shown byte set to 0 instead of 0xFF.
        let mut other = OPEN;
        other[22] = 0;
        assert_eq!(opens_menu(&steps(&other)), None);
        // The kind stored on another base register (rdx).
        let mut other = OPEN;
        other[11] = 0x82;
        assert_eq!(opens_menu(&steps(&other)), None);
        // No kind store at all.
        assert_eq!(
            opens_menu(&steps(&[&OPEN[..9], &OPEN[16..]].concat())),
            None
        );
    }

    #[test]
    fn the_head_test_is_cmp_dword_rcx_1() {
        assert!(steps(&[0x83, 0x39, 0x01]).iter().any(tests_first_word)); // cmp dword [rcx], 1
        assert!(
            !steps(&[0x83, 0x79, 0x08, 0x01])
                .iter()
                .any(tests_first_word)
        ); // [rcx+8]
        assert!(!steps(&[0x80, 0x39, 0x01]).iter().any(tests_first_word)); // byte
    }
}
