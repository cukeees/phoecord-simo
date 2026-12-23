//! SendAndForget: forwarding a message to one channel or DM leaves you where you are.
//!
//! No Vencord original in its official list; a 2.4.23 port of the reused code's plugin (behaviour
//! kept). After a forward to exactly one channel, Phoenix's forward dialog opens that channel; a
//! forward to several leaves the current one open. The loader makes the function that switches
//! channel after a forward return at once, one instruction found by the structural locators
//! (`phoecord_loader::hooks::tweaks`); this plugin is the switch, and reacts to no traffic.
//!
//! No settings (`[plugins.send_and_forget]`, off by default). Read when the client starts: turning
//! it on or off needs a client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

const PLUGIN_ID: &str = "send_and_forget";

pub struct SendAndForget {
    manifest: Manifest,
}

impl SendAndForget {
    pub fn new() -> SendAndForget {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "SendAndForget",
            env!("CARGO_PKG_VERSION"),
            "Stays in the current channel after forwarding a message to one channel or DM (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        SendAndForget { manifest: m }
    }
}

impl Default for SendAndForget {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for SendAndForget {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader patches the client; the traffic is only read, to log a forward (below).
    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::RestRequest { method: "POST", route } if is_send(route))
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::RestRequest {
            route,
            body: Some(body),
            ..
        } = event
            && forward_source(body).is_some()
        {
            // The switch is a patch of the client; this line is how a live run tells that the
            // forward went out through the proxy at all, and to which channel.
            host.log(&format!(
                "send_and_forget: forward sent ({route}, from message {}); the client patch (loader.log \
                 \"send_and_forget: enabled on\") is what keeps the current channel open",
                forward_source(body).unwrap_or(0)
            ));
        }
        Verdict::Pass
    }
}

/// `POST /channels/{id}/messages`.
fn is_send(route: &str) -> bool {
    let seg: Vec<&str> = route.trim_matches('/').split('/').collect();
    matches!(seg.as_slice(), ["channels", _, "messages"])
}

/// The message a forward carries (`message_reference.type` 1), if `body` is a forward.
fn forward_source(body: &Val) -> Option<u64> {
    let reference = body.get("message_reference")?;
    if reference.at(&["type"]).and_then(Val::as_i64) != Some(1) {
        return None;
    }
    Some(reference.id_at(&["message_id"]).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    #[test]
    fn it_is_a_switch_that_reads_only_sends() {
        let p = SendAndForget::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
        assert!(p.wants(&EventKind::RestRequest {
            method: "POST",
            route: "/channels/9/messages"
        }));
        assert!(!p.wants(&EventKind::RestRequest {
            method: "GET",
            route: "/channels/9/messages"
        }));
    }

    #[test]
    fn a_forward_is_logged_and_never_changed() {
        let p = SendAndForget::new();
        let mut host = Rec::default();
        let mut fwd = j(
            r#"{"content":"","message_reference":{"type":1,"channel_id":"3","message_id":"50"},"nonce":"1"}"#,
        );
        let v = p.on_event(
            &mut host,
            Event::RestRequest {
                method: "POST",
                route: "/channels/9/messages",
                body: Some(&mut fwd),
            },
        );
        assert_eq!(v, Verdict::Pass);
        assert_eq!(host.logs.len(), 1);
        assert!(host.logs[0].contains("message 50"));
        let mut reply = j(r#"{"message_reference":{"message_id":"50"}}"#);
        p.on_event(
            &mut host,
            Event::RestRequest {
                method: "POST",
                route: "/channels/9/messages",
                body: Some(&mut reply),
            },
        );
        assert_eq!(host.logs.len(), 1);
    }
}
