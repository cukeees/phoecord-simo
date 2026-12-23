//! PlainFolderIcon: a collapsed server folder shows a folder picture instead of the small icons
//! of its servers (Vencord: PlainFolderIcon, the idea only; no code is taken from it).
//!
//! Phoenix draws a collapsed folder's server icons in native code: the loader detours the
//! function that lays them out (`phoecord_loader::hooks::plain_folder_icon`, structural locator
//! `phoecord_sigs::locate::folder_icon`, ported from the reference mod), draws the folder with no server
//! and adds the client's own folder picture. This plugin is the switch, and reacts to no
//! traffic.
//!
//! No settings (`[plugins.plain_folder_icon]`, off by default). Read when the client starts:
//! turning it on or off needs a client restart. Found on 0.1.0.2498, not on 0.1.0.2208.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

pub const PLUGIN_ID: &str = "plain_folder_icon";

pub struct PlainFolderIcon {
    manifest: Manifest,
}

impl PlainFolderIcon {
    pub fn new() -> PlainFolderIcon {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "PlainFolderIcon",
            env!("CARGO_PKG_VERSION"),
            "A folder picture instead of the small server icons in a collapsed folder (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("PlainFolderIcon".into());
        PlainFolderIcon { manifest: m }
    }
}

impl Default for PlainFolderIcon {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for PlainFolderIcon {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader draws the folder; nothing in the traffic changes.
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
        let p = PlainFolderIcon::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert_eq!(p.manifest().vencord.as_deref(), Some("PlainFolderIcon"));
        assert!(!p.wants(&EventKind::Dispatch {
            name: "GUILD_CREATE"
        }));
        assert!(crate::settings::specs(PLUGIN_ID).is_empty());
    }
}
