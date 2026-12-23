//! BetterGifPicker: the GIF picker opens on your favourites (Vencord: BetterGifPicker).
//!
//! Ported from Vencord `src/plugins/betterGifPicker/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2022 Vendicated and contributors; author Samwich). Vencord has one patch: the picker's initial
//! state `resultType: null` becomes `"Favorites"`, so it opens on your favourite GIFs instead of
//! trending and the categories. No settings.
//!
//! On Phoenix the picker keeps its view as one byte of its state, 0 on the front page and 4 on
//! favourites. The loader detours the picker's constructor and sets that byte to 4 in the picker
//! it returns, found by the structural locators (`phoecord_sigs::locate::gif_picker_start`,
//! `phoecord_loader::hooks::gif_picker_start`); the Back arrow still goes to the front page, and
//! a search or a category works as before. This plugin is the switch and reacts to no traffic.
//!
//! `[plugins.better_gif_picker]`, off by default. Read when the client starts: turning it on or
//! off needs a client restart. Not checked live on Canary (task 2.5.1).

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "better_gif_picker";

pub struct BetterGifPicker {
    manifest: Manifest,
}

impl BetterGifPicker {
    pub fn new() -> BetterGifPicker {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "BetterGifPicker",
            env!("CARGO_PKG_VERSION"),
            "The GIF picker opens on your favourites (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Samwich".into()];
        m.vencord = Some("BetterGifPicker".into());
        BetterGifPicker { manifest: m }
    }
}

impl Default for BetterGifPicker {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for BetterGifPicker {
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
        let p = BetterGifPicker::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert_eq!(p.manifest().vencord.as_deref(), Some("BetterGifPicker"));
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
        assert!(!p.wants(&EventKind::Send { op: 2 }));
    }
}
