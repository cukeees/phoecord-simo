//! BetterSettings: the settings open and close with no fade, and the settings cog's menu has a
//! submenu per section (Vencord: BetterSettings, P.76).
//!
//! Ported from Vencord `src/plugins/betterSettings/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2024 Vendicated and contributors; author Kyuuhachi). Vencord has three settings, each on by
//! default and each needing a restart; here:
//!
//! - **`disableFade`** (ported, default true). Vencord swaps the web's `Layer` for one with no
//!   crossfade, drops `standardSidebarView`'s fade-in and the 300 ms open and close delays.
//!   Phoenix draws its full-window layers (the user, server and channel settings) in its layer
//!   host, which fades and scales a layer in as it opens and out as it closes, and fades a
//!   settings view's sidebar in. The host already has a "no motion" path for a layer, shown at
//!   once and taken away at once; the loader writes three branch patches at start
//!   (`phoecord_loader::hooks::tweaks`, found by `phoecord_sigs::locate::settings_fade`) that send
//!   every layer down it and skip the sidebar fade. Phoenix has no open or close delay to drop.
//!   A layer the client draws as a modal over the window (with a scrim) keeps its own opening
//!   motion.
//! - **`organizeMenu`** (ported on Windows, default false here). Vencord turns the sections of the
//!   settings cog's right-click menu into submenus. Phoenix has that menu (the account panel gear's
//!   right press, the web's `UserSettingsMenu`), drawn as one list with section headings. The
//!   loader takes the menu its builder finished and moves each section's rows into a submenu made
//!   with the client's own menu functions (`phoecord_loader::hooks::settings_menu`, found by
//!   `phoecord_sigs::locate::settings_menu`). As in Vencord the first section, which has no
//!   heading, is "User Settings", a section row only opens its submenu, and a section with no
//!   name (the last one, with "Log Out") stays as it is.
//! - **`eagerLoad`** (not ported, nothing to port). Vencord loads the settings pages' lazy
//!   webpack chunks before the menu opens. Phoenix is native code: its settings pages are in the
//!   executable and nothing is fetched when they first open.
//!
//! This plugin is the switch and reacts to no traffic; a change needs a client restart.
//!
//! `[plugins.better_settings]`, off by default.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "better_settings";

pub struct BetterSettings {
    manifest: Manifest,
}

impl BetterSettings {
    pub fn new() -> BetterSettings {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "BetterSettings",
            env!("CARGO_PKG_VERSION"),
            "Settings that open and close with no fade, and the cog's menu in submenus (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        BetterSettings { manifest: m }
    }
}

impl Default for BetterSettings {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for BetterSettings {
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
        let p = BetterSettings::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert_eq!(p.manifest().authors, vec!["Cheterin Group".to_owned()]);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
    }
}
