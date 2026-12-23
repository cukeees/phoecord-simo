//! DisableCallIdle: Discord stops leaving calls on its own (no Vencord original; PhoeCord's own
//! plugin for Phoenix).
//!
//! Phoenix leaves a DM call after 3 minutes with nobody else in it (`dmCall`) and moves idle
//! members to a server's AFK channel or disconnects them (`guildAfk`). Each is a timer whose
//! `poll` the loader makes answer "ready" at its entry, so the timer ends without acting; the
//! sites are found by the structural locators (`phoecord_loader::hooks::tweaks`). This plugin is
//! the switch and reacts to no traffic.
//!
//! `[plugins.disable_call_idle]`, off by default; `dmCall` and `guildAfk` default to true. Read
//! when the client starts: a change needs a client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "disable_call_idle";

pub struct DisableCallIdle {
    manifest: Manifest,
}

impl DisableCallIdle {
    pub fn new() -> DisableCallIdle {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "DisableCallIdle",
            env!("CARGO_PKG_VERSION"),
            "Stops Discord from leaving a DM call after 3 minutes alone and from moving or disconnecting idle members for server AFK (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        DisableCallIdle { manifest: m }
    }
}

impl Default for DisableCallIdle {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for DisableCallIdle {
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
        let p = DisableCallIdle::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "VOICE_STATE_UPDATE"
        }));
    }
}
