//! CopyUserURLs: "Copy User URL" in a user's context menu (Vencord: CopyUserURLs).
//!
//! Ported from Vencord `src/plugins/copyUserURLs/index.tsx` (GPL-3.0-or-later, Copyright (c) 2023
//! Vendicated and contributors; author castdrian). Vencord adds one item to the user context menu
//! that copies `<https://discord.com/users/{id}>`, the angle brackets included (so a pasted link
//! shows no embed). No settings.
//!
//! Here the entry is in Phoenix's user menu (task 2.3.11): a name in chat, the member list or a
//! DM (task 2.4.14). The text goes to the clipboard through [`crate::outside`]; where there is no
//! clipboard (through the proxy) it is shown as a notification instead.

use crate::outside;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Plugin, UiEvent, Verdict,
};

const PLUGIN_ID: &str = "copy_user_urls";
/// The menu entry (Vencord's item id is `vc-copy-user-url`).
const MENU_COPY: &str = "copy_user_url";

/// What "Copy User URL" copies for `user`.
pub fn user_url(user: u64) -> String {
    format!("<https://discord.com/users/{user}>")
}

pub struct CopyUserUrls {
    manifest: Manifest,
}

impl CopyUserUrls {
    pub fn new() -> CopyUserUrls {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "CopyUserURLs",
            env!("CARGO_PKG_VERSION"),
            "Adds a 'Copy User URL' option to the user context menu.",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["castdrian".into()];
        m.vencord = Some("CopyUserURLs".into());
        m.menu = vec![
            MenuEntry::new(MENU_COPY, "menu-copy-user-url")
                .with_icon("Link")
                .in_menu(MenuKind::User),
        ];
        CopyUserUrls { manifest: m }
    }
}

impl Default for CopyUserUrls {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CopyUserUrls {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Ui { name } if *name == "user_menu_action")
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Ui(UiEvent::UserMenuAction {
            entry: MENU_COPY,
            user_id,
            ..
        }) = event
        {
            let title = host.t("menu-copy-user-url", &[]);
            let copied = outside::copy_or_tell(host, &title, &user_url(user_id));
            // Said in the log, so a click that copies nothing can be told from one that never came.
            host.log(&format!(
                "user {user_id}: {}",
                if copied { "copied" } else { "not copied" }
            ));
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Rec;

    #[test]
    fn the_entry_is_in_the_user_menu() {
        let p = CopyUserUrls::new();
        let m = p.manifest();
        assert_eq!(m.menu.len(), 1);
        assert_eq!(
            (m.menu[0].id.as_str(), m.menu[0].menu),
            (MENU_COPY, MenuKind::User)
        );
        assert!(p.wants(&EventKind::Ui {
            name: "user_menu_action"
        }));
        assert!(!p.wants(&EventKind::Ui {
            name: "menu_action"
        }));
    }

    #[test]
    fn a_click_gives_the_users_link_in_angle_brackets() {
        assert_eq!(
            user_url(343383572805058560),
            "<https://discord.com/users/343383572805058560>"
        );
        let p = CopyUserUrls::new();
        let mut host = Rec::default();
        p.on_event(
            &mut host,
            Event::Ui(UiEvent::UserMenuAction {
                entry: MENU_COPY,
                user_id: 343383572805058560,
                guild_id: Some(1),
                channel_id: None,
            }),
        );
        // No clipboard in tests: the link is shown instead.
        assert_eq!(
            host.notes,
            [(
                "Copy User URL".to_string(),
                "<https://discord.com/users/343383572805058560>".to_string()
            )]
        );
        // The log says what the click did, so a silent one can be told from none.
        assert_eq!(host.logs.len(), 2);
        assert!(host.logs[1].ends_with("not copied"), "{:?}", host.logs);
        // Another plugin's entry is not this one's.
        p.on_event(
            &mut host,
            Event::Ui(UiEvent::UserMenuAction {
                entry: "view_raw_user",
                user_id: 1,
                guild_id: None,
                channel_id: None,
            }),
        );
        assert_eq!(host.notes.len(), 1);
    }
}
