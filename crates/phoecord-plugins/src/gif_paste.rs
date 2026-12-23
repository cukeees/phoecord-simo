//! GifPaste: a GIF chosen in the picker goes into the message box instead of being sent
//! (Vencord: GifPaste; the hook point is the reference mod `gif-paste`).
//!
//! Ported from Vencord `src/plugins/gifPaste/index.ts` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; author Vendicated). The loader takes the picker's send
//! (`phoecord_loader::hooks::gif_paste`, Windows x64) and types the link into the message box
//! instead. The plugin is only the switch and reacts to no traffic; a change needs a client
//! restart.
//!
//! `[plugins.gif_paste]`, off by default.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "gif_paste";

pub struct GifPaste {
    manifest: Manifest,
}

impl GifPaste {
    pub fn new() -> GifPaste {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "GifPaste",
            env!("CARGO_PKG_VERSION"),
            "Put a GIF chosen in the picker into the message box instead of sending it",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Vendicated".into()];
        m.vencord = Some("GifPaste".into());
        GifPaste { manifest: m }
    }
}

impl Default for GifPaste {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for GifPaste {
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
