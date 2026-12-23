//! The client's own message commands for plugins (task 2.4.18): the way from
//! `Host::message_command` to the client.
//!
//! A host that drives the client's UI (an in-process launch on Phoenix) puts its own
//! [`MessageCommandSink`] into [`Shared::message_commands`](crate::host::Shared::message_commands);
//! every other host keeps [`NoMessageCommands`], which refuses.

use phoecord_core::MessageCommand;

/// Where a plugin's message command goes. The sink only takes the command; the client runs it
/// on its own thread, once the plugin's handler has returned.
pub trait MessageCommandSink: Send + Sync {
    /// Takes `command` for `message`, or says why it cannot be run (a build without the
    /// command's entry, a message that is not on screen).
    fn run(&self, plugin: &str, command: MessageCommand, message: u64) -> Result<(), String>;
}

/// The sink of a host that cannot drive the client.
pub struct NoMessageCommands;

impl MessageCommandSink for NoMessageCommands {
    fn run(&self, _: &str, _: MessageCommand, _: u64) -> Result<(), String> {
        Err("Host::message_command needs the loader's UI (an in-process launch)".into())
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

    impl MessageCommandSink for Recorder {
        fn run(&self, plugin: &str, command: MessageCommand, message: u64) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .push(format!("{plugin} {command:?} {message}"));
            Ok(())
        }
    }

    fn dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("phoecord-msgcmd-{name}-{}", std::process::id()))
    }

    #[test]
    fn a_command_goes_to_the_hosts_sink_or_is_refused() {
        let cfg = Config::default();
        let shared = Shared::new(dir("none"));
        let mut host = ProxyHost::new(&shared, &cfg);
        host.begin_plugin("message_click_actions");
        let refused = host.message_command(MessageCommand::Edit, 7);
        assert!(refused.unwrap_err().contains("in-process"));

        let mut shared = Shared::new(dir("sink"));
        let recorder = Arc::new(Recorder::default());
        shared.message_commands = recorder.clone();
        let mut host = ProxyHost::new(&shared, &cfg);
        host.begin_plugin("message_click_actions");
        assert_eq!(host.message_command(MessageCommand::Reply, 9), Ok(()));
        assert_eq!(host.message_command(MessageCommand::Edit, 7), Ok(()));
        assert_eq!(
            *recorder.0.lock().unwrap(),
            [
                "message_click_actions Reply 9",
                "message_click_actions Edit 7"
            ]
        );
    }
}
