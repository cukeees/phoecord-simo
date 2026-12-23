//! BetterUploadButton: a plain click on the chat box's "+" opens the file dialog, Shift+click
//! opens the attach menu (Vencord: BetterUploadButton, P.28).
//!
//! Inspired by Vencord `src/plugins/betterUploadButton/index.ts` (GPL-3.0-or-later, Copyright (c)
//! Vendicated and contributors), where a right click opens the menu; Phoenix's "+" reacts to the
//! left button only, so the menu moves to Shift+click (owner's ruling, 2026-12-17). The loader
//! detours the button's click (`phoecord_loader::hooks::upload_button`, Windows x64): a plain
//! click opens the menu and picks "Upload a File" with `Down`, `Enter`. The plugin
//! is only the switch and reacts to no traffic; a change needs a client restart.
//!
//! `[plugins.better_upload_button]`, off by default.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "better_upload_button";

pub struct BetterUploadButton {
    manifest: Manifest,
}

impl BetterUploadButton {
    pub fn new() -> BetterUploadButton {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "BetterUploadButton",
            env!("CARGO_PKG_VERSION"),
            "A click on \"+\" opens the file dialog; Shift+click opens the menu",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("BetterUploadButton".into());
        BetterUploadButton { manifest: m }
    }
}

impl Default for BetterUploadButton {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for BetterUploadButton {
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
