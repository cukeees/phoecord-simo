//! MoreQuickReactions: more of your most used emojis in the message hover bar (Vencord:
//! MoreQuickReactions).
//!
//! Vencord `src/plugins/moreQuickReactions/index.ts` (GPL-3.0-or-later, Copyright (c) Vendicated
//! and contributors; author iamme) changes the quick react menu's `.slice(0, 3)` to
//! `.slice(0, reactionCount)`. Phoenix builds the hover bar's reactions the same way, frecent
//! emojis then `take(3)`, and the loader rewrites that 3 in the client's code, found by the
//! structural locators (`phoecord_loader::hooks::tweaks`); this plugin is the switch and its
//! setting, and reacts to no traffic.
//!
//! Settings (`[plugins.more_quick_reactions]`, off by default): `reactionCount` (`5`), Vencord's
//! key and default. Phoenix's hover bar takes 1 to 20 (Vencord allows 0 to 42): a value outside is
//! clamped. Read when the client starts: a change needs a client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "more_quick_reactions";

pub struct MoreQuickReactions {
    manifest: Manifest,
}

impl MoreQuickReactions {
    pub fn new() -> MoreQuickReactions {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "MoreQuickReactions",
            env!("CARGO_PKG_VERSION"),
            "Increases the number of reactions available in the Quick React hover menu",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["iamme".into()];
        m.vencord = Some("MoreQuickReactions".into());
        MoreQuickReactions { manifest: m }
    }
}

impl Default for MoreQuickReactions {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for MoreQuickReactions {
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
        let p = MoreQuickReactions::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
    }
}
