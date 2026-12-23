//! NoPendingCount: no count for incoming friend requests (Vencord: NoPendingCount).
//!
//! Vencord's original hides the pending friend request, message request and premium offer counts.
//! Here, on Phoenix, `hideFriendRequestsCount` (default true) makes the friend requests count
//! answer 0 where the client computes it: the DM list's Friends row and badge, the inbox's Friends
//! tab and the Home button's count and badge no longer show it, while the requests stay listed.
//! The loader writes the patch at start, found by the structural locators
//! (`phoecord_loader::hooks::tweaks`); this plugin is the switch and reacts to no traffic. A
//! change needs a client restart.
//!
//! Not ported: `hideMessageRequestsCount` (the Message Requests row decides whether it shows from
//! the same count, so it needs a hook on the badge only), `hidePremiumOffersCount` (Phoenix has no
//! Nitro offers), and the Pending tab's own count on the Friends page, which comes from a tally of
//! every relationship type.
//!
//! `[plugins.no_pending_count]`, off by default.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "no_pending_count";

pub struct NoPendingCount {
    manifest: Manifest,
}

impl NoPendingCount {
    pub fn new() -> NoPendingCount {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "NoPendingCount",
            env!("CARGO_PKG_VERSION"),
            "Hide the count of incoming friend requests (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("NoPendingCount".into());
        NoPendingCount { manifest: m }
    }
}

impl Default for NoPendingCount {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NoPendingCount {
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
        let p = NoPendingCount::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "RELATIONSHIP_ADD"
        }));
    }
}
