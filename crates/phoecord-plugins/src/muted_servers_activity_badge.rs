//! MutedServersActivityBadge: a muted server keeps its activity badge (Vencord:
//! MutedServersActivityBadge).
//!
//! Ported from Vencord `src/plugins/mutedServersActivityBadge/index.ts` (GPL-3.0-or-later,
//! Copyright (c) 2026 Vendicated and contributors; author NiNoX). Vencord's patch makes the
//! `isMuted` call of `GuildMediaStateStore` answer `false`, so a muted server's icon shows that
//! someone is in voice, streaming, on a stage or in an activity, as any other server's does. Here,
//! on Phoenix, the client's own summary of a server's activity is patched the same way. Unread
//! dots, mention badges and notifications stay muted. The loader writes the patch at start, found
//! by the structural locators (`phoecord_loader::hooks::tweaks`); this plugin is the switch and
//! reacts to no traffic. A change needs a client restart.
//!
//! `[plugins.muted_servers_activity_badge]`, off by default, no settings.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "muted_servers_activity_badge";

pub struct MutedServersActivityBadge {
    manifest: Manifest,
}

impl MutedServersActivityBadge {
    pub fn new() -> MutedServersActivityBadge {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "MutedServersActivityBadge",
            env!("CARGO_PKG_VERSION"),
            "Keep the activity badge of muted servers (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["NiNoX".into()];
        m.vencord = Some("MutedServersActivityBadge".into());
        MutedServersActivityBadge { manifest: m }
    }
}

impl Default for MutedServersActivityBadge {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for MutedServersActivityBadge {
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
        let p = MutedServersActivityBadge::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "VOICE_STATE_UPDATE"
        }));
    }
}
