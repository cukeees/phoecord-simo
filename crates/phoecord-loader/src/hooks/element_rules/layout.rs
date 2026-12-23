//! Container rules, written into each `Div`'s style as its layout begins, with its place among
//! its parent's children when it is one of them. `svg` rules are written into an `Svg`'s style
//! as its layout begins, and `node` rules into the finished style any other element hands the
//! layout engine, each while a `Div` lays it out inside it. A `::before` and an `::after` are
//! `Div`s of their own, put first and last among a container's children as its layout begins,
//! which GPUI lays out, paints and drops with it.
//!
//! Lengths in `px` are written as rems, a 16th of one at 100% zoom, so they follow Discord's zoom
//! as its own sizes do.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.

use super::path::{self, DEEPEST, FRAMES, Frame, Stack};
use super::{FOUND, Found, Hook, InEffect, guard, hook, hsla, lays_out, sheet, tint};
use crate::hooks::element::{ANY_ELEMENT_WORDS, Builders, Child};
use crate::hooks::element_ids::Call;
use crate::theme::elements::Sheet;
use crate::theme::elements::props::{
    Axis, Block, Edges, Flex, Len, Overflow, Placement, Prop, Sizes,
};
use crate::theme::elements::rules::Rule;
use crate::theme::elements::selector::{Level, NameSet, Target};
use phoecord_sigs::locate::elements::NodeStyle;
use phoecord_sigs::locate::gpui_layout::StyleOffsets;
use std::cell::{Cell, LazyCell};
use std::sync::{Arc, Once, OnceLock};

pub(super) static NODE: Hook = hook!("layout request", request_layout);
pub(super) static SVG: Hook = hook!("svg layout", lay_out_svg);

/// The client's element builders, for the hover boxes, `::before` and `::after` and the font
/// files' list ([`set_builders`]).
static BUILDERS: OnceLock<Builders> = OnceLock::new();

/// Hands the engine the client's element builders, once the overlay located them: without them
/// a rule's `:hover` reaches only a container Discord gave a hover style, `::before` and
/// `::after` add nothing, and `@font-face` files are not handed over.
pub fn set_builders(builders: Builders) {
    let _ = BUILDERS.set(builders);
}

pub(super) fn builders() -> Option<&'static Builders> {
    BUILDERS.get()
}

thread_local! {
    /// The window the outermost `Div` on this thread is being laid out in, 0 between layouts.
    static WINDOW: Cell<usize> = const { Cell::new(0) };
    /// How many added `::before` and `::after` are being laid out: no rule applies inside one.
    static ADDING: Cell<u32> = const { Cell::new(0) };
    /// The rem size the layout engine was last handed.
    static REM: Cell<f32> = const { Cell::new(16.0) };
}

/// `Option<ElementId>`'s `None`.
const NO_ID: u8 = 0xFF;
/// `Some(Length::Auto)`.
const LENGTH_AUTO: u64 = 0xFFFF_FFFF;
/// taffy's `Display::None`.
const DISPLAY_NONE: u8 = 3;
/// The inline capacity of a `Div`'s children.
const INLINE: usize = 2;

/// `Some(AbsoluteLength::Pixels(px))`.
fn gpui_px(px: f32) -> u64 {
    u64::from(px.to_bits()) << 32
}

/// `px` at Discord's 100% zoom, where a rem is 16px, as rems that follow the zoom.
fn zoomed(px: f32) -> u64 {
    (u64::from((px / 16.0).to_bits()) << 32) | 1
}

/// `Some(Length::Definite(DefiniteLength::Fraction(f)))`, a share of the parent.
fn fraction(f: f32) -> u64 {
    (u64::from(f.to_bits()) << 32) | 2
}

/// What `px` pixels at 100% zoom come to at the rem size the layout engine was last handed, for
/// what is painted, which takes no rems.
pub(super) fn at_zoom(px: f32) -> f32 {
    px * REM.try_with(Cell::get).unwrap_or(16.0) / 16.0
}

fn adding() -> bool {
    ADDING.try_with(Cell::get).is_ok_and(|count| count > 0)
}

/// `(engine, &mut Style, rem, scale, children, count)`, the rem size and scale floats; where
/// GPUI caches layout nodes, `(engine, key, &mut Style, rem, scale, children, count)`
/// (`NodeLayout::style_arg`).
///
/// # Safety
/// `call` is Discord's, of the layout engine's entry.
unsafe fn request_layout(call: Call) -> usize {
    let style = FOUND
        .get()
        .and_then(|found| found.rules.nodes.as_ref().ok())
        .map(|nodes| nodes.style_arg);
    if let Some(style) = style {
        let rem = call.float(0, style + 1);
        if (4.0..=256.0).contains(&rem) {
            let _ = REM.try_with(|cell| cell.set(rem));
        }
        // SAFETY: the style the engine is handed, `&mut Style`, and the number of children.
        guard("styling a layout node", || unsafe {
            style_node(call.int(style, 0), call.int(style + 2, 2))
        });
    }
    // SAFETY: the caller's call.
    unsafe { NODE.pass(&call) }
}

/// `(window, global_id, app, svg)`.
///
/// # Safety
/// `call` is Discord's, of `Svg`'s layout.
unsafe fn lay_out_svg(call: Call) -> usize {
    // SAFETY: the window and the `Svg` being laid out.
    guard("styling an svg", || unsafe {
        style_svg(call.x[0], call.x[3])
    });
    // SAFETY: the caller's call.
    unsafe { SVG.pass(&call) }
}

/// The rules in effect if any ends in `target`, and the ID stack of `window`, unless an added
/// element is being laid out.
///
/// # Safety
/// `window` is null or the live window being laid out.
unsafe fn leaf_rules(
    target: Target,
    window: usize,
) -> Option<(Arc<InEffect>, &'static Found, Stack<'static>)> {
    let sheet = sheet(|sheet| sheet.index.any_ending_in(target)).filter(|_| !adding())?;
    let found = FOUND.get()?;
    // SAFETY: forwarded from the caller.
    let stack = unsafe { found.stack(window) }?;
    Some((sheet, found, stack))
}

/// Writes the `svg` rules that match an `Svg` into its base style.
///
/// # Safety
/// `window` is the window laying out `svg`.
unsafe fn style_svg(window: usize, svg: usize) {
    // SAFETY: the caller's window.
    let Some((sheet, found, stack)) =
        (unsafe { leaf_rules(Target::Svg, window) }).filter(|_| svg != 0)
    else {
        return;
    };
    let Ok(at) = &found.rules.svg else {
        return;
    };
    let base = LazyCell::new(|| {
        // SAFETY: the `Svg`'s boxed base style, where `svg_layout` found it.
        let boxed = unsafe {
            (svg as *const u8)
                .add(at.style_box)
                .cast::<*mut u8>()
                .read_unaligned()
        };
        // SAFETY: as read there.
        unsafe { Boxed::open(boxed, found) }
    });
    leaf(&sheet, stack, Target::Svg, None, |rule| {
        if let Some(base) = &*base {
            write(&base.style, base.under, rule.props.iter());
        }
    });
}

/// Runs `apply` for each rule of `sheet` ending in `target` that matches a leaf a `Div` is laying
/// out inside it: its path is the `Div`'s, then any names pushed since, then the leaf, which has
/// no place. A layout request with `count` children, as many as the `Div` has, is the `Div`'s own.
fn leaf(
    sheet: &Sheet,
    stack: Stack<'_>,
    target: Target,
    count: Option<usize>,
    apply: impl FnMut(&Rule),
) {
    let _ = FRAMES.try_with(|frames| {
        let frames = frames.try_borrow().ok()?;
        // SAFETY: the `Div` whose layout is under way, which has laid out its children by the
        // time it asks for its own box.
        let own = |parent: &Frame, count| {
            unsafe { children(parent.div as *mut u8) }.is_none_or(|c| c.len() == count)
        };
        let parent = frames
            .last()
            .filter(|parent| count.is_none_or(|count| !own(parent, count)))?;
        let pushed = || stack.names(parent.id_len.min(stack.len()));
        let mut names = parent.names;
        pushed().for_each(|name| names.insert_name(name));
        let mut rules = sheet
            .index
            .ending_in(target)
            .map(|number| &sheet.rules[number as usize])
            .filter(|rule| names.contains(&rule.required))
            .peekable();
        rules.peek()?;
        let mut levels = [Level::EMPTY; DEEPEST];
        let mut count = path::read(&frames, stack, &mut levels)?;
        for (name, target) in pushed()
            .map(|name| (name, Target::Div))
            .chain([(&[][..], target)])
        {
            *levels.get_mut(count)? = Level {
                name,
                place: None,
                target,
                container: false,
            };
            count += 1;
        }
        rules
            .filter(|rule| rule.selector.matches(&levels[..count]))
            .for_each(apply);
        Some(())
    });
}

/// Writes the `node` rules that match a box a `Div` is laying out as one of its children into the
/// full `Style` it hands the layout engine.
///
/// # Safety
/// `style` is the full `Style` being handed to the layout engine with `count` children.
unsafe fn style_node(style: usize, count: usize) {
    let window = WINDOW.try_with(Cell::get).unwrap_or(0);
    // SAFETY: the window this thread lays out, 0 for none.
    let Some((sheet, found, stack)) =
        (unsafe { leaf_rules(Target::Node, window) }).filter(|_| style != 0)
    else {
        return;
    };
    let Ok(nodes) = &found.rules.nodes else {
        return;
    };
    leaf(&sheet, stack, Target::Node, Some(count), |rule| {
        // SAFETY: the caller's `Style`, whose fields `nodes.style` holds.
        unsafe { write_node(style as *mut u8, &nodes.style, &rule.props) };
    });
}

/// What a `Div`'s layout undoes as it ends: its frame, and the count of added elements being laid
/// out.
#[derive(Default)]
pub(crate) struct Leave {
    depth: Option<usize>,
    adding: bool,
}

impl Drop for Leave {
    fn drop(&mut self) {
        let Self { depth, adding } = *self;
        if depth.is_none() && !adding {
            return;
        }
        guard("leaving a container", || {
            if let Some(depth) = depth {
                let _ = FRAMES.try_with(|frames| {
                    frames
                        .try_borrow_mut()
                        .map(|mut frames| frames.truncate(depth))
                });
                if depth == 0 {
                    let _ = WINDOW.try_with(|cell| cell.set(0));
                }
            }
            if adding {
                let _ = ADDING.try_with(|cell| cell.set(cell.get().saturating_sub(1)));
            }
        });
    }
}

/// Called by the container layout's detour (the element ID recorder's, shared) before the
/// original runs: gives the `Div` of `call` a frame for as long as its layout runs, and writes its
/// rules before Discord reads its style or its children. Hands waiting font files to the text
/// system at the outermost container. What is returned undoes the frame when dropped.
///
/// # Safety
/// `call` is Discord's, of a `Div`'s layout: `(window, _, closure)`, the closure's first word the
/// `Div`.
pub(crate) unsafe fn enter_div(call: &Call) -> Leave {
    let mut leave = Leave::default();
    let outermost = FRAMES
        .try_with(|frames| frames.try_borrow().is_ok_and(|frames| frames.is_empty()))
        .unwrap_or(false);
    if super::fonts::waiting() && outermost {
        guard("handing font files over", super::fonts::hand_over);
    }
    if adding() || sheet(lays_out).is_none() {
        return leave;
    }
    // SAFETY: the caller's call.
    guard("styling a container", || leave = unsafe { enter(call) });
    leave
}

/// Gives the `Div` of `call` a frame, at its place among its parent's children when it is one of
/// them, and writes its rules; none for an added `::before` or `::after`, inside which no rule
/// applies.
///
/// # Safety
/// `call` is Discord's, of a `Div`'s layout.
unsafe fn enter(call: &Call) -> Leave {
    let mut leave = Leave::default();
    let [window, _, env, ..] = call.x;
    // SAFETY: the closure whose first word is the `Div` being laid out.
    let div = if env == 0 {
        std::ptr::null_mut()
    } else {
        unsafe { *(env as *const *mut u8) }
    };
    leave.depth = FRAMES
        .try_with(|frames| {
            let mut frames = frames.try_borrow_mut().ok()?;
            let child = frames.last().and_then(|parent| {
                // SAFETY: the parent `Div`, whose layout is under way and which reads its
                // children without changing them.
                let children = unsafe { children(parent.div as *mut u8) }?;
                let index = holding(children, div)?;
                Some(place(index, children.len(), parent.added))
            });
            if child == Some(None) {
                leave.adding = ADDING.try_with(|cell| cell.set(cell.get() + 1)).is_ok();
                return None;
            }
            frames.push(Frame {
                place: child.flatten(),
                div: div as usize,
                ..Frame::default()
            });
            Some(frames.len() - 1)
        })
        .ok()
        .flatten();
    let Some(depth) = leave.depth else {
        return leave;
    };
    if depth == 0 {
        let _ = WINDOW.try_with(|cell| cell.set(window));
    }
    if let Some(found) = FOUND.get()
        && !div.is_null()
    {
        // SAFETY: Discord's live window and the `Div` being laid out.
        unsafe { style(found, window, div, depth) };
    }
    leave
}

/// Writes `props` into the base style of the `Div` at `div`, as a rule that matched it would, before
/// its layout reads it (the account panel buttons' room, [`crate::hooks::panel_buttons`]), with or
/// without a theme's rules in effect; a theme's own rules for the `Div` are written after and win.
/// `false` when element rules were not located on this build or the `Div`'s style does not look
/// like one.
///
/// # Safety
/// `div` is the live `Div` whose layout is beginning, on the UI thread, its style not read yet.
pub(crate) unsafe fn write_div(div: usize, props: &[Prop]) -> bool {
    let Some(found) = FOUND.get() else {
        return false;
    };
    if div == 0 || !div.is_multiple_of(8) {
        return false;
    }
    let rules = &found.rules;
    // SAFETY: as `style` reads them: a laid-out `Div` boxes its `Interactivity`, which boxes its
    // base style.
    let base = unsafe {
        let interactivity = (div as *const u8)
            .add(rules.div.interactivity)
            .cast::<*mut u8>()
            .read_unaligned();
        if interactivity.is_null() {
            return false;
        }
        interactivity
            .add(rules.styles.style)
            .cast::<*mut u8>()
            .read_unaligned()
    };
    // SAFETY: the `Div`'s base style, as its `Interactivity` has it.
    let Some(boxed) = (unsafe { Boxed::open(base, found) }) else {
        return false;
    };
    write(&boxed.style, boxed.under, props.iter());
    true
}

/// For the element ID recorder: the place of the `Div` at `div` among the children of its parent
/// `Div` at `parent`, as `:nth-child` counts it, an added `::before` and `::after` left out. None
/// for a `Div` a component renders, which no `Div` holds, and when this build's `Div` was not
/// located. Reads only.
///
/// # Safety
/// `parent` is the live `Div` whose children are being laid out and `div` one being laid out
/// inside it, on the UI thread.
pub(crate) unsafe fn place_in(parent: usize, div: usize) -> Option<crate::element_ids::Place> {
    if parent == 0 || div == 0 {
        return None;
    }
    // SAFETY: the caller's live parent `Div`, whose children are read and not changed.
    let children = unsafe { children(parent as *mut u8) }?;
    let index = holding(children, div as *const u8)?;
    let added = FRAMES
        .try_with(|frames| {
            frames.try_borrow().ok().and_then(|frames| {
                frames
                    .iter()
                    .rev()
                    .find(|frame| frame.div == parent)
                    .map(|frame| frame.added)
            })
        })
        .ok()
        .flatten()
        .unwrap_or_default();
    let (nth, of) = place(index, children.len(), added)?;
    Some(crate::element_ids::Place { nth, of })
}

/// For the element ID recorder: the essentials of the base style of the `Div` at `div`, as
/// Discord set it, read before any element rule writes to it. None when this build's styles were
/// not located or the box does not look like one. Reads only.
///
/// # Safety
/// `div` is a live `Div` being laid out.
pub(crate) unsafe fn base_style(div: usize) -> Option<crate::element_ids::StyleSummary> {
    let found = FOUND.get()?;
    let rules = &found.rules;
    if div == 0 {
        return None;
    }
    // SAFETY: a laid-out `Div` boxes its `Interactivity`, which boxes its base style.
    let base = unsafe {
        let interactivity = (div as *const u8)
            .add(rules.div.interactivity)
            .cast::<*const u8>()
            .read_unaligned();
        if interactivity.is_null() {
            return None;
        }
        interactivity
            .add(rules.styles.style)
            .cast::<*const u8>()
            .read_unaligned()
    };
    let at = &rules.style;
    if !is_style_box(base, at.bytes) {
        return None;
    }
    // SAFETY: a heap block of a refinement's size, as the allocator says.
    let bytes = unsafe { std::slice::from_raw_parts(base, at.bytes) };
    Some(crate::element_ids::StyleSummary::read(bytes, at))
}

/// Child `index`'s place among the `count` of a container, `added` a `::before` first and an
/// `::after` last: none for those, which CSS does not count.
fn place(index: usize, count: usize, [before, after]: [bool; 2]) -> Option<(u32, u32)> {
    let ours = (before && index == 0) || (after && index + 1 == count);
    let total = count.saturating_sub(usize::from(before) + usize::from(after));
    let number = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    (!ours).then(|| (number(index + 1 - usize::from(before)), number(total)))
}

/// The children `SmallVec<[AnyElement; 2]>` of the `Div` at `div`: the elements inline or a heap
/// pointer and length, then the capacity, which is the length while inline.
///
/// # Safety
/// `div` is null or a live `Div` whose children no one changes while the slice lives.
unsafe fn children<'a>(div: *mut u8) -> Option<&'a mut [[usize; ANY_ELEMENT_WORDS]]> {
    let found = FOUND.get()?;
    if div.is_null() {
        return None;
    }
    // SAFETY: the caller's live `Div`, at the decoded children offset.
    unsafe {
        let children = div.add(found.rules.div.children);
        let capacity = children
            .add(INLINE * ANY_ELEMENT_WORDS * 8)
            .cast::<usize>()
            .read_unaligned();
        let (data, len) = if capacity <= INLINE {
            (children.cast::<[usize; ANY_ELEMENT_WORDS]>(), capacity)
        } else {
            let [heap, len] = children.cast::<[usize; 2]>().read_unaligned();
            (heap as *mut [usize; ANY_ELEMENT_WORDS], len)
        };
        (!data.is_null() && len <= 1 << 16 && data.is_aligned())
            .then(|| std::slice::from_raw_parts_mut(data, len))
    }
}

/// Which of `children` holds the `Div` at `div`, in its arena allocation, where a `Div` element
/// keeps it: exactly where the client's builders taught [`div_shape`], else the child whose data
/// starts last at or before the `Div`, within two `Div` sizes of it. None for a `Div` a component
/// renders, which is in an allocation of its own.
fn holding(children: &[[usize; ANY_ELEMENT_WORDS]], div: *const u8) -> Option<usize> {
    let div = div as usize;
    if let Some((vtable, offset)) = div_shape() {
        return children
            .iter()
            .position(|child| child[2] == vtable && child[1].wrapping_add(offset) == div);
    }
    let size = FOUND.get().map_or(0x88, |found| found.rules.div.size);
    children
        .iter()
        .enumerate()
        .filter(|(_, child)| child[1] <= div && div - child[1] < size * 2)
        .max_by_key(|(_, child)| child[1])
        .map(|(index, _)| index)
}

/// A `Div` element's vtable and where in its data the `Div` lies, learnt once on the UI thread
/// during a layout from a `div` the client's builders make.
fn div_shape() -> Option<(usize, usize)> {
    static SHAPE: OnceLock<Option<(usize, usize)>> = OnceLock::new();
    let builders = builders()?;
    let found = FOUND.get()?;
    *SHAPE.get_or_init(|| {
        // SAFETY: called from a container's layout, on the client's UI thread during a draw.
        unsafe { builders.div_shape(found.rules.div.interactivity, found.rules.div.size) }
    })
}

/// Writes the rules that match the `Div` whose frame is `depth`, and adds its `::before` and
/// `::after`.
///
/// # Safety
/// `window` is the live window and `div` the `Div` it is laying out, which has read neither its
/// style nor its children.
unsafe fn style(found: &'static Found, window: usize, div: *mut u8, depth: usize) {
    let rules = &found.rules;
    // SAFETY: a laid-out `Div` boxes its `Interactivity`, which boxes its base style and holds
    // its `Option<ElementId>`.
    let (interactivity, base, has_id) = unsafe {
        let interactivity = div
            .add(rules.div.interactivity)
            .cast::<*mut u8>()
            .read_unaligned();
        if interactivity.is_null() {
            return;
        }
        let base = interactivity
            .add(rules.styles.style)
            .cast::<*mut u8>()
            .read_unaligned();
        (
            interactivity,
            base,
            *interactivity.add(rules.ids.layout.element_id) != NO_ID,
        )
    };
    // SAFETY: the caller's live window.
    let Some(stack) = (unsafe { found.stack(window) }) else {
        return;
    };
    // SAFETY: the `Div`'s base style, as `interactivity` has it.
    let base = LazyCell::new(|| unsafe { Boxed::open(base, found) });
    let mut hover = None;
    let styled = container(stack, depth, has_id, |rule| {
        let boxed = match rule.block {
            Block::Set => base.as_ref(),
            Block::Hover if has_id => {
                if hover.is_none() {
                    // SAFETY: the live `Interactivity`, whose hover box is decoded.
                    hover = unsafe { hover_box(found, interactivity, &rule.props) };
                }
                hover.as_ref()
            }
            Block::Hover => None,
        };
        if let Some(boxed) = boxed {
            write(&boxed.style, boxed.under, rule.props.iter());
        }
    });
    let Some((sheet, since)) = styled else {
        return;
    };
    let Some(builders) = builders() else {
        return;
    };
    // SAFETY: the client's builders, on its UI thread during this layout.
    let [before, after] = [Target::Before, Target::After]
        .map(|ending| unsafe { added(builders, &sheet, stack, since, ending, &found.rules.style) });
    let present = [before.is_some(), after.is_some()];
    if present == [false; 2] {
        return;
    }
    // SAFETY: the caller's `Div`, whose children are not read yet: each element made above is
    // pushed once, then the first one moved to the front.
    unsafe {
        let existing = children(div).map_or(0, |children| children.len());
        for element in [before, after].into_iter().flatten() {
            if builders
                .push_into(div as usize, Child::Ready(element))
                .is_err()
            {
                return;
            }
        }
        if present[0]
            && let Some(children) = children(div)
            && existing < children.len()
        {
            children[..=existing].rotate_right(1);
        }
    }
    let _ = FRAMES.try_with(|frames| {
        if let Ok(mut frames) = frames.try_borrow_mut()
            && let Some(frame) = frames.get_mut(depth)
        {
            frame.added = present;
        }
    });
}

/// Runs `apply` for each rule that matches the `Div` whose frame is `depth`, once the frame has
/// what the `Div` adds to the path: the elements inside it need that of a sheet without container
/// rules too. The rules in effect and the length of the stack above the `Div`'s own entries.
fn container(
    stack: Stack<'_>,
    depth: usize,
    has_id: bool,
    apply: impl FnMut(&Rule),
) -> Option<(Arc<InEffect>, usize)> {
    let sheet = sheet(lays_out)?;
    let len = stack.len();
    let own = has_id
        .then(|| len.checked_sub(1).and_then(|last| stack.name(last)))
        .flatten();
    let (names, since) = FRAMES
        .try_with(|frames| {
            let mut frames = frames.try_borrow_mut().ok()?;
            let parent = depth
                .checked_sub(1)
                .and_then(|parent| frames.get(parent))
                .copied();
            let mut names = parent.map_or_else(NameSet::default, |parent| parent.names);
            let since = parent.map_or(0, |parent| parent.id_len.min(len));
            for name in stack.names(since) {
                names.insert_name(name);
            }
            let frame = frames.get_mut(depth)?;
            frame.id_len = len;
            frame.named = own.is_some();
            frame.names = names;
            Some((names, since))
        })
        .ok()
        .flatten()?;
    apply_matching(&sheet, own.unwrap_or_default(), names, stack, depth, apply);
    Some((sheet, since))
}

/// Runs `apply` for the container rules of `sheet` that can style a `Div` named `own`, whose frame
/// is `depth`, and match its path.
fn apply_matching(
    sheet: &Sheet,
    own: &[u8],
    names: NameSet,
    stack: Stack<'_>,
    depth: usize,
    apply: impl FnMut(&Rule),
) {
    let mut rules = sheet
        .index
        .candidates(own)
        .map(|number| &sheet.rules[number as usize])
        .filter(|rule| names.contains(&rule.required))
        .peekable();
    if rules.peek().is_none() {
        return;
    }
    let mut levels = [Level::EMPTY; DEEPEST];
    let read = FRAMES
        .try_with(|frames| path::read(&frames.try_borrow().ok()?[..=depth], stack, &mut levels));
    if let Ok(Some(count)) = read {
        rules
            .filter(|rule| rule.selector.matches(&levels[..count]))
            .for_each(apply);
    }
}

/// The `::before` or `::after` (`ending`) of the `Div` laid out first under the names pushed since
/// the `since` of its parent, the last of them its own, if a rule that sets `content` matches it:
/// a `Div` styled by each rule that does, holding the last content. Painted things are found by
/// names alone, and so is this.
///
/// # Safety
/// `builders` are the client's own, called on its UI thread during a layout.
unsafe fn added(
    builders: &Builders,
    sheet: &Sheet,
    stack: Stack<'_>,
    since: usize,
    ending: Target,
    at: &'static StyleOffsets,
) -> Option<[usize; ANY_ELEMENT_WORDS]> {
    let len = stack.len();
    if len <= since || stack.name(len - 1).is_none() || !sheet.index.any_ending_in(ending) {
        return None;
    }
    let names = || stack.names(0).take(DEEPEST - 1);
    let mut present = NameSet::default();
    names().for_each(|name| present.insert_name(name));
    let mut rules = sheet
        .index
        .ending_in(ending)
        .map(|number| &sheet.rules[number as usize])
        .filter(|rule| present.contains(&rule.required))
        .peekable();
    rules.peek()?;
    let level = |name, target| Level {
        name,
        target,
        container: false,
        ..Level::EMPTY
    };
    let path = names()
        .map(|name| level(name, Target::Div))
        .chain([level(&[][..], Target::Box)])
        .collect::<Vec<_>>();
    let props = rules
        .filter(|rule| rule.selector.matches(&path))
        .flat_map(|rule| rule.props.iter())
        .collect::<Vec<_>>();
    let content = props.iter().rev().find_map(|prop| match prop {
        Prop::Content(text) => Some(text),
        _ => None,
    })?;
    let text = if content.is_empty() {
        None
    } else {
        Some(crate::hooks::element::intern(content)?)
    };
    // SAFETY: forwarded from the caller; the refinement is the fresh `Div`'s own, of `at.bytes`.
    unsafe {
        builders.styled_div(
            |refinement| {
                let style = Style::at(refinement, at);
                write(&style, None, props.iter().copied());
            },
            text,
        )
    }
}

/// A `StyleRefinement`, written through the decoded field offsets.
pub(super) struct Style {
    ptr: *mut u8,
    pub at: &'static StyleOffsets,
}

impl Style {
    /// The `StyleRefinement` at `ptr`.
    ///
    /// # Safety
    /// `ptr` is a live `StyleRefinement` of `at.bytes` bytes.
    pub const unsafe fn at(ptr: *mut u8, at: &'static StyleOffsets) -> Self {
        Self { ptr, at }
    }

    fn put<T>(&self, field: usize, value: T) {
        if field + size_of::<T>() <= self.at.bytes {
            // SAFETY: `ptr` is a live `StyleRefinement` of `at.bytes` bytes, and the write is
            // inside it.
            unsafe { self.ptr.add(field).cast::<T>().write_unaligned(value) };
        }
    }

    /// A one-byte enum field.
    fn set(&self, field: usize, value: u8) {
        self.put(field, value);
    }

    /// An `Option<Length>` or similar 8-byte field.
    fn length(&self, field: usize, value: u64) {
        self.put(field, value);
    }

    /// `Some(Hsla)`: a `u32` tag, then four `f32`s.
    fn hsla(&self, field: usize, hsla: [f32; 4]) {
        if field + 20 <= self.at.bytes {
            self.put(field, 1u32);
            self.put(field + 4, hsla);
        }
    }

    /// `Some(f32)`: a `u32` tag, then the value.
    fn float(&self, field: usize, value: f32) {
        if field + 8 <= self.at.bytes {
            self.put(field, 1u32);
            self.put(field + 4, value);
        }
    }

    /// A `&'static str` `SharedString`.
    fn static_string(&self, field: usize, text: &'static str) {
        self.put(field, [0x18usize, text.as_ptr() as usize, text.len()]);
    }

    /// The colour of a `Some(Background::Solid(hsla))`: tag `0`, a colour space that is not
    /// `None`'s `2`.
    pub(super) fn solid(&self) -> Option<[f32; 4]> {
        let field = self.at.background;
        (field + 0x18 <= self.at.bytes)
            .then(|| {
                // SAFETY: `ptr` is a live `StyleRefinement` of `at.bytes` bytes.
                unsafe { self.ptr.add(field).cast::<[u32; 6]>().read_unaligned() }
            })
            .filter(|words| words[0] == 0 && words[1] != 2)
            .map(|words| std::array::from_fn(|at| f32::from_bits(words[2 + at])))
    }

    /// `Some(Background::Solid(hsla))`: tag `0`, the colour at `+8`, and zeroed gradient stops up
    /// to `+0x48`.
    fn solid_background(&self, hsla: [f32; 4]) {
        let field = self.at.background;
        if field + 0x48 <= self.at.bytes {
            self.put(field, 0u64);
            self.put(field + 8, hsla);
            self.put(field + 0x18, [0u64; 6]);
        }
    }
}

/// A boxed `StyleRefinement`, and the solid colour a tint takes, from before any rule wrote to
/// it.
struct Boxed {
    style: Style,
    under: Option<[f32; 4]>,
}

impl Boxed {
    /// The refinement at `ptr`, if that looks like one's box.
    ///
    /// # Safety
    /// `ptr` was read where Discord's element keeps such a box.
    unsafe fn open(ptr: *mut u8, found: &'static Found) -> Option<Self> {
        let at = &found.rules.style;
        // SAFETY: a heap block of a refinement's size, as far as can be told.
        is_style_box(ptr, at.bytes).then(|| Self::new(unsafe { Style::at(ptr, at) }))
    }

    fn new(style: Style) -> Self {
        Self {
            under: style.solid(),
            style,
        }
    }
}

/// The `Div`'s hover box, one added where Discord gave it none and `props` set more than a tint.
/// GPUI frees it with the element.
///
/// # Safety
/// `interactivity` is a live `Div`'s `Interactivity`.
unsafe fn hover_box(
    found: &'static Found,
    interactivity: *mut u8,
    props: &[Prop],
) -> Option<Boxed> {
    let at = &found.rules.style;
    // SAFETY: the caller's live `Interactivity`, the slot decoded inside it.
    unsafe {
        let slot = interactivity
            .add(found.rules.styles.hover)
            .cast::<*mut u8>();
        let boxed = slot.read_unaligned();
        if !boxed.is_null() {
            return Boxed::open(boxed, found);
        }
        if props
            .iter()
            .all(|prop| matches!(prop, Prop::BackgroundTint(_)))
        {
            return None;
        }
        let styling = builders()?.styling?;
        // No locator reads a refinement's alignment; its widest fields are words.
        let fresh = (styling.alloc)(at.bytes, 8) as *mut u8;
        if fresh.is_null() {
            return None;
        }
        (styling.default_style)(fresh as usize);
        slot.write_unaligned(fresh);
        Some(Boxed::new(Style::at(fresh, at)))
    }
}

/// Where a style keeps what a rule sets of a box: its edges, gap, sizes, position and display, a
/// refinement's or a full `Style`'s, which has no border or corners a rule sets.
struct Boxes {
    padding: [usize; 4],
    margin: [usize; 4],
    inset: [usize; 4],
    border: Option<[usize; 4]>,
    radius: Option<[usize; 4]>,
    gap: [usize; 2],
    /// Size, minimum and maximum.
    sizes: [[usize; 2]; 3],
    position: usize,
    display: usize,
}

impl From<&StyleOffsets> for Boxes {
    fn from(at: &StyleOffsets) -> Self {
        Self {
            padding: at.padding,
            margin: at.margin,
            inset: at.inset,
            border: Some(at.border_widths),
            radius: Some(at.corner_radii),
            gap: at.gap,
            sizes: [at.size, at.min_size, at.max_size],
            position: at.position,
            display: at.display,
        }
    }
}

impl From<&NodeStyle> for Boxes {
    fn from(at: &NodeStyle) -> Self {
        Self {
            padding: at.padding,
            margin: at.margin,
            inset: at.inset,
            border: None,
            radius: None,
            gap: at.gap,
            sizes: [at.size, at.min_size, at.max_size],
            position: at.position,
            display: at.display,
        }
    }
}

/// Writes `prop` through `word` and `byte` if it is an edge, a gap, a size, a position or
/// `display: none`: whether it is one.
fn write_box(
    at: &Boxes,
    prop: &Prop,
    mut word: impl FnMut(usize, u64),
    byte: impl FnOnce(usize, u8),
) -> bool {
    match prop {
        Prop::Edge(edges, side, len) => {
            let (fields, encoded) = match edges {
                Edges::Padding => (Some(at.padding), definite_word(*len)),
                Edges::Margin => (Some(at.margin), Some(length_word(*len))),
                Edges::Inset => (Some(at.inset), Some(length_word(*len))),
                Edges::BorderWidth => (at.border, absolute_word(*len)),
                Edges::Radius => (at.radius, absolute_word(*len)),
            };
            if let (Some(fields), Some(encoded)) = (fields, encoded)
                && let Some(&field) = fields.get(usize::from(*side))
            {
                word(field, encoded);
            }
        }
        Prop::Gap(len) => {
            if let Some(encoded) = definite_word(*len) {
                at.gap.iter().for_each(|&field| word(field, encoded));
            }
        }
        Prop::AxisGap(axis, len) => {
            if let Some(encoded) = definite_word(*len) {
                word(at.gap[usize::from(*axis == Axis::Height)], encoded);
            }
        }
        Prop::Size(sizes, axis, len) => {
            let fields = match sizes {
                Sizes::Size => at.sizes[0],
                Sizes::Min => at.sizes[1],
                Sizes::Max => at.sizes[2],
            };
            word(
                fields[usize::from(*axis == Axis::Height)],
                length_word(*len),
            );
        }
        Prop::Position(placement) => byte(at.position, u8::from(*placement == Placement::Absolute)),
        Prop::Hidden => byte(at.display, DISPLAY_NONE),
        _ => return false,
    }
    true
}

/// Writes `props` into a `StyleRefinement`, a tint over `under`.
fn write<'a>(style: &Style, under: Option<[f32; 4]>, props: impl IntoIterator<Item = &'a Prop>) {
    let at = style.at;
    let boxes = Boxes::from(at);
    for prop in props {
        if write_box(
            &boxes,
            prop,
            |field, word| style.length(field, word),
            |field, byte| style.set(field, byte),
        ) {
            continue;
        }
        match prop {
            Prop::Background(color) => style.solid_background(hsla(*color)),
            Prop::BackgroundTint(color) => {
                if let Some(under) = under {
                    style.solid_background(tint(under, *color));
                }
            }
            Prop::TextColor(color) => style.hsla(at.text_color, hsla(*color)),
            Prop::BorderColor(color) => style.hsla(at.border_color, hsla(*color)),
            Prop::Opacity(opacity) => style.float(at.opacity, *opacity),
            Prop::Flex(flex, keyword) => {
                let field = match flex {
                    Flex::Direction => at.flex_direction,
                    Flex::AlignItems => at.align_items,
                    Flex::AlignSelf => at.align_self,
                    Flex::JustifyContent => at.justify_content,
                    Flex::Wrap => at.flex_wrap,
                };
                style.set(field, *keyword);
            }
            Prop::FlexGrow(grow) => {
                if let Some(field) = at.flex_grow {
                    style.float(field, *grow);
                }
            }
            Prop::FlexShrink(shrink) => style.float(at.flex_shrink, *shrink),
            Prop::Overflow(overflow) => {
                style.set(at.overflow_x, overflow_byte(*overflow));
                style.set(at.overflow_y, overflow_byte(*overflow));
            }
            Prop::AxisOverflow(axis, overflow) => {
                let field = match axis {
                    Axis::Width => at.overflow_x,
                    Axis::Height => at.overflow_y,
                };
                style.set(field, overflow_byte(*overflow));
            }
            // Only an added element's style, which is fresh, takes a font: the reader refuses a
            // family on any other.
            Prop::FontFamily(family) => {
                if let Some(family) = crate::hooks::element::intern(family) {
                    style.static_string(at.font_family, family);
                }
            }
            Prop::FontSize(len) => {
                if let Some(word) = absolute_word(*len) {
                    style.length(at.font_size, word);
                }
            }
            Prop::LineHeight(len) => {
                if let Some(word) = definite_word(*len) {
                    style.length(at.line_height, word);
                }
            }
            Prop::FontWeight(weight) => {
                if let Some(field) = at.font_weight {
                    style.float(field, *weight);
                }
            }
            _ => {}
        }
    }
}

/// GPUI's `Overflow`, as a byte.
const fn overflow_byte(overflow: Overflow) -> u8 {
    match overflow {
        Overflow::Visible => 0,
        Overflow::Clip => 1,
        Overflow::Hidden => 2,
    }
}

/// Writes the `node` declarations of `props` into a full `Style`, whose lengths are encoded as a
/// refinement's.
///
/// # Safety
/// `style` is a live full `Style` whose fields `at` holds.
unsafe fn write_node(style: *mut u8, at: &NodeStyle, props: &[Prop]) {
    let boxes = Boxes::from(at);
    for prop in props {
        write_box(
            &boxes,
            prop,
            // SAFETY: a field of the caller's `Style`, eight bytes.
            |field, word| unsafe { style.add(field).cast::<u64>().write_unaligned(word) },
            // SAFETY: as above, one byte.
            |field, byte| unsafe { style.add(field).write(byte) },
        );
    }
}

/// A length as GPUI's styles encode it: `px` in rems, which follow Discord's zoom, and `dpx` in
/// pixels, which do not.
fn length_word(len: Len) -> u64 {
    match len {
        Len::Px(px) => zoomed(px),
        Len::Dpx(px) => gpui_px(px),
        Len::Fraction(part) => fraction(part),
        Len::Auto => LENGTH_AUTO,
    }
}

/// A gap, padding or line height, which GPUI holds as a `DefiniteLength`: never `auto`.
fn definite_word(len: Len) -> Option<u64> {
    (len != Len::Auto).then(|| length_word(len))
}

/// A border, corner or font size, which GPUI holds as an `AbsoluteLength`: no share of the parent.
fn absolute_word(len: Len) -> Option<u64> {
    matches!(len, Len::Px(_) | Len::Dpx(_)).then(|| length_word(len))
}

/// Whether `ptr` looks like a boxed `StyleRefinement`: the allocator says it is a block of that
/// size. That stops most writes through a box read from a field a build moved, not all: a freed
/// block passes, and so can a stray pointer.
fn is_style_box(ptr: *const u8, bytes: usize) -> bool {
    let boxed = !ptr.is_null() && (ptr as usize).is_multiple_of(16) && is_block_of(ptr, bytes);
    if !boxed && !ptr.is_null() {
        static TOLD: Once = Once::new();
        TOLD.call_once(|| {
            crate::log::Logger::from_env().log(&format!(
                "element rules: the allocator knows no style box at {ptr:p}, so rules that write \
                 to one like it do nothing"
            ));
        });
    }
    boxed
}

/// Discord's Rust heap on Windows is the process heap, whose blocks from std's allocator are the
/// request's size, as `HeapSize` answers. `ptr` may be no box at all, over which `HeapSize` ends
/// the process as heap corruption, so `HeapValidate`, which only answers, vouches for it first.
#[cfg(windows)]
fn is_block_of(ptr: *const u8, bytes: usize) -> bool {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetProcessHeap() -> *mut c_void;
        fn HeapValidate(heap: *mut c_void, flags: u32, block: *const c_void) -> i32;
        fn HeapSize(heap: *mut c_void, flags: u32, block: *const c_void) -> usize;
    }
    // SAFETY: `HeapValidate` reads only the heap's own records, and `HeapSize` runs on a block it
    // vouched for.
    unsafe {
        let heap = GetProcessHeap();
        HeapValidate(heap, 0, ptr.cast()) != 0 && HeapSize(heap, 0, ptr.cast()) == bytes
    }
}

/// Discord's Rust heap on Linux is glibc's, which keeps a block's size, three flag bits low, in
/// the word before it: the request plus that word, rounded to 16, or up to one minimum block more.
/// `ptr` may be no box at all, so the word is read without faulting.
#[cfg(target_os = "linux")]
fn is_block_of(ptr: *const u8, bytes: usize) -> bool {
    const FLAGS: usize = 0b111;
    const MMAPPED: usize = 0b010;
    const MIN: usize = 32;
    let word = size_of::<usize>();
    let header = crate::hooks::ProcessMemory.word((ptr as usize).wrapping_sub(word));
    let fits = (bytes + word).next_multiple_of(16).max(MIN);
    header.is_some_and(|header| {
        header & MMAPPED == 0 && (fits..fits + MIN).contains(&(header & !FLAGS))
    })
}

/// `malloc_size` answers with the size class the request was rounded up to.
#[cfg(target_os = "macos")]
fn is_block_of(ptr: *const u8, bytes: usize) -> bool {
    unsafe extern "C" {
        fn malloc_size(ptr: *const std::ffi::c_void) -> usize;
        fn malloc_good_size(size: usize) -> usize;
    }
    // SAFETY: `malloc_size` answers 0 for a pointer no zone owns, and `malloc_good_size` only
    // rounds.
    unsafe { malloc_size(ptr.cast()) == malloc_good_size(bytes) }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::hooks::element_rules::path::tests::stack;
    use crate::hooks::element_rules::tests::elements;
    use crate::theme::Hsla;
    use std::sync::Mutex;

    /// Held by tests that publish rules for this thread.
    pub static LOCK: Mutex<()> = Mutex::new(());

    /// A refinement of 0x280 bytes with the fields where 2.0.101321 has them.
    pub fn offsets() -> &'static StyleOffsets {
        Box::leak(Box::new(StyleOffsets {
            bytes: 0x280,
            font_size: 0x38,
            line_height: 0x58,
            font_family: 0x60,
            font_weight: Some(0x30),
            text_color: 0x88,
            white_space: 0xcd,
            font_style: Some(0xcc),
            underline: None,
            strikethrough: None,
            flex_shrink: 0xf8,
            flex_grow: Some(0xf0),
            opacity: 0x100,
            background: 0x150,
            border_color: 0x250,
            overflow_x: 0x270,
            restrict_scroll: Some(0x274),
            overflow_y: 0x271,
            position: 0x275,
            flex_wrap: 0x276,
            display: 0x277,
            flex_direction: 0x278,
            align_items: 0x279,
            align_self: 0x27a,
            justify_content: 0x27c,
            mouse_cursor: 0x27d,
            border_widths: [0x110, 0x118, 0x120, 0x128],
            corner_radii: [0x130, 0x138, 0x140, 0x148],
            padding: [0x198, 0x1a0, 0x1a8, 0x1b0],
            margin: [0x218, 0x220, 0x228, 0x230],
            inset: [0x1c8, 0x1d0, 0x1d8, 0x1e0],
            gap: [0x1b8, 0x1c0],
            size: [0x1e8, 0x1f0],
            min_size: [0x1f8, 0x200],
            max_size: [0x208, 0x210],
        }))
    }

    fn word(bytes: &[u8], at: usize) -> u64 {
        u64::from_ne_bytes(bytes[at..at + 8].try_into().unwrap())
    }

    fn floats(bytes: &[u8], at: usize) -> [f32; 4] {
        std::array::from_fn(|i| {
            f32::from_ne_bytes(bytes[at + 4 * i..at + 4 * i + 4].try_into().unwrap())
        })
    }

    /// The sample islands rule, written into a stand-in refinement: every corner 16px in rems,
    /// every border 1px, the border colour `#ffffff22`.
    #[test]
    fn the_sample_rule_writes_corners_and_borders() {
        let sheet = elements(
            "#sidebar-nav, #user-panels { border-radius: 16px; border: 1px solid #ffffff22; }",
        );
        let at = offsets();
        let mut bytes = vec![0u8; 0x280];
        // SAFETY: a buffer of `at.bytes` bytes.
        let style = unsafe { Style::at(bytes.as_mut_ptr(), at) };
        write(&style, None, sheet.dark.rules[0].props.iter());
        for &corner in &at.corner_radii {
            assert_eq!(word(&bytes, corner), zoomed(16.0), "{corner:#x}");
            assert_eq!(word(&bytes, corner) & 0xffff_ffff, 1, "rems");
        }
        for &side in &at.border_widths {
            assert_eq!(word(&bytes, side), zoomed(1.0));
        }
        assert_eq!(
            u32::from_ne_bytes(bytes[0x250..0x254].try_into().unwrap()),
            1
        );
        let [_, _, l, a] = floats(&bytes, 0x254);
        assert_eq!(l, 1.0);
        assert!((a - 0x22 as f32 / 255.0).abs() < 1e-3);
        assert_eq!(sheet.dark.rules[1].props, sheet.dark.rules[0].props);
    }

    /// A tint recolours only a solid background Discord set, its alpha times the tint's; a flex
    /// keyword and `display: none` are written where the refinement keeps them.
    #[test]
    fn a_container_rule_tints_only_a_solid_background() {
        let at = offsets();
        let mut bytes = vec![0u8; 0x280];
        bytes[0x154] = 2;
        // SAFETY: a buffer of `at.bytes` bytes.
        let style = unsafe { Style::at(bytes.as_mut_ptr(), at) };
        let red = Prop::BackgroundTint(Hsla {
            h: 0.0,
            s: 1.0,
            l: 0.5,
            a: 0.5,
        });
        let boxed = Boxed::new(style);
        write(&boxed.style, boxed.under, [&red]);
        assert_eq!(boxed.style.solid(), None, "unset stays unset");
        boxed.style.solid_background([0.5, 0.5, 0.5, 0.5]);
        let boxed = Boxed::new(boxed.style);
        write(
            &boxed.style,
            boxed.under,
            &[red, Prop::Flex(Flex::AlignItems, 4), Prop::Hidden],
        );
        assert_eq!(boxed.style.solid(), Some([0.0, 1.0, 0.5, 0.25]));
        assert_eq!(bytes[0x279], 4);
        assert_eq!(bytes[0x277], DISPLAY_NONE);
    }

    /// A `node` rule writes only what a full `Style` holds: no `auto` gap or padding, nothing a
    /// node has no field for.
    #[test]
    fn a_node_rule_writes_only_what_a_style_holds() {
        let at = NodeStyle {
            display: 0,
            position: 1,
            padding: [8, 16, 24, 32],
            margin: [40, 48, 56, 64],
            inset: [72, 80, 88, 96],
            gap: [104, 112],
            size: [120, 128],
            min_size: [136, 144],
            max_size: [152, 160],
        };
        let mut style = [0xAA_u8; 168];
        let unwritten = [
            Prop::Gap(Len::Auto),
            Prop::Edge(Edges::Padding, 0, Len::Auto),
            Prop::Opacity(0.5),
            Prop::Edge(Edges::Radius, 0, Len::Px(4.0)),
        ];
        // SAFETY: a buffer as long as the fields `at` holds.
        unsafe {
            write_node(style.as_mut_ptr(), &at, &unwritten);
            assert_eq!(style, [0xAA; 168]);
            write_node(style.as_mut_ptr(), &at, &[Prop::Gap(Len::Px(4.0))]);
        }
        assert_eq!(style[104..112], zoomed(4.0).to_ne_bytes(), "px in rems");
    }

    /// An added `::before` and `::after` take no place, and the children Discord gave count as
    /// they would without them.
    #[test]
    fn an_added_child_takes_no_place() {
        let places = |added| (0..4).map(|i| place(i, 4, added)).collect::<Vec<_>>();
        assert_eq!(
            places([false; 2]),
            [Some((1, 4)), Some((2, 4)), Some((3, 4)), Some((4, 4))]
        );
        assert_eq!(
            places([true, true]),
            [None, Some((1, 2)), Some((2, 2)), None]
        );
    }

    /// The child holding a `Div` is the one whose arena data starts last before it.
    #[test]
    fn a_div_is_held_by_the_child_whose_data_starts_before_it() {
        let children = [[0, 0x1000, 1, 0], [0, 0x1100, 1, 0], [0, 0x9000, 1, 0]];
        assert_eq!(holding(&children, 0x1108 as *const u8), Some(1));
        assert_eq!(holding(&children, 0x1008 as *const u8), Some(0));
        assert_eq!(holding(&children, 0x5000 as *const u8), None);
    }

    /// The sample rules match `#sidebar-nav` and `#user-panels` on the paths recorded on
    /// Stable 2.0.101321 (a container without an ID between `app-body` and them), a child
    /// combinator counts that level, and `:hover` goes to the hover box only.
    #[test]
    fn the_sample_rules_match_the_recorded_paths() {
        let _guard = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::hooks::element_rules::tests::publish(
            "#sidebar-nav, #user-panels { border-radius: 16px; }\n\
             #sidebar-nav:hover { border-color: #46aec5; }\n\
             #app-body > div > #sidebar-nav { gap: 1px; }\n\
             #app-body > #sidebar-nav { gap: 2px; }",
        );
        // `page-language > root > workspace > app-body > div > ...`, then `ids` under the div.
        let matched = |ids: &[Option<&'static str>]| {
            let mut names = vec![
                Some("page-language"),
                Some("root"),
                Some("workspace"),
                Some("app-body"),
            ];
            names.extend(ids);
            let bytes = stack(&names);
            let stack = Stack::new(&bytes);
            let mut above = NameSet::default();
            stack
                .names(0)
                .take(4)
                .for_each(|name| above.insert_name(name));
            let app_body = Frame {
                id_len: 4,
                named: true,
                names: above,
                ..Frame::default()
            };
            let div = Frame {
                id_len: 4,
                names: above,
                ..Frame::default()
            };
            FRAMES.set(vec![app_body, div, Frame::default()]);
            let mut blocks = Vec::new();
            container(stack, 2, true, |rule| {
                blocks.push((rule.block, rule.props.len()))
            });
            FRAMES.take();
            blocks
        };
        assert_eq!(
            matched(&[Some("sidebar-nav")]),
            [(Block::Set, 4), (Block::Hover, 1), (Block::Set, 1)]
        );
        assert_eq!(
            matched(&[Some("user-panels-host"), Some("user-panels")]),
            [(Block::Set, 4)]
        );
        assert!(matched(&[Some("chat-pane")]).is_empty());
    }

    /// PhoeCord's own overlay row, pinned at `top: 4px` before the layout begins, is moved by a
    /// rule on its element ID: the rule is written after the pin (it wins), and a rule on another
    /// ID leaves the pin alone.
    #[test]
    fn a_rule_on_phoecords_own_id_moves_its_pinned_row() {
        let _guard = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::hooks::element_rules::tests::publish(
            "#phoecord-title-buttons { top: 90px; left: 12px; }\n\
             #phoecord-toolbox { top: 7px; }",
        );
        let at = offsets();
        let top = at.inset[0];
        let left = at.inset[3];
        let laid_out = |name: &'static str| {
            let mut bytes = vec![0u8; 0x280];
            // SAFETY: a buffer of `at.bytes` bytes.
            let style = unsafe { Style::at(bytes.as_mut_ptr(), at) };
            // What `Builders::overlay_named` pinned: 4px from the top, 200px from the left.
            style.length(top, gpui_px(4.0));
            style.length(left, gpui_px(200.0));
            let bytes_of_stack = stack(&[
                Some("page-language"),
                Some("root"),
                Some("title-bar-host"),
                Some(name),
            ]);
            let ids = Stack::new(&bytes_of_stack);
            FRAMES.set(vec![Frame::default()]);
            let mut written = 0;
            container(ids, 0, true, |rule| {
                written += 1;
                write(&style, None, rule.props.iter());
            });
            FRAMES.take();
            (word(&bytes, top), word(&bytes, left), written)
        };
        assert_eq!(
            laid_out("phoecord-title-buttons"),
            (zoomed(90.0), zoomed(12.0), 1)
        );
        assert_eq!(
            laid_out("phoecord-toolbox"),
            (zoomed(7.0), gpui_px(200.0), 1),
            "only what the rule sets moves"
        );
        assert_eq!(
            laid_out("other"),
            (gpui_px(4.0), gpui_px(200.0), 0),
            "no rule, the pin stays"
        );
    }
}
