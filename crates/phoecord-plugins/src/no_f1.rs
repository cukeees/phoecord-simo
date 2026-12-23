//! NoF1: F1 no longer opens Discord's help page (ported plugin, 2.4.27).
//!
//! Discord binds F1 to its help page. With this plugin on, the loader's key hook (the one the
//! chat shortcuts use, a `WH_GETMESSAGE` hook on the client's UI thread) drops every F1 press,
//! repeats included, before the client sees it. The hook is installed from the first draw of the
//! chat input, so F1 stays the client's until a channel was shown. The plugin is only the switch
//! and reacts to no traffic; a change needs a client restart.
//!
//! `[plugins.no_f1]`, off by default.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "no_f1";

pub struct NoF1 {
    manifest: Manifest,
}

impl NoF1 {
    pub fn new() -> NoF1 {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "NoF1",
            env!("CARGO_PKG_VERSION"),
            "Stop F1 from opening Discord's help page (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        NoF1 { manifest: m }
    }
}

impl Default for NoF1 {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NoF1 {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader's key hook does the work; nothing in the traffic changes.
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
        let p = NoF1::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
    }
}
