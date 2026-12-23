//! A card shown while the pointer is over a view's element (task P.25), on GPUI's group hover
//! ([`BlockHover`]): the element is wrapped in a `div` that names a group, and the card is pinned
//! over it, invisible until that group is hovered. The client does the hit testing and the
//! repaint; there is no mouse listener and no state of PhoeCord's.
//!
//! What it cannot do: the card is part of the view's own paint, so what is drawn after the view
//! (the next rows of a list, the column beside it) covers whatever sticks out of it. A card must
//! fit inside the element it belongs to. A hidden card keeps its room, but a pinned one takes
//! none. Its content is built with every render of the view, hovered or not.

use crate::hooks::abi::Memory;
use crate::hooks::element::{
    Block, Builders, Child, Composed, ElementError, Hover as BlockHover, Placement, holds_element,
    intern,
};
use crate::hooks::style::{Direction, Edges, Hsla, Justify, Length, Style};
use crate::ui::kit::ICON_BUTTON;

/// What is shown over the element.
#[derive(Clone, Copy, Debug)]
pub struct Card<'a> {
    /// The hover group. Each element drawn at the same time needs a name of its own: those that
    /// share one share the client's hover state.
    pub group: &'static str,
    /// The card's own style. `opacity` is not used: the hover owns it.
    pub style: Style,
    pub children: &'a [Child],
    /// Where the card is pinned over the element.
    pub at: Placement,
}

/// Puts `card` over the element at `out`. `Ok(false)`, with the element left as it was, when the
/// card could not be hidden until hovered: a card that is always on is not drawn at all.
///
/// # Safety
/// As [`Builders::compose`]; every [`Child::Ready`] of the card is used here and nowhere else.
pub unsafe fn show(
    builders: &Builders,
    mem: &dyn Memory,
    out: usize,
    card: &Card<'_>,
) -> Result<bool, ElementError> {
    // Checked before anything is built: an element made for nothing would never be dropped.
    if !holds_element(mem, out) {
        return Err(ElementError::NotAnElement);
    }
    if builders.styling.is_none() || !builders.layout {
        return Ok(false);
    }
    let block = Block {
        style: card.style,
        children: card.children,
        hover: BlockHover::Reveal {
            group: card.group,
            until: 0.0,
        },
        ..Block::default()
    };
    // SAFETY: forwarded from the caller's contract; the block is used once, right here.
    unsafe {
        let built = builders.block(&block)?;
        if !built.styled || !built.hovers {
            return Ok(false);
        }
        builders.compose(
            mem,
            out,
            &Composed {
                group: Some(card.group),
                pinned: Some((&[built.element], card.at)),
                ..Composed::default()
            },
        )
    }
}

/// A control's name over it while the pointer is on it.
#[derive(Clone, Copy, Debug)]
pub struct Tip<'a> {
    /// The hover group, one per surface.
    pub group: &'static str,
    pub text: &'a str,
    pub width: f32,
    /// Where it sits, from the control's top edge (negative: above it).
    pub top: f32,
}

/// `element`, a control [`ICON_BUTTON`] px square, with `tip` over it while the pointer is on
/// it; as it was where that cannot be done. The tip takes no room, so nothing around moves.
///
/// # Safety
/// As [`show`]; `element` is used here only.
pub unsafe fn tipped(
    builders: &Builders,
    mem: &dyn Memory,
    element: Child,
    tip: &Tip<'_>,
) -> Child {
    let (Child::Ready(mut words), Some(text)) =
        (element, intern(tip.text).filter(|t| !t.is_empty()))
    else {
        return element;
    };
    let text = [Child::Text(text)];
    let card = Card {
        group: tip.group,
        style: Style {
            width: Some(Length::Px(tip.width)),
            padding: Some(Edges::xy(4.0, 3.0)),
            justify: Some(Justify::Center),
            flex: Some(Direction::Row),
            background: Some(Hsla::rgb(0x0011_1214, 1.0)),
            text_color: Some(Hsla::rgb(0x00db_dee1, 1.0)),
            text_size: Some(12.0),
            radius: Some(6.0),
            ..Style::default()
        },
        children: &text,
        at: Placement {
            top: tip.top,
            // Centred over the control.
            right: (ICON_BUTTON - tip.width) / 2.0,
            from_bottom: false,
            from_left: false,
        },
    };
    // SAFETY: the caller's contract; `words` is the element just built.
    let shown = unsafe { show(builders, mem, words.as_mut_ptr() as usize, &card) };
    if !matches!(shown, Ok(true)) {
        return Child::Ready(words);
    }
    // The card's root is as wide as its slot: give it the control's.
    let inner = [Child::Ready(words)];
    let block = Block {
        style: Style {
            width: Some(Length::Px(ICON_BUTTON)),
            height: Some(Length::Px(ICON_BUTTON)),
            ..Style::default()
        },
        children: &inner,
        ..Block::default()
    };
    // SAFETY: as above; `words` is moved into the block.
    match unsafe { builders.block(&block) } {
        Ok(built) => built.element,
        Err(_) => Child::Ready(words),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;

    const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];
    const AT: Placement = Placement {
        top: 2.0,
        right: 8.0,
        from_bottom: false,
        from_left: false,
    };

    struct Words(usize);

    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let Some(offset) = addr.checked_sub(self.0).filter(|o| o + buf.len() <= 32) else {
                return false;
            };
            // SAFETY: inside the test's live four words.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    (self.0 + offset) as *const u8,
                    buf.as_mut_ptr(),
                    buf.len(),
                )
            };
            true
        }
    }

    fn run(builders: Builders) -> (Result<bool, ElementError>, [u64; 4]) {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let card = Card {
            group: "test-card",
            style: Style::default(),
            children: &[Child::Text("1:00")],
            at: AT,
        };
        // SAFETY: the stand-in builders over this test's buffer.
        let result = unsafe { show(&builders, &Words(at), at, &card) };
        (result, out)
    }

    #[test]
    fn the_card_is_hidden_until_the_element_is_hovered() {
        stand_in::take();
        stand_in::take_looks();
        let (result, out) = run(stand_in::BUILDERS);
        assert_eq!(result, Ok(true));
        assert_ne!(out, ORIGINAL);
        let looks = stand_in::take_looks();
        let card = looks
            .iter()
            .find(|l| l.group_hover.is_some())
            .expect("a card that waits for the hover");
        assert_eq!(card.opacity, Some(0.0));
        assert_eq!(card.group_hover, Some(("test-card".to_string(), Some(1.0))));
        assert!(
            looks
                .iter()
                .any(|l| l.group.as_deref() == Some("test-card"))
        );
    }

    #[test]
    fn without_a_way_to_hide_it_nothing_is_built() {
        for builders in [
            Builders {
                styling: None,
                ..stand_in::BUILDERS
            },
            Builders {
                layout: false,
                ..stand_in::BUILDERS
            },
        ] {
            stand_in::take();
            assert_eq!(run(builders), (Ok(false), ORIGINAL));
            assert!(stand_in::take().is_empty());
        }
    }
}
