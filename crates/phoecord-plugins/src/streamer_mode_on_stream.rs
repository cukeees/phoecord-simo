//! StreamerModeOnStream: streamer mode turns on while you stream (Vencord: StreamerModeOnStream).
//!
//! Ported from Vencord `src/plugins/streamerModeOnStream/index.ts` (GPL-3.0-or-later, Copyright
//! (c) 2023 Vendicated and contributors; author Kodarru). Vencord listens to the client's
//! `STREAM_CREATE` and `STREAM_DELETE`; when the stream key's last part is your own user id it
//! dispatches `STREAMER_MODE_UPDATE` with `enabled` true or false.
//!
//! Here the gateway's own `STREAM_CREATE` and `STREAM_DELETE` dispatches are read (their
//! `stream_key`, `guild:{guild}:{channel}:{user}` or `call:{channel}:{user}`, ends in the
//! streamer's id, as the client's do) and [`Host::set_streamer_mode`] is asked to flip the
//! switch. On Phoenix the loader does it with the client's own `set_streamer_mode` (located
//! structurally, `phoecord_sigs::locate::streamer_mode`), at the client's next frame; it runs in
//! the loader's observer too, so a proxy launch switches it. A host that cannot (the proxy's own
//! copy, a build whose switch is not located) refuses, and the plugin writes that once per run to
//! the log. Traffic is never changed. No settings, as in Vencord.

use crate::state::dispatch_data;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};
use std::sync::atomic::{AtomicBool, Ordering};

const PLUGIN_ID: &str = "streamer_mode_on_stream";
const CREATE: &str = "STREAM_CREATE";
const DELETE: &str = "STREAM_DELETE";

pub struct StreamerModeOnStream {
    manifest: Manifest,
    /// Whether the host's refusal is already in the log, so a run logs it once.
    refusal_logged: AtomicBool,
}

impl StreamerModeOnStream {
    pub fn new() -> StreamerModeOnStream {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "StreamerModeOnStream",
            env!("CARGO_PKG_VERSION"),
            "Automatically enables streamer mode when you start streaming in Discord",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("StreamerModeOnStream".into());
        StreamerModeOnStream {
            manifest: m,
            refusal_logged: AtomicBool::new(false),
        }
    }
}

impl Default for StreamerModeOnStream {
    fn default() -> Self {
        Self::new()
    }
}

/// The user id a stream key ends in (`guild:1:2:{user}`, `call:2:{user}`).
pub fn streamer(stream_key: &str) -> Option<u64> {
    stream_key.rsplit(':').next()?.parse().ok()
}

impl Plugin for StreamerModeOnStream {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if *name == CREATE || *name == DELETE)
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let Event::Dispatch { name, payload, .. } = event else {
            return Verdict::Pass;
        };
        let on = match name {
            CREATE => true,
            DELETE => false,
            _ => return Verdict::Pass,
        };
        let key = dispatch_data(payload).str_at(&["stream_key"]);
        let me = host.self_id();
        if me.is_none() || key.and_then(streamer) != me {
            return Verdict::Pass;
        }
        if let Err(why) = host.set_streamer_mode(on)
            && !self.refusal_logged.swap(true, Ordering::Relaxed)
        {
            host.log(&format!("{PLUGIN_ID}: streamer mode not switched: {why}"));
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, j};
    use phoecord_core::Val;

    /// A [`Cfg`] that records `set_streamer_mode`, or refuses it like every host today.
    #[derive(Default)]
    struct Switch {
        cfg: Cfg,
        calls: Vec<bool>,
        refuse: bool,
    }

    impl Host for Switch {
        fn setting(&self, key: &str) -> Option<Val> {
            self.cfg.setting(key)
        }
        fn kv_get(&self, key: &str) -> Option<Val> {
            self.cfg.kv_get(key)
        }
        fn kv_set(&mut self, key: &str, value: Val) {
            self.cfg.kv_set(key, value)
        }
        fn self_id(&self) -> Option<u64> {
            self.cfg.self_id()
        }
        fn notify(&mut self, title: &str, body: &str) {
            self.cfg.notify(title, body)
        }
        fn log(&mut self, message: &str) {
            self.cfg.log(message)
        }
        fn emit_send(&mut self, op: i64, payload: Val) {
            self.cfg.emit_send(op, payload)
        }
        fn guild_emojis(&self, guild: u64) -> Vec<u64> {
            self.cfg.guild_emojis(guild)
        }
        fn channel_guild(&self, channel: u64) -> Option<u64> {
            self.cfg.channel_guild(channel)
        }
        fn set_streamer_mode(&mut self, on: bool) -> Result<(), String> {
            if self.refuse {
                return Err("not located".into());
            }
            self.calls.push(on);
            Ok(())
        }
    }

    fn host(me: Option<u64>) -> Switch {
        Switch {
            cfg: Cfg {
                me,
                ..Cfg::default()
            },
            ..Switch::default()
        }
    }

    fn dispatch(p: &StreamerModeOnStream, h: &mut Switch, name: &str, key: &str) -> Verdict {
        let mut payload = j(&format!(
            r#"{{"op":0,"t":"{name}","d":{{"stream_key":"{key}"}}}}"#
        ));
        let before = payload.clone();
        let v = p.on_event(
            h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        assert_eq!(payload, before, "traffic is never changed");
        v
    }

    #[test]
    fn it_wants_only_the_stream_dispatches() {
        let p = StreamerModeOnStream::new();
        assert!(p.wants(&EventKind::Dispatch { name: CREATE }));
        assert!(p.wants(&EventKind::Dispatch { name: DELETE }));
        assert!(!p.wants(&EventKind::Dispatch {
            name: "STREAM_UPDATE"
        }));
        assert!(!p.wants(&EventKind::Send { op: 18 }));
        assert!(p.wants_gateway());
    }

    #[test]
    fn the_streamer_is_the_last_part_of_the_key() {
        assert_eq!(streamer("guild:1:2:77"), Some(77));
        assert_eq!(streamer("call:2:77"), Some(77));
        assert_eq!(streamer("call:2:"), None);
        assert_eq!(streamer("nonsense"), None);
    }

    #[test]
    fn your_stream_turns_streamer_mode_on_then_off() {
        let p = StreamerModeOnStream::new();
        let mut h = host(Some(77));
        assert_eq!(dispatch(&p, &mut h, CREATE, "guild:1:2:77"), Verdict::Pass);
        assert_eq!(dispatch(&p, &mut h, DELETE, "guild:1:2:77"), Verdict::Pass);
        assert_eq!(dispatch(&p, &mut h, CREATE, "call:5:77"), Verdict::Pass);
        assert_eq!(h.calls, vec![true, false, true]);
        assert!(h.cfg.logs.is_empty());
    }

    #[test]
    fn someone_elses_stream_changes_nothing() {
        let p = StreamerModeOnStream::new();
        let mut h = host(Some(77));
        dispatch(&p, &mut h, CREATE, "guild:1:2:78");
        dispatch(&p, &mut h, DELETE, "call:5:770");
        assert!(h.calls.is_empty());
    }

    #[test]
    fn without_knowing_who_you_are_nothing_changes() {
        let p = StreamerModeOnStream::new();
        let mut h = host(None);
        dispatch(&p, &mut h, CREATE, "guild:1:2:77");
        let mut payload = j(r#"{"op":0,"t":"STREAM_CREATE","d":{}}"#);
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: CREATE,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        assert!(h.calls.is_empty());
    }

    #[test]
    fn a_refusing_host_is_logged_once_per_run() {
        let p = StreamerModeOnStream::new();
        let mut h = host(Some(77));
        h.refuse = true;
        dispatch(&p, &mut h, CREATE, "guild:1:2:77");
        dispatch(&p, &mut h, DELETE, "guild:1:2:77");
        assert_eq!(
            h.cfg.logs,
            vec!["streamer_mode_on_stream: streamer mode not switched: not located".to_string()]
        );
    }

    #[test]
    fn the_hosts_of_today_refuse() {
        let p = StreamerModeOnStream::new();
        let mut h = Cfg {
            me: Some(77),
            ..Cfg::default()
        };
        let mut payload = j(r#"{"op":0,"t":"STREAM_CREATE","d":{"stream_key":"call:5:77"}}"#);
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: CREATE,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        assert_eq!(h.logs.len(), 1);
        assert!(h.logs[0].contains("Host::set_streamer_mode is not supported"));
    }
}
