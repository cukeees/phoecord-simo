//! HideComposerButtons: the Nitro gift button leaves the chat bar.
//!
//! No Vencord original in its official list; a 2.4.23 port of the reused code's plugin (setting key
//! kept). The loader turns the branch that draws the chat bar's gift button into a jump past it,
//! one instruction found by the structural locators (`phoecord_loader::hooks::tweaks`); this
//! plugin is the switch and its setting, and reacts to no traffic.
//!
//! Settings (`[plugins.hide_composer_buttons]`, off by default): `gift` (`true`). The reused
//! plugin's `voice` switch (the Record Voice Message button) is not ported: on desktop the
//! reused code itself refuses it as not on this platform (it is a phone-only button hide), and
//! Desktop Phoenix's locators have nothing that finds that button. Read when the client starts: a
//! change needs a client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "hide_composer_buttons";

pub struct HideComposerButtons {
    manifest: Manifest,
}

impl HideComposerButtons {
    pub fn new() -> HideComposerButtons {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "HideComposerButtons",
            env!("CARGO_PKG_VERSION"),
            "Hides the Nitro Gift button in the message bar (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        HideComposerButtons { manifest: m }
    }
}

impl Default for HideComposerButtons {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for HideComposerButtons {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader patches the client; nothing in the traffic changes.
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
    fn it_is_a_switch_only() {
        let p = HideComposerButtons::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
    }
}
