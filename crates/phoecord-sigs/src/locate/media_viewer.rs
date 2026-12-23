//! What opens an avatar in the media viewer, for
//! `phoenix.ui.unlockAvatarViewer`.
//!
//! libdiscord's `avatar_viewer` op, in `ops/media_viewer.rs`, builds a
//! `ViewerStart` holding one `ViewerItem` named `avatar`, with
//! `can_copy_image` and `can_save` off and `hide_media_options` on, where an
//! attachment has them the other way. The runtime hooks the function building
//! it and turns them around once it returns. Where the three flags and the
//! items sit is read from the two types' `Serialize`, which pass each field's
//! address along with its name.

use crate::{
    Found,
    index::{Func, Index, Op, Reg, Step, Value},
};

/// The libdiscord file the `avatar_viewer` op panics in.
const OPS: &str = "ops/media_viewer.rs";
/// The avatar item's file name. Windows writes it as a 4-byte and a 2-byte
/// immediate, Linux and macOS copy it from a string literal.
const AVATAR: &[u8] = b"avatar";
const AVAT: u64 = 0x7461_7661;
const AR: u64 = 0x7261;
/// A field only `ViewerItem` names, and one only `ViewerStart` does.
const ITEM_FIELD: &[u8] = b"can_copy_image";
const START_FIELD: &[u8] = b"has_gallery";

/// The function building the avatar's `ViewerStart` and where its flags sit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AvatarViewer {
    /// `fn(out: &mut ViewerStart, url, len, animated, options) -> out`.
    pub build: usize,
    /// Where `ViewerStart` keeps the pointer to its items.
    pub items: isize,
    /// `ViewerStart::hide_media_options`.
    pub hide_options: isize,
    /// `ViewerItem::can_copy_image`.
    pub copy: isize,
    /// `ViewerItem::can_save`.
    pub save: isize,
    /// `fn(user, in_server, server, window, app)`: opens the viewer with a user's avatar
    /// (Windows x64 only).
    #[serde(default)]
    pub open: Option<usize>,
    /// Where the item keeps the width and the height it is drawn at, two `u32`.
    #[serde(default)]
    pub size: Option<isize>,
}

pub fn avatar_viewer(ix: &Index<'_>) -> Found<AvatarViewer> {
    let build = build(ix)?;
    let serialized = fields(ix, ITEM_FIELD, [ITEM_FIELD, b"can_save"]).and_then(|item| {
        fields(ix, START_FIELD, [b"hide_media_options"]).map(|[hide]| (item, hide))
    });
    let ([copy, save], hide_options) = match serialized {
        Ok(found) => found,
        // 2.0.x serializes neither type: the builder's own stores say.
        Err(why) => {
            built_flags(ix, &build.flat_steps()).map_err(|built| format!("{why}; {built}"))?
        }
    };
    if save != copy + 1 {
        return Err(format!(
            "ViewerItem keeps can_copy_image at +{copy:#x} and can_save at +{save:#x}"
        ));
    }
    let items = items(ix, &build.flat_steps(), hide_options)?;
    crate::locate::entry_hookable(ix, build.start)?;
    Ok(AvatarViewer {
        build: build.start,
        items,
        hide_options,
        copy,
        save,
        open: opener(ix, &build),
        size: drawn_size(&build.flat_steps(), copy),
    })
}

/// The request for a user's avatar is the second kind of an enum kept in a `Vec`'s capacity.
const AVATAR_REQUEST: u64 = 0x8000_0000_0000_0001;

/// The function that opens the viewer with the avatar of the user it is given.
///
/// One function makes the `ViewerStart` of any request, the only caller of the op that calls
/// `build`. What opens the viewer with a start is a caller of that, and for an avatar the one
/// function that does nothing but fill in the request from its first three arguments and pass it
/// on.
fn opener(ix: &Index<'_>, build: &Func<'_>) -> Option<usize> {
    if !matches!(ix.isa, crate::index::Isa::X86_64 { win64: true }) {
        return None;
    }
    let single =
        |func: &Func<'_>| match func.callers().iter().map(|f| f.start).collect::<Vec<_>>()[..] {
            [one] => ix.function(one),
            _ => None,
        };
    let start = single(&single(build)?)?;
    let mut found: Vec<usize> = start
        .callers()
        .iter()
        .flat_map(|show| show.callers().iter().map(|f| f.start).collect::<Vec<_>>())
        .filter_map(|at| ix.function(at))
        .filter(|func| func.calls().len() == 1 && fills_avatar_request(&func.steps()))
        .map(|func| func.start)
        .collect();
    found.sort_unstable();
    found.dedup();
    match found[..] {
        [one] => Some(one),
        _ => None,
    }
}

/// Whether `steps` store [`AVATAR_REQUEST`] and behind it the second, the third and the first
/// argument.
fn fills_avatar_request(steps: &[Step]) -> bool {
    let [user, in_server, server]: [Reg; 3] = [1, 2, 8];
    let stores = |want: Value, to: Reg, at: isize| {
        steps.iter().any(|step| {
            matches!(step.op, Op::Store { value, base, offset, size: 8 }
                if value == want && base == to && offset == at)
        })
    };
    let kind = steps.iter().find_map(|step| match step.op {
        Op::Imm {
            reg,
            value: AVATAR_REQUEST,
        } => Some(reg),
        _ => None,
    });
    steps.iter().any(|step| {
        let Op::Store {
            value,
            base,
            offset,
            size: 8,
        } = step.op
        else {
            return false;
        };
        (value == Value::Imm(AVATAR_REQUEST) || kind.is_some_and(|reg| value == Value::Reg(reg)))
            && stores(Value::Reg(in_server), base, offset + 8)
            && stores(Value::Reg(server), base, offset + 0x10)
            && stores(Value::Reg(user), base, offset + 0x18)
    })
}

/// Where the avatar's item keeps the size it is drawn at: one register stored as both width and
/// height, in the frame the item's flags (from the byte before `copy`) are set in.
fn drawn_size(steps: &[Step], copy: isize) -> Option<isize> {
    let mut found = steps.iter().filter_map(|step| {
        let Op::Store {
            value: value @ Value::Reg(_),
            base,
            offset,
            size: 4,
        } = step.op
        else {
            return None;
        };
        let height = steps.iter().any(|step| {
            matches!(step.op, Op::Store { value: v, base: b, offset: o, size: 4 }
                if v == value && b == base && o == offset + 4)
        });
        let flags = steps.iter().find_map(|step| match step.op {
            Op::Store {
                value: Value::Imm(1),
                base: b,
                offset,
                size: 4,
            } if b == base => Some(offset),
            _ => None,
        })?;
        height.then_some(copy - 1 - (flags - offset))
    });
    match (found.next(), found.next()) {
        (Some(at), None) => (at >= 0).then_some(at),
        _ => None,
    }
}

/// The one function the `avatar_viewer` op calls that names its item
/// `avatar`, which only that op calls.
fn build<'ix>(ix: &'ix Index<'ix>) -> Found<Func<'ix>> {
    let ops = ix.source(OPS);
    let mut found = Vec::<Func<'ix>>::new();
    for op in ops.iter() {
        for callee in op.calls() {
            if found.iter().any(|func| func.start == callee) {
                continue;
            }
            if let Some(func) = ix.function(callee)
                && names_avatar(ix, &func.steps())
            {
                found.push(func);
            }
        }
    }
    let build = match found[..] {
        [one] => one,
        [] => return Err(format!("nothing {OPS} calls names an item \"avatar\"")),
        _ => {
            return Err(format!(
                "{} functions {OPS} calls name an item \"avatar\"",
                found.len()
            ));
        }
    };
    // Another caller would get its items unlocked too.
    let callers = build.callers();
    if callers.len() != 1
        || !callers
            .iter()
            .all(|caller| ops.iter().any(|op| op.start == caller.start))
    {
        return Err(format!(
            "{build:?} has {} callers, not just the avatar_viewer op",
            callers.len()
        ));
    }
    Ok(build)
}

/// The flags as the avatar's builder sets them, for builds that serialize neither type.
///
/// The item is built in the frame and copied whole into its allocation; its flags
/// `can_zoom, can_copy_image, can_save, has_details` are one 4-byte store of 1 (zoom on, the rest
/// off), so the copy and save flags are its second and third bytes. The returned `ViewerStart`
/// gets its byte flags as immediates, of which only `hide_media_options` is 1.
fn built_flags(ix: &Index<'_>, steps: &[Step]) -> Found<([isize; 2], isize)> {
    use crate::index::flow::Val;
    let regs = crate::locate::regs_of(ix, steps);
    let frame = |at: usize, base: Reg| match regs[at][usize::from(base)] {
        Val::Stack(offset) => Some(offset),
        _ => None,
    };
    let items = crate::locate::copies(ix, steps, &regs)
        .into_iter()
        .filter_map(|copy| match copy.src {
            Val::Stack(src) => Some((src, isize::try_from(copy.len).ok()?)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [(item, len)] = items[..] else {
        return Err(format!("the avatar item is copied {} times", items.len()));
    };
    let mut zoom = steps
        .iter()
        .enumerate()
        .filter_map(|(at, step)| match step.op {
            Op::Store {
                value: Value::Imm(1),
                base,
                offset,
                size: 4,
            } => Some(frame(at, base)? + offset - item),
            _ => None,
        })
        .filter(|&offset| (0..len - 4).contains(&offset))
        .collect::<Vec<_>>();
    zoom.dedup();
    let [zoom] = zoom[..] else {
        return Err(format!(
            "the avatar item's flags are set {} times",
            zoom.len()
        ));
    };
    // The register returned at the end holds the `ViewerStart`.
    let ret = ix.isa.ret();
    let start = steps
        .iter()
        .rev()
        .find_map(|step| match step.op {
            Op::Move { dst, src } if dst == ret => Some(src),
            _ => None,
        })
        .ok_or("the avatar builder returns no register")?;
    let mut hide = Vec::new();
    for step in steps {
        if let Op::Store {
            value: Value::Imm(value),
            base,
            offset,
            size: size @ 1..=2,
        } = step.op
            && base == start
        {
            for byte in 0..size {
                if value >> (8 * byte) & 0xFF == 1 {
                    hide.push(offset + isize::from(byte));
                }
            }
        }
    }
    let [hide] = hide[..] else {
        return Err(format!("the ViewerStart has {} flags set", hide.len()));
    };
    Ok(([zoom + 1, zoom + 2], hide))
}

/// Whether `steps` write `avatar` as `avat` and `ar` right after it, in
/// either order, or load the literal to copy it.
fn names_avatar(ix: &Index<'_>, steps: &[Step]) -> bool {
    let copied = steps.iter().any(|step| {
        matches!(step.op, Op::Addr { target, .. }
         if ix.image.read(target, AVATAR.len()) == Some(AVATAR))
    });
    // `(value, offset)` of each store through one base register.
    let store = |step: &Step, want: u64, size: u8| match step.op {
        Op::Store {
            value: Value::Imm(value),
            base,
            offset,
            size: len,
        } if value == want && len == size => Some((base, offset)),
        _ => None,
    };
    copied
        || steps.windows(2).any(|pair| {
            let forwards = store(&pair[0], AVAT, 4).zip(store(&pair[1], AR, 2));
            let backwards = store(&pair[1], AVAT, 4).zip(store(&pair[0], AR, 2));
            forwards.is_some_and(|((base, at), (next, after))| next == base && after == at + 4)
                || backwards
                    .is_some_and(|((base, at), (next, after))| next == base && after == at + 4)
        })
}

/// Where the built `ViewerStart` keeps its items: the field the allocation
/// holding them is stored in, on the register that also gets the flags around
/// `hide_media_options` as an immediate and keeps its value between the two
/// stores.
fn items(ix: &Index<'_>, steps: &[Step], hide_options: isize) -> Found<isize> {
    let covers =
        |offset: isize, size: u8| (offset..offset + isize::from(size)).contains(&hide_options);
    let mut starts = steps.iter().enumerate().filter_map(|(at, step)| {
        let Op::Store {
            value,
            base,
            offset,
            size,
        } = step.op
        else {
            return None;
        };
        let immediate = match value {
            Value::Imm(_) => true,
            // arm64 has no store of an immediate, so it goes through a register.
            Value::Reg(reg) => steps[..at]
                .iter()
                .rfind(|step| step.writes & 1 << reg != 0)
                .is_some_and(|step| matches!(step.op, Op::Imm { .. })),
        };
        (immediate && size <= 2 && covers(offset, size)).then_some((at, base))
    });
    let (flags, start) = match (starts.next(), starts.next()) {
        (Some(start), None) => start,
        (None, _) => return Err("nothing writes the ViewerStart's flags".to_owned()),
        (Some(_), Some(_)) => return Err("the ViewerStart's flags are written twice".to_owned()),
    };
    let ret = ix.isa.ret();
    let mut stored = Vec::new();
    for (at, step) in steps.iter().enumerate() {
        let (base, slots) = match step.op {
            Op::Store {
                value: Value::Reg(value),
                base,
                offset,
                size: 8,
            } => (base, [Some((value, offset)), None]),
            Op::StorePair {
                values: [first, second],
                base,
                offset,
                size: 8,
            } => (base, [Some((first, offset)), Some((second, offset + 8))]),
            _ => continue,
        };
        let (first, last) = (at.min(flags), at.max(flags));
        let kept = steps[first + 1..last]
            .iter()
            .all(|step| step.writes & 1 << start == 0);
        if base != start || !kept {
            continue;
        }
        for (value, offset) in slots.into_iter().flatten() {
            if returned(&steps[..at], value, ret) {
                stored.push(offset);
            }
        }
    }
    match stored[..] {
        [items] => Ok(items),
        _ => Err(format!(
            "the ViewerStart gets {} allocations stored, not one",
            stored.len()
        )),
    }
}

/// Whether `reg` holds what a call in `before` returned in `ret`, directly or
/// through moves. A register other than `ret` that a call leaves alone is one
/// the callee saves.
fn returned(before: &[Step], mut reg: Reg, ret: Reg) -> bool {
    for step in before.iter().rev() {
        if matches!(step.op, Op::Call(_)) && reg == ret {
            return true;
        }
        if step.writes & 1 << reg == 0 {
            continue;
        }
        let Op::Move { dst, src } = step.op else {
            return false;
        };
        if dst != reg {
            return false;
        }
        reg = src;
    }
    false
}

/// The offsets the `Serialize` loading `anchor` passes with each of `names`:
/// the field's address is set up as the fourth argument between the calls
/// around the load of its name as the second, and kept until the call.
fn fields<const N: usize>(ix: &Index<'_>, anchor: &[u8], names: [&[u8]; N]) -> Found<[isize; N]> {
    let what = String::from_utf8_lossy(anchor);
    let mut sites = Vec::new();
    for hit in ix.text(anchor) {
        sites.extend(ix.loads_of(hit..hit + 1).into_iter().map(|(site, _)| site));
    }
    let mut funcs = sites.iter().filter_map(|&site| ix.function(site));
    let serialize = match (funcs.next(), funcs.next()) {
        (Some(func), None) => func,
        (None, _) => return Err(format!("nothing loads {what}")),
        (Some(_), Some(_)) => return Err(format!("{} sites load {what}", sites.len())),
    };
    let (Some(name_reg), Some(field_reg)) = (ix.isa.arg(1), ix.isa.arg(3)) else {
        return Err("no argument registers".to_owned());
    };
    let steps = serialize.steps();
    let mut offsets = [0; N];
    for (slot, name) in offsets.iter_mut().zip(names) {
        let shown = String::from_utf8_lossy(name);
        let loaded = steps.iter().position(|step| {
            matches!(step.op, Op::Addr { reg, target } if reg == name_reg
            && ix.image.read(target, name.len()) == Some(name))
        });
        let Some(loaded) = loaded else {
            return Err(format!("{serialize:?} doesn't name {shown}"));
        };
        let is_call = |step: &Step| matches!(step.op, Op::Call(_));
        let from = steps[..loaded]
            .iter()
            .rposition(is_call)
            .map_or(0, |call| call + 1);
        let to = steps[loaded..]
            .iter()
            .position(is_call)
            .map_or(steps.len(), |call| loaded + call);
        let mut found = (from..to).filter_map(|at| match steps[at].op {
            Op::Offset { reg, offset, .. } if reg == field_reg => Some((at, offset)),
            _ => None,
        });
        let (Some((set, offset)), None) = (found.next(), found.next()) else {
            return Err(format!(
                "{serialize:?} passes no single address with {shown}"
            ));
        };
        if steps[set + 1..to]
            .iter()
            .any(|step| step.writes & 1 << field_reg != 0)
        {
            return Err(format!(
                "{serialize:?} changes the address it passes with {shown}"
            ));
        }
        *slot = offset;
    }
    Ok(offsets)
}
