//! SecretRingToneEnabler: an incoming call always rings with one of Discord's secret ring tones
//! (Vencord: SecretRingToneEnabler).
//!
//! Ported from Vencord `src/plugins/secretRingTone/index.ts` (GPL-3.0-or-later, Copyright (c) 2023
//! Vendicated and contributors; authors AndrewDLO, FieryFlames, RamziAH), whose patch makes the web
//! client's one-in-a-thousand draw between `call_ringing_beat` and `call_ringing_snow_halation`
//! always win, except during special ringtone events.
//!
//! Phoenix has the same draw and the same two tones. The loader puts one of their names in the
//! command that asks the client's sound thread for the usual tone
//! (`phoecord_loader::hooks::sounds`, structural locator `phoecord_sigs::locate::sounds`); the
//! tones of the Halloween and winter sound packs stay. This plugin is the switch and its setting,
//! and reacts to no traffic.
//!
//! Settings (`[plugins.secret_ring_tone_enabler]`, off by default): `onlySnow` (`false`, Vencord's
//! key), only the Snow Halation tone. Switching the plugin on needs a client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

pub const PLUGIN_ID: &str = "secret_ring_tone_enabler";

pub struct SecretRingToneEnabler {
    manifest: Manifest,
}

impl SecretRingToneEnabler {
    pub fn new() -> SecretRingToneEnabler {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "SecretRingToneEnabler",
            env!("CARGO_PKG_VERSION"),
            "Always ring with one of Discord's two secret ring tones",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("SecretRingToneEnabler".into());
        SecretRingToneEnabler { manifest: m }
    }
}

impl Default for SecretRingToneEnabler {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for SecretRingToneEnabler {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader names the tone; nothing in the traffic changes.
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
    fn it_is_a_switch_only_with_either_tone_by_default() {
        let p = SecretRingToneEnabler::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
        let specs = crate::settings::specs(PLUGIN_ID);
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].key, "onlySnow");
        assert_eq!(specs[0].default, Val::Bool(false));
    }
}
