//! The search box's menu, for BetterSearch's filters in it (P.75).
//!
//! The menu under Phoenix's search box is a list of groups of rows. One function builds the list
//! for the drawing, for the arrow keys and for Enter alike, one draws what a row shows, and one
//! turns the chosen row into what the box does next (search, or go on with another text). A
//! detour on each of the three gives the menu rows of its own (`hooks::search_menu`).
//!
//! * The drawing is the one function that loads the element id `search-popout-suggested-text`.
//!   Its only caller draws the row around it, and that one's only caller the menu.
//! * The list's builder is the only caller of the function that loads the history group's string
//!   key, and the menu calls it.
//! * The choice is the small function that asks for the filters' names, as both the drawing and
//!   the row around it do, and hands them to a function only it calls.

use crate::{
    Found,
    index::{Func, Index, Isa, Op},
};

/// The element id only the row's drawing loads.
const SUGGESTED: &[u8] = b"search-popout-suggested-text";
/// The string key of the history group's header.
const HISTORY: &[u8] = b"SEARCH_GROUP_HEADER_HISTORY";
/// The most bytes the choice has: it only passes the menu's state on.
const CHOICE: usize = 0x100;
/// The tags the rows the hook knows are told by: a history entry, and "More filters".
const ENTRY_TAG: u64 = 0x8000_0000_0000_0004;
const MORE_TAG: u64 = 0x8000_0000_0000_0002;

/// The functions of the search box's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SearchMenu {
    /// `rows(out, state, text, len) -> out`: the menu's groups of rows for the typed text.
    pub rows: usize,
    /// `draw(out, state, _, row, _, cx) -> out`: the nodes a row shows.
    pub draw: usize,
    /// `choose(out, state, row, text, len) -> out`: what choosing a row does.
    pub choose: usize,
    /// `free(nodes)`: drops the nodes left in a `vec::IntoIter`.
    pub free: usize,
}

/// Locates [`SearchMenu`].
pub fn search_menu(ix: &Index<'_>) -> Found<SearchMenu> {
    if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
        return Err("only Windows x86-64 is supported".to_owned());
    }
    let draw = ix.literal(SUGGESTED).one("search row drawing")?;
    let row = draw.callers().one("search row")?;
    let menu = row.callers().one("search menu")?;
    let groups = ix.literal(HISTORY).one("search groups")?;
    let rows = groups.callers().one("search rows")?;
    if !menu.calls().contains(&rows.start) {
        return Err("search rows: the menu does not ask for them".to_owned());
    }
    if !loads(&row, ENTRY_TAG) {
        return Err("search row: no history entry".to_owned());
    }
    let more = groups
        .calls()
        .into_iter()
        .filter_map(|callee| ix.function(callee))
        .any(|callee| loads(&callee, MORE_TAG));
    if !more {
        return Err("search groups: no \"More filters\"".to_owned());
    }
    let choose = choice(ix, &draw, &row)?;
    let free = node_drop(ix, [&draw, &row, &menu])?;
    for hooked in [rows.start, draw.start, choose] {
        crate::locate::entry_hookable(ix, hooked)?;
    }
    Ok(SearchMenu {
        rows: rows.start,
        draw: draw.start,
        choose,
        free,
    })
}

/// Whether `func` loads the constant `value`.
fn loads(func: &Func<'_>, value: u64) -> bool {
    func.flat_steps()
        .iter()
        .any(|step| matches!(step.op, Op::Imm { value: v, .. } if v == value))
}

/// The callees `funcs` have in common.
fn common(funcs: &[&Func<'_>]) -> Vec<usize> {
    let mut callees = funcs.first().map(|func| func.calls()).unwrap_or_default();
    callees.sort_unstable();
    callees.dedup();
    for func in funcs {
        let calls = func.calls();
        callees.retain(|callee| calls.contains(callee));
    }
    callees
}

/// The small function that, like `draw` and `row`, asks for the filters' names, and hands them to
/// a function that only it calls and that writes a filter's key as `draw` does.
fn choice(ix: &Index<'_>, draw: &Func<'_>, row: &Func<'_>) -> Found<usize> {
    let drawn = draw.calls();
    let mut found = Vec::new();
    for names in common(&[draw, row]) {
        let Some(names) = ix.function(names) else {
            continue;
        };
        let callers = names.callers();
        // The client's everyday helpers have hundreds of callers.
        if callers.len() > 32 {
            continue;
        }
        for caller in callers.iter().filter(|func| func.size() <= CHOICE) {
            let hands_on = caller.calls().into_iter().any(|callee| {
                callee != names.start
                    && ix.call_sites(callee).len() == 1
                    && ix.function(callee).is_some_and(|callee| {
                        callee.size() > CHOICE
                            && callee.calls().iter().any(|deeper| drawn.contains(deeper))
                    })
            });
            if hands_on {
                found.push(caller.start);
            }
        }
    }
    crate::only(found, "search choice")
}

/// What drops the nodes left over: the last call of the function that gives a node its children,
/// which all of `drawing` use. That one walks the nodes, so it calls one helper twice or more, and
/// what it ends with is small and used all over the client.
fn node_drop(ix: &Index<'_>, drawing: [&Func<'_>; 3]) -> Found<usize> {
    let mut found = Vec::new();
    for callee in common(&drawing) {
        let Some(children) = ix.function(callee) else {
            continue;
        };
        let calls = children.calls();
        let Some(&last) = calls.last() else {
            continue;
        };
        let walks = calls.len() >= 4
            && calls[..calls.len() - 1]
                .iter()
                .any(|a| calls.iter().filter(|b| a == *b).count() >= 2);
        let jumps_back = children
            .flat_steps()
            .iter()
            .any(|step| matches!(step.op, Op::Branch(to) if to < step.at && to >= children.start));
        let small = ix.function(last).is_some_and(|func| func.size() <= 0x70);
        if walks && jumps_back && small && ix.call_sites(last).len() > 20 {
            found.push(last);
        }
    }
    crate::only(found, "node drop")
}
