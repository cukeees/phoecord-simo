//! GPUI's `Quad` and `Shadow` layouts from its precompiled SPIR-V shaders.
//!
//! Linux builds from 2.0.101917 carry the renderer's shaders as SPIR-V, no
//! longer as WGSL source. The modules have no names, but the storage buffer
//! types keep each member's type and byte offset and the element stride.
//! Structs also stay apart by type id where their contents are the same:
//! `Hsla`, `Corners` and `Edges` are four floats each, and a module holding
//! both `Quad` and `Shadow` shows which is which. `Hsla` is the solid colour
//! of a `Background`, and only `Corners` is twice in a `Shadow`.

use std::collections::{BTreeMap, HashMap};

use crate::image::Image;

/// The magic number and the high bytes of a `1.x` version word.
const MAGIC: [u8; 5] = [0x03, 0x02, 0x23, 0x07, 0x00];
const HEADER_WORDS: usize = 5;
/// More ids than any shader module uses.
const MOST_IDS: u32 = 1 << 20;

const OP_TYPE_INT: u32 = 21;
const OP_TYPE_FLOAT: u32 = 22;
const OP_TYPE_VECTOR: u32 = 23;
const OP_TYPE_ARRAY: u32 = 28;
const OP_TYPE_RUNTIME_ARRAY: u32 = 29;
const OP_TYPE_STRUCT: u32 = 30;
const OP_CONSTANT: u32 = 43;
const OP_FUNCTION: u32 = 54;
const OP_DECORATE: u32 = 71;
const OP_MEMBER_DECORATE: u32 = 72;
const ARRAY_STRIDE: u32 = 6;
const OFFSET: u32 = 35;

/// A member's type as the shader source names it.
#[derive(Clone, Copy)]
enum Ty {
    U32,
    F32,
    Vec2,
    /// `array<LinearColorStop, 2>`, 20 bytes each.
    Stops,
    Struct(&'static str),
}

/// A struct's members, `(offset, type)` in order.
type Members = &'static [(u32, Ty)];

const HSLA: &str = "Hsla";
const FOUR_FLOATS: Members = &[(0, Ty::F32), (4, Ty::F32), (8, Ty::F32), (12, Ty::F32)];

const fn members(name: &str) -> Members {
    match name.as_bytes() {
        b"Bounds" => &[(0, Ty::Vec2), (8, Ty::Vec2)],
        b"LinearColorStop" => &[(0, Ty::Struct(HSLA)), (16, Ty::F32)],
        b"Background" => &[
            (0, Ty::U32),
            (4, Ty::U32),
            (8, Ty::Struct(HSLA)),
            (24, Ty::F32),
            (28, Ty::Stops),
            (68, Ty::U32),
        ],
        // `Hsla`, `Corners` and `Edges`.
        _ => FOUR_FLOATS,
    }
}

/// `order`, `border_style`, `bounds`, `content_mask`, `background`,
/// `border_color`, `corner_radii`, `border_widths`.
const QUAD: Members = &[
    (0, Ty::U32),
    (4, Ty::U32),
    (8, Ty::Struct("Bounds")),
    (24, Ty::Struct("Bounds")),
    (40, Ty::Struct("Background")),
    (112, Ty::Struct(HSLA)),
    (128, Ty::Struct("Corners")),
    (144, Ty::Struct("Edges")),
];
const QUAD_BYTES: u32 = 160;

/// `order`, `blur_radius`, `bounds`, `corner_radii`, `content_mask`, `color`,
/// `shape_bounds`, `shape_corner_radii`, `inset`, `pad`.
const SHADOW: Members = &[
    (0, Ty::U32),
    (4, Ty::F32),
    (8, Ty::Struct("Bounds")),
    (24, Ty::Struct("Corners")),
    (40, Ty::Struct("Bounds")),
    (56, Ty::Struct(HSLA)),
    (72, Ty::Struct("Bounds")),
    (88, Ty::Struct("Corners")),
    (104, Ty::U32),
    (108, Ty::U32),
];
const SHADOW_BYTES: u32 = 112;

/// Whether some SPIR-V module in `image` has a storage buffer of `Quad`s and
/// one of `Shadow`s, both laid out as above with the same member structs.
pub(super) fn confirms_layouts(image: &Image<'_>) -> bool {
    image
        .find_data(&MAGIC)
        .into_iter()
        .filter_map(|at| Module::parse(|word| image.read_u32(at + 4 * word)))
        .any(|module| module.has_quads_and_shadows())
}

/// The type section of a module.
#[derive(Default)]
struct Module {
    /// `(opcode, operands)` of each type, by id.
    types: HashMap<u32, (u32, Vec<u32>)>,
    constants: HashMap<u32, u32>,
    strides: HashMap<u32, u32>,
    offsets: HashMap<(u32, u32), u32>,
}

impl Module {
    /// Reads the module whose words `word` gives, up to its first function:
    /// decorations, constants and types all come before it.
    fn parse(word: impl Fn(usize) -> Option<u32>) -> Option<Self> {
        let (bound, schema) = (word(3)?, word(4)?);
        if bound > MOST_IDS || schema != 0 {
            return None;
        }
        let mut module = Self::default();
        let mut at = HEADER_WORDS;
        loop {
            let first = word(at)?;
            let (op, len) = (first & 0xFFFF, usize::try_from(first >> 16).ok()?);
            if op == OP_FUNCTION {
                return Some(module);
            }
            if len == 0 {
                return None;
            }
            let operands = || (at + 1..at + len).map(&word).collect::<Option<Vec<_>>>();
            match op {
                OP_TYPE_INT..=OP_TYPE_VECTOR | OP_TYPE_ARRAY..=OP_TYPE_STRUCT => {
                    let operands = operands()?;
                    let (&id, rest) = operands.split_first()?;
                    module.types.insert(id, (op, rest.to_vec()));
                }
                OP_CONSTANT => {
                    if let [_, id, value] = operands()?[..] {
                        module.constants.insert(id, value);
                    }
                }
                OP_DECORATE => {
                    if let [id, ARRAY_STRIDE, stride] = operands()?[..] {
                        module.strides.insert(id, stride);
                    }
                }
                OP_MEMBER_DECORATE => {
                    if let [id, member, OFFSET, offset] = operands()?[..] {
                        module.offsets.insert((id, member), offset);
                    }
                }
                _ => {}
            }
            at += len;
        }
    }

    fn has_quads_and_shadows(&self) -> bool {
        self.elements(QUAD_BYTES).any(|quad| {
            let mut names = BTreeMap::new();
            self.is_struct(quad, QUAD, &mut names)
                && self
                    .elements(SHADOW_BYTES)
                    .any(|shadow| self.is_struct(shadow, SHADOW, &mut names.clone()))
        })
    }

    /// The element types of the buffers (`array<T>`) with this stride.
    fn elements(&self, stride: u32) -> impl Iterator<Item = u32> {
        self.types.iter().filter_map(move |(id, (op, operands))| {
            (*op == OP_TYPE_RUNTIME_ARRAY && self.strides.get(id) == Some(&stride))
                .then(|| operands.first().copied())?
        })
    }

    /// Whether `id` is a struct with exactly `want`'s members. `names` keeps
    /// the type id each struct name stands for: one id per name, no two names
    /// with the same one.
    fn is_struct(&self, id: u32, want: Members, names: &mut BTreeMap<&'static str, u32>) -> bool {
        let Some((OP_TYPE_STRUCT, members)) = self.types.get(&id) else {
            return false;
        };
        members.len() == want.len()
            && members.iter().zip(want).zip(0..).all(|((&ty, want), nth)| {
                self.offsets.get(&(id, nth)) == Some(&want.0) && self.is_type(ty, want.1, names)
            })
    }

    fn is_type(&self, id: u32, want: Ty, names: &mut BTreeMap<&'static str, u32>) -> bool {
        let Some((op, operands)) = self.types.get(&id) else {
            return false;
        };
        match (want, *op, &operands[..]) {
            (Ty::U32, OP_TYPE_INT, [32, 0]) | (Ty::F32, OP_TYPE_FLOAT, [32, ..]) => true,
            (Ty::Vec2, OP_TYPE_VECTOR, &[of, 2]) => self.is_type(of, Ty::F32, names),
            (Ty::Stops, OP_TYPE_ARRAY, &[of, len]) => {
                self.constants.get(&len) == Some(&2)
                    && self.strides.get(&id) == Some(&20)
                    && self.is_type(of, Ty::Struct("LinearColorStop"), names)
            }
            (Ty::Struct(name), OP_TYPE_STRUCT, _) => {
                if let Some(&known) = names.get(name) {
                    return known == id;
                }
                if names.values().any(|&other| other == id) {
                    return false;
                }
                names.insert(name, id);
                self.is_struct(id, members(name), names)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const U32: u32 = 1;
    const F32: u32 = 2;
    const VEC2: u32 = 3;
    const TWO: u32 = 4;
    const BOUNDS: u32 = 5;
    const COLOR: u32 = 6;
    const CORNERS: u32 = 7;
    const EDGES: u32 = 8;
    const STOP: u32 = 9;
    const STOPS: u32 = 10;
    const BACKGROUND: u32 = 11;

    /// Appends an instruction.
    fn op(words: &mut Vec<u32>, op: u32, operands: &[u32]) {
        words.push(u32::try_from(operands.len() + 1).unwrap() << 16 | op);
        words.extend(operands);
    }

    fn structure(words: &mut Vec<u32>, id: u32, members: &[(u32, u32)]) {
        for (nth, &(offset, _)) in (0..).zip(members) {
            op(words, OP_MEMBER_DECORATE, &[id, nth, OFFSET, offset]);
        }
        let mut operands = vec![id];
        operands.extend(members.iter().map(|&(_, ty)| ty));
        op(words, OP_TYPE_STRUCT, &operands);
    }

    fn buffer(words: &mut Vec<u32>, id: u32, of: u32, stride: u32) {
        op(words, OP_DECORATE, &[id, ARRAY_STRIDE, stride]);
        op(words, OP_TYPE_RUNTIME_ARRAY, &[id, of]);
    }

    /// A module with a `Quad` buffer whose last three members have these
    /// types, and a `Shadow` buffer.
    fn confirmed(tail: [u32; 3], stride: u32) -> bool {
        let mut words = vec![0x0723_0203, 0x1_0000, 0, 64, 0];
        let w = &mut words;
        op(w, OP_TYPE_INT, &[U32, 32, 0]);
        op(w, OP_TYPE_FLOAT, &[F32, 32]);
        op(w, OP_TYPE_VECTOR, &[VEC2, F32, 2]);
        op(w, OP_CONSTANT, &[U32, TWO, 2]);
        structure(w, BOUNDS, &[(0, VEC2), (8, VEC2)]);
        for id in [COLOR, CORNERS, EDGES] {
            structure(w, id, &[(0, F32), (4, F32), (8, F32), (12, F32)]);
        }
        structure(w, STOP, &[(0, COLOR), (16, F32)]);
        op(w, OP_DECORATE, &[STOPS, ARRAY_STRIDE, 20]);
        op(w, OP_TYPE_ARRAY, &[STOPS, STOP, TWO]);
        structure(
            w,
            BACKGROUND,
            &[
                (0, U32),
                (4, U32),
                (8, COLOR),
                (24, F32),
                (28, STOPS),
                (68, U32),
            ],
        );
        structure(
            w,
            20,
            &[
                (0, U32),
                (4, U32),
                (8, BOUNDS),
                (24, BOUNDS),
                (40, BACKGROUND),
                (112, tail[0]),
                (128, tail[1]),
                (144, tail[2]),
            ],
        );
        buffer(w, 21, 20, stride);
        structure(
            w,
            22,
            &[
                (0, U32),
                (4, F32),
                (8, BOUNDS),
                (24, CORNERS),
                (40, BOUNDS),
                (56, COLOR),
                (72, BOUNDS),
                (88, CORNERS),
                (104, U32),
                (108, U32),
            ],
        );
        buffer(w, 23, 22, SHADOW_BYTES);
        op(w, OP_FUNCTION, &[24, 24, 0, 24]);
        Module::parse(|at| words.get(at).copied())
            .unwrap()
            .has_quads_and_shadows()
    }

    #[test]
    fn quads_and_shadows_of_one_module_confirm_the_layouts() {
        assert!(confirmed([COLOR, CORNERS, EDGES], QUAD_BYTES));
    }

    #[test]
    fn four_float_members_in_another_order_do_not() {
        assert!(!confirmed([COLOR, EDGES, CORNERS], QUAD_BYTES));
        assert!(!confirmed([CORNERS, COLOR, EDGES], QUAD_BYTES));
        assert!(!confirmed([COLOR, CORNERS, CORNERS], QUAD_BYTES));
    }

    #[test]
    fn another_member_type_or_quad_size_does_not() {
        assert!(!confirmed([COLOR, CORNERS, BOUNDS], QUAD_BYTES));
        assert!(!confirmed([COLOR, CORNERS, EDGES], QUAD_BYTES + 8));
    }

    #[test]
    fn a_cut_off_module_is_none() {
        let words = [0x0723_0203, 0x1_0000, 0, 64, 0, 4 << 16 | OP_TYPE_INT, 1];
        assert!(Module::parse(|at| words.get(at).copied()).is_none());
    }
}
