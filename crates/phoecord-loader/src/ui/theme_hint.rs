//! Discord's own colour theme against a PhoeCord theme (owner's PC, Stable 2.0.101321,
//! 2026-12-16): with a Nitro colour theme on in Settings → Appearance (a gradient theme such as
//! "Midnight Blurple"), the client paints its own backgrounds over the palette PhoeCord writes,
//! so the theme is installed (`theme: installed: 273 colours painted`) and almost nothing changes
//! on screen. With the plain Dark or Light theme the palette shows.
//!
//! The theme hook already reads the installed `ManaTheme`'s `Option<GradientTheme>` byte
//! (`ReadBack::Read::gradient`); a value other than the layout's `None` marker means a colour
//! theme is on ([`colour_theme_on`]). The hook records it with [`note_client`]; the worker records
//! whether PhoeCord's theme sets anything with [`note_theme`]. This module keeps both and decides:
//!
//! - [`conflict`]: the Themes page shows a notice.
//!
//! There is no toast: PhoeCord's toasts are drawn in the root view's content, under the client's
//! own layer stack, and the Themes page is inside the user-settings modal, so a toast shown
//! when a theme is picked there stayed behind the modal (live, 2026-12-16).
//!
//! Pure bookkeeping on atomics, no hook of its own.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

const UNKNOWN: u8 = 0;
const OFF: u8 = 1;
const ON: u8 = 2;

/// What the last read-back found: [`UNKNOWN`] before the first one.
static CLIENT: AtomicU8 = AtomicU8::new(UNKNOWN);
/// The theme in force sets palette colours (or ClientTheme's tint).
static PAINTS: AtomicBool = AtomicBool::new(false);

/// Whether the `Option<GradientTheme>` byte `tag` of the client's `ManaTheme` is a `Some`:
/// `none` is the layout's value of `None` (`ManaThemeLayout::gradient_none`).
pub fn colour_theme_on(tag: u8, none: u8) -> bool {
    tag != none
}

/// What a read-back of the installed theme found.
pub fn note_client(tag: u8, none: u8) {
    let v = if colour_theme_on(tag, none) { ON } else { OFF };
    CLIENT.store(v, Ordering::Relaxed);
}

/// The theme in force: whether it sets palette colours.
pub fn note_theme(paints: bool) {
    PAINTS.store(paints, Ordering::Relaxed);
}

/// `Some(true)` when the client's colour theme is on, `None` before the first read-back.
pub fn client_colour_theme() -> Option<bool> {
    match CLIENT.load(Ordering::Relaxed) {
        ON => Some(true),
        OFF => Some(false),
        _ => None,
    }
}

/// A theme that sets palette colours is in force and the client's colour theme paints over it.
pub fn conflict() -> bool {
    conflicts(PAINTS.load(Ordering::Relaxed), client_colour_theme())
}

/// [`conflict`] on given values.
pub fn conflicts(paints: bool, client: Option<bool>) -> bool {
    paints && client == Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The statics are shared: tests that touch them take turns.
    static LOCK: Mutex<()> = Mutex::new(());

    fn reset() {
        CLIENT.store(UNKNOWN, Ordering::Relaxed);
        PAINTS.store(false, Ordering::Relaxed);
    }

    #[test]
    fn a_tag_other_than_none_is_a_colour_theme() {
        // `None` is 2 in the layout the tests use: 0 and 1 are the client's gradient variants.
        assert!(!colour_theme_on(2, 2));
        assert!(colour_theme_on(0, 2));
        assert!(colour_theme_on(1, 2));
    }

    #[test]
    fn a_conflict_needs_a_painting_theme_and_a_known_colour_theme() {
        assert!(conflicts(true, Some(true)));
        assert!(!conflicts(true, Some(false)));
        assert!(!conflicts(true, None));
        assert!(!conflicts(false, Some(true)));
    }

    #[test]
    fn the_notice_follows_the_theme_and_the_client() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        note_theme(true);
        assert!(!conflict(), "client not read yet");
        note_client(0, 2);
        assert!(conflict());
        note_client(2, 2);
        assert!(!conflict());
        note_client(0, 2);
        note_theme(false);
        assert!(!conflict());
        reset();
    }
}
