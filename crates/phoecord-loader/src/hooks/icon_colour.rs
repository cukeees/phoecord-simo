//! The colours of the client's own icon buttons (chat input, account panel, title bar), for the
//! buttons PhoeCord puts beside them: the theme's `interactive-icon-default`, and
//! `interactive-icon-hover` while the pointer is on one. [`crate::hooks::mana_theme`] reads both
//! each time the client installs a theme, so they follow a change of theme; until it has, or
//! where it is not hooked, they are the dark theme's.

use std::sync::atomic::{AtomicU32, Ordering};

/// The client's tokens, by name.
pub const REST_TOKEN: &str = "interactive-icon-default";
pub const HOVER_TOKEN: &str = "interactive-icon-hover";

/// The dark theme's own.
const DARK_REST: u32 = 0x00ab_acb2;
const DARK_HOVER: u32 = 0x00fb_fbfb;

/// As the theme's table has them (`0xRRGGBBAA`), 0 before one was read.
static REST: AtomicU32 = AtomicU32::new(0);
static HOVER: AtomicU32 = AtomicU32::new(0);

/// Keeps the theme's colours, as its table has them; `None` leaves the last one.
pub fn remember(rest: Option<u32>, hover: Option<u32>) {
    for (to, read) in [(&REST, rest), (&HOVER, hover)] {
        if let Some(rgba) = read {
            to.store(rgba, Ordering::Relaxed);
        }
    }
}

fn of(read: &AtomicU32) -> Option<u32> {
    match read.load(Ordering::Relaxed) {
        0 => None,
        rgba => Some(rgba >> 8),
    }
}

/// The theme's icon colour, `0xRRGGBB`, once read.
pub fn known() -> Option<u32> {
    of(&REST)
}

/// An icon at rest.
pub fn rest() -> u32 {
    known().unwrap_or(DARK_REST)
}

/// An icon under the pointer.
pub fn hover() -> u32 {
    of(&HOVER).unwrap_or(DARK_HOVER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_value_is_the_colour_without_its_opacity() {
        let read = AtomicU32::new(0);
        assert_eq!(of(&read), None);
        read.store(0x4e50_58ff, Ordering::Relaxed);
        assert_eq!(of(&read), Some(0x4e_5058));
    }
}
