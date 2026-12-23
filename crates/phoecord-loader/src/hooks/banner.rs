//! ViewIcons' click on a profile's banner (P.1), on the view-render wrap of 2.3.10.
//!
//! Vencord makes the banner of a profile clickable: a click opens it full size. Phoenix draws the
//! banner of a profile and of a popout with one component,
//! `features_ui::profile_banner::BaseUserProfileBanner`; the hook sits on the closures GPUI's
//! cached component path calls to render it ([`View::Banner`], [`View::Banner2`],
//! [`View::Banner3`], [`View::Banner4`], signatures `banner_render*`: 0.1.0.2498 compiles three
//! byte-identical copies, Linux 2.0.101652 four).
//!
//! * **Before the render** the banner is still in its cell. The closure's second argument points
//!   at a pointer to the cell (`&&RefCell<Option<Banner>>`): the borrow flag, then the banner at
//!   [`BANNER_AT`], [`BANNER_LEN`] bytes whose first `u32` is [`NONE`] once taken (two closures
//!   of 0.1.0.2208 and of Linux 2.0.101652 take a bare `Option<Banner>`, see [`read`]). The picture's
//!   link is found by looking through the banner for a string that is a link of Discord's CDN to
//!   a user's (or a member's) banner ([`crate::hooks::avatar::find_link_in`]); a banner of only a
//!   colour has none and stays as it is.
//! * **After the render** the element it wrote to `out` is put in a `div` that takes the click,
//!   as the avatar's.
//! * **A click** runs ViewIcons' "View Banner" user menu entry, which opens its image window,
//!   through the avatars' click routing ([`AvatarClicks`]); without a menu runner the full-size
//!   link opens in the browser.
//!
//! Static RE on 0.1.0.2498 (the closures, the cell and the banner's length, read from the closure:
//! `mov r10,[rdx]`, the borrow check at `[r10]`, the `Option` tag at `[r10+8]` set to 2, then
//! `0x8c` bytes copied from `[r10+0xc]`). Where the link sits in the banner is not known, hence
//! the search. Not run on Phoenix (2.5.1).

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::avatar::{AVATAR_KEYS, AvatarClicks, Picture, find_link_in};
use crate::hooks::element::{Builders, Click, ElementError, intern};
use crate::hooks::guard::LogFn;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::profile::Kind;
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Where the banner starts in its cell (after the `RefCell`'s borrow flag), 0.1.0.2498.
pub const BANNER_AT: usize = 8;
/// The banner's length from there: the `Option`'s `u32` tag and the `0x8c` bytes the closure
/// copies, 0.1.0.2498.
pub const BANNER_LEN: usize = 0x90;
/// The tag of a cell whose banner was taken (`Option::None`).
pub const NONE: u32 = 2;

/// The views the surface hooks: every copy of the banner's closure.
pub const VIEWS: [View; 4] = [View::Banner, View::Banner2, View::Banner3, View::Banner4];

/// The picture of the banner whose cell `state` points at through a pointer, when it links a
/// user's (or a member's) banner.
///
/// The cell is a `RefCell<Option<Banner>>` (0.1.0.2498, and one closure of 0.1.0.2208): the
/// borrow flag, 0 while free, then the `Option`'s tag at [`BANNER_AT`]. Two closures of 0.1.0.2208
/// take a bare `Option<Banner>`, the tag first. Either way a tag of [`NONE`] is a taken banner;
/// the link is searched for in both forms' bytes.
pub fn read(mem: &dyn Memory, state: usize) -> Option<Picture> {
    let cell = mem.word(state)?;
    let tag = |at: usize| {
        let mut tag = [0u8; 4];
        mem.read(at, &mut tag).then(|| u32::from_le_bytes(tag))
    };
    let first = mem.word(cell)?;
    // A borrowed cell is the client's business, and an empty one has no banner. A free cell's
    // flag (0) reads as a bare tag of 0, so a free cell is told by the tag past it.
    let taken = match first {
        0 => tag(cell + BANNER_AT)? == NONE,
        _ => (first as u32) >= NONE,
    };
    if taken {
        return None;
    }
    find_link_in(mem, cell, BANNER_AT + BANNER_LEN, |kind| {
        matches!(kind, Kind::Banner | Kind::ServerBanner)
    })
}

thread_local! {
    /// The picture `before` read, for the `after` of the same render.
    static PENDING: RefCell<Option<Picture>> = const { RefCell::new(None) };
}

/// The banner surface.
pub struct BannerHook<M> {
    memory: M,
    builders: Builders,
    clicks: Arc<AvatarClicks>,
    log: LogFn,
    off: AtomicBool,
}

impl<M: Memory + Send + Sync + 'static> BannerHook<M> {
    /// # Safety
    /// `builders` must be the client's own functions (with the click functions), and the hook
    /// may run only around the banner's render closures, on the thread that draws them, with the
    /// [`RenderCall`] of that call.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        clicks: Arc<AvatarClicks>,
        log: LogFn,
    ) -> BannerHook<M> {
        BannerHook {
            memory,
            builders,
            clicks,
            log,
            off: AtomicBool::new(false),
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for BannerHook<M> {
    fn before(&self, call: &RenderCall) {
        let picture = if self.off.load(Ordering::Acquire) || self.builders.clicks.is_none() {
            None
        } else {
            read(&self.memory, call.state)
        };
        PENDING.with(|p| *p.borrow_mut() = picture);
    }

    fn after(&self, call: &RenderCall) {
        let Some(picture) = PENDING.with(|p| p.borrow_mut().take()) else {
            return;
        };
        let key = self.clicks.key(&picture);
        let Some(id) = intern(&format!("phoecord-banner-{key}")) else {
            return;
        };
        let click = Click {
            id,
            key: AVATAR_KEYS + key,
        };
        // SAFETY: what `new` requires: the client's builders, right after the banner's render
        // wrote its element to `out`, on the UI thread.
        let done = unsafe { self.builders.clickable(&self.memory, call.out, click) };
        if let Err(e) = done
            && !self.off.swap(true, Ordering::AcqRel)
        {
            let why = match e {
                ElementError::Unreadable => "the render's output cannot be read",
                ElementError::NotAnElement => "the render's output is not an element",
                ElementError::NoText => "no text element",
            };
            (self.log)(&format!("banner clicks: off ({why})"));
        }
    }
}

/// Registers the surface on every copy of the banner's closure ([`VIEWS`]), sharing the avatars'
/// clicks.
///
/// # Safety
/// As [`BannerHook::new`].
pub unsafe fn add<M: Memory + Clone + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    clicks: Arc<AvatarClicks>,
    log: LogFn,
) {
    for view in VIEWS {
        // SAFETY: forwarded from the caller's contract.
        let hook =
            unsafe { BannerHook::new(memory.clone(), builders, clicks.clone(), log.clone()) };
        hooks.add(view, hook);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::avatar::picture_of;
    use std::collections::HashMap;

    const USER: u64 = 715_548_813_896_581_222;
    const LINK: &str = "https://cdn.discordapp.com/banners/715548813896581222/a_0f9e.png?size=600";

    /// Byte-addressed memory of a test.
    #[derive(Default)]
    struct Bytes(HashMap<usize, u8>);

    impl Bytes {
        fn put(&mut self, at: usize, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.0.insert(at + i, *b);
            }
        }
        fn put_word(&mut self, at: usize, value: usize) {
            self.put(at, &(value as u64).to_le_bytes());
        }
    }

    impl Memory for Bytes {
        fn read(&self, at: usize, out: &mut [u8]) -> bool {
            for (i, b) in out.iter_mut().enumerate() {
                match self.0.get(&(at + i)) {
                    Some(v) => *b = *v,
                    None => return false,
                }
            }
            true
        }
    }

    const STATE: usize = 0x1000;
    const CELL: usize = 0x2000;
    const TEXT: usize = 0x3000;

    /// A banner cell (unborrowed, tag `tag`) whose link sits at `slot` words into the banner.
    fn banner(tag: u32, slot: usize, link: &str) -> Bytes {
        let mut mem = Bytes::default();
        mem.put_word(STATE, CELL);
        mem.put(CELL, &[0; 8 + BANNER_LEN]);
        mem.put(CELL + BANNER_AT, &tag.to_le_bytes());
        mem.put_word(CELL + BANNER_AT + slot * 8, TEXT);
        mem.put_word(CELL + BANNER_AT + slot * 8 + 8, link.len());
        mem.put(TEXT, link.as_bytes());
        mem
    }

    #[test]
    fn a_banner_link_is_a_banner_of_its_user() {
        let picture = picture_of(LINK).unwrap();
        assert_eq!(picture.user, USER);
        assert_eq!(picture.kind, Kind::Banner);
        assert_eq!(picture.guild, None);
        assert!(picture.full.ends_with("?size=4096"), "{}", picture.full);
        let member = picture_of(
            "https://cdn.discordapp.com/guilds/10/users/715548813896581222/banners/0f9e.png",
        )
        .unwrap();
        assert_eq!((member.kind, member.guild), (Kind::ServerBanner, Some(10)));
        let (_, entry, _) = member.menu();
        assert_eq!(entry, phoecord_plugins::view_icons::MENU_BANNER);
    }

    #[test]
    fn the_cell_gives_the_banner_link() {
        let mem = banner(0, 3, LINK);
        let picture = read(&mem, STATE).unwrap();
        assert_eq!(picture.user, USER);
        assert_eq!(picture.kind, Kind::Banner);
    }

    #[test]
    fn a_taken_or_borrowed_cell_or_an_avatar_link_gives_nothing() {
        assert_eq!(read(&banner(NONE, 3, LINK), STATE), None);
        let mut borrowed = banner(0, 3, LINK);
        borrowed.put_word(CELL, usize::MAX);
        assert_eq!(read(&borrowed, STATE), None);
        let avatar = "https://cdn.discordapp.com/avatars/715548813896581222/a_0f9e.webp?size=160";
        assert_eq!(read(&banner(0, 3, avatar), STATE), None);
    }

    #[test]
    fn a_bare_option_gives_the_banner_link_too() {
        // 0.1.0.2208's other closures: the tag (1, a height) first, no borrow flag.
        let mut mem = banner(0, 3, LINK);
        mem.put(CELL, &1u32.to_le_bytes());
        mem.put(CELL + 4, &200f32.to_le_bytes());
        assert_eq!(read(&mem, STATE).unwrap().kind, Kind::Banner);
        mem.put(CELL, &NONE.to_le_bytes());
        assert_eq!(read(&mem, STATE), None);
    }

    #[test]
    fn every_copy_of_the_closure_is_hooked() {
        assert_eq!(VIEWS.len(), 4);
        for view in VIEWS {
            assert!(View::ALL.contains(&view));
            assert!(view.signature().starts_with("banner_render"));
        }
    }
}
