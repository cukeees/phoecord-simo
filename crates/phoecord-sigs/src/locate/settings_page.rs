//! What PhoeCord's native settings page calls besides the element builders: the user settings
//! section's render (the hook) and the client's switch row, its label setter and its
//! `into_any_element` (`phoecord-loader`'s `locators::settings_page`, whose masked AOBs miss on
//! Discord 2.0.x). On 0.1.0.2498 each equals that locator's result.

use crate::{
    Found,
    index::{Index, Op},
    locate::{fields, gpui, gpui_layout, settings},
};

/// The functions, as addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SettingsPageFns {
    /// The user settings section's render.
    pub render: usize,
    /// `Switch::new(out, id_ptr, id_len, checked)`.
    pub switch_row: usize,
    /// The setter that drops the row's old label and takes a new `SharedString`: the one function
    /// that reads the label's tag byte from the row in its second argument, among the callees of
    /// `Switch::label` (which takes the row by value). On Canary 2.0.101441 and Stable
    /// 2.0.101652 there is no such wrapper, and the function the section calls is the setter.
    pub switch_label: usize,
    /// `<Switch as IntoElement>::into_any_element(out, row)`.
    pub switch_into_any: usize,
}

/// How many steps of the setter's head are looked at for the label read.
const HEAD: usize = 24;

/// Locates [`SettingsPageFns`].
pub fn settings_page(ix: &Index<'_>) -> Found<SettingsPageFns> {
    let render = settings::settings_section(ix)?.func;
    let builders = gpui::gpui(ix)?;
    let label_at = gpui_layout::gpui_layouts(ix, &builders)?.switch.label;
    // The row comes after the output: in the second argument, or in arm64's first (`x8` holds the
    // output).
    let row = ix
        .isa
        .slot_arg(0)
        .ok_or("ISA has no second argument register")?;
    let sets_label = |setter: usize| {
        ix.func(setter).is_ok_and(|func| {
            let steps = func.flat_steps();
            let head = &steps[..steps.len().min(HEAD)];
            let mut reads = false;
            // A copy of the row counts: macOS 2.0.101321 reads the tag with
            // `ldrb w8, [x23, #0x98]!` after `mov x23, x0`.
            crate::index::flow::follow(ix.isa, head, row, |step, holds| {
                let read = match step.op {
                    Op::Load {
                        base,
                        offset,
                        size: 1,
                        ..
                    } => Some((base, offset)),
                    Op::Other => byte_load_arm64(ix, step.at),
                    _ => None,
                };
                reads |= read.is_some_and(|(base, offset)| {
                    holds(base) && usize::try_from(offset).ok() == Some(label_at)
                });
            });
            reads
        })
    };
    let mut setters = ix
        .func(builders.switch_label)?
        .calls()
        .into_iter()
        .filter(|&callee| sets_label(callee))
        .collect::<Vec<_>>();
    if setters.is_empty() && sets_label(builders.switch_label) {
        setters.push(builders.switch_label);
    }
    setters.sort_unstable();
    setters.dedup();
    let switch_label = crate::one("switch row label setter", &setters)?;
    let (switch_into_any, _) = fields::into_any(ix, "Switch")?;
    Ok(SettingsPageFns {
        render,
        switch_row: builders.switch_new,
        switch_label,
        switch_into_any,
    })
}

/// `(base, offset)` of an arm64 `ldrb` the index leaves as [`Op::Other`]: unscaled (`ldurb`) or
/// pre-indexed (`ldrb wN, [xM, #imm]!`), whose access is at the offset.
fn byte_load_arm64(ix: &Index<'_>, at: usize) -> Option<(crate::index::Reg, isize)> {
    if ix.isa != crate::index::Isa::Aarch64 {
        return None;
    }
    let &[a, b, c, d] = ix.image.read(at, 4)? else {
        return None;
    };
    let word = u32::from_le_bytes([a, b, c, d]);
    // `ldurb` (`..00`) or pre-index (`..11`) in bits 10-11.
    if word & 0xFFE0_0C00 != 0x3840_0000 && word & 0xFFE0_0C00 != 0x3840_0C00 {
        return None;
    }
    let imm9 = ((((word >> 12) & 0x1FF) as i32) << 23 >> 23) as isize;
    Some((((word >> 5) & 0x1F) as crate::index::Reg, imm9))
}
