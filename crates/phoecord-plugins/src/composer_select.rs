//! ComposerSelect: Ctrl+Shift+Up and Ctrl+Shift+Down extend the selection in the message box,
//! and Ctrl+Up and Ctrl+Down move the caret by paragraph, as in Electron Discord and browsers
//! (P.88).
//!
//! Ctrl+Shift+Up selects from the caret to the start of its paragraph, then of the paragraph
//! before on each further press; Ctrl+Shift+Down to the end of its paragraph, then of the next
//! one. In a one-line message that is everything before or after the caret. The other end of the
//! selection stays put. Setting `wholeText` (default `false`): both keys go straight to the
//! start or the end of the whole message.
//!
//! Ctrl+Up and Ctrl+Down take the caret to the same places without selecting. QuickReply uses
//! Ctrl+Up/Down too: while it is on (when Discord starts) those two keys stay QuickReply's.
//!
//! The loader does the work (`phoecord_loader::hooks::line_select`, Windows x64): Phoenix binds
//! nothing to these keys, so the key-down is replaced by the editor's own extend-selection keys
//! (Shift+arrows, Ctrl+Shift+Left/Right, Ctrl+Shift+Home/End), sent through the client's key
//! dispatch until the caret, read from the editor, is where it should be. The plugin is only the
//! switch and reacts to no traffic; a change needs a client restart.
//!
//! `[plugins.composer_select]`, off by default.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "composer_select";

pub struct ComposerSelect {
    manifest: Manifest,
}

impl ComposerSelect {
    pub fn new() -> ComposerSelect {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ComposerSelect",
            env!("CARGO_PKG_VERSION"),
            "Ctrl+Shift+Up/Down select the text above or below the caret in the message box, Ctrl+Up/Down move the caret by paragraph",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        ComposerSelect { manifest: m }
    }
}

impl Default for ComposerSelect {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ComposerSelect {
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
        let p = ComposerSelect::new();
        assert_eq!(p.manifest().id, "composer_select");
        assert_eq!(p.manifest().authors, ["Cheterin Group"]);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
    }

    #[test]
    fn its_one_setting_is_whole_text_off_by_default() {
        let specs = crate::settings::specs(PLUGIN_ID);
        let keys: Vec<_> = specs.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, ["wholeText"]);
        assert_eq!(specs[0].default, phoecord_core::Val::Bool(false));
    }
}
