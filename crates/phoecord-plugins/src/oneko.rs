//! oneko: a cat that follows the mouse (Vencord: oneko).
//!
//! Ported from Vencord `src/plugins/oneko/index.ts` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; authors Ven, adryd), which runs adryd325's `oneko.js`: a 32 px
//! cat runs after the mouse over the page, ten steps a second, and naps or scratches when it
//! catches it.
//!
//! On Phoenix the loader draws the cat in a small click-through window of its own over the
//! client (`phoecord_loader::oneko_window`, the steps in `phoecord_loader::ui::oneko`); this
//! plugin is the switch and reacts to no traffic. No settings, as in Vencord. Read when the client
//! starts: turning it on or off needs a client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "oneko";

pub struct Oneko {
    manifest: Manifest,
}

impl Oneko {
    pub fn new() -> Oneko {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "oneko",
            env!("CARGO_PKG_VERSION"),
            "cat follow mouse (real)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("oneko".into());
        Oneko { manifest: m }
    }
}

impl Default for Oneko {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for Oneko {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader draws the cat; nothing in the traffic changes.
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
        let p = Oneko::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert_eq!(p.manifest().vencord.as_deref(), Some("oneko"));
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
    }
}
