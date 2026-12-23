//! Where Phoenix shows its unread badge outside its window on Windows (NoSystemBadge, P.64): the
//! overlay on its taskbar button and the tray icon's unread picture.
//!
//! - The taskbar overlay goes through `ITaskbarList3::SetOverlayIcon` (vtable slot 18, `+0x90`).
//!   Phoenix keeps one `ITaskbarList3` behind a getter, the one function that loads the
//!   interface's IID; of the functions it calls back from, one wraps the slot:
//!   `fn(this: &ITaskbarList3, hwnd, icon: HICON, description: PCWSTR) -> Result<()>`.
//! - The tray icon's picture is picked by a function that lays out the six names
//!   [`TRAY_NAMES`] as a table of `&str` and indexes it with its second argument (`dl` on
//!   Win64), the tray's state; [`TrayIcon::unread`] is the state that names `tray-unread.png`.
//!
//! Read on Stable 2.0.101652. 0.1.0.2498 has the same overlay wrapper but picks the tray picture
//! inline in its tray update, where no argument holds the state: [`tray_icon`] misses there.
//! Windows only: other systems draw their badges elsewhere.

use crate::{
    Found,
    index::{Func, Index, Op},
};

/// `IID_ITaskbarList3`, `{EA1AFB91-9E28-4B86-90E9-9E9F8A5EEFAF}`, as it is stored.
pub const IID_TASKBAR_LIST3: [u8; 16] = [
    0x91, 0xFB, 0x1A, 0xEA, 0x28, 0x9E, 0x86, 0x4B, 0x90, 0xE9, 0x9E, 0x9F, 0x8A, 0x5E, 0xEF, 0xAF,
];
/// `ITaskbarList3::SetOverlayIcon`'s offset in the vtable (slot 18).
pub const SET_OVERLAY_SLOT: isize = 0x90;
/// The tray's pictures, in the order of its states.
pub const TRAY_NAMES: [&[u8]; 6] = [
    b"tray.png",
    b"tray-unread.png",
    b"tray-connected.png",
    b"tray-speaking.png",
    b"tray-muted.png",
    b"tray-deafened.png",
];
/// The tray picture shown for unread messages.
pub const TRAY_UNREAD: &[u8] = b"tray-unread.png";
/// How many of a wrapper's first steps are looked at for the slot's load.
const WRAPPER_HEAD: usize = 16;
/// How many of the picker's first instructions are looked at for the read of its state.
const PICKER_HEAD: usize = 80;

/// The tray icon's picture picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TrayIcon {
    /// `fn(out, state: u8, ...)`: picks the picture of `state` (Win64 `dl`).
    pub picker: usize,
    /// The state that picks [`TRAY_UNREAD`].
    pub unread: u8,
    /// The state that picks the plain picture (`tray.png`).
    pub plain: u8,
}

/// The wrapper of `ITaskbarList3::SetOverlayIcon`.
pub fn taskbar_overlay(ix: &Index<'_>) -> Found<usize> {
    let getter = ix
        .literal(&IID_TASKBAR_LIST3)
        .one("loader of IID_ITaskbarList3")?;
    let mut wrappers = Vec::new();
    for caller in getter.callers() {
        for callee in caller.calls() {
            if callee != getter.start
                && !wrappers.contains(&callee)
                && let Ok(func) = ix.func(callee)
                && loads_overlay_slot(&func)
            {
                wrappers.push(callee);
            }
        }
    }
    crate::one("SetOverlayIcon wrapper", &wrappers)
}

/// Whether `func` loads the vtable's [`SET_OVERLAY_SLOT`] among its first steps.
fn loads_overlay_slot(func: &Func<'_>) -> bool {
    func.head(WRAPPER_HEAD).iter().any(|step| {
        matches!(
            step.op,
            Op::Load {
                offset: SET_OVERLAY_SLOT,
                size: 8,
                ..
            }
        )
    })
}

/// The tray icon's picture picker and its unread state.
pub fn tray_icon(ix: &Index<'_>) -> Found<TrayIcon> {
    let mut found = ix.literal(TRAY_UNREAD);
    for name in TRAY_NAMES {
        found = found.and(&ix.literal(name));
    }
    let picker = found.one("loader of every tray picture")?;
    // The table's entries in the order the picker writes them.
    let bases: Vec<Vec<usize>> = TRAY_NAMES.iter().map(|n| ix.literal_bases(n)).collect();
    let order: Vec<usize> = picker
        .steps()
        .iter()
        .filter_map(|step| match step.op {
            Op::Addr { target, .. } => bases.iter().position(|b| b.contains(&target)),
            _ => None,
        })
        .collect();
    if order.len() != TRAY_NAMES.len() {
        return Err(format!(
            "the tray picker at {:#x} loads {} pictures, not {}",
            picker.start,
            order.len(),
            TRAY_NAMES.len()
        ));
    }
    let state_of = |name: usize| {
        order
            .iter()
            .position(|&n| n == name)
            .and_then(|s| u8::try_from(s).ok())
            .ok_or_else(|| format!("the tray picker does not load {:?}", TRAY_NAMES[name]))
    };
    if !reads_state_from_dl(ix, &picker) {
        return Err(format!(
            "the tray picker at {:#x} reads no byte of its second argument",
            picker.start
        ));
    }
    Ok(TrayIcon {
        picker: picker.start,
        unread: state_of(1)?,
        plain: state_of(0)?,
    })
}

/// Whether `picker` widens `dl` (its second argument's low byte) before anything writes `rdx`:
/// the state it indexes its table with.
fn reads_state_from_dl(ix: &Index<'_>, picker: &Func<'_>) -> bool {
    use iced_x86::{Mnemonic, OpKind, Register};
    let Some(code) = ix.image.read(picker.start, picker.size()) else {
        return false;
    };
    let mut decoder = iced_x86::Decoder::with_ip(
        64,
        code,
        picker.start as u64,
        iced_x86::DecoderOptions::NONE,
    );
    for _ in 0..PICKER_HEAD {
        if !decoder.can_decode() {
            break;
        }
        let ins = decoder.decode();
        if ins.mnemonic() == Mnemonic::Movzx
            && ins.op1_kind() == OpKind::Register
            && ins.op1_register() == Register::DL
        {
            return true;
        }
        let writes_rdx = ins.op_count() > 0
            && ins.op0_kind() == OpKind::Register
            && ins.op0_register().full_register() == Register::RDX
            && ins.mnemonic() != Mnemonic::Cmp
            && ins.mnemonic() != Mnemonic::Test;
        if writes_rdx {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_iid_is_itaskbarlist3_as_stored() {
        // Data1 little-endian, Data2 and Data3 little-endian, Data4 as it is.
        let mut want = Vec::new();
        want.extend_from_slice(&0xEA1A_FB91u32.to_le_bytes());
        want.extend_from_slice(&0x9E28u16.to_le_bytes());
        want.extend_from_slice(&0x4B86u16.to_le_bytes());
        want.extend_from_slice(&[0x90, 0xE9, 0x9E, 0x9F, 0x8A, 0x5E, 0xEF, 0xAF]);
        assert_eq!(IID_TASKBAR_LIST3.as_slice(), want.as_slice());
        // SetOverlayIcon: IUnknown (3), ITaskbarList (5), ITaskbarList2 (1), then
        // ITaskbarList3's SetProgressValue .. ThumbBarSetImageList (9) before it.
        assert_eq!(SET_OVERLAY_SLOT, (3 + 5 + 1 + 9) * 8);
        assert_eq!(TRAY_NAMES[1], TRAY_UNREAD);
    }
}
