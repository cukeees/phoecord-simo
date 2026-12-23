//! Marks after a name in a row the client builds as GPUI `Div`s (Discord 2.0.x): UserVoiceShow's
//! voice badge after a DM's name ([`crate::hooks::dm_name`]), appended to the name's `Div` (`gpui::append_pieces`).
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! The marks go into one row `div` of PhoeCord's own ([`row`]), [`GAP`] pixels after the name,
//! its children centred: each mark is the client's bundled icon ([`Builders::icon`],
//! [`ICON_SIZE`] square, tinted) where the `Svg` builders are located, else its glyph in its
//! colour. The row is pushed onto the name's `Div` ([`Builders::push_into`]), so the client's own
//! layout of the name keeps its place.
//!
//! Meant to be shared: the voice channel's member row (P.97's role colour, P.98's fake deafen
//! mark) can build its marks with [`row`] too, once its name's `Div` is located
//! (`hooks::voice_user_card` already holds the row builder and its user).

use crate::hooks::element::{Block, Builders, Child, ElementError};
use crate::hooks::style::{Align, Direction, Edges, Hsla, Style};
use phoecord_plugins::user_voice_show::Badge;

/// The side of an icon, in pixels: level with a 14 px name, as the member list's platforms.
pub const ICON_SIZE: f32 = 14.0;
/// Pixels between the name and the first mark: the DM row's name box spaces nothing itself.
pub const GAP: f32 = 4.0;
/// Pixels between two marks.
const BETWEEN: f32 = 2.0;
/// The most marks one name gets.
pub const MOST: usize = 8;

/// One mark after a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameMark {
    /// Shown where the icon cannot be drawn.
    pub glyph: &'static str,
    /// `0xRRGGBB`.
    pub color: u32,
    /// The client's bundled icon (`icons/VoiceNormal.svg`).
    pub icon: Option<&'static str>,
}

impl From<Badge> for NameMark {
    fn from(badge: Badge) -> NameMark {
        NameMark {
            glyph: badge.glyph,
            color: badge.color,
            icon: Some(badge.icon),
        }
    }
}

/// The row's style: a centred row, [`GAP`] pixels from the name, never shrunk.
pub fn row_style() -> Style {
    Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        gap: Some(BETWEEN),
        padding: Some(Edges {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: GAP,
        }),
        shrink: Some(0.0),
        ..Style::default()
    }
}

/// A glyph's style: its colour, never shrunk.
pub fn glyph_style(color: u32) -> Style {
    Style {
        text_color: Some(Hsla::rgb(color, 1.0)),
        shrink: Some(0.0),
        ..Style::default()
    }
}

/// The marks as one row element, or `None` with no marks.
///
/// # Safety
/// As [`Builders::block`]: the client's functions (with text, styling and layout), on its UI
/// thread during a draw; the element is used once, in that draw.
pub unsafe fn row(builders: &Builders, marks: &[NameMark]) -> Result<Option<Child>, ElementError> {
    if marks.is_empty() {
        return Ok(None);
    }
    let mut children = Vec::with_capacity(marks.len().min(MOST));
    for mark in marks.iter().take(MOST) {
        // SAFETY: forwarded from the caller's contract.
        let icon = mark
            .icon
            .and_then(|path| unsafe { builders.icon(path, ICON_SIZE, mark.color) });
        let child = match icon {
            Some(icon) => icon,
            None => {
                let text = [Child::Text(mark.glyph)];
                let glyph = Block {
                    style: glyph_style(mark.color),
                    children: &text,
                    ..Block::default()
                };
                // SAFETY: forwarded from the caller's contract.
                unsafe { builders.block(&glyph) }?.element
            }
        };
        children.push(child);
    }
    let row = Block {
        style: row_style(),
        children: &children,
        ..Block::default()
    };
    // SAFETY: forwarded from the caller's contract; each child is moved into the row once.
    Ok(Some(unsafe { builders.block(&row) }?.element))
}

/// Pushes the marks, as one [`row`], onto the children of the `Div` at `div`; whether anything
/// was pushed.
///
/// # Safety
/// As [`row`], with `div` a live `Div` of the draw that is running, not yet an element.
pub unsafe fn push_after(
    builders: &Builders,
    div: usize,
    marks: &[NameMark],
) -> Result<bool, ElementError> {
    // SAFETY: forwarded from the caller's contract.
    match unsafe { row(builders, marks) }? {
        // SAFETY: forwarded from the caller's contract; the row is moved once.
        Some(row) => unsafe { builders.push_into(div, row) }.map(|()| true),
        None => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_plugins::state::Quiet;

    #[test]
    fn a_badge_becomes_a_tinted_icon_mark() {
        let mark = NameMark::from(Badge::of(Some(Quiet::Muted)));
        assert_eq!(mark.icon, Some("icons/MicrophoneSlash.svg"));
        assert_eq!(mark.color, 0xF23F43);
        assert!(!mark.glyph.is_empty());
    }

    #[test]
    fn the_row_keeps_its_gap_from_the_name() {
        let style = row_style();
        assert_eq!(style.padding.map(|p| p.left), Some(GAP));
        assert_eq!(style.flex, Some(Direction::Row));
        assert_eq!(style.shrink, Some(0.0));
        assert!(glyph_style(0x23A55A).text_color.is_some());
    }
}
