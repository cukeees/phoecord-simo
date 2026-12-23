//! Live gateway connections, so a payload a plugin queues outside a gateway frame (a REST event,
//! a timer) reaches Discord at once instead of waiting for the next frame.
//!
//! Each bridged connection ([`crate::gateway::bridge`]) registers a channel while it runs; the
//! [`LiveGuard`] it holds removes it again when the connection ends, however it ends.

use phoecord_core::Val;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// Frames waiting per connection before more are dropped (plugins cannot flood a socket).
const QUEUE: usize = 256;

/// Client → server frames (`{"op":…,"d":…}`, already through the Send chain) for one connection.
pub type LiveRx = mpsc::Receiver<Val>;

struct Conn {
    id: u64,
    /// The account it is signed in as; `None` before its first frame (or with a token that names
    /// none, before `READY`).
    account: Option<u64>,
    tx: mpsc::Sender<Val>,
}

#[derive(Default)]
struct Inner {
    next_id: u64,
    /// Oldest first; the last one is the newest connection.
    conns: Vec<Conn>,
    /// Every account a connection was signed in as.
    accounts: BTreeSet<u64>,
    /// The connection the client last sent a voice state update (op 4) on, and the voice channel
    /// it named: with several accounts in the client the newest connection may be another
    /// account's, and a voice state sent there changes nothing for the account in the call.
    voice: Option<(u64, Option<u64>)>,
}

impl Inner {
    /// Where a frame of `account`'s event goes: its own newest connection. One that has not said
    /// whose it is stands in only while no other account was ever seen here.
    fn of(&self, account: Option<u64>) -> Option<&Conn> {
        let Some(account) = account else {
            return self.conns.last();
        };
        let mut newest_first = self.conns.iter().rev();
        let own = newest_first.find(|c| c.account == Some(account));
        own.or_else(|| {
            let alone = self.accounts.iter().all(|a| *a == account);
            self.conns.last().filter(|_| alone)
        })
    }

    /// Where a voice state goes: the connection the client sent its own on, when the event is of
    /// that account or the frame is about the call open there (FakeDeafen sends that call's state
    /// again whichever account is on screen); else as any other frame.
    fn voice(&self, account: Option<u64>, frame: &Val) -> Option<&Conn> {
        let call = self.voice.and_then(|(id, channel)| {
            let conn = self.conns.iter().find(|c| c.id == id)?;
            let same_call = channel.is_some() && frame.id_at(&["d", "channel_id"]) == channel;
            let same_account = account.is_none() || conn.account == account;
            (same_call || same_account).then_some(conn)
        });
        call.or_else(|| self.of(account))
    }
}

/// Gateway op 4: voice state update.
const VOICE_STATE_UPDATE: i64 = 4;

/// The registry of live gateway connections.
#[derive(Clone, Default)]
pub struct LiveGateways {
    inner: Arc<Mutex<Inner>>,
}

/// Keeps a connection registered; dropping it unregisters the connection.
pub struct LiveGuard {
    inner: Arc<Mutex<Inner>>,
    id: u64,
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        let mut inner = self.inner.lock().unwrap();
        inner.conns.retain(|c| c.id != self.id);
    }
}

impl LiveGuard {
    /// The client sent a voice state update for `channel` on this connection: plugin voice state
    /// updates of its account, or for that channel, go here from now on.
    pub fn mark_voice(&self, channel: Option<u64>) {
        self.inner.lock().unwrap().voice = Some((self.id, channel));
    }

    /// The connection is signed in as `account` (`None`: not known yet, nothing changes).
    pub fn belongs_to(&self, account: Option<u64>) {
        let Some(id) = account else { return };
        let mut inner = self.inner.lock().unwrap();
        inner.accounts.insert(id);
        if let Some(conn) = inner.conns.iter_mut().find(|c| c.id == self.id) {
            conn.account = account;
        }
    }
}

impl LiveGateways {
    /// Register a new connection; it becomes the newest one.
    pub fn register(&self) -> (LiveGuard, LiveRx) {
        let (tx, rx) = mpsc::channel(QUEUE);
        let mut inner = self.inner.lock().unwrap();
        inner.next_id += 1;
        let id = inner.next_id;
        inner.conns.push(Conn {
            id,
            account: None,
            tx,
        });
        let guard = LiveGuard {
            inner: self.inner.clone(),
            id,
        };
        (guard, rx)
    }

    /// How many connections are registered.
    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().conns.len()
    }

    /// Whether a connection is signed in as `account`.
    pub fn has(&self, account: u64) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.conns.iter().any(|c| c.account == Some(account))
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Hand `frames`, queued by an event of `account`, to that account's live connection, never to
    /// another account's; with the account unknown, to the newest connection. A voice state update
    /// (op 4) goes to the connection of the call it is about ([`Inner::voice`]). Returns how many
    /// were dropped (no such connection, or its queue is full); drops are logged.
    pub fn push(&self, account: Option<u64>, frames: Vec<Val>) -> usize {
        let (mut nowhere, mut busy) = (0, 0);
        for f in frames {
            let tx = {
                let inner = self.inner.lock().unwrap();
                let conn = if f.get("op").and_then(Val::as_i64) == Some(VOICE_STATE_UPDATE) {
                    inner.voice(account, &f)
                } else {
                    inner.of(account)
                };
                conn.map(|c| c.tx.clone())
            };
            match tx {
                None => nowhere += 1,
                Some(tx) => busy += usize::from(tx.try_send(f).is_err()),
            }
        }
        if nowhere > 0 {
            tracing::info!(
                "{nowhere} plugin gateway payload(s) dropped: no live gateway connection of the \
                 account they are for"
            );
        }
        if busy > 0 {
            tracing::info!(
                "{busy} plugin gateway payload(s) dropped: the gateway connection is busy or closing"
            );
        }
        nowhere + busy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(op: i64) -> Val {
        let mut v = Val::map();
        v.set("op", Val::Int(op));
        v
    }

    #[test]
    fn the_newest_connection_gets_the_frames_and_a_closed_one_is_removed() {
        let live = LiveGateways::default();
        assert_eq!(
            live.push(None, vec![frame(1)]),
            1,
            "nobody connected: dropped"
        );
        let (old_guard, mut old_rx) = live.register();
        let (new_guard, mut new_rx) = live.register();
        assert_eq!(live.len(), 2);
        assert_eq!(live.push(None, vec![frame(3), frame(4)]), 0);
        assert_eq!(new_rx.try_recv().unwrap(), frame(3));
        assert_eq!(new_rx.try_recv().unwrap(), frame(4));
        assert!(old_rx.try_recv().is_err());
        drop(new_guard);
        assert_eq!(live.len(), 1);
        live.push(None, vec![frame(5)]);
        assert_eq!(old_rx.try_recv().unwrap(), frame(5));
        drop(old_guard);
        assert!(live.is_empty());
    }

    #[test]
    fn a_voice_state_goes_to_the_connection_the_client_sent_its_own_on() {
        let live = LiveGateways::default();
        let (voice_guard, mut voice_rx) = live.register();
        let (_other_guard, mut other_rx) = live.register();
        voice_guard.mark_voice(None);
        assert_eq!(live.push(None, vec![frame(4), frame(3)]), 0);
        assert_eq!(voice_rx.try_recv().unwrap(), frame(4));
        assert!(
            voice_rx.try_recv().is_err(),
            "only the voice state goes there"
        );
        assert_eq!(other_rx.try_recv().unwrap(), frame(3));
        // Once that connection is gone, the newest one gets it again.
        drop(voice_guard);
        assert_eq!(live.push(None, vec![frame(4)]), 0);
        assert_eq!(other_rx.try_recv().unwrap(), frame(4));
    }

    #[test]
    fn frames_go_to_the_connection_of_their_account_or_nowhere() {
        let live = LiveGateways::default();
        let (first, mut first_rx) = live.register();
        first.belongs_to(Some(1));
        let (second, mut second_rx) = live.register();
        second.belongs_to(Some(2));
        assert_eq!(live.push(Some(1), vec![frame(3)]), 0);
        assert_eq!(first_rx.try_recv().unwrap(), frame(3));
        assert_eq!(live.push(Some(2), vec![frame(8)]), 0);
        assert_eq!(second_rx.try_recv().unwrap(), frame(8));
        // The first account's connection ends: nobody else's stands in, nor one not signed in yet.
        drop(first);
        let (_unknown, mut unknown_rx) = live.register();
        assert_eq!(live.push(Some(1), vec![frame(3), frame(4)]), 2);
        assert!(second_rx.try_recv().is_err() && unknown_rx.try_recv().is_err());
    }

    #[test]
    fn with_one_account_every_frame_goes_to_the_newest_connection_as_before() {
        let live = LiveGateways::default();
        let (old, mut old_rx) = live.register();
        assert_eq!(live.push(Some(1), vec![frame(3)]), 0, "not signed in yet");
        assert_eq!(old_rx.try_recv().unwrap(), frame(3));
        old.belongs_to(Some(1));
        drop(old);
        let (new, mut new_rx) = live.register();
        assert_eq!(live.push(Some(1), vec![frame(3)]), 0);
        new.belongs_to(Some(1));
        assert_eq!(live.push(Some(1), vec![frame(4)]), 0);
        assert_eq!(new_rx.try_recv().unwrap(), frame(3));
        assert_eq!(new_rx.try_recv().unwrap(), frame(4));
    }

    #[test]
    fn a_voice_state_of_another_account_leaves_the_open_call_alone() {
        let voice = |channel: &str| {
            let mut d = Val::map();
            d.set("channel_id", Val::Str(channel.into()));
            let mut v = frame(4);
            v.set("d", d);
            v
        };
        let live = LiveGateways::default();
        let (first, mut first_rx) = live.register();
        first.belongs_to(Some(1));
        let (second, mut second_rx) = live.register();
        second.belongs_to(Some(2));
        first.mark_voice(Some(70));
        // The second account joins another channel (FollowUser): its own connection.
        assert_eq!(live.push(Some(2), vec![voice("71")]), 0);
        assert_eq!(second_rx.try_recv().unwrap(), voice("71"));
        // The open call's state again (FakeDeafen), with the second account on screen.
        assert_eq!(live.push(Some(2), vec![voice("70")]), 0);
        assert_eq!(first_rx.try_recv().unwrap(), voice("70"));
        assert!(second_rx.try_recv().is_err());
    }
}
