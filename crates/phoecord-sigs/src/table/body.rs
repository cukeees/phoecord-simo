//! The message row's body on 2.0.x (`discord_desktop_message_row::chat::row_body::Lowered`): the
//! message's content, which the reference mod `MessageRow::render` does not draw itself. The render moves
//! a `Lowered` value into a `gpui::view::ViewElement<Lowered>` (it keeps the type's name beside
//! the value) and hands that on; the body's own elements, the message's text among them, are made
//! only when GPUI lays that element out, by one of a few closures that take the `Lowered` out of
//! its `Option` and render it. So nothing in the row's element holds the text when the row's
//! render returns (read offline on Stable 2.0.101321, 2026-12-13: the builder `0x14e483aca`, the
//! request-layout `0x14e483bf9` and prepaint `0x14e483edb` of the view element, the closures
//! `0x14e459190`, `0x14e460760` and `0x14e44ef50`, and the body's render `0x14e48125b`).
//!
//! [`message_body`] finds those closures (`message_body_render`, `_2`, `_3`): each has a render's
//! signature, `(out: &mut AnyElement, env, window, cx)`, where `env` points at a pointer to the
//! `Option<Lowered>` (a plain cell) or to a `RefCell` holding it (the flag first).

use crate::{
    Found,
    index::{Index, Op},
    locate,
};

/// The body's type name, which its view element keeps beside the value (`&'static str`).
pub const BODY: &str = "discord_desktop_message_row::chat::row_body::Lowered";

/// The longest closure looked at: it takes the value out, renders it and returns the element.
const SMALL: usize = 0x100;
/// How many closures there may be (three on Stable 2.0.101321).
const MOST: usize = 3;
/// The sizes a `Lowered` may plausibly have.
const LEN: std::ops::RangeInclusive<usize> = 0x10..=0x400;

/// One closure that renders the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BodyClosure {
    /// Its RVA.
    pub rva: usize,
    /// Where the `Option<Lowered>` is in what `env` points at: 0 in a plain cell, 8 after a
    /// `RefCell`'s borrow flag.
    pub cell: usize,
}

/// What the loader needs to find the body in a row and to tell which row a body belongs to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MessageBodyLayout {
    /// The closures, by RVA (the order of `message_body_render`, `_2`, `_3`).
    pub closures: Vec<BodyClosure>,
    /// The body's render they all call first, an RVA (only reported).
    pub render: usize,
    /// The type name's RVA: the view element keeps `(pointer, length)` to it right after the
    /// value.
    pub name: usize,
    /// The type name's length.
    pub name_len: usize,
    /// The size of a `Lowered`, which its `Option` shares (the niche of its first byte, `0xff`
    /// for `None`).
    pub len: usize,
}

/// [`MessageBodyLayout`] (addresses as RVAs through `rva`).
///
/// The functions loading [`BODY`] are the view element's builder and its layout methods. The
/// builder moves the `Lowered` its second argument points at (a constant-length copy from that
/// argument, the value's size). The layout methods, and the functions they call, load the
/// vtables of the closures they hand GPUI: those of 8 bytes (a pointer) whose `call_mut` is
/// small and first calls the one function that two or more of them call first, the body's
/// render, are the closures.
pub fn message_body(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Found<MessageBodyLayout> {
    let image = ix.image;
    let mut loaders = Vec::new();
    let mut name = None;
    for hit in ix.text(BODY.as_bytes()) {
        for (site, _) in ix.loads_of(hit..hit + 1) {
            if let Some(func) = ix.function(site) {
                loaders.push(func);
                name = Some(hit);
            }
        }
    }
    let name = name.ok_or("the body's type name is not loaded")?;
    loaders.sort_by_key(|f| f.start);
    loaders.dedup_by_key(|f| f.start);

    // The value's size: the builder's copy of what its second argument points at.
    let arg = ix.isa.arg(1).ok_or("no second argument register")?;
    let mut lens = Vec::new();
    for func in &loaders {
        let steps = locate::seeded_steps(ix, func.steps(), &[(arg, 0)]);
        let regs = locate::regs_of(ix, &steps);
        lens.extend(
            locate::copies(ix, &steps, &regs)
                .into_iter()
                .filter(|copy| locate::arg_offset(copy.src) == Some(0) && LEN.contains(&copy.len))
                .map(|copy| copy.len),
        );
    }
    lens.sort_unstable();
    lens.dedup();
    let len = crate::one("the body's builder copy", &lens)?;

    // The closures' vtables, loaded by the layout methods or by what they call.
    let mut holders = loaders.clone();
    for func in &loaders {
        holders.extend(func.calls().into_iter().filter_map(|c| ix.func(c).ok()));
    }
    let mut candidates = Vec::new();
    for func in &holders {
        for vtable in func.loads() {
            let read = |at: usize| image.read_usize(vtable.checked_add(at)?);
            let (Some(8), Some(8), Some(call_mut)) = (read(8), read(16), read(32)) else {
                continue;
            };
            let Ok(closure) = ix.func(call_mut) else {
                continue;
            };
            if closure.size() >= SMALL {
                continue;
            }
            if let Some(&first) = closure.calls().first() {
                candidates.push((call_mut, first));
            }
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    let mut firsts: Vec<(usize, usize)> = Vec::new();
    for &(_, first) in &candidates {
        match firsts.iter_mut().find(|(f, _)| *f == first) {
            Some((_, n)) => *n += 1,
            None => firsts.push((first, 1)),
        }
    }
    let shared: Vec<usize> = firsts
        .iter()
        .filter(|&&(_, n)| n >= 2)
        .map(|&(f, _)| f)
        .collect();
    let render = crate::one("the body's render (the closures' first call)", &shared)?;
    let mut closures = Vec::new();
    for &(call_mut, _) in candidates.iter().filter(|&&(_, f)| f == render) {
        let closure = ix.func(call_mut)?;
        let steps = closure.steps();
        // A `RefCell` closure checks the borrow flag, the first word of what `env` points at,
        // before anything else is read through it.
        let flagged = steps.iter().take(12).any(|step| {
            matches!(
                step.op,
                Op::CmpMem {
                    offset: 0,
                    size: 8,
                    ..
                }
            )
        });
        // Each copies the value after its first byte (the `Option`'s tag) into its frame.
        let regs = locate::regs_of(ix, &steps);
        let copies_value = locate::copies(ix, &steps, &regs)
            .iter()
            .any(|copy| copy.len + 1 == len || copy.len == len);
        if !copies_value {
            continue;
        }
        closures.push(BodyClosure {
            rva: rva(call_mut),
            cell: if flagged { 8 } else { 0 },
        });
    }
    if closures.is_empty() || closures.len() > MOST {
        return Err(format!("body render closures: {closures:x?}"));
    }
    Ok(MessageBodyLayout {
        closures,
        render: rva(render),
        name: rva(name),
        name_len: BODY.len(),
        len,
    })
}

/// The table names of the closures, in [`MessageBodyLayout::closures`]' order.
pub const RENDERS: [&str; MOST] = [
    "message_body_render",
    "message_body_render_2",
    "message_body_render_3",
];
