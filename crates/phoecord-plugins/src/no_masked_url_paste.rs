//! NoMaskedUrlPaste: a link pasted over selected text in the message box goes in as the plain
//! link, not as a masked link `[selected text](link)` (Vencord: NoMaskedUrlPaste, P.37).
//!
//! Ported from Vencord `src/plugins/noMaskedUrlPaste/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author CatNoir). Vencord's one patch turns off the branch of
//! the composer's paste handler that wraps the selection in a masked link when text is selected
//! (`if (null != e.selection && Range.isExpanded(e.selection))` becomes `if (false)`), so the
//! paste replaces the selection as any paste does. The plugin has no settings.
//!
//! The loader does the work (`phoecord_loader::hooks::no_masked_url_paste`, Windows x64): at a
//! Ctrl+V or Shift+Insert in a message box with text selected and a link on the clipboard, the
//! selection is first deleted with the editor's own Backspace, sent through the client's key
//! dispatch, and the paste then goes on with nothing selected. The end result is Vencord's: the
//! link in place of the selection. The plugin is only the switch and reacts to no traffic; a
//! change needs a client restart.
//!
//! `[plugins.no_masked_url_paste]`, off by default.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "no_masked_url_paste";

pub struct NoMaskedUrlPaste {
    manifest: Manifest,
}

impl NoMaskedUrlPaste {
    pub fn new() -> NoMaskedUrlPaste {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "NoMaskedUrlPaste",
            env!("CARGO_PKG_VERSION"),
            "Pasting a link while text is selected in the message box pastes the plain link, not a masked link",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["CatNoir".into()];
        m.vencord = Some("NoMaskedUrlPaste".into());
        NoMaskedUrlPaste { manifest: m }
    }
}

impl Default for NoMaskedUrlPaste {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NoMaskedUrlPaste {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader's hook does the work; nothing in the traffic changes.
    fn wants(&self, _: &EventKind) -> bool {
        false
    }

    fn on_event(&self, _: &mut dyn Host, _: Event<'_>) -> Verdict {
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_a_switch_that_wants_no_traffic() {
        let p = NoMaskedUrlPaste::new();
        assert_eq!(p.manifest().id, "no_masked_url_paste");
        assert_eq!(p.manifest().vencord.as_deref(), Some("NoMaskedUrlPaste"));
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
        assert!(!p.wants(&EventKind::RestRequest {
            method: "POST",
            route: "/channels/1/messages"
        }));
    }

    #[test]
    fn it_has_no_settings() {
        assert!(crate::settings::specs(PLUGIN_ID).is_empty());
    }
}
