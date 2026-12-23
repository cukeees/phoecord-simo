//! HideNitroClutter: the quest card above the account panel and the Nitro Home, Shop, Quests and
//! "In case you missed it" rows above the DM list leave the client (not a Vencord plugin).
//!
//! The loader does the work; this plugin is the switch and its settings, and reacts to no
//! traffic. The rows are static slots the client copies into its list when it starts: the loader
//! gives each hidden row a `visible` function answering false before the client's `main`
//! (`phoecord_loader::hooks::home_nav`), so the client leaves the row out, its room too. The
//! quest card's two views (`QuestBar`, `QuestBarBountyView`) are wrapped and return an empty
//! element, as the client does when there is no quest.
//!
//! Settings (`[plugins.hide_nitro_clutter]`, off by default): `questCard`, `nitro`, `shop`,
//! `quests` (all `true`) and `icymi` (`false`). Read when the client starts: a change needs a
//! client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

pub const PLUGIN_ID: &str = "hide_nitro_clutter";

/// The settings, with their defaults, in the order the settings tab shows them.
pub const SETTINGS: [(&str, bool); 5] = [
    ("questCard", true),
    ("nitro", true),
    ("shop", true),
    ("quests", true),
    ("icymi", false),
];

pub struct HideNitroClutter {
    manifest: Manifest,
}

impl HideNitroClutter {
    pub fn new() -> HideNitroClutter {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "HideNitroClutter",
            env!("CARGO_PKG_VERSION"),
            "Hides the quest card and the Nitro Home, Shop and Quests rows (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Tymon3310".into()];
        HideNitroClutter { manifest: m }
    }
}

impl Default for HideNitroClutter {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for HideNitroClutter {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader changes the client; nothing in the traffic changes.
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
        let p = HideNitroClutter::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
    }

    #[test]
    fn the_settings_tab_lists_every_setting_with_its_default() {
        let specs = crate::settings::specs(PLUGIN_ID);
        assert_eq!(specs.len(), SETTINGS.len());
        for (spec, (key, default)) in specs.iter().zip(SETTINGS) {
            assert_eq!(spec.key, key);
            assert_eq!(spec.default, phoecord_core::Val::Bool(default));
        }
    }
}
