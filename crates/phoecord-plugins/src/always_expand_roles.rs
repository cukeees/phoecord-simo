//! AlwaysExpandRoles: a profile popout shows all of a member's roles (Vencord: AlwaysExpandRoles).
//!
//! Phoenix draws the roles of a profile popout collapsed under a "View All Roles" button. The
//! loader rewrites two instructions of the function that builds the list, found by the structural
//! locators (`phoecord_loader::hooks::tweaks`), so that every role is drawn and the button is
//! left out; this plugin is the switch, and reacts to no traffic.
//!
//! No settings (`[plugins.always_expand_roles]`, off by default). Read when the client starts:
//! turning it on or off needs a client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "always_expand_roles";

pub struct AlwaysExpandRoles {
    manifest: Manifest,
}

impl AlwaysExpandRoles {
    pub fn new() -> AlwaysExpandRoles {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "AlwaysExpandRoles",
            env!("CARGO_PKG_VERSION"),
            "Draws every role in profile popouts, with no \"View All Roles\" button (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Vendicated".into()];
        m.vencord = Some("AlwaysExpandRoles".into());
        AlwaysExpandRoles { manifest: m }
    }
}

impl Default for AlwaysExpandRoles {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for AlwaysExpandRoles {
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
        let p = AlwaysExpandRoles::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
    }
}
