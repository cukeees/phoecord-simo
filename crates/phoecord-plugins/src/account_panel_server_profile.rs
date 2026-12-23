// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from Vencord src/plugins/accountPanelServerProfile/index.tsx,
// Copyright (c) 2024 Vendicated and contributors (authors Nuckyz, relitrix).

//! AccountPanelServerProfile: a right click on the account panel opens your profile for the
//! current server (Vencord: AccountPanelServerProfile).
//!
//! This is the plugin's manifest; the work is the loader's `hooks::account_profile`, which reads
//! `[plugins.account_panel_server_profile]` when the panel is pressed.
//!
//! Settings: [`PRIORITIZE`] (default off): a left click opens the server profile too.
//!
//! Not ported: Vencord's right-click menu with "View Server Profile" and "View Account Profile".
//! The right click opens the server profile at once, and the account profile on Home.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

pub const ID: &str = "account_panel_server_profile";
/// The setting of the left click, under Vencord's name.
pub const PRIORITIZE: &str = "prioritizeServerProfile";

pub struct AccountPanelServerProfile {
    manifest: Manifest,
}

impl AccountPanelServerProfile {
    pub fn new() -> AccountPanelServerProfile {
        let mut manifest = Manifest::new(
            ID,
            "AccountPanelServerProfile",
            env!("CARGO_PKG_VERSION"),
            "Right click your account panel to view your profile for the current server",
        );
        manifest.layers = vec![phoecord_core::Layer::Ui];
        manifest.authors = vec!["Nuckyz".into(), "relitrix".into()];
        manifest.vencord = Some("AccountPanelServerProfile".into());
        AccountPanelServerProfile { manifest }
    }
}

impl Default for AccountPanelServerProfile {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for AccountPanelServerProfile {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, _: &EventKind) -> bool {
        false
    }

    fn on_event(&self, _: &mut dyn Host, _: Event<'_>) -> Verdict {
        Verdict::Pass
    }
}
