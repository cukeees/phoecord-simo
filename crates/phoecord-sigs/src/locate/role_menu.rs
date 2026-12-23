//! The client's role menus, for BetterRoleContext's entries in them.
//!
//! * A role pill of a profile: the right click's listener is the one function that loads the
//!   menu's id `pb-role-menu-`. It has one function build "Copy Role ID" for the role, puts that
//!   entry into a `Vec`, and hands it to the function that opens the menu, which nothing else
//!   calls.
//! * A role mention in the chat: one function builds the whole menu, the only one that loads the
//!   string key of "Open in Server Settings". The function that makes that entry loads the
//!   vtable of its click, a closure of the server's and the role's id.
//! * That click is made for the client's `Workspace`. The client updates one by its type's name:
//!   the function called with that name is `App::update_entity`, and the closure it is given
//!   compares the state's type with the workspace's `TypeId`, a constant of the image.

use crate::{
    Found,
    index::{Func, Index, Isa, Native, Op},
};

/// The element id only the pill's listener loads.
const PILL: &[u8] = b"pb-role-menu-";
/// The string key of "Copy Role ID".
const COPY_ID: &[u8] = b"COPY_ID_ROLE";
/// The string key only the mention's menu loads.
const SETTINGS: &[u8] = b"ROLE_MENTION_OPEN_IN_SERVER_SETTINGS";

/// The type name of the view the click of that entry is made for.
const WORKSPACE: &[u8] = b"discord_desktop_workspace::workspace::Workspace";

/// The functions of the client's role menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RoleMenus {
    /// `copy_id(out, role) -> out`: the pill's "Copy Role ID".
    pub copy_id: usize,
    /// `open(window, id, x, y, entries, cx)`: opens the pill's menu.
    pub open: usize,
    /// `mention(out, flag, server, role, ..) -> out`: the entries of a role mention's menu.
    pub mention: usize,
    /// The vtable of the click that opens a role in the server's settings.
    pub settings: usize,
    /// The view that click is made for.
    #[serde(default)]
    pub workspace: Option<Workspace>,
}

/// How the client updates its `Workspace`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Workspace {
    /// `update(app, entity, name, len, f, vtable)`: `App::update_entity`.
    pub update: usize,
    /// The workspace's `TypeId`.
    pub type_id: usize,
}

/// Locates [`RoleMenus`].
pub fn role_menus(ix: &Index<'_>) -> Found<RoleMenus> {
    if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
        return Err("only Windows x86-64 is supported".to_owned());
    }
    let pill = ix.literal(PILL).one("role pill menu")?;
    let copies: Vec<usize> = ix.literal(COPY_ID).iter().map(|func| func.start).collect();
    let calls = pill.calls_at();
    let copy_id = crate::only(
        calls
            .iter()
            .filter(|(_, callee)| copies.contains(callee))
            .map(|&(_, callee)| callee)
            .collect(),
        "role pill's Copy Role ID",
    )?;
    let open = crate::only(
        calls
            .iter()
            .skip_while(|&&(_, callee)| callee != copy_id)
            .skip(1)
            .filter(|&&(_, callee)| ix.call_sites(callee).len() == 1)
            .map(|&(_, callee)| callee)
            .collect(),
        "role pill menu's opening",
    )?;
    let mention = ix.literal(SETTINGS).one("role mention menu")?;
    if !mention.calls().iter().any(|callee| copies.contains(callee)) {
        return Err("role mention menu: no Copy Role ID".to_owned());
    }
    let settings = settings_click(ix, &mention)?;
    for hooked in [copy_id, open, mention.start] {
        crate::locate::entry_hookable(ix, hooked)?;
    }
    Ok(RoleMenus {
        copy_id,
        open,
        mention: mention.start,
        settings,
        workspace: workspace(ix),
    })
}

/// Locates [`Workspace`]; `None` unless every update of one agrees.
fn workspace(ix: &Index<'_>) -> Option<Workspace> {
    let name_len = ix.isa.arg(3)?;
    let mut found: Vec<(usize, usize)> = Vec::new();
    for hit in ix.text(WORKSPACE) {
        for (site, _) in ix.loads_of(hit..hit + 1) {
            let Some(func) = ix.function(site) else {
                continue;
            };
            let steps = func.steps();
            let Some(at) = steps.iter().position(|step| step.at == site) else {
                continue;
            };
            let near = &steps[at..steps.len().min(at + 6)];
            let named = near.iter().any(|step| {
                matches!(step.op, Op::Imm { reg, value }
                    if reg == name_len && value == WORKSPACE.len() as u64)
            });
            let update = near.iter().find_map(|step| match step.op {
                Op::Call(target) => Some(target),
                _ => None,
            });
            let kind = steps[at.saturating_sub(6)..at].iter().find_map(|step| {
                let Op::Addr { target, .. } = step.op else {
                    return None;
                };
                compared_type(ix, &ix.function(closure(ix, target)?)?)
            });
            if let (true, Some(update), Some(kind)) = (named, update, kind) {
                found.push((update, kind));
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    match found[..] {
        [(update, type_id)] => Some(Workspace { update, type_id }),
        _ => None,
    }
}

/// The function of the `FnMut` closure whose vtable is at `at`: no drop, a size, an alignment of
/// 8, then the one function for both ways to call it.
fn closure(ix: &Index<'_>, at: usize) -> Option<usize> {
    let word = |n: usize| ix.image.read_usize(at + 8 * n);
    let call = word(3)?;
    (word(0) == Some(0)
        && word(2) == Some(8)
        && word(4) == Some(call)
        && ix.image.is_function(call))
    .then_some(call)
}

/// The one 16-byte constant `func` compares with (`pcmpeqb xmm, [rip+..]`).
fn compared_type(ix: &Index<'_>, func: &Func<'_>) -> Option<usize> {
    use iced_x86::{Decoder, DecoderOptions, Mnemonic};
    let mut found: Vec<usize> = func
        .steps()
        .iter()
        .filter(|step| matches!(step.native, Native::X86(Mnemonic::Pcmpeqb)))
        .filter_map(|step| {
            let code = ix.image.read(step.at, usize::from(step.len))?;
            let insn = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
            insn.is_ip_rel_memory_operand()
                .then(|| insn.ip_rel_memory_address() as usize)
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    match found[..] {
        [one] => Some(one),
        _ => None,
    }
}

/// The vtable of the click of the entry a function only `mention` calls makes.
fn settings_click(ix: &Index<'_>, mention: &Func<'_>) -> Found<usize> {
    let mut found: Vec<usize> = mention
        .calls()
        .into_iter()
        .filter(|&callee| ix.call_sites(callee).len() == 1)
        .filter_map(|callee| ix.function(callee))
        .flat_map(|func| func.loads())
        .filter(|&at| is_click(ix, at))
        .collect();
    found.sort_unstable();
    found.dedup();
    crate::only(found, "role settings click")
}

/// Whether the vtable of a `Fn` closure of two words with nothing to drop is at `at`: no drop,
/// its size and alignment, then the one function for all three ways to call it.
fn is_click(ix: &Index<'_>, at: usize) -> bool {
    let word = |n: usize| ix.image.read_usize(at + 8 * n);
    let Some(call) = word(3) else {
        return false;
    };
    word(0) == Some(0)
        && word(1) == Some(16)
        && word(2) == Some(8)
        && word(4) == Some(call)
        && word(5) == Some(call)
        && ix.image.is_function(call)
}
