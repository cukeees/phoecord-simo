//! NoAccidentalCalls: the DM header's voice and video call buttons never show.
//!
//! No Vencord original in its official list; a 2.4.23 port of the reused code's plugin
//! (behaviour kept). A call still starts from the input bar's "+" menu or a right-click; only
//! the one-click header buttons are gone, found by the structural locators
//! (`phoecord_loader::hooks::calls`): the function that answers both is replaced as a whole.
//! This plugin is the switch, and reacts to no traffic.
//!
//! No settings (`[plugins.no_accidental_calls]`, off by default). Read when the client starts:
//! turning it on or off needs a client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "no_accidental_calls";

pub struct NoAccidentalCalls {
    manifest: Manifest,
}

impl NoAccidentalCalls {
    pub fn new() -> NoAccidentalCalls {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "NoAccidentalCalls",
            env!("CARGO_PKG_VERSION"),
            "Hides the DM header's call buttons; call from the \"+\" menu or a right-click instead (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        NoAccidentalCalls { manifest: m }
    }
}

impl Default for NoAccidentalCalls {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NoAccidentalCalls {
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
        let p = NoAccidentalCalls::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
    }
}
