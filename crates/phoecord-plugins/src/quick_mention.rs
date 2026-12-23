//! QuickMention: mention a message's author from the message (Vencord: QuickMention).
//!
//! Ported from Vencord `src/plugins/quickMention/index.tsx` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; author kemo). Vencord adds a button to a message's hover bar that
//! puts `<@author> ` in the chat input, and leaves it out in a server channel where the user may
//! not send messages.
//!
//! Here (task P.42) Phoenix's hover bar takes no buttons of a plugin's, so it is an entry of the
//! message menu, "Quick Mention". It asks Discord for the message (the menu gives its id only),
//! and puts `<@author> ` in the message box the way GifPaste does: on the clipboard, then Ctrl+V
//! to the client once the menu has closed (`outside::paste`). The mention stays on the clipboard.
//! On the proxy transport the plugins run in `phoecord.exe`, which pastes into the client's
//! window (its process id comes with the loader's `hello`). Where that cannot be done (the client
//! is not in front) the mention is copied and a notification says to paste it. Not ported:
//! leaving the entry out where the user may not send (the client refuses the send there anyway).

use crate::copy_file_contents::fetch_message;
use crate::outside;
use phoecord_core::{Event, EventKind, Host, Manifest, MenuEntry, Plugin, UiEvent, Verdict};

const PLUGIN_ID: &str = "quick_mention";
/// The message menu entry.
const MENU_MENTION: &str = "quick_mention";

/// What goes in the message box for `author`: the mention and a space, as Vencord's.
pub fn mention(author: u64) -> String {
    format!("<@{author}> ")
}

pub struct QuickMention {
    manifest: Manifest,
}

impl QuickMention {
    pub fn new() -> QuickMention {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "QuickMention",
            env!("CARGO_PKG_VERSION"),
            "Mention a message's author from its menu",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["kemo".into()];
        m.vencord = Some("QuickMention".into());
        m.menu = vec![MenuEntry::new(MENU_MENTION, "menu-quick-mention").with_icon("UserCircle")];
        QuickMention { manifest: m }
    }

    fn tell(host: &mut dyn Host, key: &str, args: &[(&str, &str)]) {
        let title = host.t("menu-quick-mention", &[]);
        let body = host.t(key, args);
        host.notify(&title, &body);
    }

    fn menu(&self, host: &mut dyn Host, channel: u64, id: u64) {
        let Some(author) =
            fetch_message(host, channel, id).and_then(|m| m.id_at(&["author", "id"]))
        else {
            Self::tell(host, "quick-mention-no-message", &[]);
            return;
        };
        let text = mention(author);
        if outside::paste(&text) {
            return;
        }
        let title = host.t("menu-quick-mention", &[]);
        if outside::copy_or_tell(host, &title, &text) {
            Self::tell(host, "quick-mention-copied", &[]);
        }
    }
}

impl Default for QuickMention {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for QuickMention {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Ui { name } if *name == "menu_action")
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Ui(UiEvent::MenuAction {
            entry: MENU_MENTION,
            channel_id,
            message_id,
        }) = event
        {
            self.menu(host, channel_id, message_id);
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_core::plugin::HostResponse;

    const CH: u64 = 1_300_000_000_000_000_001;
    const MSG: u64 = 1_300_000_000_000_000_002;
    const ANN: u64 = 168_290_535_847_493_632;

    fn click(host: &mut Rec) {
        QuickMention::new().on_event(
            host,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_MENTION,
                channel_id: CH,
                message_id: MSG,
            }),
        );
    }

    #[test]
    fn the_mention_is_the_authors_with_a_space() {
        assert_eq!(mention(ANN), format!("<@{ANN}> "));
    }

    fn route() -> String {
        format!("GET /channels/{CH}/messages?limit=1&around={MSG}")
    }

    #[test]
    fn a_click_asks_for_the_message_and_hands_out_its_authors_mention() {
        let mut h = Rec::default();
        let mut page = HostResponse::new(200);
        page.body = Some(j(&format!(
            r#"[{{"id":"{MSG}","author":{{"id":"{ANN}","username":"ann"}}}}]"#
        )));
        h.rest_answers.insert(route(), page);
        click(&mut h);
        assert_eq!(h.rest_calls, [(route(), None)]);
        // No paster and no clipboard in tests: the mention is shown, to be copied by hand.
        assert!(
            h.notes.iter().any(|(_, body)| body == &mention(ANN)),
            "{:?}",
            h.notes
        );
    }

    #[test]
    fn a_message_that_cannot_be_read_says_so() {
        // No answer: the test host says 404.
        let mut h = Rec::default();
        click(&mut h);
        assert_eq!(h.notes.len(), 1);
        assert!(!h.notes[0].1.contains("<@"));
    }
}
