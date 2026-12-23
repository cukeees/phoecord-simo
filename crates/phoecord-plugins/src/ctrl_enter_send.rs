//! CtrlEnterSend: Enter starts a new line in the message box and Ctrl+Enter sends (P.87).
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! The loader does the work (`phoecord_loader::hooks::ctrl_enter`, Windows x64): it
//! changes the modifiers of an Enter key-down before Phoenix's key dispatch sees it, only while a
//! message box without a suggestion list has the focus. Shift+Enter still starts a new line. The
//! plugin is only the switch and reacts to no traffic; a change needs a client restart.
//!
//! `[plugins.ctrl_enter_send]`, off by default.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "ctrl_enter_send";

pub struct CtrlEnterSend {
    manifest: Manifest,
}

impl CtrlEnterSend {
    pub fn new() -> CtrlEnterSend {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "CtrlEnterSend",
            env!("CARGO_PKG_VERSION"),
            "Enter starts a new line in the message box and Ctrl+Enter sends",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        CtrlEnterSend { manifest: m }
    }
}

impl Default for CtrlEnterSend {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CtrlEnterSend {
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
        let p = CtrlEnterSend::new();
        assert_eq!(p.manifest().id, "ctrl_enter_send");
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
    }
}
