//! Plugin modals (task 2.3.12): the way from `Host::open_modal` to the client's window and the
//! answers back.
//!
//! A host that can draw the client's UI (an in-process launch on Phoenix) puts its own
//! [`ModalSink`] into [`Shared::modals`](crate::host::Shared::modals); every other host keeps
//! [`NoModals`], which refuses. What the user does with a modal comes back through
//! [`Engine::modal_event`], which runs the `UiEvent` for the opening plugin only.

use crate::{Effects, Engine};
use phoecord_core::{CloseReason, Modal, UiEvent};

/// Where a plugin's modal is shown. `plugin` is the opening plugin's id: it names the modal
/// together with its id, and is who the answers go back to.
pub trait ModalSink: Send + Sync {
    /// Shows `modal`, replacing the plugin's open modal of that id. The modal has passed
    /// [`Modal::check`].
    fn open(&self, plugin: &str, modal: Modal) -> Result<(), String>;
    /// [`ModalSink::open`] for an event of `account`, where several clients may show it.
    fn open_as(&self, account: Option<u64>, plugin: &str, modal: Modal) -> Result<(), String> {
        let _ = account;
        self.open(plugin, modal)
    }
    /// Closes the plugin's modal `id` without telling the plugin.
    fn close(&self, plugin: &str, id: &str);
}

/// The sink of a host that shows no modals.
pub struct NoModals;

impl ModalSink for NoModals {
    fn open(&self, _: &str, _: Modal) -> Result<(), String> {
        Err("Host::open_modal needs the loader's UI (an in-process launch)".into())
    }

    fn close(&self, _: &str, _: &str) {}
}

/// The window an event is about.
pub(crate) fn modal_of<'a>(event: &UiEvent<'a>) -> Option<&'a str> {
    match *event {
        UiEvent::ModalField { modal, .. }
        | UiEvent::ModalAction { modal, .. }
        | UiEvent::ModalClosed { modal, .. } => Some(modal),
        _ => None,
    }
}

impl Engine {
    /// A modal event (`ModalField`, `ModalAction`, `ModalClosed`) for `plugin` alone. What the
    /// plugin queues is returned for the transport to deliver at once. A plugin that is off or
    /// does not listen to it runs nothing (`Err` says why, for the log).
    pub fn modal_event(&self, plugin: &str, event: UiEvent<'_>) -> Result<Effects, String> {
        let account = self.ui_session(plugin, &event);
        if let UiEvent::ModalClosed { modal, reason } = event
            // Replaced: the window that took its place is open, and its account was noted.
            && reason != CloseReason::Replaced
        {
            // Before the plugin runs: it may open the window again.
            self.shared.forget_modal(plugin, modal);
        }
        self.ui_event_as(account, plugin, event)
    }

    /// A click on a message's row for `plugin` alone, as [`Engine::modal_event`]. The event names
    /// only the message; `channel` is where the plugin saw it, which says whose click it is.
    pub fn message_click(
        &self,
        plugin: &str,
        channel: Option<u64>,
        event: UiEvent<'_>,
    ) -> Result<Effects, String> {
        self.ui_event_as(self.place_account(channel, None), plugin, event)
    }

    fn ui_event_as(
        &self,
        account: Option<u64>,
        plugin: &str,
        event: UiEvent<'_>,
    ) -> Result<Effects, String> {
        let cfg = self.cfg();
        let mut host = crate::host::ProxyHost::new(&self.shared, &cfg).acting_as(account);
        if self.chain.ui_to(&mut host, plugin, event).is_none() {
            return Err(format!(
                "{plugin} is off or does not listen to {}",
                event.name()
            ));
        }
        Ok(self.finish(host))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::host::{ProxyHost, Shared};
    use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
    use phoecord_plugin_runtime::Chain;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recorder(Mutex<Vec<String>>);

    impl ModalSink for Recorder {
        fn open(&self, plugin: &str, modal: Modal) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .push(format!("open {plugin} {}", modal.id));
            Ok(())
        }

        fn close(&self, plugin: &str, id: &str) {
            self.0.lock().unwrap().push(format!("close {plugin} {id}"));
        }
    }

    /// Answers a modal's action with a local payload.
    struct Asker(Manifest);

    impl Plugin for Asker {
        fn manifest(&self) -> &Manifest {
            &self.0
        }
        fn wants(&self, e: &EventKind) -> bool {
            matches!(e, EventKind::Ui { name } if name.starts_with("modal_"))
        }
        fn on_event(&self, host: &mut dyn Host, e: Event<'_>) -> Verdict {
            if let Event::Ui(UiEvent::ModalAction { modal, action }) = e {
                host.emit_dispatch(Val::Str(format!("{modal}/{action}")));
            }
            Verdict::Pass
        }
    }

    fn dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("phoecord-test-modal-{}-{name}", std::process::id()))
    }

    #[test]
    fn a_host_without_a_sink_refuses_and_one_with_a_sink_is_told() {
        let shared = Shared::new(dir("sink"));
        let cfg = Config::default();
        let mut host = ProxyHost::new(&shared, &cfg);
        phoecord_core::ChainHost::begin_plugin(&mut host, "raw");
        let refused = host.open_modal(Modal::new("m", "t"));
        assert!(refused.unwrap_err().contains("in-process"));

        let mut shared = Shared::new(dir("sink2"));
        let recorder = Arc::new(Recorder::default());
        shared.modals = recorder.clone();
        let mut host = ProxyHost::new(&shared, &cfg);
        phoecord_core::ChainHost::begin_plugin(&mut host, "raw");
        assert_eq!(host.open_modal(Modal::new("m", "t")), Ok(()));
        assert!(
            host.open_modal(Modal::new("", "t")).is_err(),
            "checked first"
        );
        host.close_modal("m");
        assert_eq!(*recorder.0.lock().unwrap(), ["open raw m", "close raw m"]);
    }

    #[test]
    fn an_event_goes_to_the_opening_plugin_alone() {
        let plugins: Vec<Box<dyn Plugin>> = ["a", "b"]
            .iter()
            .map(|id| Box::new(Asker(Manifest::new(*id, *id, "0", ""))) as Box<dyn Plugin>)
            .collect();
        let engine = Engine::new(
            Chain::new(plugins),
            Shared::new(dir("event")),
            Config::default(),
        );
        engine.chain.set_enabled(["a".to_string(), "b".to_string()]);
        let effects = engine
            .modal_event(
                "a",
                UiEvent::ModalAction {
                    modal: "m",
                    action: "ok",
                },
            )
            .unwrap();
        assert_eq!(effects.locals, [Val::Str("m/ok".into())]);
        engine.chain.set_enabled(["b".to_string()]);
        assert!(
            engine
                .modal_event(
                    "a",
                    UiEvent::ModalAction {
                        modal: "m",
                        action: "ok"
                    }
                )
                .is_err()
        );
        let off = engine.modal_event(
            "nobody",
            UiEvent::ModalClosed {
                modal: "m",
                reason: phoecord_core::CloseReason::Escape,
            },
        );
        assert!(off.is_err());
    }
}
