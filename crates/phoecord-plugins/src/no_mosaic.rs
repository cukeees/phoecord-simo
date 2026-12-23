//! NoMosaic: a message's pictures and videos one under another, each at its own size, instead of
//! Discord's grid (Vencord: NoMosaic).
//!
//! Ported from Vencord `src/plugins/noMosaic/` (GPL-3.0-or-later, Copyright (c) 2023-2025
//! Vendicated and contributors; author AutumnVN). Vencord patches the web client's check that
//! puts images, videos and clips into the mosaic, and its `useFullWidth` choice.
//!
//! Phoenix builds the mosaic in native code: the loader detours the function that lays out a
//! message's media (`phoecord_loader::hooks::no_mosaic`, structural locator
//! `phoecord_sigs::locate::mosaic`) and lets the client lay out each item on its own, as it does
//! for a single picture. This plugin is the switch and its setting, and reacts to no traffic. The
//! hook is put in when the client starts: switching it needs a client restart.
//!
//! Settings (`[plugins.no_mosaic]`, off by default): `inlineVideo` (`true`), kept under Vencord's
//! key. Vencord's setting plays videos inline instead of as file links; Phoenix's video path is
//! not reversed yet, so the setting is read and kept but changes nothing (task 2.5.1).

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

pub const PLUGIN_ID: &str = "no_mosaic";

pub struct NoMosaic {
    manifest: Manifest,
}

impl NoMosaic {
    pub fn new() -> NoMosaic {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "NoMosaic",
            env!("CARGO_PKG_VERSION"),
            "Removes Discord image mosaic",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("NoMosaic".into());
        NoMosaic { manifest: m }
    }
}

impl Default for NoMosaic {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NoMosaic {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader lays out the media; nothing in the traffic changes.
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
        let p = NoMosaic::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert_eq!(p.manifest().vencord.as_deref(), Some("NoMosaic"));
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
        assert!(!p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/channels/1/messages"
        }));
        let spec = crate::settings::specs(PLUGIN_ID);
        assert_eq!(spec.len(), 1);
        assert_eq!(spec[0].key, "inlineVideo");
        assert_eq!(spec[0].default, phoecord_core::Val::Bool(true));
    }
}
