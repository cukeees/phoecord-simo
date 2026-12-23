//! NoSystemBadge: no unread badge on Discord's taskbar button or in its tray icon (Vencord:
//! NoSystemBadge, the idea only; no code is taken from it).
//!
//! Phoenix sets the taskbar overlay and picks the tray picture in native code: the loader detours
//! both (`phoecord_loader::hooks::no_system_badge`, structural locator
//! `phoecord_sigs::locate::system_badge`), so the overlay is cleared and the unread tray picture
//! is drawn as the plain one. This plugin is the switch, and reacts to no traffic.
//!
//! No settings (`[plugins.no_system_badge]`, off by default). Windows only. Read when the client
//! starts: turning it on or off needs a client restart. Found on Stable 2.0.101652; 0.1.0.x has
//! only the taskbar part.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

pub const PLUGIN_ID: &str = "no_system_badge";

pub struct NoSystemBadge {
    manifest: Manifest,
}

impl NoSystemBadge {
    pub fn new() -> NoSystemBadge {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "NoSystemBadge",
            env!("CARGO_PKG_VERSION"),
            "Disables the taskbar and system tray unread count badge (Windows)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("NoSystemBadge".into());
        NoSystemBadge { manifest: m }
    }
}

impl Default for NoSystemBadge {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NoSystemBadge {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader clears the badge; nothing in the traffic changes.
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
    fn a_switch_for_the_loader_that_wants_no_traffic() {
        let p = NoSystemBadge::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert_eq!(p.manifest().vencord.as_deref(), Some("NoSystemBadge"));
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
        assert!(crate::settings::specs(PLUGIN_ID).is_empty());
    }
}
