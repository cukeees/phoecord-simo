//! A `Div`'s layout and colours (task 2.3.24), written into its base `StyleRefinement`, from the
//! static pass on Phoenix `0.1.0.2208` (private recon note `gpui-primitives-2.3.24-2026-12-01.md`).
//!
//! No setter of the client is called: a field is a tag and a value at a fixed place. The offsets
//! and each field's unset tag come from the client's own `StyleRefinement::default`, which the
//! `element_layout` signature matches whole, so a build that moves one misses
//! ([`crate::found::ElementLayout`]). The structural locator finds that function wherever the
//! fields sit, so a build it is found on must also decode to these offsets ([`moved`],
//! `crate::div_layout`). What each field means comes from the client's own
//! style-to-CSS function. On top of that [`write()`] writes nothing unless every field it is about
//! to write still holds its unset tag.
//!
//! **Not run on Phoenix** (2.5.1).

use phoecord_sigs::locate::gpui_layout::StyleOffsets;

/// Size of a `StyleRefinement`; its alignment is 8.
const SIZE: usize = 0x280;

/// A colour, each part from 0 to 1, as GPUI keeps it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsla {
    pub h: f32,
    pub s: f32,
    pub l: f32,
    pub a: f32,
}

impl Hsla {
    /// `0xRRGGBB` with the opacity `a`.
    pub fn rgb(rgb: u32, a: f32) -> Hsla {
        let part = |shift: u32| ((rgb >> shift) & 0xff) as f32 / 255.0;
        let (r, g, b) = (part(16), part(8), part(0));
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let (l, d) = ((max + min) / 2.0, max - min);
        if d == 0.0 {
            return Hsla {
                h: 0.0,
                s: 0.0,
                l,
                a,
            };
        }
        let s = d / (1.0 - (2.0 * l - 1.0).abs());
        let sixth = if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        Hsla {
            h: sixth / 6.0,
            s: s.min(1.0),
            l,
            a,
        }
    }
}

/// A width, a height or a margin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    /// Pixels at Discord's 100 % zoom, written as rems ([`ZOOM_REM`]).
    Px(f32),
    /// Pixels as drawn, whatever the zoom: a size taken from the window itself.
    Dpx(f32),
    /// A part of the parent's (`1.0` is all of it).
    Fraction(f32),
    Auto,
}

/// The main axis of a flex `div`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Row = 0,
    Column = 1,
    /// The first child at the bottom: painted before the ones above it, which so lie over it.
    ColumnReverse = 3,
}

/// `align-items`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start = 0,
    End = 1,
    FlexStart = 2,
    FlexEnd = 3,
    Center = 4,
    Baseline = 5,
    Stretch = 6,
}

/// `justify-content`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    Start = 0,
    End = 1,
    FlexStart = 2,
    FlexEnd = 3,
    Center = 4,
    Stretch = 5,
    SpaceBetween = 6,
    SpaceEvenly = 7,
    SpaceAround = 8,
}

/// Pixels on the four sides.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl Edges {
    pub fn all(px: f32) -> Edges {
        Edges::xy(px, px)
    }

    /// `x` left and right, `y` top and bottom.
    pub fn xy(x: f32, y: f32) -> Edges {
        Edges {
            top: y,
            right: x,
            bottom: y,
            left: x,
        }
    }

    fn sides(self) -> [f32; 4] {
        [self.top, self.right, self.bottom, self.left]
    }
}

/// A solid border of one width on every side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Border {
    pub width: f32,
    pub color: Hsla,
}

/// What to set on a `Div`; a `None` (or `false`) leaves the client's default.
///
/// Every length is in pixels at Discord's 100 % zoom and is written as rems, so it follows the
/// zoom as the client's own sizes do (Stable 2.0.101989 and Canary 2.0.102113 multiply theirs by
/// the zoom before they write them): pixels stayed as they were while everything around them grew
/// or shrank. The exceptions are [`Length::Dpx`], [`Style::as_drawn`] and a hairline border.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    /// `display: flex` along this axis.
    pub flex: Option<Direction>,
    /// `flex-wrap: wrap`.
    pub wrap: bool,
    pub align: Option<Align>,
    pub justify: Option<Justify>,
    pub grow: Option<f32>,
    pub shrink: Option<f32>,
    /// Pixels between rows and between columns.
    pub gap: Option<f32>,
    pub padding: Option<Edges>,
    pub margin: Option<Edges>,
    pub width: Option<Length>,
    pub height: Option<Length>,
    /// The least width: `Px(0.0)` lets a flex item narrower than its content, so cells of one
    /// row keep the width they are given whatever they hold.
    pub min_width: Option<Length>,
    /// The least and the most height (2.4.10: a modal's panel and its scrolling body).
    pub min_height: Option<Length>,
    pub max_width: Option<Length>,
    pub max_height: Option<Length>,
    /// What does not fit scrolls up and down (`overflow-y: scroll`); the wheel moves it only on a
    /// block with an id ([`crate::hooks::element::Block::id`]), else it is only cut off.
    pub scroll_y: bool,
    /// What lies outside the block is not drawn, both ways (`overflow: clip`; P.85: the profile
    /// status bubble's tail circles, which stand out of the bubble).
    pub clip: bool,
    pub background: Option<Hsla>,
    pub border: Option<Border>,
    /// Each corner on its own (top left, top right, bottom right, bottom left), in pixels; over
    /// [`Style::radius`] where both are given.
    pub corners: Option<[f32; 4]>,
    /// Placed out of the flow, at these insets (top, right, bottom, left; `None` leaves an edge
    /// unset) from its parent: `position: absolute`. Drawn over the siblings before it.
    pub inset: Option<[Option<f32>; 4]>,
    /// All four corners, in pixels.
    pub radius: Option<f32>,
    /// Inherited by the text inside.
    pub text_color: Option<Hsla>,
    /// In pixels, inherited by the text inside.
    pub text_size: Option<f32>,
    /// The height of each line of the text inside, in pixels, inherited by it.
    pub text_line: Option<f32>,
    /// The text's weight (400 regular, 600 semibold), inherited by the text inside.
    pub text_weight: Option<f32>,
    /// From 0 (invisible) to 1; inherited by everything inside (2.4.9's motion fades with it).
    pub opacity: Option<f32>,
    /// A line through the text inside, in the text's colour, 1 px.
    pub strike: bool,
    /// The pointing-hand cursor.
    pub pointer: bool,
    /// Hits on the block do not reach what is drawn under it: the byte at +0x4d9 of its
    /// interactivity, found live on 0.1.0.2208 (2.3.24 probe). Not a style field: it is set by
    /// `Builders::block`, which needs the style functions for it.
    pub blocks_hits: bool,
    /// The lengths are pixels as drawn, not at 100 % zoom: they come from sizes the client has
    /// already multiplied by the zoom.
    pub as_drawn: bool,
}

/// `Option<FontWeight>`, a `f32` as GPUI keeps it.
const FONT_WEIGHT: usize = 0x30;
const FONT_SIZE: usize = 0x38;
/// `Option<DefiniteLength>`: the height of a line (`StyleOffsets::line_height`).
const LINE_HEIGHT: usize = 0x58;
const TEXT_COLOR: usize = 0x88;
const GROW: usize = 0xf0;
const SHRINK: usize = 0xf8;
/// `Option<f32>`: the same field `Builders::mark` dims a struck element with.
const OPACITY: usize = 0x100;
/// The strike-through's tag (`u32`; 0 is on with the text's colour, [`NO_STRIKE`] unset), and its
/// thickness (`f32`), the fields `Builders::mark` strikes with.
const STRIKE: usize = 0x40;
const STRIKE_THICKNESS: usize = 0x54;
const NO_STRIKE: u32 = 2;
const BORDER_WIDTHS: [usize; 4] = [0x110, 0x118, 0x120, 0x128];
const RADII: [usize; 4] = [0x130, 0x138, 0x140, 0x148];
/// `Option<Fill>`: the background's kind (0 solid), then at [`BACKGROUND_SPACE`] its colour space,
/// which is [`NO_BACKGROUND`] for `None`, then the solid colour. [`BACKGROUND_LEN`] bytes.
const BACKGROUND: usize = 0x150;
const BACKGROUND_SPACE: usize = 0x154;
const BACKGROUND_COLOR: usize = 0x158;
const BACKGROUND_LEN: usize = 0x48;
const NO_BACKGROUND: u32 = 2;
const PADDING: [usize; 4] = [0x198, 0x1a0, 0x1a8, 0x1b0];
/// Between columns, then between rows.
const GAPS: [usize; 2] = [0x1b8, 0x1c0];
const WIDTH: usize = 0x1e8;
const HEIGHT: usize = 0x1f0;
/// `min_size.height` and `max_size.height` (`max_size.width` is at 0x208), found live on
/// 0.1.0.2208 (ken, 2026-12-03: a panel's height capped by the one, its overflow cut by the
/// other).
const MIN_HEIGHT: usize = 0x200;
const MAX_WIDTH: usize = 0x208;
const MAX_HEIGHT: usize = 0x210;
/// `min_size.width`: the word before `min_size.height`, as `size.width` is before `size.height`
/// (`size` at 0x1e8, `min_size` at 0x1f8, `max_size` at 0x208, each `{ width, height }`).
const MIN_WIDTH: usize = 0x1f8;
/// `position`, one byte (`Position::Absolute` = [`ABSOLUTE`]), and the insets before `size`
/// (GPUI's `Edges`: top, right, bottom, left), as `hooks::element` pins a `Div` with them.
const POSITION: usize = 0x275;
const ABSOLUTE: u8 = 1;
/// `position` unset: not [`NO_ENUM`] (`hooks::element`'s `NO_POSITION`).
const NO_POSITION: u8 = 2;
const INSETS: [usize; 4] = [0x1c8, 0x1d0, 0x1d8, 0x1e0];
const MARGIN: [usize; 4] = [0x218, 0x220, 0x228, 0x230];
/// `overflow.y` (`overflow.x` is the byte before), one byte, `Overflow::Scroll` = [`SCROLL`]
/// (found live with the heights above).
const OVERFLOW_Y: usize = 0x271;
const SCROLL: u8 = 3;
/// `overflow.x`, and `Overflow::Clip` (GPUI's `Visible`, `Clip`, `Hidden`, `Scroll`).
const OVERFLOW_X: usize = 0x270;
const CLIP: u8 = 1;
const BORDER_COLOR: usize = 0x250;
const WRAP: usize = 0x276;
const DISPLAY: usize = 0x277;
const DIRECTION: usize = 0x278;
const ALIGN: usize = 0x279;
const JUSTIFY: usize = 0x27c;
const CURSOR: usize = 0x27d;

/// The first field a build lays out elsewhere than [`write`] writes it, from its decoded style
/// ([`StyleOffsets`]). One the locators could not read there says nothing: its neighbours do.
pub fn moved(at: &StyleOffsets) -> Option<String> {
    let strike = at.strikethrough.map(|line| line.at);
    let thickness = at.strikethrough.map(|line| line.at + line.thickness);
    let single = [
        ("whole size", Some(at.bytes), SIZE),
        ("font size", Some(at.font_size), FONT_SIZE),
        ("font weight", at.font_weight, FONT_WEIGHT),
        ("text colour", Some(at.text_color), TEXT_COLOR),
        ("flex grow", at.flex_grow, GROW),
        ("flex shrink", Some(at.flex_shrink), SHRINK),
        ("opacity", Some(at.opacity), OPACITY),
        ("strike-through", strike, STRIKE),
        ("strike thickness", thickness, STRIKE_THICKNESS),
        ("background", Some(at.background), BACKGROUND),
        ("overflow x", Some(at.overflow_x), OVERFLOW_X),
        ("overflow y", Some(at.overflow_y), OVERFLOW_Y),
        ("border colour", Some(at.border_color), BORDER_COLOR),
        ("position", Some(at.position), POSITION),
        ("flex wrap", Some(at.flex_wrap), WRAP),
        ("display", Some(at.display), DISPLAY),
        ("flex direction", Some(at.flex_direction), DIRECTION),
        ("align items", Some(at.align_items), ALIGN),
        ("justify content", Some(at.justify_content), JUSTIFY),
        ("cursor", Some(at.mouse_cursor), CURSOR),
    ];
    let single = single
        .into_iter()
        .filter_map(|(name, at, ours)| Some((name, at?, ours)));
    let groups: [(&str, &[usize], &[usize]); 9] = [
        ("border widths", &at.border_widths, &BORDER_WIDTHS),
        ("corner radii", &at.corner_radii, &RADII),
        ("padding", &at.padding, &PADDING),
        ("margin", &at.margin, &MARGIN),
        ("insets", &at.inset, &INSETS),
        ("gap", &at.gap, &GAPS),
        ("size", &at.size, &[WIDTH, HEIGHT]),
        ("min size", &at.min_size, &[MIN_WIDTH, MIN_HEIGHT]),
        ("max size", &at.max_size, &[MAX_WIDTH, MAX_HEIGHT]),
    ];
    let groups = groups.into_iter().flat_map(|(name, at, ours)| {
        let pairs = at.iter().zip(ours);
        pairs.map(move |(&at, &ours)| (name, at, ours))
    });
    single
        .chain(groups)
        .find(|(_, at, ours)| at != ours)
        .map(|(name, at, ours)| format!("the style's {name} is {at:#x}, PhoeCord's is {ours:#x}"))
}

const FLEX: u8 = 1;
const WRAPPING: u8 = 1;
const POINTING: u8 = 5;
/// The unset one-byte enum.
const NO_ENUM: u8 = 0xff;
/// The units of a length: pixels as drawn, and rems.
const PIXELS: u32 = 0;
const REMS: u32 = 1;
/// A rem at Discord's 100 % zoom, in pixels; the client's zoom changes the rem.
pub const ZOOM_REM: f32 = 16.0;
/// The widest border that stays as thin at every zoom: a hairline.
const HAIRLINE: f32 = 1.0;
/// "Set" of an `Option<f32>` or `Option<Hsla>`.
const SOME: u32 = 1;
const FRACTION: u32 = 2;
const AUTO: u32 = u32::MAX;
/// The unset tags: of a padding or gap, of a width, height or margin, and of a border width,
/// corner radius or font size.
const NO_DEFINITE: u32 = u32::MAX;
const NO_LENGTH: u32 = 0xffff_fffe;
const NO_ABSOLUTE: u32 = 2;
/// The unset tag of an `Option<f32>` or `Option<Hsla>`.
const NONE: u32 = 0;

/// One field: where its unset tag is and what it reads, and the bytes to put at `at`.
struct Field {
    tag: usize,
    unset: Tag,
    at: usize,
    bytes: Vec<u8>,
}

enum Tag {
    Byte(u8),
    Word(u32),
}

fn byte(at: usize, value: u8) -> Field {
    Field {
        tag: at,
        unset: Tag::Byte(NO_ENUM),
        at,
        bytes: vec![value],
    }
}

fn words(at: usize, unset: u32, tag: u32, values: &[f32]) -> Field {
    let mut bytes = tag.to_le_bytes().to_vec();
    bytes.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    Field {
        tag: at,
        unset: Tag::Word(unset),
        at,
        bytes,
    }
}

fn length(at: usize, length: Length) -> Field {
    let (tag, value) = match length {
        Length::Px(px) => (REMS, px / ZOOM_REM),
        Length::Dpx(px) => (PIXELS, px),
        Length::Fraction(part) => (FRACTION, part),
        Length::Auto => (AUTO, 0.0),
    };
    words(at, NO_LENGTH, tag, &[value])
}

fn parts(color: Hsla) -> [f32; 4] {
    [color.h, color.s, color.l, color.a]
}

impl Style {
    fn fields(&self) -> Vec<Field> {
        let mut fields = Vec::new();
        let unit = |px: f32| match self.as_drawn {
            true => (PIXELS, px),
            false => (REMS, px / ZOOM_REM),
        };
        let absolute = |at: usize, unset: u32, px: f32| {
            let (tag, value) = unit(px);
            words(at, unset, tag, &[value])
        };
        let length = |at: usize, l: Length| match l {
            Length::Px(px) if self.as_drawn => length(at, Length::Dpx(px)),
            l => length(at, l),
        };
        if let Some(direction) = self.flex {
            fields.push(byte(DISPLAY, FLEX));
            fields.push(byte(DIRECTION, direction as u8));
        }
        if self.wrap {
            fields.push(byte(WRAP, WRAPPING));
        }
        fields.extend(self.align.map(|a| byte(ALIGN, a as u8)));
        fields.extend(self.justify.map(|j| byte(JUSTIFY, j as u8)));
        if self.pointer {
            fields.push(byte(CURSOR, POINTING));
        }
        fields.extend(self.grow.map(|v| words(GROW, NONE, SOME, &[v])));
        fields.extend(self.shrink.map(|v| words(SHRINK, NONE, SOME, &[v])));
        if self.strike {
            fields.push(words(STRIKE, NO_STRIKE, 0, &[]));
            fields.push(Field {
                tag: STRIKE,
                unset: Tag::Word(NO_STRIKE),
                at: STRIKE_THICKNESS,
                bytes: 1.0f32.to_le_bytes().to_vec(),
            });
        }
        fields.extend(
            self.opacity
                .map(|v| words(OPACITY, NONE, SOME, &[v.clamp(0.0, 1.0)])),
        );
        if let Some(gap) = self.gap {
            fields.extend(GAPS.map(|at| absolute(at, NO_DEFINITE, gap)));
        }
        if let Some(padding) = self.padding {
            let sides = PADDING.into_iter().zip(padding.sides());
            fields.extend(sides.map(|(at, px)| absolute(at, NO_DEFINITE, px)));
        }
        if let Some(margin) = self.margin {
            let sides = MARGIN.into_iter().zip(margin.sides());
            fields.extend(sides.map(|(at, px)| length(at, Length::Px(px))));
        }
        if let Some(inset) = self.inset {
            fields.push(Field {
                tag: POSITION,
                unset: Tag::Byte(NO_POSITION),
                at: POSITION,
                bytes: vec![ABSOLUTE],
            });
            for (at, edge) in INSETS.into_iter().zip(inset) {
                fields.extend(edge.map(|px| length(at, Length::Px(px))));
            }
        }
        fields.extend(self.width.map(|w| length(WIDTH, w)));
        fields.extend(self.min_width.map(|w| length(MIN_WIDTH, w)));
        fields.extend(self.min_height.map(|h| length(MIN_HEIGHT, h)));
        fields.extend(self.max_width.map(|w| length(MAX_WIDTH, w)));
        fields.extend(self.max_height.map(|h| length(MAX_HEIGHT, h)));
        if self.scroll_y {
            fields.push(byte(OVERFLOW_Y, SCROLL));
        }
        if self.clip {
            fields.push(byte(OVERFLOW_X, CLIP));
            if !self.scroll_y {
                fields.push(byte(OVERFLOW_Y, CLIP));
            }
        }
        fields.extend(self.height.map(|h| length(HEIGHT, h)));
        if let Some(color) = self.background {
            // A solid fill in sRGB; the gradient's fields stay zero.
            let mut bytes = vec![0u8; BACKGROUND_LEN];
            let start = BACKGROUND_COLOR - BACKGROUND;
            for (i, part) in parts(color).into_iter().enumerate() {
                bytes[start + 4 * i..start + 4 * i + 4].copy_from_slice(&part.to_le_bytes());
            }
            fields.push(Field {
                tag: BACKGROUND_SPACE,
                unset: Tag::Word(NO_BACKGROUND),
                at: BACKGROUND,
                bytes,
            });
        }
        if let Some(border) = self.border {
            let (tag, width) = if border.width <= HAIRLINE {
                (PIXELS, border.width)
            } else {
                unit(border.width)
            };
            fields.extend(BORDER_WIDTHS.map(|at| words(at, NO_ABSOLUTE, tag, &[width])));
            fields.push(words(BORDER_COLOR, NONE, SOME, &parts(border.color)));
        }
        if let Some(radius) = self.radius {
            fields.extend(RADII.map(|at| absolute(at, NO_ABSOLUTE, radius)));
        }
        if let Some(corners) = self.corners {
            // GPUI's `Corners`: top left, top right, bottom right, bottom left.
            for (at, px) in RADII.into_iter().zip(corners) {
                fields.push(absolute(at, NO_ABSOLUTE, px));
            }
        }
        fields.extend(
            self.text_color
                .map(|c| words(TEXT_COLOR, NONE, SOME, &parts(c))),
        );
        fields.extend(
            self.text_size
                .map(|px| absolute(FONT_SIZE, NO_ABSOLUTE, px)),
        );
        fields.extend(
            self.text_line
                .map(|px| absolute(LINE_HEIGHT, NO_DEFINITE, px)),
        );
        fields.extend(
            self.text_weight
                .map(|w| words(FONT_WEIGHT, NONE, SOME, &[w])),
        );
        fields
    }
}

/// Writes `style` into the `StyleRefinement` at `into`: all of it, or, when a field it would write
/// is not unset, none of it (`false`).
///
/// # Safety
/// `into` is a `StyleRefinement` of the build the `element_layout` signature matched: 0x280 bytes,
/// readable and writable.
pub unsafe fn write(into: *mut u8, style: &Style) -> bool {
    let fields = style.fields();
    let unset = fields.iter().all(|field| {
        let tag_len = match field.unset {
            Tag::Byte(_) => 1,
            Tag::Word(_) => 4,
        };
        debug_assert!(field.tag + tag_len <= SIZE && field.at + field.bytes.len() <= SIZE);
        // SAFETY: the tag is inside the style, by the caller's contract; read unaligned.
        unsafe {
            let at = into.add(field.tag);
            match field.unset {
                Tag::Byte(want) => at.read() == want,
                Tag::Word(want) => at.cast::<u32>().read_unaligned() == want,
            }
        }
    });
    if !unset {
        return false;
    }
    for field in &fields {
        // SAFETY: the field's bytes lie inside the style, by the caller's contract, and no field
        // owns anything while unset.
        unsafe {
            std::ptr::copy_nonoverlapping(
                field.bytes.as_ptr(),
                into.add(field.at),
                field.bytes.len(),
            );
        }
    }
    true
}

/// Whether the `StyleRefinement` at `from` sets a text colour of its own.
///
/// # Safety
/// As [`write()`]: `from` is a `StyleRefinement` of the matched build, readable.
pub unsafe fn has_text_color(from: *const u8) -> bool {
    // SAFETY: the tag is inside the style, by the caller's contract; read unaligned.
    unsafe { from.add(TEXT_COLOR).cast::<u32>().read_unaligned() != NONE }
}

/// How many bytes of a `StyleRefinement` [`looks_like_refinement`] reads.
pub const REFINEMENT_LEN: usize = SIZE;

/// Whether `bytes` (the first [`REFINEMENT_LEN`] bytes at an address) read as a
/// `StyleRefinement` of the matched build: the tags of the text colour, the opacity and the
/// font size hold one of their few values, a set text colour is a colour, and the one-byte enums
/// (position, overflow) are in range. A pointer that only looked like a `Div`'s style (an element
/// reached through a stale word) fails it far more often than not, so nothing is written there.
#[must_use]
pub fn looks_like_refinement(bytes: &[u8]) -> bool {
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let float = |at: usize| word(at).map(f32::from_bits);
    if bytes.len() < SIZE {
        return false;
    }
    let colour_ok = match word(TEXT_COLOR) {
        Some(NONE) => true,
        Some(SOME) => (1..=4).all(|i| {
            float(TEXT_COLOR + 4 * i).is_some_and(|v| v.is_finite() && (-0.01..=1.01).contains(&v))
        }),
        _ => false,
    };
    let opacity_ok = matches!(word(OPACITY), Some(NONE | SOME));
    let font_ok = matches!(word(FONT_SIZE), Some(PIXELS | 1 | NO_ABSOLUTE));
    let position_ok = matches!(bytes[POSITION], 0 | ABSOLUTE | NO_POSITION);
    let overflow_ok = [OVERFLOW_X, OVERFLOW_Y]
        .iter()
        .all(|&at| matches!(bytes[at], 0..=SCROLL | NO_ENUM));
    colour_ok && opacity_ok && font_ok && position_ok && overflow_ok
}

/// How an `Option<Length>` at `at` reads, for the log: `unset`, `auto`, `12px` or `0.5 of parent`.
fn describe_length(bytes: &[u8], at: usize) -> String {
    let (Some(tag), Some(value)) = (bytes.get(at..at + 4), bytes.get(at + 4..at + 8)) else {
        return "?".into();
    };
    let tag = u32::from_le_bytes(tag.try_into().unwrap_or_default());
    let value = f32::from_le_bytes(value.try_into().unwrap_or_default());
    match tag {
        PIXELS => format!("{value}px"),
        REMS => format!("{value}rem"),
        FRACTION => format!("{value} of parent"),
        AUTO => "auto".into(),
        NO_LENGTH => "unset".into(),
        other => format!("tag {other:#x}"),
    }
}

/// The width a style sets in pixels; `None` for another unit or none.
pub fn width_in(style: &[u8]) -> Option<f32> {
    let word = |at: usize| Some(u32::from_le_bytes(style.get(at..at + 4)?.try_into().ok()?));
    let value = f32::from_bits(word(WIDTH + 4)?);
    match word(WIDTH)? {
        PIXELS => Some(value),
        REMS => Some(value * ZOOM_REM),
        _ => None,
    }
}
/// The layout fields of the `StyleRefinement` read into `bytes`, as one line for the log
/// (SpotifyControls: which element the card went above): position, display and direction,
/// insets (top right bottom left), width, height, margins and grow.
#[must_use]
pub fn describe(bytes: &[u8]) -> String {
    let byte = |at: usize| bytes.get(at).map_or("?".to_string(), |b| b.to_string());
    let lengths = |fields: [usize; 4]| {
        fields
            .iter()
            .map(|&at| describe_length(bytes, at))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let grow = match bytes.get(GROW..GROW + 8) {
        Some(b) if b[..4] == SOME.to_le_bytes() => {
            f32::from_le_bytes(b[4..8].try_into().unwrap_or_default()).to_string()
        }
        _ => "unset".into(),
    };
    format!(
        "position {} (1 absolute, 2 unset), display {}, direction {}, inset [{}], width {}, height {}, margin [{}], grow {grow}",
        byte(POSITION),
        byte(DISPLAY),
        byte(DIRECTION),
        lengths(INSETS),
        describe_length(bytes, WIDTH),
        describe_length(bytes, HEIGHT),
        lengths(MARGIN),
    )
}

/// Whether the `StyleRefinement` read into `bytes` sets a text colour (`false` when it does not
/// read as one).
#[must_use]
pub fn text_color_in(bytes: &[u8]) -> bool {
    looks_like_refinement(bytes)
        && bytes
            .get(TEXT_COLOR..TEXT_COLOR + 4)
            .is_some_and(|tag| tag != NONE.to_le_bytes())
}

/// Sets the text colour of the `StyleRefinement` at `into` to `color`, whatever it was (a
/// deleted message's text in red over the colour the client's own `Div` gives it).
/// `Option<Hsla>` owns nothing, so the old value is written over without a drop.
///
/// # Safety
/// As [`write()`]: `into` is a `StyleRefinement` of the matched build, readable and writable,
/// not borrowed elsewhere while this runs.
pub unsafe fn force_text_color(into: *mut u8, color: Hsla) {
    let field = words(TEXT_COLOR, NONE, SOME, &parts(color));
    // SAFETY: the field lies inside the style, by the caller's contract.
    unsafe {
        std::ptr::copy_nonoverlapping(field.bytes.as_ptr(), into.add(field.at), field.bytes.len())
    };
}

#[cfg(test)]
pub(crate) mod stand_in {
    //! The unset tags the client's `StyleRefinement::default` writes, for every field here.

    use super::*;

    fn word_at(style: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(style[at..at + 4].try_into().unwrap())
    }

    fn float_at(style: &[u8], at: usize) -> f32 {
        f32::from_le_bytes(style[at..at + 4].try_into().unwrap())
    }

    /// The opacity of a style's solid background, if it has one.
    pub fn background_alpha(style: &[u8]) -> Option<f32> {
        (word_at(style, BACKGROUND_SPACE) != NO_BACKGROUND)
            .then(|| float_at(style, BACKGROUND_COLOR + 12))
    }

    /// A style's left padding in pixels at 100 % zoom, if it is set.
    pub fn padding_left(style: &[u8]) -> Option<f32> {
        (word_at(style, PADDING[3]) != NO_DEFINITE)
            .then(|| float_at(style, PADDING[3] + 4) * ZOOM_REM)
    }

    /// # Safety
    /// `at` is `SIZE` zeroed, writable bytes.
    pub unsafe fn unset(at: *mut u8) {
        let word = |offset: usize, value: u32| {
            // SAFETY: every offset below is inside the style.
            unsafe { at.add(offset).cast::<u32>().write_unaligned(value) }
        };
        for offset in PADDING.into_iter().chain(GAPS).chain([LINE_HEIGHT]) {
            word(offset, NO_DEFINITE);
        }
        for offset in MARGIN
            .into_iter()
            .chain(INSETS)
            .chain([WIDTH, HEIGHT, MIN_WIDTH, MIN_HEIGHT, MAX_WIDTH, MAX_HEIGHT])
        {
            word(offset, NO_LENGTH);
        }
        for offset in BORDER_WIDTHS.into_iter().chain(RADII).chain([FONT_SIZE]) {
            word(offset, NO_ABSOLUTE);
        }
        // SAFETY: as above.
        unsafe { at.add(POSITION).write(NO_POSITION) };
        word(BACKGROUND_SPACE, NO_BACKGROUND);
        word(STRIKE, NO_STRIKE);
        for offset in [
            WRAP, DISPLAY, DIRECTION, ALIGN, JUSTIFY, CURSOR, OVERFLOW_X, OVERFLOW_Y,
        ] {
            // SAFETY: as above.
            unsafe { at.add(offset).write(NO_ENUM) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C, align(8))]
    struct Refinement([u8; SIZE]);

    fn fresh() -> Refinement {
        let mut style = Refinement([0; SIZE]);
        // SAFETY: `SIZE` zeroed bytes.
        unsafe { stand_in::unset(style.0.as_mut_ptr()) };
        style
    }

    #[test]
    fn the_layout_of_a_style_is_described_for_the_log() {
        let mut from = fresh();
        from.0[POSITION] = ABSOLUTE;
        for (at, px) in [(INSETS[2], 8.0f32), (INSETS[3], 8.0), (WIDTH, 359.0)] {
            from.0[at..at + 4].copy_from_slice(&PIXELS.to_le_bytes());
            from.0[at + 4..at + 8].copy_from_slice(&px.to_le_bytes());
        }
        let line = describe(&from.0);
        assert!(line.contains("position 1"), "{line}");
        assert!(line.contains("inset [unset unset 8px 8px]"), "{line}");
        assert!(line.contains("width 359px"), "{line}");
        assert!(line.contains("height unset"), "{line}");
    }

    #[test]
    fn a_refinement_looks_like_one_and_stray_bytes_do_not() {
        let mut style = fresh();
        assert!(looks_like_refinement(&style.0));
        // SAFETY: a fresh refinement of `SIZE` bytes.
        unsafe {
            assert!(write(style.0.as_mut_ptr(), &all()));
        }
        assert!(looks_like_refinement(&style.0));
        assert!(!looks_like_refinement(&style.0[..SIZE - 1]));
        // Text (a label, a path) where a style was hoped for.
        assert!(!looks_like_refinement(&[b'a'; SIZE]));
        assert!(!looks_like_refinement(&[0xff; SIZE]));
        let mut bad = fresh();
        bad.0[TEXT_COLOR..TEXT_COLOR + 4].copy_from_slice(&7u32.to_le_bytes());
        assert!(!looks_like_refinement(&bad.0));
        let mut bad = fresh();
        bad.0[POSITION] = 9;
        assert!(!looks_like_refinement(&bad.0));
    }

    fn word(style: &Refinement, at: usize) -> u32 {
        u32::from_le_bytes(style.0[at..at + 4].try_into().unwrap())
    }

    fn float(style: &Refinement, at: usize) -> f32 {
        f32::from_bits(word(style, at))
    }

    fn all() -> Style {
        let color = Hsla {
            h: 0.1,
            s: 0.2,
            l: 0.3,
            a: 0.4,
        };
        Style {
            corners: None,
            inset: None,
            flex: Some(Direction::Column),
            wrap: true,
            align: Some(Align::Center),
            justify: Some(Justify::SpaceBetween),
            grow: Some(1.0),
            shrink: Some(0.0),
            gap: Some(8.0),
            padding: Some(Edges {
                top: 1.0,
                right: 2.0,
                bottom: 3.0,
                left: 4.0,
            }),
            margin: Some(Edges::xy(5.0, 6.0)),
            width: Some(Length::Fraction(1.0)),
            height: Some(Length::Auto),
            min_width: Some(Length::Px(0.0)),
            min_height: Some(Length::Px(0.0)),
            max_width: Some(Length::Fraction(0.8)),
            max_height: Some(Length::Fraction(0.9)),
            scroll_y: true,
            clip: false,
            background: Some(color),
            border: Some(Border { width: 1.5, color }),
            radius: Some(12.0),
            text_color: Some(color),
            text_size: Some(14.0),
            text_line: Some(16.0),
            text_weight: Some(600.0),
            opacity: Some(0.25),
            strike: false,
            pointer: true,
            blocks_hits: false,
            as_drawn: false,
        }
    }

    #[test]
    fn a_width_is_read_back_in_pixels_only() {
        for (width, read) in [
            (Some(Length::Px(406.0)), Some(406.0)),
            (Some(Length::Dpx(406.0)), Some(406.0)),
            (Some(Length::Fraction(1.0)), None),
            (Some(Length::Auto), None),
            (None, None),
        ] {
            let mut style = fresh();
            let wide = Style {
                width,
                ..Style::default()
            };
            // SAFETY: a stand-in `StyleRefinement`.
            assert!(unsafe { write(style.0.as_mut_ptr(), &wide) });
            assert_eq!(width_in(&style.0), read, "{width:?}");
        }
        assert_eq!(width_in(&[]), None);
    }
    #[test]
    fn a_hairline_and_sizes_as_drawn_do_not_follow_the_zoom() {
        let color = Hsla::rgb(0, 1.0);
        let mut style = fresh();
        let hairline = Style {
            border: Some(Border { width: 1.0, color }),
            width: Some(Length::Dpx(40.0)),
            height: Some(Length::Px(40.0)),
            ..Style::default()
        };
        // SAFETY: a stand-in `StyleRefinement`.
        assert!(unsafe { write(style.0.as_mut_ptr(), &hairline) });
        for (at, tag, value) in [(0x110, 0, 1.0), (WIDTH, 0, 40.0), (HEIGHT, 1, 2.5)] {
            assert_eq!(
                (word(&style, at), float(&style, at + 4)),
                (tag, value),
                "{at:#x}"
            );
        }
        let mut style = fresh();
        let measured = Style {
            radius: Some(8.0),
            margin: Some(Edges::all(2.0)),
            as_drawn: true,
            ..Style::default()
        };
        // SAFETY: as above.
        assert!(unsafe { write(style.0.as_mut_ptr(), &measured) });
        for (at, value) in [(RADII[0], 8.0), (MARGIN[0], 2.0)] {
            assert_eq!((word(&style, at), float(&style, at + 4)), (0, value));
        }
    }

    #[test]
    fn clip_sets_both_overflows_to_clip() {
        let mut style = fresh();
        let clip = Style {
            clip: true,
            ..Style::default()
        };
        // SAFETY: a stand-in `StyleRefinement`.
        assert!(unsafe { write(style.0.as_mut_ptr(), &clip) });
        assert_eq!([style.0[OVERFLOW_X], style.0[OVERFLOW_Y]], [CLIP, CLIP]);
    }

    #[test]
    fn every_field_goes_to_its_place_with_its_tag() {
        let mut style = fresh();
        // SAFETY: a stand-in `StyleRefinement`.
        assert!(unsafe { write(style.0.as_mut_ptr(), &all()) });
        let bytes =
            [DISPLAY, DIRECTION, WRAP, ALIGN, JUSTIFY, CURSOR, OVERFLOW_Y].map(|at| style.0[at]);
        assert_eq!(bytes, [1, 1, 1, 4, 6, 5, 3]);
        for (at, tag, value) in [
            (GROW, 1, 1.0),
            (SHRINK, 1, 0.0),
            (OPACITY, 1, 0.25),
            // Lengths in rems: a 16th of a pixel at 100 % zoom.
            (0x1b8, 1, 0.5),
            (0x1c0, 1, 0.5),
            (0x198, 1, 1.0 / 16.0),
            (0x1a0, 1, 2.0 / 16.0),
            (0x1a8, 1, 3.0 / 16.0),
            (0x1b0, 1, 4.0 / 16.0),
            (0x218, 1, 6.0 / 16.0),
            (0x220, 1, 5.0 / 16.0),
            (WIDTH, 2, 1.0),
            (HEIGHT, u32::MAX, 0.0),
            (MIN_WIDTH, 1, 0.0),
            (MIN_HEIGHT, 1, 0.0),
            (MAX_WIDTH, 2, 0.8),
            (MAX_HEIGHT, 2, 0.9),
            (0x110, 1, 1.5 / 16.0),
            (0x128, 1, 1.5 / 16.0),
            (0x130, 1, 0.75),
            (0x148, 1, 0.75),
            (FONT_SIZE, 1, 0.875),
            (FONT_WEIGHT, 1, 600.0),
        ] {
            assert_eq!(
                (word(&style, at), float(&style, at + 4)),
                (tag, value),
                "{at:#x}"
            );
        }
        for at in [TEXT_COLOR, BORDER_COLOR] {
            assert_eq!(word(&style, at), 1);
            assert_eq!(
                [4, 8, 12, 16].map(|o| float(&style, at + o)),
                [0.1, 0.2, 0.3, 0.4]
            );
        }
        assert_eq!(
            (word(&style, BACKGROUND), word(&style, BACKGROUND_SPACE)),
            (0, 0)
        );
        assert_eq!(
            [0, 4, 8, 12].map(|o| float(&style, 0x158 + o)),
            [0.1, 0.2, 0.3, 0.4]
        );
        assert!(style.0[0x168..0x198].iter().all(|b| *b == 0));
    }

    #[test]
    fn a_text_colour_is_forced_over_one_already_set() {
        let mut style = fresh();
        let green = Style {
            text_color: Some(Hsla::rgb(0x00ff00, 1.0)),
            ..Style::default()
        };
        // SAFETY: a fresh refinement of `SIZE` bytes.
        unsafe {
            assert!(!has_text_color(style.0.as_ptr()));
            assert!(write(style.0.as_mut_ptr(), &green));
            assert!(has_text_color(style.0.as_ptr()));
            let red = Hsla::rgb(0xF23F43, 1.0);
            force_text_color(style.0.as_mut_ptr(), red);
            assert_eq!(word(&style, TEXT_COLOR), SOME);
            assert_eq!(
                [4, 8, 12, 16].map(|o| float(&style, TEXT_COLOR + o)),
                parts(red)
            );
        }
        // Nothing else moved: the rest is as a fresh one.
        let mut other = fresh();
        let at = TEXT_COLOR..TEXT_COLOR + 20;
        other.0[at.clone()].copy_from_slice(&style.0[at]);
        assert_eq!(other.0, style.0);
    }

    #[test]
    fn an_absolute_block_and_its_own_corners() {
        let mut style = fresh();
        let s = Style {
            inset: Some([Some(4.0), None, None, Some(-8.0)]),
            corners: Some([2.0, 30.0, 30.0, 30.0]),
            ..Style::default()
        };
        // SAFETY: a fresh refinement of `SIZE` bytes.
        assert!(unsafe { write(style.0.as_mut_ptr(), &s) });
        assert_eq!(style.0[POSITION], ABSOLUTE);
        assert_eq!((word(&style, 0x1c8), float(&style, 0x1cc)), (1, 0.25));
        assert_eq!(word(&style, 0x1d0), NO_LENGTH, "the right edge stays unset");
        assert_eq!((word(&style, 0x1e0), float(&style, 0x1e4)), (1, -0.5));
        assert_eq!(
            RADII.map(|at| float(&style, at + 4) * ZOOM_REM),
            [2.0, 30.0, 30.0, 30.0]
        );
        // A position the client set already is left alone, and so is the rest of the style.
        let mut taken = fresh();
        taken.0[POSITION] = 0;
        // SAFETY: as above.
        assert!(!unsafe { write(taken.0.as_mut_ptr(), &s) });
    }

    #[test]
    fn nothing_is_written_when_one_wanted_field_is_taken_or_looks_different() {
        let mut style = fresh();
        style.0[CURSOR] = 0;
        let before = style.0;
        // SAFETY: a stand-in `StyleRefinement`.
        assert!(!unsafe { write(style.0.as_mut_ptr(), &all()) });
        assert_eq!(style.0, before);
        // A field not asked for does not matter.
        let only_padding = Style {
            padding: Some(Edges::all(4.0)),
            ..Style::default()
        };
        // SAFETY: as above.
        assert!(unsafe { write(style.0.as_mut_ptr(), &only_padding) });
        let mut other = Refinement([7; SIZE]);
        // SAFETY: as above.
        assert!(!unsafe { write(other.0.as_mut_ptr(), &only_padding) });
        assert_eq!(other.0, [7; SIZE]);
    }

    #[test]
    fn an_empty_style_writes_nothing() {
        let mut style = fresh();
        let before = style.0;
        // SAFETY: a stand-in `StyleRefinement`.
        assert!(unsafe { write(style.0.as_mut_ptr(), &Style::default()) });
        assert_eq!(style.0, before);
    }

    #[test]
    fn rgb_becomes_hue_saturation_and_lightness() {
        let close = |a: Hsla, b: [f32; 4]| {
            parts(a)
                .into_iter()
                .zip(b)
                .all(|(a, b)| (a - b).abs() < 0.002)
        };
        assert!(close(Hsla::rgb(0xff0000, 1.0), [0.0, 1.0, 0.5, 1.0]));
        assert!(close(Hsla::rgb(0x00ff00, 0.5), [1.0 / 3.0, 1.0, 0.5, 0.5]));
        assert!(close(Hsla::rgb(0x0000ff, 1.0), [2.0 / 3.0, 1.0, 0.5, 1.0]));
        assert!(close(Hsla::rgb(0xff00ff, 1.0), [5.0 / 6.0, 1.0, 0.5, 1.0]));
        assert!(close(Hsla::rgb(0xffffff, 1.0), [0.0, 0.0, 1.0, 1.0]));
        // Discord's blurple.
        assert!(close(Hsla::rgb(0x5865f2, 1.0), [0.6527, 0.856, 0.647, 1.0]));
    }

    #[test]
    fn a_strike_sets_its_tag_and_a_thickness() {
        let mut style = fresh();
        let struck = Style {
            strike: true,
            ..Style::default()
        };
        // SAFETY: a stand-in `StyleRefinement`.
        assert!(unsafe { write(style.0.as_mut_ptr(), &struck) });
        assert_eq!(word(&style, STRIKE), 0);
        assert_eq!(float(&style, STRIKE_THICKNESS), 1.0);
        // A second strike finds the tag set and writes nothing.
        // SAFETY: as above.
        assert!(!unsafe { write(style.0.as_mut_ptr(), &struck) });
    }
}
