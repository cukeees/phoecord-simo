//! ClientTheme: one colour for the whole client (Vencord: ClientTheme).
//!
//! Ported from Vencord `src/plugins/clientTheme/` (GPL-3.0-or-later, Copyright (c) 2023-2025
//! Vendicated and contributors; author Nuckyz), a revival of Discord's old client theme
//! experiment. Vencord rewrites every neutral shade of Discord's stylesheets from the picked
//! colour: each keeps its distance in lightness from the chat background's shade and takes the
//! colour's hue and saturation.
//!
//! Phoenix has no stylesheets: the loader does the same to the client's own palette tokens in the
//! theme engine's structural hook (`phoecord_loader::theme::tint`, `hooks::mana_theme`), over the
//! client's light or dark theme, under `theme.toml`'s own `[colors]`. This plugin is the switch
//! and its setting, and reacts to no traffic.
//!
//! Settings (`[plugins.client_theme]`, off by default): `color` (`"313338"`, six hex digits as
//! Vencord keeps them; a leading `#` is also taken). A change applies while the client runs.
//! Vencord's `resetColor` is a button that sets `color` back to the default: the settings tab's
//! own reset does that here.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

pub const PLUGIN_ID: &str = "client_theme";

/// Vencord's default `color`: the old dark chat background.
pub const DEFAULT_COLOR: &str = "313338";

pub struct ClientTheme {
    manifest: Manifest,
}

impl ClientTheme {
    pub fn new() -> ClientTheme {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ClientTheme",
            env!("CARGO_PKG_VERSION"),
            "Recreation of the old client theme experiment. Add a color to your Discord client theme",
        );
        m.layers = vec![phoecord_core::Layer::Theme];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("ClientTheme".into());
        ClientTheme { manifest: m }
    }
}

impl Default for ClientTheme {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ClientTheme {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader recolours the client's palette; nothing in the traffic changes.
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
        let p = ClientTheme::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert_eq!(p.manifest().vencord.as_deref(), Some("ClientTheme"));
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
        assert!(!p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/users/@me"
        }));
        let spec = crate::settings::specs(PLUGIN_ID);
        assert_eq!(spec.len(), 1);
        assert_eq!(spec[0].key, "color");
        assert_eq!(
            spec[0].default,
            phoecord_core::Val::Str(DEFAULT_COLOR.into())
        );
    }
}
