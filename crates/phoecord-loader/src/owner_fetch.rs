//! The owner of a server the loader's names model never read from the gateway.
//!
//! On a proxy launch the loader sees the gateway through the read-only inflate hook only; the
//! REST answers that name an owner reach the proxy alone. When a member list is drawn for a server
//! with no known owner, [`want`] asks the proxy (`owner.get`), on a thread of its own, and puts the
//! answer in the names model, so the crown shows from the next draw. Once it answered, it is not
//! asked about that server again; while it does not answer (it may be starting again), it is
//! asked anew after [`AGAIN`].

use crate::ipc::Msg;
use phoecord_plugins::names::shared_names;
use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Servers asked about; with the time a server is to be asked about again when the proxy did not
/// answer, `None` while it is being asked and once it answered.
static ASKED: Mutex<BTreeMap<u64, Option<Instant>>> = Mutex::new(BTreeMap::new());
/// The most servers asked about.
const MOST: usize = 200;
/// Tries per server, a few seconds apart: the proxy may not be connected yet.
const TRIES: u32 = 3;
/// How long after unanswered tries a server is asked about again.
const AGAIN: Duration = Duration::from_secs(60);

/// Whether `guild` is to be asked about at `now`: `Some(true)` for the first time, `Some(false)`
/// for a new round after no answer. It is marked as being asked about then.
fn due(guild: u64, now: Instant) -> Option<bool> {
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    let first = match asked.get(&guild) {
        None if asked.len() >= MOST => return None,
        None => true,
        Some(Some(at)) if now >= *at => false,
        Some(_) => return None,
    };
    asked.insert(guild, None);
    Some(first)
}

/// The proxy did not answer about `guild`.
fn unanswered(guild: u64, now: Instant) {
    ASKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(guild, Some(now + AGAIN));
}

/// Asks the proxy, off the calling thread, who owns `guild`, unless it answered before or was
/// asked a moment ago.
pub fn want(guild: u64) {
    let Some(first) = due(guild, Instant::now()) else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("phoecord-owner".into())
        .spawn(move || ask(guild, first));
    if let Err(e) = spawned {
        crate::log::Logger::from_env().log(&format!(
            "owner of server {guild}: no thread to ask the proxy ({e})"
        ));
        unanswered(guild, Instant::now());
    }
}

fn ask(guild: u64, first: bool) {
    let log = |line: &str| crate::log::Logger::from_env().log(line);
    for _ in 0..TRIES {
        let answer = crate::pipe::current_pipe_name()
            .and_then(|name| crate::pipe::request(&name, &Msg::OwnerGet { id: 1, guild }));
        match answer {
            Ok(Msg::OwnerValue {
                owner: Some(owner),
                data,
                ..
            }) => {
                if let Some(data) = data {
                    // Roles and owner as a server object: the names model reads it as it reads
                    // a `GUILD_UPDATE`.
                    shared_names().observe("GUILD_UPDATE", &phoecord_core::Val::from_json(data));
                }
                shared_names().set_owner(guild, owner);
                log(&format!("owner of server {guild}: learnt from the proxy"));
                return;
            }
            Ok(Msg::OwnerValue { owner: None, .. }) => {
                return log(&format!(
                    "owner of server {guild}: the proxy does not know it either (see phoecord.log)"
                ));
            }
            Ok(_) | Err(_) => std::thread::sleep(Duration::from_secs(3)),
        }
    }
    if first {
        log(&format!(
            "owner of server {guild}: no answer from the proxy; asked again while its members show"
        ));
    }
    unanswered(guild, Instant::now());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_is_asked_about_once_and_again_only_after_no_answer() {
        let (guild, now) = (777_000_001, Instant::now());
        assert_eq!(due(guild, now), Some(true));
        assert_eq!(due(guild, now + 2 * AGAIN), None, "asked, or answered");
        assert_eq!(due(777_000_002, now), Some(true));
        unanswered(guild, now);
        assert_eq!(due(guild, now), None, "not at every draw");
        assert_eq!(due(guild, now + AGAIN), Some(false));
        assert_eq!(due(guild, now + 2 * AGAIN), None);
    }
}
