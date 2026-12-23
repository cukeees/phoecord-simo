//! NoAnimations: new and deleted messages show at once, with no fade (ported plugin, 2.4.27).
//!
//! `messageFade` (default true): Phoenix animates a new message in and a deleted one out, and
//! skips both when its window is unfocused, through Mana's instant-motion check. The loader
//! writes two patches at start (`phoecord_loader::hooks::tweaks`), found by the structural
//! locators (`locate::message_fade`): the two calls of that check in the message arrival and
//! deleted row renders answer true, and the check's other callers are left alone. This plugin is
//! the switch and reacts to no traffic; a change needs a client restart.
//!
//! `[plugins.no_animations]`, off by default.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "no_animations";

pub struct NoAnimations {
    manifest: Manifest,
}

impl NoAnimations {
    pub fn new() -> NoAnimations {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "NoAnimations",
            env!("CARGO_PKG_VERSION"),
            "Show new and deleted messages at once, with no fade (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        NoAnimations { manifest: m }
    }
}

impl Default for NoAnimations {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NoAnimations {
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
        let p = NoAnimations::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
    }
}
