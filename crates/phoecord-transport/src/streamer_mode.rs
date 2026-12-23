//! The client's own streamer mode for plugins (P.73, StreamerModeOnStream): the way from
//! `Host::set_streamer_mode` to the client.
//!
//! A host inside the client (the loader on Phoenix, in-process or as the observer behind the
//! proxy) puts its own [`StreamerModeSink`] into
//! [`Shared::streamer_mode`](crate::host::Shared::streamer_mode); every other host keeps
//! [`NoStreamerMode`], which refuses.

/// Where a plugin's streamer mode switch goes. The sink only takes the wish; the client switches
/// on its own thread, at its next frame.
pub trait StreamerModeSink: Send + Sync {
    /// Takes `on`, or says why streamer mode cannot be switched (a build whose switch is not
    /// located, a host outside the client).
    fn set(&self, plugin: &str, on: bool) -> Result<(), String>;
}

/// The sink of a host that cannot drive the client.
pub struct NoStreamerMode;

impl StreamerModeSink for NoStreamerMode {
    fn set(&self, _: &str, _: bool) -> Result<(), String> {
        Err("Host::set_streamer_mode needs the loader inside the client".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::host::{ProxyHost, Shared};
    use phoecord_core::{ChainHost, Host};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recorder(Mutex<Vec<String>>);

    impl StreamerModeSink for Recorder {
        fn set(&self, plugin: &str, on: bool) -> Result<(), String> {
            self.0.lock().unwrap().push(format!("{plugin} {on}"));
            Ok(())
        }
    }

    fn dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("phoecord-streamer-{name}-{}", std::process::id()))
    }

    #[test]
    fn a_host_outside_the_client_refuses() {
        let shared = Shared::read_only(dir("none"));
        let cfg = Config::default();
        let mut host = ProxyHost::new(&shared, &cfg);
        host.begin_plugin("streamer_mode_on_stream");
        assert!(host.set_streamer_mode(true).is_err());
    }

    #[test]
    fn the_sink_gets_the_plugin_and_the_wish() {
        let recorder = Arc::new(Recorder::default());
        let mut shared = Shared::read_only(dir("sink"));
        shared.streamer_mode = recorder.clone();
        let cfg = Config::default();
        let mut host = ProxyHost::new(&shared, &cfg);
        host.begin_plugin("streamer_mode_on_stream");
        host.set_streamer_mode(true).unwrap();
        host.set_streamer_mode(false).unwrap();
        assert_eq!(
            *recorder.0.lock().unwrap(),
            [
                "streamer_mode_on_stream true",
                "streamer_mode_on_stream false"
            ]
        );
    }
}
