//! NoMiddleClickPaste: a middle click does not paste the primary selection (Linux) (Vencord:
//! NoMiddleClickPaste).
//!
//! Ported from Vencord `src/plugins/noMiddleClickPaste/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2024 Vendicated and contributors; author Darxoon). Vencord calls `preventDefault` on every
//! `mouseup` of button 1. The `pasteScope` setting is from Equicord's
//! `src/equicordplugins/middleClickTweaks/index.ts` (GPL-3.0-or-later, Copyright (c) 2025
//! Vendicated and contributors; authors Etorix, korzi): its names and default are kept.
//!
//! Only Linux pastes on a middle click. Phoenix draws its text fields natively, so the paste is
//! refused by the Linux loader (`phoecord_loader::hooks::middle_paste`), which reads this
//! plugin's switch and `pasteScope` once when it starts (a change needs a client restart) and
//! decides by [`blocks`]: with `"always"` the client's primary-selection read answers nothing,
//! with `"focus"` the press on a field that did not have the focus is kept from arming the paste.
//!
//! Settings (`[plugins.no_middle_click_paste]`, off by default): `pasteScope`, `"always"`
//! (default, as Vencord) or `"focus"` (only when the clicked field does not already have the
//! keyboard focus).

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

pub const PLUGIN_ID: &str = "no_middle_click_paste";

/// `pasteScope`: refuse every middle-click paste.
pub const ALWAYS: &str = "always";
/// `pasteScope`: refuse it only in a field that does not have the focus.
pub const FOCUS: &str = "focus";

/// Whether a middle-click paste into a text field is refused, given `pasteScope` and whether that
/// field had the focus when clicked. An unknown or missing scope is [`ALWAYS`].
pub fn blocks(scope: Option<&str>, field_focused: bool) -> bool {
    scope != Some(FOCUS) || !field_focused
}

pub struct NoMiddleClickPaste {
    manifest: Manifest,
}

impl NoMiddleClickPaste {
    pub fn new() -> NoMiddleClickPaste {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "NoMiddleClickPaste",
            env!("CARGO_PKG_VERSION"),
            "Stops middle click from pasting on Linux",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("NoMiddleClickPaste".into());
        NoMiddleClickPaste { manifest: m }
    }

    /// [`blocks`] with the user's `pasteScope`.
    pub fn refuses(&self, host: &dyn Host, field_focused: bool) -> bool {
        let scope: Option<Val> = host.setting("pasteScope");
        blocks(scope.as_ref().and_then(|v| v.as_str()), field_focused)
    }
}

impl Default for NoMiddleClickPaste {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NoMiddleClickPaste {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The paste happens inside the client; nothing in the traffic changes.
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
    use phoecord_plugin_runtime::NullHost;

    #[test]
    fn always_refuses_and_focus_only_unfocused() {
        for focused in [false, true] {
            assert!(blocks(None, focused));
            assert!(blocks(Some(ALWAYS), focused));
            assert!(blocks(Some("nonsense"), focused));
        }
        assert!(blocks(Some(FOCUS), false));
        assert!(!blocks(Some(FOCUS), true));
    }

    #[test]
    fn without_a_setting_every_paste_is_refused() {
        let p = NoMiddleClickPaste::new();
        assert!(p.refuses(&NullHost::default(), true));
    }

    #[test]
    fn it_reacts_to_no_traffic() {
        let p = NoMiddleClickPaste::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert_eq!(p.manifest().vencord.as_deref(), Some("NoMiddleClickPaste"));
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
    }
}
