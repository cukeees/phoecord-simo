//! DontRoundMyTimestamps: relative timestamps round down, so 7.6 years shows as "7 years ago"
//! (Vencord: DontRoundMyTimestamps).
//!
//! Ported from Vencord `src/plugins/dontRoundMyTimestamps/index.ts` (GPL-3.0-or-later, Copyright
//! (c) 2022 Vendicated and contributors; author Lexi), which sets moment's
//! `relativeTimeRounding` to `Math.floor`.
//!
//! Phoenix ports moment's `relativeTime` natively (`libdiscord/crates/intl/src/relative.rs`). The
//! loader points its calls to the runtime's `round` at `floor`, and the function that says when a
//! label next changes counts with `floor` too, found by the structural locators
//! (`phoecord_sigs::locate::relative_time`, `phoecord_loader::hooks::tweaks`). This plugin is the
//! switch and reacts to no traffic.
//!
//! No settings (`[plugins.dont_round_my_timestamps]`, off by default), as in Vencord. Read when
//! the client starts: turning it on or off needs a client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "dont_round_my_timestamps";

pub struct DontRoundMyTimestamps {
    manifest: Manifest,
}

impl DontRoundMyTimestamps {
    pub fn new() -> DontRoundMyTimestamps {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "DontRoundMyTimestamps",
            env!("CARGO_PKG_VERSION"),
            "Always rounds relative timestamps down, so 7.6y becomes 7y instead of 8y (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("DontRoundMyTimestamps".into());
        DontRoundMyTimestamps { manifest: m }
    }
}

impl Default for DontRoundMyTimestamps {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for DontRoundMyTimestamps {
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
        let p = DontRoundMyTimestamps::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert_eq!(
            p.manifest().vencord.as_deref(),
            Some("DontRoundMyTimestamps")
        );
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
    }
}
