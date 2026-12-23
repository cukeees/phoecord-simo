//! Where the view wraps (2.3.10) find what they read in a view's struct and in a render's
//! output, per Phoenix build.
//!
//! 0.1.0.2208 was read live in 2.3.x; 0.1.0.2498 was read live on 2026-12-07 (2.4.21, the
//! read-only probe `phoecord-recon/probes/2.4.21-views/vf2498`, owner's account, ids checked
//! against "Copy User ID"): the viewed user's id in `ProfileView` moved from `+0x1018` to
//! `+0x10a0` (and its copy `+0x1128` to `+0x11b0`, the same `+0x88`), the member's user id in
//! `MemberRowView` from `+0x80` to `+0x88`, and `MemberRowView`'s render now leaves its element
//! at the start of its output. Unchanged on 2498: the message row's id (`RowView +0x88`), the
//! root view's content element (`out+0x40`, four words: arena, data, vtable, zero), the DM row's
//! element (`out+0x40`) and the composer's (`out+0`).
//!
//! A build that is not listed has no layout: the wraps that read these stay off there.

use std::sync::atomic::{AtomicUsize, Ordering};

/// The offsets of one build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewLayout {
    /// `ProfileView`'s viewed user's id (a `u64` in the view, [`crate::hooks::view_wrap::RenderCall::state`]).
    pub profile_user: usize,
    /// `MemberRowView`'s member's user id.
    pub member_user: usize,
    /// The element in `MemberRowView`'s output.
    pub member_element: usize,
    /// How far `TypingIndicator`'s leading fields (channel, server, typers) sit from where
    /// 0.1.0.2208 has them ([`crate::hooks::typing`]).
    pub typing_shift: usize,
}

/// 0.1.0.2208.
pub const LAYOUT_2208: ViewLayout = ViewLayout {
    profile_user: 0x1018,
    member_user: 0x80,
    member_element: 0x40,
    typing_shift: 0,
};

/// 0.1.0.2498.
pub const LAYOUT_2498: ViewLayout = ViewLayout {
    profile_user: 0x10a0,
    member_user: 0x88,
    member_element: 0,
    // Read from the render's prologue, not live: its flags moved from +0x408/+0x409 to
    // +0x3f0/+0x3f1 and its first reads of the self (channel, server tag and id, typers' Vec)
    // from +0x10/+0x18/+0x20/+0x28 to +0x240/+0x248/+0x250/+0x258.
    typing_shift: 0x230,
};

/// The layout of the build `file_version` (`None` for a build nobody read).
pub fn for_build(file_version: Option<&str>) -> Option<ViewLayout> {
    match file_version? {
        "0.1.0.2208" => Some(LAYOUT_2208),
        "0.1.0.2498" => Some(LAYOUT_2498),
        build => structural_layout().map(|mut layout| {
            if layout.profile_user == 0 {
                layout.profile_user = profile_user_read_live(build).unwrap_or(0);
            }
            layout
        }),
    }
}

/// `ProfileView`'s viewed user id where the code does not give it: read live with the profile
/// probe (`hooks::profile_probe`) on the build named. 2.0.101321: +0x718 held the viewed user's
/// id in four profiles, the user's own (three) and a friend's (main session, 2026-12-10), the
/// lowest of the five offsets that did. The same way from the owner's `loader.log` (2026-12-22), the
/// lowest offset with the profile's user in every render: 2.0.101652 +0xc58 (7 people, 44 renders),
/// 2.0.101989 +0x800 (13 people, 106 renders); read on Windows, so used only there. Any other build keeps the profile wrap off and probes.
fn profile_user_read_live(build: &str) -> Option<usize> {
    match build {
        "2.0.101321" => Some(0x718),
        "2.0.101652" if cfg!(windows) => Some(0xc58),
        "2.0.101989" if cfg!(windows) => Some(0x800),
        _ => None,
    }
}

/// The layout decoded from the running build's code (2.0.x Stable and Canary). Only with the
/// profile's user id decoded, since the profile wrap reads it as soon as the layout is set. The
/// member row's fields are taken as decoded or, where they miss, as 0: they are read only by the
/// member row wraps, whose render (`MemberRowView`'s) a build without that view never resolves.
fn structural_layout() -> Option<ViewLayout> {
    let found = crate::structural::layouts()?.view_layout.as_ref().ok()?;
    let typing_shift = *found.typing_shift.as_ref().ok()?;
    // 0 where a field is not decoded (2.0.x: the profile's user id; the member row view is gone):
    // the loader then leaves out the wraps that read it (`ViewLayout::profile_known`, `member_known`).
    Some(ViewLayout {
        profile_user: found.profile_user.clone().unwrap_or(0),
        member_user: found.member_user.clone().unwrap_or(0),
        member_element: found.member_element.clone().unwrap_or(0),
        typing_shift,
    })
}

static PROFILE_USER: AtomicUsize = AtomicUsize::new(LAYOUT_2208.profile_user);
static MEMBER_USER: AtomicUsize = AtomicUsize::new(LAYOUT_2208.member_user);
static MEMBER_ELEMENT: AtomicUsize = AtomicUsize::new(LAYOUT_2208.member_element);
static TYPING_SHIFT: AtomicUsize = AtomicUsize::new(LAYOUT_2208.typing_shift);

impl ViewLayout {
    /// Whether the profile wrap can read the viewed user's id (0: not decoded on this build).
    #[must_use]
    pub const fn profile_known(&self) -> bool {
        self.profile_user != 0
    }

    /// Whether the member row wraps can read the member's user id (0: not decoded on this build).
    #[must_use]
    pub const fn member_known(&self) -> bool {
        self.member_user != 0
    }
}

/// Makes `layout` the one the running client's wraps use (once, at the loader's start).
pub fn set_current(layout: ViewLayout) {
    PROFILE_USER.store(layout.profile_user, Ordering::Release);
    MEMBER_USER.store(layout.member_user, Ordering::Release);
    MEMBER_ELEMENT.store(layout.member_element, Ordering::Release);
    TYPING_SHIFT.store(layout.typing_shift, Ordering::Release);
}

/// The layout the wraps use now (0.1.0.2208's until [`set_current`]).
pub fn current() -> ViewLayout {
    ViewLayout {
        profile_user: PROFILE_USER.load(Ordering::Acquire),
        member_user: MEMBER_USER.load(Ordering::Acquire),
        member_element: MEMBER_ELEMENT.load(Ordering::Acquire),
        typing_shift: TYPING_SHIFT.load(Ordering::Acquire),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_builds_are_known_and_others_are_not() {
        assert_eq!(for_build(Some("0.1.0.2208")), Some(LAYOUT_2208));
        assert_eq!(for_build(Some("0.1.0.2498")), Some(LAYOUT_2498));
        assert_eq!(for_build(Some("0.1.0.9999")), None);
        assert_eq!(for_build(None), None);
    }

    #[test]
    fn the_moves_of_2498_are_the_ones_read_live() {
        // The profile id and its copy moved together; the member's id by 8.
        assert_eq!(LAYOUT_2498.profile_user - LAYOUT_2208.profile_user, 0x88);
        assert_eq!(profile_user_read_live("2.0.101321"), Some(0x718));
        let windows = |at| cfg!(windows).then_some(at);
        assert_eq!(profile_user_read_live("2.0.101652"), windows(0xc58));
        assert_eq!(profile_user_read_live("2.0.101989"), windows(0x800));
        assert_eq!(profile_user_read_live("2.0.101329"), None);
        assert_eq!(0x11b0 - 0x1128, 0x88);
        assert_eq!(LAYOUT_2498.member_user, LAYOUT_2208.member_user + 8);
        assert_eq!(LAYOUT_2498.member_element, 0);
        assert_eq!(LAYOUT_2498.typing_shift, 0x230);
    }
}
