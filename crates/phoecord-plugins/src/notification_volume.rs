//! NotificationVolume: the app's own sounds play quieter than voices (Vencord:
//! NotificationVolume).
//!
//! Ported from Vencord `src/plugins/notificationVolume/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author philipbry), whose one patch multiplies the output
//! volume the web client plays its sounds at by the setting.
//!
//! Phoenix plays its sounds in native code: the loader detours the function that hands a sound to
//! the sound thread (`phoecord_loader::hooks::sounds`, structural locator
//! `phoecord_sigs::locate::sounds`) and turns down the volume in it. Voice, video and soundboard
//! sounds keep their level. This plugin is the switch and its settings, and reacts to no traffic.
//!
//! Settings (`[plugins.notification_volume]`, off by default), percents from 0 to 100 of the
//! volume Discord asks for, each 100: `notificationVolume` (Vencord's key: messages and mentions),
//! `callVolume` (incoming and outgoing call tones) and `otherVolume` (joining, muting, streams and
//! the rest). Vencord has one for all sounds. Switching the plugin on needs a client restart; a
//! volume applies from the next sound.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

pub const PLUGIN_ID: &str = "notification_volume";

pub struct NotificationVolume {
    manifest: Manifest,
}

impl NotificationVolume {
    pub fn new() -> NotificationVolume {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "NotificationVolume",
            env!("CARGO_PKG_VERSION"),
            "Turn down notifications, call tones and other app sounds, apart from voices",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("NotificationVolume".into());
        NotificationVolume { manifest: m }
    }
}

impl Default for NotificationVolume {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NotificationVolume {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader turns the sounds down; nothing in the traffic changes.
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
    use phoecord_core::Val;

    #[test]
    fn it_is_a_switch_only_with_full_volumes_by_default() {
        let p = NotificationVolume::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
        let specs = crate::settings::specs(PLUGIN_ID);
        assert_eq!(
            specs.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(),
            ["notificationVolume", "callVolume", "otherVolume"]
        );
        assert!(specs.iter().all(|s| s.default == Val::Int(100)));
    }
}
