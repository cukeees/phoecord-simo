//! SuperReactionTweaks: the reaction picker opens with Super Reaction on
//! (Vencord: SuperReactionTweaks, P.45).
//!
//! Ported from Vencord `src/plugins/superReactionTweaks/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated, ant0n, FieryFlames and contributors), its `superReactByDefault` setting. The
//! loader does the work (`phoecord_loader::hooks::super_reaction`, Windows x64): a new reaction
//! picker of a user with Nitro starts with the toggle on. The plugin is only the switch and reacts
//! to no traffic; a change needs a client restart.
//!
//! Not ported: the limit on Super Reaction animations playing at once. No such limit has been
//! located in the desktop client.
//!
//! `[plugins.super_reaction_tweaks]`, off by default.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "super_reaction_tweaks";

pub struct SuperReactionTweaks {
    manifest: Manifest,
}

impl SuperReactionTweaks {
    pub fn new() -> SuperReactionTweaks {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "SuperReactionTweaks",
            env!("CARGO_PKG_VERSION"),
            "The reaction picker opens with Super Reaction on",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["FieryFlames".into(), "ant0n".into()];
        m.vencord = Some("SuperReactionTweaks".into());
        SuperReactionTweaks { manifest: m }
    }
}

impl Default for SuperReactionTweaks {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for SuperReactionTweaks {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader's hook does the work; nothing in the traffic changes.
    fn wants(&self, _: &EventKind) -> bool {
        false
    }

    fn on_event(&self, _: &mut dyn Host, _: Event<'_>) -> Verdict {
        Verdict::Pass
    }
}
