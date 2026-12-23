//! What RoleColorEverywhere's `memberList` hooks (P.57): the builder of a role group's header in
//! the member list on Discord 2.0.x, where the list is a tree of UI nodes. Read on Stable
//! 2.0.101321 (offline):
//!
//! - **the item builder** turns one list item into its host element and formats the host's id:
//!   `member-group-host-{}-{}` for a group, `member-placeholder-host-{}-{}` for a placeholder and
//!   `member-row-host-{}-{}` for a member. It is the one function loading the group template;
//! - **the header builder** is the callee the group branch calls with the group's key
//!   (the first two arguments: a pointer to the role's id in decimal and its length) and its member count
//!   (the fourth). It formats the header's accessibility label (`CHANNEL_MEMBERS_A11Y_LABEL`,
//!   `{title}, {count, plural, one {# member} other {# members}}`), and reads the header text's
//!   colour from the client's palette (`channels-default`) while it builds, into a stack slot it
//!   hands to the style call: so the colour is captured at build time.
//!
//! All addresses are image addresses; [`crate::targets::Targets`] turns them into RVAs.

use crate::{
    Found,
    index::{Func, Index, Isa, Op},
    locate::stack_arity,
};

/// The group template the item builder formats the host's id with.
const GROUP_HOST: &[u8] = b"member-group-host-{}-{}";
/// The header's label key, loaded by the header builder.
const LABEL: &[u8] = b"CHANNEL_MEMBERS_A11Y_LABEL";

/// How many call sites the theme lookup has at least (it is called wherever a view reads a colour:
/// 5234 on 2.0.101321).
const THEME_CALLERS: usize = 500;

/// Where the palette keeps `channels-default`, the header text's colour: four bytes a colour at
/// the token's index in the palette (`phoecord-loader`'s `theme::tokens`, index 127). The
/// builder reads it with a 4-byte load at this offset from the palette's base.
pub const CHANNELS_DEFAULT_AT: isize = 0x1fc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MemberHeader {
    /// The list item builder.
    pub items: usize,
    /// `header(first, second, item_tail, count, ..stack) -> element`: the role group's header.
    pub builder: usize,
    /// Integer arguments the header builder takes, from the highest stack slot it reads.
    pub args: usize,
    /// `theme(cx) -> &Theme`: the builder's first call, with its last argument (the context) and
    /// before anything else: the lookup of the theme whose palette the header text's colour is
    /// read from (it has thousands of callers).
    pub theme: usize,
}

/// The header builder, with the item builder it is called from.
///
/// x86-64 Windows only: the arguments are read as Win64 passes them.
pub fn member_header(ix: &Index<'_>) -> Found<MemberHeader> {
    if ix.isa != (Isa::X86_64 { win64: true }) {
        return Err("read on Windows x86-64 only".into());
    }
    let items = ix
        .literal(GROUP_HOST)
        .one("member list item builder (member-group-host-{}-{})")?;
    let builder = header_builder(ix, &items)?;
    let func = ix.func(builder)?;
    let reads_palette = func.steps().iter().any(|s| {
        matches!(
            s.op,
            Op::Load {
                offset: CHANNELS_DEFAULT_AT,
                size: 4,
                ..
            }
        )
    });
    if !reads_palette {
        return Err(format!(
            "the header builder {builder:#x} does not read a colour at palette +{CHANNELS_DEFAULT_AT:#x}"
        ));
    }
    let args = stack_arity(ix, &func)
        .ok_or_else(|| format!("the header builder {builder:#x} reads no stack argument"))?;
    let theme = func
        .calls()
        .first()
        .copied()
        .ok_or_else(|| format!("the header builder {builder:#x} calls nothing"))?;
    let callers = ix.call_sites(theme).len();
    if callers < THEME_CALLERS {
        return Err(format!(
            "the header builder's first callee {theme:#x} has {callers} callers, not a theme lookup"
        ));
    }
    Ok(MemberHeader {
        items: items.start,
        builder,
        args,
        theme,
    })
}

/// The one callee of `items` that formats the members label.
fn header_builder(ix: &Index<'_>, items: &Func<'_>) -> Found<usize> {
    let labelled = ix.literal(LABEL);
    let mut found: Vec<usize> = items
        .calls()
        .into_iter()
        .filter(|&callee| labelled.iter().any(|f| f.start == callee))
        .collect();
    found.sort_unstable();
    found.dedup();
    match found.as_slice() {
        [one] => Ok(*one),
        [] => Err("the item builder calls nothing that formats the members label".into()),
        many => Err(format!(
            "the item builder calls {} functions formatting the members label: {many:#x?}",
            many.len()
        )),
    }
}
