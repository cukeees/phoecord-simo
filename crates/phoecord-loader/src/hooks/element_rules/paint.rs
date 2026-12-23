//! Rules for what an element paints (`::text`, `::icon`, `::image`, `::box`), applied as GPUI
//! paints it. Text, icons and images have no style of their own: their element hands GPUI a
//! finished colour or set of corners. Each of `Window`'s paint functions is hooked, and inside a
//! matching element its argument is swapped for a changed copy; Discord's memory is not written.
//!
//! The window's ID stack is as valid while painting as during layout, so a selector is matched
//! against the names on it.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.

use super::layout::at_zoom;
use super::path::{DEEPEST, Stack};
use super::{FOUND, Hook, guard, hook, hsla, sheet, tint};
use crate::hooks::element_ids::Call;
use crate::theme::elements::Sheet;
use crate::theme::elements::props::{Edges, Len, Prop};
use crate::theme::elements::selector::{Level, NameSet, Target};
use phoecord_sigs::layout;
use phoecord_sigs::locate::paint::QuadShape;
use std::cell::{Cell, LazyCell, RefCell};

/// The four hooks, in the order of `Paints::subject`.
const GLYPH: usize = 0;
const IMAGE: usize = 1;
const SVG: usize = 2;
const QUAD: usize = 3;
pub(super) const ENDINGS: [Target; 4] = [Target::Text, Target::Image, Target::Icon, Target::Box];

pub(super) static HOOKS: [Hook; 4] = [
    hook!("paint glyph", painted::<GLYPH>),
    hook!("paint image", painted::<IMAGE>),
    #[cfg(windows)]
    Hook::new("paint svg", svg_detour),
    #[cfg(not(windows))]
    hook!("paint svg", painted::<SVG>),
    hook!("paint quad", painted::<QUAD>),
];

type Floats = [f32; 4];

thread_local! {
    /// What a hooked call reads in place of Discord's own argument.
    static FLOATS: Cell<Floats> = const { Cell::new([0.0; 4]) };
    static QUAD_COPY: Cell<[u8; layout::PAINT_QUAD_CAP]> =
        const { Cell::new([0; layout::PAINT_QUAD_CAP]) };
    /// The rules each hook matched for the names on the last ID stack it saw. The glyphs of one
    /// run of text come one after another under the same stack.
    static MEMO: RefCell<[Memo; 4]> = RefCell::new(Default::default());
}

#[derive(Default)]
struct Memo {
    /// The generation of the rules in effect the memo is of.
    sheet: u64,
    /// Copied, since a name the stack held may be gone by the next call.
    names: Vec<Box<[u8]>>,
    rules: Vec<u32>,
}

/// # Safety
/// `call` is Discord's, of the paint function `KIND`.
unsafe fn painted<const KIND: usize>(mut call: Call) -> usize {
    // SAFETY: `Window`'s paint function's own arguments, decoded by `paints`.
    guard("painting", || unsafe { repaint(KIND, &mut call.x) });
    // SAFETY: the caller's call, its subject at most swapped for a copy.
    unsafe { HOOKS[KIND].pass(&call) }
}

/// `paint_svg`'s detour on Win64, where it can take more arguments than a [`Call`] holds (nine on
/// Stable 2.0.101989): the colour's pointer is changed where the caller put it and the original
/// jumped to, so every other argument stays untouched, however many there are.
#[cfg(windows)]
#[unsafe(naked)]
unsafe extern "C" fn svg_detour() {
    core::arch::naked_asm!(
        "lea rax, [rip + {run}]",
        "jmp {enter}",
        run = sym svg_in_place,
        enter = sym crate::hooks::element_ids::win64::enter_in_place,
    );
}

#[cfg(windows)]
unsafe extern "C" fn svg_in_place(places: *mut usize) -> usize {
    // SAFETY: Discord's own call of `paint_svg`, its places as `enter_in_place` gives them.
    guard("painting", || unsafe {
        in_place(places, |x| repaint(SVG, x));
    });
    HOOKS[SVG].original()
}

/// Runs `change` on a copy of the first eight argument places and writes back only those it
/// changed.
///
/// # Safety
/// `places` are readable for eight words, and those `change` changes are the callee's arguments.
#[cfg(windows)]
unsafe fn in_place(places: *mut usize, change: impl FnOnce(&mut [usize; 8])) {
    // SAFETY: the caller's readable places.
    let before = unsafe { places.cast::<[usize; 8]>().read() };
    let mut now = before;
    change(&mut now);
    for (at, (now, before)) in now.into_iter().zip(before).enumerate() {
        if now != before {
            // SAFETY: an argument of the hooked function, whose place belongs to the callee.
            unsafe { places.add(at).write(now) };
        }
    }
}

/// Points the call's argument at a changed copy when rules match.
///
/// # Safety
/// `x` are the arguments of the hooked paint function `kind`.
unsafe fn repaint(kind: usize, x: &mut [usize; 8]) {
    let window = x[0];
    let wanted = |sheet: &Sheet| sheet.index.any_ending_in(ENDINGS[kind]);
    let (Some(sheet), Some(found)) = (sheet(wanted), FOUND.get()) else {
        return;
    };
    let Ok(paints) = &found.rules.paints else {
        return;
    };
    // SAFETY: the window being painted.
    let Some(stack) = (unsafe { found.stack(window) }) else {
        return;
    };
    let subject = paints.subject[kind];
    if subject >= x.len() {
        return;
    }
    let _ = MEMO.try_with(|memo| {
        let mut memo = memo.borrow_mut();
        let memo = &mut memo[kind];
        matched(memo, &sheet, sheet.generation, kind, stack);
        let props = memo
            .rules
            .iter()
            .flat_map(|&rule| sheet.rules[rule as usize].props.iter());
        if memo.rules.is_empty() || x[subject] == 0 {
            return;
        }
        if kind == QUAD {
            // SAFETY: `paint_quad`'s `&PaintQuad`, of the shape `paints` read.
            let host = unsafe { Quad::read(x[subject] as *const u8, &paints.shape) };
            let mut quad = host;
            for prop in props {
                restyle(&mut quad, &host, prop);
            }
            x[subject] = QUAD_COPY.with(|cell| {
                cell.set(quad.bytes);
                cell.as_ptr() as usize
            });
            return;
        }
        // SAFETY: the colour or corner radii the function reads, four floats.
        let mut floats = unsafe { (x[subject] as *const Floats).read_unaligned() };
        for prop in props {
            match prop {
                Prop::TextColor(color) => floats = hsla(*color),
                Prop::Edge(Edges::Radius, corner, len) => set(&mut floats, *corner, px(*len)),
                _ => {}
            }
        }
        x[subject] = FLOATS.with(|cell| {
            cell.set(floats);
            cell.as_ptr() as usize
        });
    });
}

/// Brings `memo` up to date with the rules of `sheet`, of `generation`, ending in hook `kind`'s
/// target that match the names on `stack`.
fn matched(memo: &mut Memo, sheet: &Sheet, generation: u64, kind: usize, stack: Stack<'_>) {
    let names = || stack.names(0).take(DEEPEST);
    if memo.sheet == generation && names().eq(memo.names.iter().map(|name| &**name)) {
        return;
    }
    memo.sheet = generation;
    memo.names = names().map(Box::from).collect();
    memo.rules.clear();
    let mut present = NameSet::default();
    names().for_each(|name| present.insert_name(name));
    let path = LazyCell::new(|| {
        let level = |name, target| Level {
            name,
            target,
            container: false,
            ..Level::EMPTY
        };
        names()
            .map(|name| level(name, Target::Div))
            .chain([level(&[], ENDINGS[kind])])
            .collect::<Vec<_>>()
    });
    memo.rules
        .extend(sheet.index.ending_in(ENDINGS[kind]).filter(|&number| {
            let rule = &sheet.rules[number as usize];
            present.contains(&rule.required) && rule.selector.matches(&path)
        }));
}

/// The pixels a length of a painted part comes to: `px` follow Discord's zoom, `dpx` do not.
fn px(len: Len) -> Option<f32> {
    match len {
        Len::Px(px) => Some(at_zoom(px)),
        Len::Dpx(px) => Some(px),
        Len::Fraction(_) | Len::Auto => None,
    }
}

fn set(sides: &mut Floats, side: u8, value: Option<f32>) {
    if let Some(value) = value {
        sides[usize::from(side)] = value;
    }
}

/// A copy of a `PaintQuad`, its parts where `shape` has them.
#[derive(Clone, Copy)]
struct Quad {
    bytes: [u8; layout::PAINT_QUAD_CAP],
    shape: QuadShape,
}

impl Quad {
    const fn empty(shape: QuadShape) -> Self {
        Self {
            bytes: [0; layout::PAINT_QUAD_CAP],
            shape,
        }
    }

    /// # Safety
    /// `at` points to a `PaintQuad` of `shape`.
    unsafe fn read(at: *const u8, shape: &QuadShape) -> Self {
        let mut quad = Self::empty(*shape);
        let bytes = shape.bytes.min(layout::PAINT_QUAD_CAP);
        // SAFETY: the caller's quad, `shape.bytes` long, which the locator checked fits the copy.
        unsafe { std::ptr::copy_nonoverlapping(at, quad.bytes.as_mut_ptr(), bytes) };
        quad
    }

    fn get(&self, at: usize) -> Floats {
        std::array::from_fn(|index| {
            let word = self.bytes[at + index * 4..at + index * 4 + 4]
                .try_into()
                .unwrap_or_default();
            f32::from_ne_bytes(word)
        })
    }

    fn put(&mut self, at: usize, value: Floats) {
        for (index, float) in value.iter().enumerate() {
            self.bytes[at + index * 4..at + index * 4 + 4].copy_from_slice(&float.to_ne_bytes());
        }
    }

    fn filled(&self) -> bool {
        let background = self.shape.background;
        self.bytes[background..background + 4] != [0; 4] || self.get(self.shape.solid())[3] > 0.0
    }

    fn bordered(&self) -> bool {
        self.get(self.shape.border_widths)
            .iter()
            .any(|&width| width > 0.0)
    }
}

/// Sets a part of `quad` whether it has it or not.
fn put(quad: &mut Quad, prop: &Prop) {
    let shape = quad.shape;
    match prop {
        Prop::Background(color) => quad.put(shape.solid(), hsla(*color)),
        Prop::BorderColor(color) => quad.put(shape.border_color, hsla(*color)),
        Prop::Edge(edges @ (Edges::BorderWidth | Edges::Radius), side, len) => {
            let at = if *edges == Edges::Radius {
                shape.corner_radii
            } else {
                shape.border_widths
            };
            let mut values = quad.get(at);
            set(&mut values, *side, px(*len));
            quad.put(at, values);
        }
        _ => {}
    }
}

/// One `::box` declaration on a `PaintQuad`, Discord's `host` as it came. An element paints its
/// background and its border as separate quads, the border after its children, so a property
/// changes only a quad that has that part. A tint takes Discord's colour, whatever rules wrote
/// before it.
fn restyle(quad: &mut Quad, host: &Quad, prop: &Prop) {
    match prop {
        Prop::Background(_) if quad.filled() => {
            let background = quad.shape.background;
            quad.bytes[background..background + layout::BACKGROUND].fill(0);
            put(quad, prop);
        }
        Prop::BackgroundTint(color) => {
            let (background, solid) = (host.shape.background, host.shape.solid());
            let under = host.get(solid);
            if host.bytes[background..background + 4] == [0; 4] && under[3] > 0.0 {
                quad.put(solid, tint(under, *color));
            }
        }
        Prop::BorderColor(_) | Prop::Edge(Edges::BorderWidth, ..) if quad.bordered() => {
            put(quad, prop);
        }
        Prop::Edge(Edges::Radius, ..) => put(quad, prop),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element_rules::path::tests::stack;
    use crate::hooks::element_rules::tests::elements;
    use crate::theme::Hsla;

    /// What was matched for the names on one stack is not kept for others.
    #[test]
    fn matching_follows_the_names() {
        let elements = elements("#a::box { background: #ffffff; }");
        let named = stack(&[Some("a")]);
        let mut memo = Memo::default();
        matched(&mut memo, &elements.dark, 1, QUAD, Stack::new(&named));
        assert_eq!(memo.rules.len(), 1);
        matched(
            &mut memo,
            &elements.dark,
            1,
            QUAD,
            Stack::new(&stack(&[Some("b")])),
        );
        assert_eq!(memo.rules, Vec::<u32>::new());
    }

    /// `paint_svg` as Stable 2.0.101989 has it: nine places, the colour's the eighth. `path`
    /// of 0 panics, as a call that unwinds.
    #[cfg(windows)]
    type PaintSvg = unsafe extern "C-unwind" fn(
        usize,
        *const Floats,
        usize,
        usize,
        usize,
        *const Floats,
        usize,
        *const Floats,
        usize,
    ) -> usize;

    #[cfg(windows)]
    thread_local! {
        /// What the stand-in was called with.
        static GOT: Cell<([usize; 6], [Floats; 3])> = const { Cell::new(([0; 6], [[0.0; 4]; 3])) };
    }

    #[cfg(windows)]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn paint_svg(
        window: usize,
        bounds: *const Floats,
        path: usize,
        data: usize,
        len: usize,
        transform: *const Floats,
        mask: usize,
        color: *const Floats,
        cx: usize,
    ) -> usize {
        // SAFETY: the test's own floats, or the detour's copy.
        let floats = unsafe { [*bounds, *transform, *color] };
        GOT.set(([window, path, data, len, mask, cx], floats));
        assert_ne!(path, 0, "unwinds");
        std::hint::black_box(window + cx + len)
    }

    #[cfg(windows)]
    static NINE: Hook = Hook::new("nine places", nine_detour);

    #[cfg(windows)]
    #[unsafe(naked)]
    unsafe extern "C" fn nine_detour() {
        core::arch::naked_asm!(
            "lea rax, [rip + {run}]",
            "jmp {enter}",
            run = sym nine_in_place,
            enter = sym crate::hooks::element_ids::win64::enter_in_place,
        );
    }

    #[cfg(windows)]
    unsafe extern "C" fn nine_in_place(places: *mut usize) -> usize {
        // SAFETY: the test's call of `paint_svg`.
        unsafe {
            in_place(places, |x| {
                x[7] = FLOATS.with(|cell| {
                    cell.set([0.6, 0.5, 0.4, 0.3]);
                    cell.as_ptr() as usize
                });
            });
        }
        NINE.original()
    }

    /// The Win64 `paint_svg` detour on a function of nine arguments: the colour alone is
    /// swapped, for a copy, every other argument and the result pass, an unwind goes
    /// through to the caller, and out it leaves the function as it was.
    #[cfg(windows)]
    #[test]
    fn nine_arguments_pass_and_only_the_colour_changes() {
        let (bounds, transform, color) = ([1.0; 4], [2.0; 4], [0.1, 0.2, 0.3, 0.4]);
        let call = |path: usize| {
            let f = std::hint::black_box(paint_svg as PaintSvg);
            // SAFETY: the stand-in reads the three sets of floats only.
            unsafe { f(1, &bounds, path, 3, 4, &transform, 6, &color, 8) }
        };
        let got = |color| ([1, 2, 3, 4, 6, 8], [bounds, transform, color]);
        assert_eq!(call(2), 13);
        assert_eq!(GOT.get(), got(color));
        let target = paint_svg as PaintSvg as *const () as usize;
        NINE.set(target, true).expect("hooked");
        for _ in 0..3 {
            assert_eq!(call(2), 13);
            assert_eq!(GOT.get(), got([0.6, 0.5, 0.4, 0.3]));
        }
        assert_eq!(color, [0.1, 0.2, 0.3, 0.4], "Discord's own is not written");
        assert!(std::panic::catch_unwind(|| call(0)).is_err());
        assert_eq!(GOT.get().0, [1, 0, 3, 4, 6, 8]);
        NINE.set(target, false).expect("taken out");
        assert_eq!(call(2), 13);
        assert_eq!(GOT.get(), got(color));
    }

    /// The float registers pass whole, and a register argument can be changed as well.
    #[cfg(windows)]
    #[test]
    fn the_float_registers_pass_in_place() {
        extern "C" fn mixed(a: f64, b: usize, c: f64, d: f64, e: f32, f: usize) -> f64 {
            std::hint::black_box(a + b as f64 * 10.0 + c + d + f64::from(e) + f as f64 * 100.0)
        }
        unsafe extern "C" fn run(places: *mut usize) -> usize {
            // SAFETY: the test's call of `mixed`, eight readable words of its caller's frame.
            unsafe { in_place(places, |x| x[1] += 1) };
            mixed as *const () as usize
        }
        #[unsafe(naked)]
        unsafe extern "C" fn detour(a: f64, b: usize, c: f64, d: f64, e: f32, f: usize) -> f64 {
            core::arch::naked_asm!(
                "lea rax, [rip + {run}]",
                "jmp {enter}",
                run = sym run,
                enter = sym crate::hooks::element_ids::win64::enter_in_place,
            );
        }
        // SAFETY: `detour` has `mixed`'s own shape and jumps to it.
        let sum = unsafe { detour(0.5, 1, 0.25, 0.125, 4.0, 3) };
        assert_eq!(sum, 0.875 + 20.0 + 4.0 + 300.0);
    }

    fn quad(background: Floats, widths: Floats) -> Quad {
        // As `paints` reads it on 2.0.101321.
        const SHAPE: QuadShape = QuadShape {
            background: 0x4,
            bounds: 0x4C,
            corner_radii: 0x5C,
            border_widths: 0x6C,
            border_color: 0x7C,
            bytes: 0x8C,
        };
        let mut quad = Quad::empty(SHAPE);
        quad.put(quad.shape.solid(), background);
        quad.put(quad.shape.border_widths, widths);
        quad.put(quad.shape.corner_radii, [8.0; 4]);
        quad
    }

    #[test]
    fn a_box_changes_only_the_part_it_has() {
        let color = |h, s, l, a| Hsla { h, s, l, a };
        let white = Prop::Background(color(0.0, 0.0, 1.0, 1.0));
        let red = Prop::BorderColor(color(0.0, 1.0, 0.5, 1.0));
        let square = (0..4).map(|corner| Prop::Edge(Edges::Radius, corner, Len::Dpx(0.0)));
        let square = square.collect::<Vec<_>>();
        let mut background = quad([0.0, 0.0, 0.1, 1.0], [0.0; 4]);
        let mut border = quad([0.0; 4], [1.0; 4]);
        for quad in [&mut background, &mut border] {
            let host = *quad;
            for prop in [&white, &red].into_iter().chain(&square) {
                restyle(quad, &host, prop);
            }
        }
        let shape = background.shape;
        assert_eq!(background.get(shape.solid()), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(background.get(shape.border_color), [0.0; 4], "no border");
        assert_eq!(border.get(shape.solid()), [0.0; 4], "no background to fill");
        assert_eq!(border.get(shape.border_color), [0.0, 1.0, 0.5, 1.0]);
        assert_eq!(background.get(shape.corner_radii), [0.0; 4]);
        let host = quad([0.5, 0.5, 0.5, 0.5], [0.0; 4]);
        let mut tinted = host;
        restyle(
            &mut tinted,
            &host,
            &Prop::BackgroundTint(color(0.6, 1.0, 0.5, 0.5)),
        );
        assert_eq!(tinted.get(shape.solid()), [0.6, 1.0, 0.5, 0.25]);
    }
}
