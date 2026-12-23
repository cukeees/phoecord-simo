//! MessageClickActions' reply and edit on the proxy transport. The plugin runs in the proxy (it
//! knows the messages from the wire and deletes through REST), but only the loader in the client
//! can run the client's own "Reply" and "Edit Message", and only inside the click's listener. So
//! the loader asks with `message.click`, the proxy runs the plugin while this sink collects what
//! it asks of `Host::message_command`, and the answer (`message.commands`) carries it back.

use phoecord_core::MessageCommand;
use phoecord_transport::message_command::MessageCommandSink;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// The most commands one click collects.
const MAX: usize = 8;

#[derive(Default)]
pub struct MessageRelay {
    /// One click at a time: what the plugin asks during it is that click's.
    turn: Mutex<()>,
    asked: Mutex<Vec<(MessageCommand, u64)>>,
}

impl MessageRelay {
    /// Runs `click` (the plugin's handler) and returns the commands it asked for.
    pub fn collect<E>(
        &self,
        click: impl FnOnce() -> Result<(), E>,
    ) -> Result<Vec<(MessageCommand, u64)>, E> {
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        self.asked().clear();
        let ran = click();
        let asked = std::mem::take(&mut *self.asked());
        ran.map(|()| asked)
    }

    fn asked(&self) -> MutexGuard<'_, Vec<(MessageCommand, u64)>> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl MessageCommandSink for MessageRelay {
    fn run(&self, _plugin: &str, command: MessageCommand, message: u64) -> Result<(), String> {
        let mut asked = self.asked();
        if asked.len() >= MAX {
            return Err("too many commands for one click".into());
        }
        asked.push((command, message));
        Ok(())
    }
}

/// The relay of this process.
pub fn shared() -> Arc<MessageRelay> {
    static SHARED: OnceLock<Arc<MessageRelay>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_gets_the_commands_asked_while_it_ran() {
        let relay = MessageRelay::default();
        // Something asked outside a click is not given to the next one.
        relay.run("x", MessageCommand::Edit, 1).unwrap();
        let got = relay
            .collect(|| {
                relay.run("message_click_actions", MessageCommand::Reply, 9)?;
                Ok::<_, String>(())
            })
            .unwrap();
        assert_eq!(got, [(MessageCommand::Reply, 9)]);
        let none = relay.collect(|| Ok::<_, String>(())).unwrap();
        assert!(none.is_empty());
        let failed = relay.collect(|| Err::<(), _>("no plugin"));
        assert_eq!(failed.unwrap_err(), "no plugin");
    }
}
