//! NoOnboardingDelay: a server's onboarding moves on at once (Vencord: NoOnboardingDelay).
//!
//! Ported from Vencord `src/plugins/noOnboardingDelay/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author nekohaxx). Vencord rewrites the `3e3` of the web
//! client's onboarding module (the one with `ONBOARDING_COVER_WELCOME_SUBTITLE`) to `0`.
//!
//! On Phoenix the onboarding page (`nav/member/onboarding.rs`) waits 3 seconds twice, each an
//! async block awaiting a 3-second timer before it updates the page. The loader makes both
//! durations zero, found by the structural locators (`phoecord_sigs::locate::onboarding`,
//! `phoecord_loader::hooks::tweaks`); this plugin is the switch and reacts to no traffic.
//!
//! No settings (`[plugins.no_onboarding_delay]`, off by default), as in Vencord. Read when the
//! client starts: turning it on or off needs a client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "no_onboarding_delay";

pub struct NoOnboardingDelay {
    manifest: Manifest,
}

impl NoOnboardingDelay {
    pub fn new() -> NoOnboardingDelay {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "NoOnboardingDelay",
            env!("CARGO_PKG_VERSION"),
            "Skips the slow and annoying onboarding delay (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("NoOnboardingDelay".into());
        NoOnboardingDelay { manifest: m }
    }
}

impl Default for NoOnboardingDelay {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NoOnboardingDelay {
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
        let p = NoOnboardingDelay::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert_eq!(p.manifest().vencord.as_deref(), Some("NoOnboardingDelay"));
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
        assert!(!p.wants(&EventKind::Send { op: 2 }));
    }
}
