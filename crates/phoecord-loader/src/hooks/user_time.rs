//! TimezoneDB's entry in the user's context menu: "Local time: 14:05", from the plugin's clock of
//! that user ([`phoecord_plugins::timezone_db::Zones::clock_of_user`]).
//!
//! In an in-process launch the plugin is in this process. On the proxy transport the clock is
//! asked over the pipe (`zone.user.get`), off the UI thread: the menu's first frame waits a few
//! milliseconds for the proxy ([`WAIT`]), never for the service. While the service is still being
//! asked about the user the entry stands without a time; if it then says they set no zone, the entry
//! leaves the menu, also an open one (the menu is built on every frame). A user known to have no
//! zone gets no entry.

use super::ask::{self, Asked};
use crate::ipc::Msg;
use phoecord_plugins::timezone_db::{self, Clock};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// How long the first frame of a menu waits for the proxy, as the menu gate does.
const WAIT: Duration = Duration::from_millis(40);
const STALE: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(1);
/// The most labels made: the times of a day in both forms, in a few languages.
const LABELS: usize = 8192;

/// What the entry says about a user.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shown {
    /// No zone: no entry.
    Out,
    /// Not known yet: the entry's own label.
    Plain,
    /// The clock, `14:05`.
    Time(String),
}

/// `clock`: `None` before the first answer.
fn decide(clock: Option<Clock>, now_ms: i64) -> Shown {
    let Some(clock) = clock else {
        return Shown::Plain;
    };
    let time = clock
        .offset_min
        .and_then(|offset| timezone_db::offset_time(offset, clock.h24, now_ms));
    match time {
        Some(time) => Shown::Time(time),
        None if clock.pending => Shown::Plain,
        None => Shown::Out,
    }
}

/// The clock of `user` where the plugin runs; `None`: no answer yet.
fn clock_of(user: u64) -> Option<Clock> {
    if crate::worker::in_process().is_some() {
        return Some(timezone_db::shared_zones().clock_of_user(user));
    }
    static ASKED: OnceLock<Option<Arc<Asked<u64, Clock>>>> = OnceLock::new();
    ASKED
        .get_or_init(|| {
            let fetch = |user| {
                let name = crate::pipe::current_pipe_name().ok()?;
                match crate::pipe::request(&name, &Msg::ZoneUserGet { id: 1, user }).ok()? {
                    // Asked again soon: the answer is on its way.
                    Msg::ZoneValue {
                        offset_min: None,
                        pending: true,
                        ..
                    } => Some(None),
                    Msg::ZoneValue {
                        offset_min, h24, ..
                    } => Some(Some(Clock {
                        offset_min,
                        h24,
                        pending: false,
                    })),
                    _ => None,
                }
            };
            ask::spawn("phoecord-user-time", STALE, RETRY, fetch).ok()
        })
        .as_ref()?
        .get_waiting(user, Instant::now(), WAIT)
}

/// The label of the entry for `user`, from its own `label`; `None` leaves the entry out.
pub fn label(label: &'static str, user: u64) -> Option<&'static str> {
    let now_ms = crate::ui::clock::now() * 1000;
    match decide(clock_of(user), now_ms) {
        Shown::Out => None,
        Shown::Plain => Some(label),
        Shown::Time(time) => Some(kept(format!("{label}: {time}")).unwrap_or(label)),
    }
}

/// `text` for as long as the client may hold it (a menu record points at its label): one copy of
/// each, at most [`LABELS`].
fn kept(text: String) -> Option<&'static str> {
    static KEPT: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut kept = KEPT
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = kept.get(&text) {
        return Some(known);
    }
    if kept.len() >= LABELS {
        return None;
    }
    let leaked: &'static str = Box::leak(text.clone().into_boxed_str());
    kept.insert(text, leaked);
    Some(leaked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_shows_the_time_and_leaves_once_no_zone_is_known() {
        let clock = |offset_min, pending| {
            Some(Clock {
                offset_min,
                h24: true,
                pending,
            })
        };
        let noon = 12 * 3_600_000;
        let time = Shown::Time("14:00".into());
        assert_eq!(decide(clock(Some(120), false), noon), time);
        assert_eq!(decide(clock(Some(120), true), noon), time);
        assert_eq!(decide(clock(None, false), noon), Shown::Out);
        // The service is being asked, or the proxy did not answer in time.
        assert_eq!(decide(clock(None, true), noon), Shown::Plain);
        assert_eq!(decide(None, noon), Shown::Plain);
    }

    #[test]
    fn a_label_is_kept_once() {
        let a = kept("Local time: 14:00".into()).unwrap();
        let b = kept("Local time: 14:00".into()).unwrap();
        assert!(std::ptr::eq(a, b));
    }
}
