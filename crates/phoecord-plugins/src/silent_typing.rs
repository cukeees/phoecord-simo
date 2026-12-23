//! SilentTyping: your typing indicator is never sent (Vencord: SilentTyping).
//!
//! Settings (`[plugins.silent_typing]`, Vencord's names and defaults): `isEnabled` (`true`:
//! the typing request is answered locally; `false`: it passes) and `showIcon` (`false`: whether
//! the chat bar has Vencord's keyboard button; a click flips `isEnabled`, and the button shows a
//! red slash over the keyboard while it is on).

use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Plugin, UiEvent, Val, Verdict,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// The chat bar button's entry id.
pub const BUTTON: &str = "toggle";

/// The switch (`isEnabled`), for the chat bar's button to read; on until switched off.
pub fn shared_on() -> Arc<AtomicBool> {
    static SHARED: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    SHARED
        .get_or_init(|| Arc::new(AtomicBool::new(true)))
        .clone()
}

pub struct SilentTyping {
    manifest: Manifest,
    on: Arc<AtomicBool>,
    /// The last `isEnabled` read from the config, so a change there is noticed.
    seen: Mutex<Option<bool>>,
}

impl SilentTyping {
    pub fn new() -> SilentTyping {
        SilentTyping::with_on(Arc::new(AtomicBool::new(true)))
    }

    /// A plugin over the switch `on` ([`shared_on`] for the built-in one).
    pub fn with_on(on: Arc<AtomicBool>) -> SilentTyping {
        SilentTyping {
            on,
            seen: Mutex::new(None),
            manifest: {
                let mut m = Manifest::new(
                    "silent_typing",
                    "SilentTyping",
                    env!("CARGO_PKG_VERSION"),
                    "Your typing indicator is never sent",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("SilentTyping".into());
                m.menu = vec![
                    MenuEntry::new(BUTTON, "chat-bar-silent-typing").in_menu(MenuKind::ChatBar),
                ];
                m
            },
        }
    }
}

impl Default for SilentTyping {
    fn default() -> Self {
        Self::new()
    }
}

/// `POST /channels/{id}/typing` and nothing else.
fn matches(method: &str, route: &str) -> bool {
    let seg: Vec<&str> = route.trim_matches('/').split('/').collect();
    method == "POST" && matches!(seg.as_slice(), ["channels", _, "typing"])
}

impl SilentTyping {
    /// The switch now: the config's `isEnabled` when it changed since last read, else what a
    /// click left. A click's own write shows here only when the config is applied again, a moment
    /// later, so it is not noted as read: the old value still in force would undo the click.
    fn enabled(&self, host: &dyn Host) -> bool {
        let setting = host.setting("isEnabled").and_then(|v| v.as_bool());
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if *seen != setting {
            *seen = setting;
            if let Some(v) = setting {
                self.on.store(v, Ordering::Relaxed);
            }
        }
        self.on.load(Ordering::Relaxed)
    }
}

impl Plugin for SilentTyping {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => matches(method, route),
            EventKind::Ui { name } => *name == "chat_bar_action",
            _ => false,
        }
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Ui(UiEvent::ChatBarAction { entry }) => {
                if entry == BUTTON {
                    let want = !self.enabled(host);
                    self.on.store(want, Ordering::Relaxed);
                    let _ = host.set_setting("isEnabled", Val::Bool(want));
                }
                Verdict::Pass
            }
            Event::RestRequest { method, route, .. }
                if matches(method, route) && self.enabled(host) =>
            {
                Verdict::Reply {
                    status: 204,
                    body: None,
                }
            }
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_plugin_runtime::{Chain, NullHost, Outcome};

    #[test]
    fn the_button_is_a_chat_bar_entry_and_a_click_flips_the_switch() {
        let p = SilentTyping::new();
        let entry = &p.manifest().menu[0];
        assert_eq!((entry.id.as_str(), entry.menu), (BUTTON, MenuKind::ChatBar));
        let mut host = NullHost::default();
        assert!(p.enabled(&host));
        let click = Event::Ui(UiEvent::ChatBarAction { entry: BUTTON });
        assert_eq!(p.on_event(&mut host, click), Verdict::Pass);
        assert!(!p.on.load(Ordering::Relaxed));
        // Off: the request passes.
        let typing = Event::RestRequest {
            method: "POST",
            route: "/channels/1/typing",
            body: None,
        };
        assert_eq!(p.on_event(&mut host, typing), Verdict::Pass);
        let click = Event::Ui(UiEvent::ChatBarAction { entry: BUTTON });
        p.on_event(&mut host, click);
        assert!(p.on.load(Ordering::Relaxed));
        // Another entry does nothing.
        let other = Event::Ui(UiEvent::ChatBarAction { entry: "other" });
        p.on_event(&mut host, other);
        assert!(p.on.load(Ordering::Relaxed));
    }

    #[test]
    fn matches_only_the_typing_route() {
        assert!(matches("POST", "/channels/1/typing"));
        assert!(matches("POST", "/channels/1/typing/"));
        assert!(!matches("GET", "/channels/1/typing"));
        assert!(!matches("POST", "/channels/1/messages"));
        assert!(!matches("POST", "/channels/typing"));
        assert!(!matches("POST", "/channels/1/messages/2/typing"));
    }

    #[test]
    fn typing_is_answered_locally() {
        let chain = Chain::new(vec![Box::new(SilentTyping::new())]);
        let mut host = NullHost::default();
        let out = chain.rest_request(&mut host, "POST", "/channels/1/typing", None);
        assert!(matches!(out, Outcome::Replied { status: 204, .. }));
    }

    #[test]
    fn other_requests_pass() {
        let chain = Chain::new(vec![Box::new(SilentTyping::new())]);
        let mut host = NullHost::default();
        let out = chain.rest_request(&mut host, "POST", "/channels/1/messages", None);
        assert_eq!(out, Outcome::Untouched);
    }

    #[test]
    fn a_click_holds_while_the_old_setting_is_still_in_force() {
        let p = SilentTyping::new();
        // As the real host: a written setting shows only when the config is applied again.
        let mut host = crate::testutil::Rec::default().with("isEnabled", Val::Bool(false));
        assert!(!p.enabled(&host));
        let click = Event::Ui(UiEvent::ChatBarAction { entry: BUTTON });
        p.on_event(&mut host, click);
        assert_eq!(host.written, [("isEnabled".to_string(), Val::Bool(true))]);
        assert!(p.enabled(&host), "the next typing request is held back");
        host.settings.insert("isEnabled".into(), Val::Bool(true));
        assert!(p.enabled(&host));
        host.settings.insert("isEnabled".into(), Val::Bool(false));
        assert!(!p.enabled(&host), "the settings page still decides");
    }
}
