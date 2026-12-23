//! UnlockedAvatarZoom: zoom further in the avatar crop window (Vencord: UnlockedAvatarZoom, P.56).
//!
//! Ported from Vencord `src/plugins/unlockedAvatarZoom/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2024 Vendicated and contributors; author nakoyasha). Vencord replaces the crop slider's
//! `maxValue` with its `zoomMultiplier` setting (2 to 16, default 4). On Phoenix the slider goes
//! from 1.0 to 2.0, and the loader does the same: it points the instruction that loads the
//! slider's maximum at a value of its own (`phoecord_loader::ui::avatar_zoom`, the patch of
//! `hooks::volume`). This plugin is the switch and the setting and reacts to no traffic; a change
//! needs a client restart.
//!
//! `[plugins.unlocked_avatar_zoom]`, off by default; `zoomMultiplier`, the highest zoom.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "unlocked_avatar_zoom";

pub struct UnlockedAvatarZoom {
    manifest: Manifest,
}

impl UnlockedAvatarZoom {
    pub fn new() -> UnlockedAvatarZoom {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "UnlockedAvatarZoom",
            env!("CARGO_PKG_VERSION"),
            "Zoom further in the avatar crop window (Phoenix, restart needed)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["nakoyasha".into()];
        m.vencord = Some("UnlockedAvatarZoom".into());
        UnlockedAvatarZoom { manifest: m }
    }
}

impl Default for UnlockedAvatarZoom {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for UnlockedAvatarZoom {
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
        let p = UnlockedAvatarZoom::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert_eq!(p.manifest().vencord.as_deref(), Some("UnlockedAvatarZoom"));
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
    }
}
