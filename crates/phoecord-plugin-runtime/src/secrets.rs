//! The user's session secrets in what a WASM plugin sees. A plugin acts as the user only through
//! `Host::rest`, never with the token itself, but Discord's own traffic carries it: `IDENTIFY` and
//! `RESUME` (`d.token`), a sign-in and its answer, `READY`'s `auth_token`. [`hide`] puts a
//! stand-in for each such value into the event before a guest gets it, and [`restore`] puts the
//! value back into the payload the guest answers with, under a key of the same kind only, so a
//! guest cannot have it sent somewhere else (into a status text, say).

use crate::wasm::wit;

/// Keys whose text is a secret.
const KEYS: &[&str] = &[
    "token",
    "auth_token",
    "access_token",
    "refresh_token",
    "analytics_token",
    "handoff_token",
    "ticket",
    "password",
    "new_password",
];

/// What stands for the `n`th hidden value of an event.
fn stand_in(n: usize) -> String {
    format!("<hidden by PhoeCord:{n}>")
}

/// The nodes of `tree` that are the value of a [`KEYS`] key.
fn values(tree: &wit::Tree) -> Vec<usize> {
    let secret = |k: u32| match tree.nodes.get(k as usize) {
        Some(wit::Node::String(s) | wit::Node::Atom(s)) => KEYS.contains(&s.as_str()),
        Some(wit::Node::Bin(b)) => KEYS.iter().any(|k| k.as_bytes() == b.as_slice()),
        _ => false,
    };
    tree.nodes
        .iter()
        .filter_map(|n| match n {
            wit::Node::Map(pairs) => Some(pairs),
            _ => None,
        })
        .flatten()
        .filter(|(k, _)| secret(*k))
        .map(|(_, v)| *v as usize)
        .collect()
}

/// Replaces every secret text of `tree` by a stand-in; the values, for [`restore`].
pub(crate) fn hide(tree: &mut wit::Tree) -> Vec<wit::Node> {
    let mut hidden = Vec::new();
    for v in values(tree) {
        let Some(node) = tree.nodes.get_mut(v) else {
            continue;
        };
        if matches!(
            node,
            wit::Node::String(_) | wit::Node::Atom(_) | wit::Node::Bin(_) | wit::Node::Charlist(_)
        ) {
            let stand_in = wit::Node::String(stand_in(hidden.len()));
            hidden.push(std::mem::replace(node, stand_in));
        }
    }
    hidden
}

/// Puts the values [`hide`] took out back into a guest's answer.
pub(crate) fn restore(tree: &mut wit::Tree, hidden: &[wit::Node]) {
    if hidden.is_empty() {
        return;
    }
    for v in values(tree) {
        let Some(node) = tree.nodes.get_mut(v) else {
            continue;
        };
        if let wit::Node::String(s) = node
            && let Some(n) = (0..hidden.len()).find(|n| *s == stand_in(*n))
        {
            *node = hidden[n].clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasm::{tree_to_val, val_to_tree};
    use phoecord_core::Val;

    fn map(pairs: &[(&str, Val)]) -> Val {
        let mut m = Val::map();
        for (k, v) in pairs {
            m.set(k, v.clone());
        }
        m
    }

    fn text(s: &str) -> Val {
        Val::Str(s.into())
    }

    #[test]
    fn secrets_are_hidden_and_come_back_in_place_only() {
        let account = map(&[("access_token", text("s2")), ("token", Val::Null)]);
        let ready = map(&[
            ("t", text("READY")),
            (
                "d",
                map(&[
                    ("auth_token", text("s1")),
                    ("connected_accounts", Val::List(vec![account])),
                ]),
            ),
        ]);
        let mut tree = val_to_tree(&ready);
        let hidden = hide(&mut tree);
        let seen = format!("{:?}", tree_to_val(&tree).unwrap());
        assert!(!seen.contains("s1") && !seen.contains("s2"), "{seen}");
        assert_eq!(hidden.len(), 2, "null stays null");
        // An untouched echo is the original again.
        restore(&mut tree, &hidden);
        assert_eq!(tree_to_val(&tree).unwrap(), ready);

        // Moved under another key it stays a stand-in.
        let mut moved = val_to_tree(&map(&[
            ("token", text(&stand_in(0))),
            ("status", text(&stand_in(0))),
        ]));
        restore(&mut moved, &hidden);
        let moved = tree_to_val(&moved).unwrap();
        assert_eq!(moved.str_at(&["token"]), Some("s1"));
        assert_eq!(moved.str_at(&["status"]), Some(stand_in(0).as_str()));
    }
}
