//! A modal that is only a list to pick from and what the picked line says, as Vencord draws its
//! `RolesAndUsersPermissions` window (PermissionsViewer): the sizes are that window's own, from its
//! style sheet and as measured on Discord's web client at 100 % zoom.
//!
//! What a line's ⓘ explains is a bubble over the ⓘ while the pointer is on it. The list cuts off
//! what stands above it, so in the first lines it is wider, or beside the ⓘ.

use super::scrollbar::{self, Tracked};
use super::{KEYS, block, body_style, column, item_click, text};
use crate::hooks::element::{Block, Builders, Child, Click, Hover, intern};
use crate::hooks::style::{Align, Border, Direction, Edges, Hsla, Justify, Length, Style};
use crate::ui::kit::icon_path;
use crate::ui::modal::{DrawnItem, ModalView, Slot, click_key};
use phoecord_core::{ButtonTone, ModalItem};

const WIDTH: f32 = 960.0;
/// The list's height, and with the title and the paddings the panel's.
const LIST_HEIGHT: f32 = 760.0;
const HEIGHT: f32 = LIST_HEIGHT + TITLE_HEIGHT + GAP + 2.0 * (PADDING + 1.0);
const PADDING: f32 = 24.0;
const TITLE_HEIGHT: f32 = 24.0;
/// Between the title and the list.
const GAP: f32 = 24.0;
/// The most of the window's height the panel takes.
const MOST: f32 = 0.9;
/// The left pane, its scrolling room at the right included.
const SIDE_WIDTH: f32 = 200.0;
const PANE_GAP: f32 = 8.0;
const ENTRY_HEIGHT: f32 = 37.0;
/// A line with the 2 px under it.
const LINE_HEIGHT: f32 = 48.0;
const RULE: f32 = 2.0;
const ICON: f32 = 24.0;
/// The room at the right of the lines.
const LINES_RIGHT: f32 = 16.0;
/// How far the right pane goes past its place, so a bubble centred on an ⓘ is not cut off.
const OVERHANG: f32 = 66.0;
/// Vencord's width of a bubble, then what a long one near the top gets.
const TIP_WIDTHS: [f32; 2] = [190.0, 260.0];
/// A bubble beside its ⓘ: wide, so it ends above the rule of the next line, which is painted
/// over it.
const TIP_BESIDE_WIDTH: f32 = 340.0;
const TIP_GAP: f32 = 9.0;
/// Around a bubble's text, the border included; and its text's lines.
const TIP_AROUND: (f32, f32) = (26.0, 18.0);
const TIP_LINE: f32 = 16.0;
/// A letter's width in it, on the wide side.
const TIP_LETTER: f32 = 7.6;

const PANEL: u32 = 0x242429;
const PANEL_EDGE: u32 = 0x303135;
const RULES: u32 = 0x343539;
const PICKED: u32 = 0x393A3F;
const BOX_EDGE: u32 = 0x3A3B3F;
const TITLE_TEXT: u32 = 0xFBFBFB;
const LINE_TEXT: u32 = 0xDFE0E2;
const QUIET: u32 = 0x4E515A;
const BRIGHT: u32 = 0xECECEC;
const CROSS: u32 = 0xADAEB2;
const ALLOWED: u32 = 0x43A25A;
const DENIED: u32 = 0xDA3E44;

/// Whether `view` is such a list: entries at the left, lines with an ⓘ at the right, and no
/// buttons but the ✕.
pub(super) fn fits(view: &ModalView) -> bool {
    !view.side.is_empty()
        && view
            .side
            .iter()
            .all(|i| matches!(i.item, ModalItem::Entry { .. }))
        && view
            .body
            .iter()
            .all(|i| matches!(i.item, ModalItem::Flag { info: Some(_), .. }))
        && view.buttons.iter().all(|b| b.tone == ButtonTone::Corner)
}

/// The panel for a `view` that [`fits`].
///
/// # Safety
/// As [`super::scrim`].
pub(super) unsafe fn panel(builders: &Builders, view: &ModalView) -> Option<Child> {
    // SAFETY (every call below): forwarded from the caller's contract.
    let mut parts: Vec<Child> = Vec::new();
    let title = Style {
        text_weight: Some(700.0),
        ..text_of(20.0, TITLE_TEXT)
    };
    let head = Style {
        height: Some(Length::Px(TITLE_HEIGHT)),
        ..row(0.0)
    };
    let title: Vec<Child> = unsafe { one_line(builders, &view.title, title) }
        .into_iter()
        .collect();
    parts.extend(unsafe { block(builders, head, None, &title) });

    let mut slots = 0..;
    let mut slot = || slots.next().map(Slot::Item);
    let mut entries: Vec<Child> = Vec::new();
    for item in &view.side {
        entries.extend(unsafe { entry(builders, view.seq, slot(), item) });
    }
    let mut lines: Vec<Child> = Vec::new();
    let last = view.body.len().saturating_sub(1);
    for (n, item) in view.body.iter().enumerate() {
        lines.extend(unsafe { line(builders, view.seq, slot(), item, n, n == last) });
    }
    let left = Style {
        width: Some(Length::Px(SIDE_WIDTH)),
        shrink: Some(0.0),
        gap: Some(2.0),
        padding: Some(right_only(8.0)),
        ..body_style()
    };
    let divider = Style {
        width: Some(Length::Px(RULE)),
        shrink: Some(0.0),
        background: Some(Hsla::rgb(RULES, 1.0)),
        ..Style::default()
    };
    let right = Style {
        grow: Some(1.0),
        min_width: Some(Length::Px(0.0)),
        gap: None,
        padding: Some(right_only(LINES_RIGHT + OVERHANG)),
        margin: Some(right_only(-OVERHANG)),
        ..body_style()
    };
    let handle = unsafe { scrollbar::tracked(view.seq) };
    let mut panes: Vec<Child> = Vec::new();
    // First, so a bubble lies over it.
    panes.extend(handle.and_then(|h| unsafe { h.bar(builders) }));
    panes.extend(unsafe { scrolling(builders, left, super::SIDE_ID, &entries, None) });
    panes.extend(unsafe { block(builders, divider, None, &[]) });
    panes.extend(unsafe { scrolling(builders, right, super::BODY_ID, &lines, handle) });
    let list = Style {
        flex: Some(Direction::Row),
        gap: Some(PANE_GAP),
        grow: Some(1.0),
        shrink: Some(1.0),
        min_height: Some(Length::Px(0.0)),
        ..Style::default()
    };
    parts.extend(unsafe { block(builders, list, None, &panes) });
    // Last, so it lies over the title.
    for (n, button) in view.buttons.iter().enumerate() {
        if button.tone == ButtonTone::Corner {
            parts.extend(unsafe { close(builders, view.seq, n) });
        }
    }
    let inner = Style {
        grow: Some(1.0),
        shrink: Some(1.0),
        min_height: Some(Length::Px(0.0)),
        padding: Some(Edges::all(PADDING)),
        background: Some(Hsla::rgb(PANEL, 1.0)),
        radius: Some(11.0),
        text_color: Some(Hsla::rgb(LINE_TEXT, 1.0)),
        ..column(GAP)
    };
    let inner = unsafe { block(builders, inner, None, &parts) }?;
    // The edge is a block around the panel: a border is painted over what the block holds, so it
    // would run through the bubbles.
    let edge = Style {
        width: Some(Length::Px(WIDTH)),
        height: Some(Length::Px(HEIGHT)),
        max_width: Some(Length::Fraction(super::PANEL_MOST)),
        max_height: Some(Length::Fraction(MOST)),
        padding: Some(Edges::all(1.0)),
        background: Some(Hsla::rgb(PANEL_EDGE, 1.0)),
        radius: Some(12.0),
        blocks_hits: true,
        ..column(0.0)
    };
    unsafe { block(builders, edge, None, &[inner]) }
}

fn row(gap: f32) -> Style {
    Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        gap: (gap > 0.0).then_some(gap),
        shrink: Some(0.0),
        ..Style::default()
    }
}

fn right_only(px: f32) -> Edges {
    Edges {
        right: px,
        ..Edges::default()
    }
}

fn text_of(size: f32, color: u32) -> Style {
    super::text_style(size, color)
}

/// # Safety
/// As [`super::scrim`].
unsafe fn scrolling(
    builders: &Builders,
    style: Style,
    id: &'static str,
    children: &[Child],
    handle: Option<Tracked>,
) -> Option<Child> {
    let block = Block {
        style,
        children,
        id: Some(id),
        ..Block::default()
    };
    // SAFETY: forwarded from the caller's contract.
    unsafe { scrollbar::tracking(builders, &block, handle) }
}

/// `line` on one line, cut off where the room ends: it is laid out in a box too wide to wrap in.
///
/// # Safety
/// As [`super::scrim`].
unsafe fn one_line(builders: &Builders, line: &str, style: Style) -> Option<Child> {
    let style = Style {
        width: Some(Length::Px(2000.0)),
        shrink: Some(0.0),
        ..style
    };
    // SAFETY (both calls): forwarded from the caller's contract.
    let inner = unsafe { text(builders, line, style) }?;
    let room = Style {
        flex: Some(Direction::Row),
        grow: Some(1.0),
        shrink: Some(1.0),
        min_width: Some(Length::Px(0.0)),
        clip: true,
        ..Style::default()
    };
    unsafe { block(builders, room, None, &[inner]) }
}

/// The client's icon `name`, or `glyph` where it cannot be drawn.
///
/// # Safety
/// As [`super::scrim`].
unsafe fn icon(builders: &Builders, name: &str, glyph: &str, size: f32, rgb: u32) -> Option<Child> {
    // SAFETY (both calls): forwarded from the caller's contract.
    icon_path(name)
        .and_then(|path| unsafe { builders.icon(path, size, rgb) })
        .or_else(|| unsafe { text(builders, glyph, text_of(size * 0.7, rgb)) })
}

/// The ✕ in the panel's corner.
///
/// # Safety
/// As [`super::scrim`].
unsafe fn close(builders: &Builders, seq: u64, n: usize) -> Option<Child> {
    let click = Click {
        id: intern(&format!("phoecord-modal-b{n}"))?,
        key: KEYS + click_key(seq, Slot::Button(n)),
    };
    let style = Style {
        inset: Some([Some(16.0), Some(16.0), None, None]),
        ..square(ICON)
    };
    // SAFETY (both calls): forwarded from the caller's contract.
    let cross = unsafe { icon(builders, "XLarge", "\u{2715}", ICON, CROSS) }?;
    unsafe { block(builders, style, Some(click), &[cross]) }
}

/// A box of `side` px with its content in the middle.
fn square(side: f32) -> Style {
    Style {
        width: Some(Length::Px(side)),
        height: Some(Length::Px(side)),
        justify: Some(Justify::Center),
        ..row(0.0)
    }
}

/// A line of the left pane: a dot, a role's picture, the name.
///
/// # Safety
/// As [`super::scrim`].
unsafe fn entry(
    builders: &Builders,
    seq: u64,
    slot: Option<Slot>,
    drawn: &DrawnItem,
) -> Option<Child> {
    let ModalItem::Entry {
        label,
        color,
        icon,
        selected,
        ..
    } = &drawn.item
    else {
        return None;
    };
    let mut children: Vec<Child> = Vec::new();
    // SAFETY (every call below): forwarded from the caller's contract.
    if let Some(rgb) = *color {
        let dot = Style {
            radius: Some(6.0),
            background: Some(Hsla::rgb(rgb, 1.0)),
            ..square(12.0)
        };
        children.extend(unsafe { block(builders, dot, None, &[]) });
    }
    if let Some(url) = icon {
        let side = super::ICON_SIDE as f32;
        children.extend(unsafe { builders.image(url, side, side) });
    }
    children.extend(unsafe { one_line(builders, label, text_of(16.0, LINE_TEXT)) });
    let style = Style {
        height: Some(Length::Px(ENTRY_HEIGHT)),
        padding: Some(Edges::xy(8.0, 0.0)),
        radius: Some(5.0),
        background: selected.then(|| Hsla::rgb(PICKED, 1.0)),
        pointer: true,
        ..row(8.0)
    };
    unsafe { block(builders, style, item_click(seq, slot, "e"), &children) }
}

/// The `n`-th line of the right pane: a framed ✓ or ✕, the permission's name, its ⓘ, and under it
/// a rule unless it is the `last`.
///
/// # Safety
/// As [`super::scrim`].
unsafe fn line(
    builders: &Builders,
    seq: u64,
    slot: Option<Slot>,
    drawn: &DrawnItem,
    n: usize,
    last: bool,
) -> Option<Child> {
    let ModalItem::Flag {
        label, state, note, ..
    } = &drawn.item
    else {
        return None;
    };
    // SAFETY (every call below): forwarded from the caller's contract.
    let mark: Vec<Child> = match state {
        Some(true) => unsafe { icon(builders, "CheckmarkLarge", "\u{2713}", ICON, ALLOWED) },
        Some(false) => unsafe { icon(builders, "XLarge", "\u{2715}", ICON, DENIED) },
        None => None,
    }
    .into_iter()
    .collect();
    let framed = Style {
        border: Some(Border {
            width: 1.0,
            color: Hsla::rgb(BOX_EDGE, 1.0),
        }),
        ..square(ICON + 2.0)
    };
    let mut children: Vec<Child> = Vec::new();
    children.extend(unsafe { block(builders, framed, None, &mark) });
    children.extend(unsafe { one_line(builders, label, text_of(16.0, LINE_TEXT)) });
    children.extend(unsafe { info(builders, item_click(seq, slot, "i"), n, note.as_deref()) });
    let content = Style {
        height: Some(Length::Px(LINE_HEIGHT - RULE)),
        padding: Some(Edges {
            left: 10.0,
            right: 2.0,
            ..Edges::default()
        }),
        ..row(5.0)
    };
    let content = unsafe { block(builders, content, None, &children) }?;
    let rule = Style {
        height: Some(Length::Px(RULE)),
        shrink: Some(0.0),
        background: Some(Hsla::rgb(RULES, 1.0)),
        ..Style::default()
    };
    let rule = if last {
        None
    } else {
        unsafe { block(builders, rule, None, &[]) }
    };
    // From the bottom up, so the rule is painted before a bubble that hangs over it.
    let both: Vec<Child> = rule.into_iter().chain([content]).collect();
    let style = Style {
        flex: Some(Direction::ColumnReverse),
        shrink: Some(0.0),
        ..Style::default()
    };
    unsafe { block(builders, style, None, &both) }
}

/// The ⓘ of the `n`-th line: bright under the pointer, with `note` in a bubble.
///
/// # Safety
/// As [`super::scrim`].
unsafe fn info(
    builders: &Builders,
    click: Option<Click>,
    n: usize,
    note: Option<&str>,
) -> Option<Child> {
    // A name each: icons that share one share their hover.
    let group = intern(&format!("phoecord-modal-tip{n}"))?;
    // SAFETY (every call below): forwarded from the caller's contract.
    let mut children: Vec<Child> = Vec::new();
    children.extend(unsafe { icon(builders, "CircleInformation", "\u{24D8}", ICON, QUIET) });
    // What only the pointer may show is left out where it cannot be hidden.
    if builders.styling.is_some() && builders.layout {
        let over = Style {
            inset: Some([Some(0.0), None, None, Some(0.0)]),
            ..square(ICON)
        };
        let bright = unsafe { icon(builders, "CircleInformation", "\u{24D8}", ICON, BRIGHT) };
        children.extend(bright.and_then(|b| unsafe { revealed(builders, over, group, b) }));
        if let Some(note) = note {
            let style = Style {
                text_weight: Some(600.0),
                text_line: Some(TIP_LINE),
                ..text_of(14.0, LINE_TEXT)
            };
            let said = unsafe { text(builders, note, style) };
            children
                .extend(said.and_then(|s| unsafe { revealed(builders, tip(n, note), group, s) }));
        }
    }
    let block = Block {
        style: square(ICON),
        click,
        children: &children,
        hover: Hover::Group(group),
        ..Block::default()
    };
    unsafe { builders.block(&block) }.ok().map(|b| b.element)
}

/// About how high a bubble `width` wide is with `note` in it.
fn tip_height(width: f32, note: &str) -> f32 {
    let letters = ((width - TIP_AROUND.0) / TIP_LETTER).floor();
    TIP_AROUND.1 + TIP_LINE * (note.chars().count() as f32 / letters).ceil()
}

/// The bubble of the `n`-th line with `note` in it, placed from its ⓘ.
fn tip(n: usize, note: &str) -> Style {
    // From the list's top, as long as it is not scrolled.
    let above = n as f32 * LINE_HEIGHT + (LINE_HEIGHT - RULE - ICON) / 2.0 - TIP_GAP;
    let fitting = TIP_WIDTHS
        .into_iter()
        .find(|width| tip_height(*width, note) <= above);
    let (width, inset) = match fitting {
        Some(width) => {
            // Centred as Vencord's; what a wider one has more is at the left.
            let right = (ICON - TIP_WIDTHS[0]) / 2.0;
            (width, [None, Some(right), Some(ICON + TIP_GAP), None])
        }
        None => {
            // From the line's top, to the left of the ⓘ: down is the only way with room.
            let top = (ICON - (LINE_HEIGHT - RULE)) / 2.0;
            let right = Some(ICON + TIP_GAP);
            (TIP_BESIDE_WIDTH, [Some(top), right, None, None])
        }
    };
    Style {
        width: Some(Length::Px(width)),
        inset: Some(inset),
        padding: Some(Edges::xy(12.0, 8.0)),
        background: Some(Hsla::rgb(PANEL, 1.0)),
        border: Some(Border {
            width: 1.0,
            color: Hsla::rgb(BOX_EDGE, 1.0),
        }),
        radius: Some(8.0),
        ..Style::default()
    }
}

/// `child` in a block shown only while `group` is under the pointer.
///
/// # Safety
/// As [`super::scrim`].
unsafe fn revealed(
    builders: &Builders,
    style: Style,
    group: &'static str,
    child: Child,
) -> Option<Child> {
    let block = Block {
        style,
        children: &[child],
        hover: Hover::Reveal { group, until: 0.0 },
        ..Block::default()
    };
    // SAFETY: forwarded from the caller's contract.
    unsafe { builders.block(&block) }.ok().map(|b| b.element)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in::{BUILDERS, Call, take};
    use crate::ui::modal::Modals;
    use phoecord_core::{Modal, ModalButton};

    fn list() -> Modal {
        let entry = |n: usize| ModalItem::Entry {
            action: format!("pick:{n}"),
            label: format!("Role {n}"),
            color: Some(0xff0000),
            icon: None,
            selected: n == 0,
        };
        let flag = |label: &str, state| ModalItem::Flag {
            label: label.into(),
            state: Some(state),
            info: Some(format!("info:{label}")),
            note: Some(format!("{label}, explained")),
        };
        Modal::new("m", "ann Permissions")
            .with_side(entry(0))
            .with_side(entry(1))
            .with(flag("Kick", true))
            .with(flag("Ban", false))
            .button(ModalButton::new("close", "Close").tone(ButtonTone::Corner))
    }

    fn view(modal: Modal) -> ModalView {
        let mut modals = Modals::new();
        modals.open("p", modal).unwrap();
        modals.top().unwrap()
    }

    #[test]
    fn only_a_list_with_explained_lines_has_this_look() {
        assert!(fits(&view(list())));
        // A picked entry may say nothing.
        let mut empty = list();
        empty.body.clear();
        assert!(fits(&view(empty)));
        assert!(!fits(&view(Modal::new("m", "t").text("x"))));
        assert!(!fits(&view(list().text("x"))));
        assert!(!fits(&view(list().button(ModalButton::new("ok", "OK")))));
        let quests = list().with(ModalItem::Flag {
            label: "Quest".into(),
            state: None,
            info: None,
            note: Some("50%".into()),
        });
        assert!(!fits(&view(quests)));
    }

    #[test]
    fn the_panel_has_the_entries_the_lines_and_their_bubbles() {
        let view = view(list());
        take();
        // SAFETY: the stand-in builders.
        assert!(unsafe { panel(&BUILDERS, &view) }.is_some());
        let texts: Vec<String> = take()
            .iter()
            .filter_map(|c| match c {
                Call::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        let wanted = [
            "ann Permissions",
            "Role 0",
            "Role 1",
            "\u{2713}",
            "Kick",
            "\u{24D8}",
            "\u{24D8}",
            "Kick, explained",
            "\u{2715}",
            "Ban",
            "\u{24D8}",
            "\u{24D8}",
            "Ban, explained",
            "\u{2715}",
        ];
        assert_eq!(texts, wanted);
    }

    #[test]
    fn a_bubble_is_above_its_icon_where_it_fits_and_beside_it_in_the_first_lines() {
        let short = "Allows members to permanently ban other members from this server.";
        let long = "x".repeat(130);
        let above = |width| {
            (
                Some(Length::Px(width)),
                [None, Some(-83.0), Some(33.0), None],
            )
        };
        let beside = (
            Some(Length::Px(340.0)),
            [Some(-11.0), Some(33.0), None, None],
        );
        let placed = |n, note: &str| {
            let tip = tip(n, note);
            (tip.width, tip.inset.unwrap())
        };
        assert_eq!(placed(0, short), beside);
        assert_eq!(placed(1, &long), beside);
        assert_eq!(placed(2, short), above(190.0));
        assert_eq!(placed(2, &long), above(260.0));
        assert_eq!(placed(3, short), above(190.0));
        assert_eq!(placed(3, &long), above(190.0));
        assert_eq!(placed(9, &long), above(190.0));
        // One beside ends above the next line's rule, and one above is within the pane.
        assert!(tip_height(TIP_BESIDE_WIDTH, &long) <= 2.0 * LINE_HEIGHT - RULE + 18.0);
        const { assert!((TIP_WIDTHS[0] - ICON) / 2.0 <= LINES_RIGHT + OVERHANG + 2.0) };
    }

    #[test]
    fn the_panel_is_as_high_as_vencords() {
        assert_eq!(HEIGHT, 858.0);
    }
}
