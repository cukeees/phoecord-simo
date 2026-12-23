//! Where PhoeCord's entries go in a finished user menu (grow mode, [`super::grow`]), as Vencord's
//! patches place them: PermissionsViewer's entry under "Roles", ViewIcons' and ReviewDB's in a
//! section of their own at the end. Everything else stays right after the menu's anchor.
//!
//! [`arrange`] is pure: it says in which order the menu's own records, PhoeCord's and the
//! separators between sections come; [`super::grow`] moves the records so.

use phoecord_plugins::{message_logger, permissions_viewer, review_db, view_icons};

/// Where one of PhoeCord's rows goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Right after the menu's anchor ("Add Note").
    Anchor,
    /// Under "Roles"; where the menu has none, a section of its own before the last one.
    Roles,
    /// The section at the end of the menu, the lowest number first.
    End(u8),
}

/// Where `plugin`'s `entry` goes in a user menu.
pub fn place_of(plugin: &str, entry: &str) -> Place {
    match (plugin, entry) {
        (permissions_viewer::PLUGIN_ID, _) => Place::Roles,
        (view_icons::PLUGIN_ID, view_icons::MENU_AVATAR) => Place::End(0),
        (view_icons::PLUGIN_ID, view_icons::MENU_SERVER_AVATAR) => Place::End(1),
        (view_icons::PLUGIN_ID, view_icons::MENU_DECORATION) => Place::End(2),
        (review_db::PLUGIN_ID, _) => Place::End(3),
        (message_logger::PLUGIN_ID, _) => Place::End(4),
        _ => Place::Anchor,
    }
}

/// What one of the menu's own records is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Native {
    /// The line between two sections.
    Separator,
    /// A row that opens a submenu.
    Submenu,
    Entry,
}

/// One record of the arranged menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The menu's own record of this index.
    Native(usize),
    /// PhoeCord's row of this index.
    Own(usize),
    /// A new separator.
    Separator,
}

/// The menu with PhoeCord's rows (`own`, where each goes) in their places. `anchor` is the index
/// of the anchor in `native`. "Roles" is told by its shape, not its name (which is translated):
/// after the anchor, the first section that is one submenu row alone.
pub fn arrange(native: &[Native], anchor: usize, own: &[Place]) -> Vec<Step> {
    // The first record and the length of each section.
    let mut sections: Vec<(usize, usize)> = Vec::new();
    let mut open = false;
    for (i, n) in native.iter().enumerate() {
        match (n, open) {
            (Native::Separator, _) => open = false,
            (_, false) => {
                sections.push((i, 1));
                open = true;
            }
            (_, true) => {
                if let Some(last) = sections.last_mut() {
                    last.1 += 1;
                }
            }
        }
    }
    let roles = sections
        .iter()
        .find(|&&(at, len)| at > anchor && len == 1 && native[at] == Native::Submenu)
        .map(|&(at, _)| at);
    let last = sections.last().map(|&(at, _)| at).filter(|&at| at > anchor);
    let at_place = |place: Place| {
        own.iter()
            .enumerate()
            .filter(move |(_, p)| **p == place)
            .map(|(k, _)| Step::Own(k))
    };
    let has_roles = own.contains(&Place::Roles);
    let mut out = Vec::with_capacity(native.len() + own.len() + 2);
    for i in 0..native.len() {
        if has_roles && roles.is_none() && last == Some(i) {
            out.extend(at_place(Place::Roles));
            out.push(Step::Separator);
        }
        out.push(Step::Native(i));
        if i == anchor {
            out.extend(at_place(Place::Anchor));
            if roles.is_none() && last.is_none() {
                out.extend(at_place(Place::Roles));
            }
        }
        if roles == Some(i) {
            out.extend(at_place(Place::Roles));
        }
    }
    let mut end: Vec<(u8, usize)> = own
        .iter()
        .enumerate()
        .filter_map(|(k, p)| match p {
            Place::End(rank) => Some((*rank, k)),
            _ => None,
        })
        .collect();
    end.sort_unstable();
    if !end.is_empty() {
        if native.last() != Some(&Native::Separator) {
            out.push(Step::Separator);
        }
        out.extend(end.into_iter().map(|(_, k)| Step::Own(k)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A menu as text: `-` a separator, `>` a submenu row, anything else an entry.
    fn native(menu: &[&str]) -> Vec<Native> {
        menu.iter()
            .map(|r| match *r {
                "-" => Native::Separator,
                r if r.ends_with('>') => Native::Submenu,
                _ => Native::Entry,
            })
            .collect()
    }

    fn text(menu: &[&str], own: &[(&str, &str)]) -> Vec<String> {
        let places: Vec<Place> = own.iter().map(|(p, e)| place_of(p, e)).collect();
        let anchor = menu.iter().position(|r| *r == "note").unwrap();
        arrange(&native(menu), anchor, &places)
            .into_iter()
            .map(|s| match s {
                Step::Native(i) => menu[i].to_string(),
                Step::Own(k) => own[k].1.to_string(),
                Step::Separator => "-".into(),
            })
            .collect()
    }

    const OWN: &[(&str, &str)] = &[
        ("message_logger", message_logger::MENU_CLEAR_DELETED),
        ("review_db", review_db::MENU_REVIEWS),
        ("view_icons", view_icons::MENU_AVATAR),
        ("view_icons", view_icons::MENU_DECORATION),
        ("permissions_viewer", permissions_viewer::MENU_USER),
        ("timezone_db", "time"),
    ];

    #[test]
    fn a_server_members_menu_is_ordered_as_vencords() {
        // Stable 2.0.101989, a member's menu in chat.
        let menu = [
            "profile", "mention", "message", "note", "-", "nickname", "apps>", "invite>", "add",
            "ignore", "block", "-", "roles>", "-", "mod view", "timeout", "kick", "ban", "-",
            "copy id",
        ];
        assert_eq!(
            text(&menu, OWN),
            [
                "profile",
                "mention",
                "message",
                "note",
                "time",
                "-",
                "nickname",
                "apps>",
                "invite>",
                "add",
                "ignore",
                "block",
                "-",
                "roles>",
                "user_permissions",
                "-",
                "mod view",
                "timeout",
                "kick",
                "ban",
                "-",
                "copy id",
                "-",
                "view_avatar",
                "view_avatar_decoration",
                "view_reviews",
                "clear_deleted_messages",
            ]
        );
    }

    #[test]
    fn without_roles_the_permissions_are_a_section_before_the_last() {
        let menu = ["profile", "note", "-", "block", "-", "copy id"];
        let own = [("permissions_viewer", permissions_viewer::MENU_USER)];
        assert_eq!(
            text(&menu, &own),
            [
                "profile",
                "note",
                "-",
                "block",
                "-",
                "user_permissions",
                "-",
                "copy id"
            ]
        );
        // A menu of one section: with the other entries, after the anchor.
        assert_eq!(
            text(&["profile", "note"], &own),
            ["profile", "note", "user_permissions"]
        );
    }

    #[test]
    fn nothing_of_the_menu_is_lost_and_no_line_is_doubled() {
        let menu = ["-", "profile", "note", "-", "roles>", "-", "copy id", "-"];
        let places: Vec<Place> = OWN.iter().map(|(p, e)| place_of(p, e)).collect();
        let steps = arrange(&native(&menu), 2, &places);
        let natives: Vec<usize> = steps
            .iter()
            .filter_map(|s| match s {
                Step::Native(i) => Some(*i),
                _ => None,
            })
            .collect();
        assert_eq!(natives, (0..menu.len()).collect::<Vec<_>>());
        for k in 0..OWN.len() {
            assert_eq!(steps.iter().filter(|s| **s == Step::Own(k)).count(), 1);
        }
        assert!(
            !steps.contains(&Step::Separator),
            "the menu's own last line does"
        );
        // Nothing of PhoeCord's: the menu as it was.
        assert_eq!(
            arrange(&native(&menu), 2, &[]).len(),
            menu.len(),
            "unchanged"
        );
    }
}
