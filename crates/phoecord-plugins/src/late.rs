//! Messages that went on to the client before a plugin had looked up what it adds to them.
//!
//! A lookup (`Host::rest`, `Host::fetch`) takes as long as the network does, and the gateway
//! waits for `on_event`: a plugin that asks inside a `MESSAGE_CREATE` holds up every message
//! behind it. Instead the message goes on as it is, its copy waits here ([`Late::wait`]), a timer
//! of the plugin asks, and the client gets a `MESSAGE_UPDATE` with only the fields that changed
//! ([`update`]).
//!
//! The copy follows what happens to the message meanwhile ([`Late::saw`], called by the transport
//! with each frame as it goes to the client, after all plugins): an edit replaces its fields, a
//! deletion ends the wait. So a late update never brings back an older text, embed or message.
//! The plugins share one store: two that both add to `embeds` build on each other's result.

use crate::state::dispatch_data;
use phoecord_core::plugin::TIMER_EVENT;
use phoecord_core::{Host, Val};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// How soon after its message the first lookup starts.
pub const SOON_MS: u64 = 50;
/// Messages waiting at once; the oldest goes first.
const CAP: usize = 200;
/// How long one waits.
const TTL: Duration = Duration::from_secs(600);
/// A timer this late does not come any more (the plugin was off when it was due).
const LOST: Duration = Duration::from_secs(2);
/// How the tag of a [`Late`] timer begins. The driver runs these one after the other, whatever
/// their plugin: an update goes out when its timer ends, and of two that build on each other's
/// result the newer one has to go last.
pub const TAG: &str = "late:";

struct Waiting {
    id: u64,
    /// The account whose gateway brought it: the lookups leave as that one.
    account: Option<u64>,
    msg: Val,
    since: Instant,
    plugins: Vec<&'static str>,
}

struct Timer {
    plugin: &'static str,
    account: Option<u64>,
    due: Instant,
}

#[derive(Default)]
struct Inner {
    waiting: VecDeque<Waiting>,
    timers: Vec<Timer>,
}

#[derive(Default)]
pub struct Late(Mutex<Inner>);

/// The one store of the process. In this crate's tests each caller gets its own.
pub fn shared() -> Arc<Late> {
    static SHARED: OnceLock<Arc<Late>> = OnceLock::new();
    if cfg!(test) {
        return Arc::default();
    }
    SHARED.get_or_init(Arc::default).clone()
}

/// A message event as it goes to the client (`dropped`: it does not), for the shared store.
pub fn saw_frame(name: &str, d: &Val, dropped: bool) {
    match d.id_at(&["id"]) {
        Some(id) if dropped => shared().forget(&[id]),
        _ => shared().saw(name, d),
    }
}

/// Puts the fields of `from` over those of `into`.
fn merge(into: &mut Val, from: &Val) {
    let Val::Map(fields) = from else { return };
    for (key, value) in fields {
        if let Some(key) = key.as_str() {
            into.set(key, value.clone());
        }
    }
}

/// The `MESSAGE_UPDATE` that gives the client `keys` of `msg`, and nothing else.
pub fn update(msg: &Val, keys: &[&str]) -> Val {
    let mut d = Val::map();
    for key in ["id", "channel_id", "guild_id"].iter().chain(keys) {
        if let Some(v) = msg.get(key) {
            d.set(key, v.clone());
        }
    }
    let mut frame = Val::map();
    frame.set("op", Val::Int(0));
    frame.set("t", Val::Str("MESSAGE_UPDATE".into()));
    frame.set("d", d);
    frame
}

/// A plugin's own timer that is not set twice, for work with no message to it. The host drops a
/// timer that falls due while its plugin is off, so one that is overdue counts as not set: a mere
/// flag would then hold the plugin's work up until the next start.
#[derive(Debug, Default)]
pub struct Alarm(Option<Instant>);

impl Alarm {
    pub fn is_set(&self) -> bool {
        self.0.is_some_and(|due| Instant::now() < due + LOST)
    }

    /// The timer was scheduled, or its work runs and takes at most `ms`.
    pub fn set(&mut self, ms: u64) {
        self.0 = Some(Instant::now() + Duration::from_millis(ms));
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }

    /// As it stands once the timer was due with the plugin off.
    #[cfg(test)]
    pub fn lose(&mut self) {
        self.0 = Instant::now().checked_sub(LOST);
    }
}

impl Late {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `plugin` has something left to look up for `msg`: keeps it and comes back in `after_ms`.
    /// `false` for a message that cannot be updated (no ids) and on a host without timers.
    pub fn wait(
        &self,
        host: &mut dyn Host,
        plugin: &'static str,
        msg: &Val,
        after_ms: u64,
    ) -> bool {
        let (Some(id), Some(_)) = (msg.id_at(&["id"]), msg.id_at(&["channel_id"])) else {
            return false;
        };
        if !self.come_back(host, plugin, after_ms) {
            return false;
        }
        let account = host.self_id();
        let mut inner = self.lock();
        if let Some(known) = inner.waiting.iter_mut().find(|w| w.id == id) {
            merge(&mut known.msg, msg);
            if !known.plugins.contains(&plugin) {
                known.plugins.push(plugin);
            }
            return true;
        }
        if inner.waiting.len() >= CAP {
            inner.waiting.pop_front();
        }
        inner.waiting.push_back(Waiting {
            id,
            account,
            msg: msg.clone(),
            since: Instant::now(),
            plugins: vec![plugin],
        });
        true
    }

    /// A timer for `plugin` in `after_ms`, unless one of this account comes sooner.
    pub fn come_back(&self, host: &mut dyn Host, plugin: &'static str, after_ms: u64) -> bool {
        let account = host.self_id();
        let now = Instant::now();
        let due = now + Duration::from_millis(after_ms);
        let mut inner = self.lock();
        inner.timers.retain(|t| t.due + LOST > now);
        let same = |t: &Timer| t.plugin == plugin && t.account == account;
        if inner.timers.iter().any(|t| same(t) && t.due <= due) {
            return true;
        }
        let tag = format!("{TAG}{}", account.unwrap_or(0));
        host.cancel_schedule(&tag);
        inner.timers.retain(|t| !same(t));
        let set = host.schedule_as_event(after_ms, &tag).is_ok();
        if set {
            inner.timers.push(Timer {
                plugin,
                account,
                due,
            });
        }
        set
    }

    /// Whether this event is the timer of [`Late::wait`] for `plugin`.
    pub fn is_due(&self, host: &dyn Host, plugin: &'static str, name: &str, payload: &Val) -> bool {
        let tag = dispatch_data(payload).str_at(&["tag"]);
        if name != TIMER_EVENT || !tag.is_some_and(|t| t.starts_with(TAG)) {
            return false;
        }
        let account = host.self_id();
        self.lock()
            .timers
            .retain(|t| t.plugin != plugin || t.account != account);
        true
    }

    /// The messages of this account `plugin` has left, the oldest first, as they are now.
    pub fn of(&self, host: &dyn Host, plugin: &'static str) -> Vec<(u64, Val)> {
        let account = host.self_id();
        let mut inner = self.lock();
        inner.waiting.retain(|w| w.since.elapsed() < TTL);
        inner
            .waiting
            .iter()
            .filter(|w| w.account == account && w.plugins.contains(&plugin))
            .map(|w| (w.id, w.msg.clone()))
            .collect()
    }

    /// Runs `f` on message `id` as it is now, unless it is gone; `false` ends the plugin's wait
    /// for it. No event of the message is noted meanwhile, so `f` must not ask the network.
    pub fn settle(&self, plugin: &'static str, id: u64, f: impl FnOnce(&mut Val) -> bool) {
        let mut inner = self.lock();
        let Some(at) = inner.waiting.iter().position(|w| w.id == id) else {
            return;
        };
        let known = &mut inner.waiting[at];
        if known.plugins.contains(&plugin) && !f(&mut known.msg) {
            known.plugins.retain(|p| *p != plugin);
            if known.plugins.is_empty() {
                inner.waiting.remove(at);
            }
        }
    }

    /// A message event (`d` of the frame) as the client gets it.
    pub fn saw(&self, name: &str, d: &Val) {
        match name {
            "MESSAGE_CREATE" | "MESSAGE_UPDATE" => {
                let Some(id) = d.id_at(&["id"]) else { return };
                if let Some(known) = self.lock().waiting.iter_mut().find(|w| w.id == id) {
                    merge(&mut known.msg, d);
                }
            }
            "MESSAGE_DELETE" => {
                if let Some(id) = d.id_at(&["id"]) {
                    self.forget(&[id]);
                }
            }
            "MESSAGE_DELETE_BULK" => {
                let ids = d.get("ids").map(Val::as_list).unwrap_or_default();
                self.forget(&ids.iter().filter_map(Val::snowflake).collect::<Vec<_>>());
            }
            _ => {}
        }
    }

    /// Messages the client has no more, or never got.
    pub fn forget(&self, ids: &[u64]) {
        self.lock().waiting.retain(|w| !ids.contains(&w.id));
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.lock().waiting.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const MSG: &str = r#"{"id":"1","channel_id":"7","content":"old","embeds":[]}"#;

    #[test]
    fn a_waiting_message_follows_its_edits_and_ends_with_its_deletion() {
        let late = Late::default();
        let mut h = Rec::default();
        assert!(late.wait(&mut h, "a", &j(MSG), SOON_MS));
        late.saw("MESSAGE_UPDATE", &j(r#"{"id":"1","content":"new"}"#));
        let (_, msg) = &late.of(&h, "a")[0];
        assert_eq!(msg.str_at(&["content"]), Some("new"));
        assert!(late.of(&h, "b").is_empty());
        late.saw("MESSAGE_DELETE", &j(r#"{"id":"1","channel_id":"7"}"#));
        assert!(late.is_empty());
        late.wait(&mut h, "a", &j(MSG), SOON_MS);
        late.saw("MESSAGE_DELETE_BULK", &j(r#"{"ids":["1","2"]}"#));
        late.settle("a", 1, |_| panic!("it is gone"));
    }

    #[test]
    fn two_plugins_build_on_each_others_result() {
        let late = Late::default();
        let mut h = Rec::default();
        late.wait(&mut h, "a", &j(MSG), SOON_MS);
        late.wait(&mut h, "b", &j(MSG), SOON_MS);
        late.settle("a", 1, |msg| {
            msg.set("embeds", j(r#"[{"title":"a"}]"#));
            false
        });
        late.settle("b", 1, |msg| {
            assert_eq!(msg.get("embeds").unwrap().as_list().len(), 1);
            false
        });
        assert!(late.is_empty());
    }

    #[test]
    fn one_timer_per_plugin_and_account_the_sooner_one() {
        let late = Late::default();
        let mut h = Rec {
            self_id: Some(5),
            ..Rec::default()
        };
        assert!(late.come_back(&mut h, "a", 5000));
        assert!(late.come_back(&mut h, "a", 9000));
        assert_eq!(h.scheduled.len(), 1);
        assert!(late.come_back(&mut h, "a", 50));
        assert_eq!(h.scheduled[1], (50, "late:5".to_string()));
        assert_eq!(h.cancelled.last().unwrap(), "late:5");
        let tick = j(r#"{"d":{"tag":"late:5"}}"#);
        assert!(late.is_due(&h, "a", TIMER_EVENT, &tick));
        assert!(late.come_back(&mut h, "a", 5000));
        assert_eq!(h.scheduled.len(), 3);
        // The other account's messages are not this one's to look up.
        late.wait(&mut h, "a", &j(MSG), SOON_MS);
        h.self_id = Some(6);
        assert!(late.of(&h, "a").is_empty());
    }

    #[test]
    fn an_update_carries_only_what_changed() {
        assert_eq!(
            update(&j(MSG), &["embeds"]).get("d"),
            Some(&j(r#"{"id":"1","channel_id":"7","embeds":[]}"#))
        );
    }
}
