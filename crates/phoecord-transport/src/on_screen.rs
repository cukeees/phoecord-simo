//! Which account a client window shows, with several signed in (the account switcher keeps a
//! gateway connection for each).
//!
//! Three sources, the surest first:
//! 1. the loader inside the client reads it off the account panel at each of its renders and says
//!    it here ([`put`]): directly in an in-process launch, over the pipe (`account.shown`) on the
//!    proxy transport. One entry per client, for Stable and Canary open at once;
//! 2. Phoenix's own `desktop.main_account` of `device_prefs.json`, the account switched to last
//!    ([`crate::phoenix_store::main_account`]). With one client it also outdoes a panel that has
//!    not changed since the file did: a panel not drawn again would say the old account. Not asked once
//!    two clients' data folders were seen;
//! 3. the account the client last asked Discord about a channel as.
//!
//! With none of them the answer is empty: nobody knows, and nothing may be decided on it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// The account a client's panel shows, and since when.
type Panel = (u64, Instant);

/// Each client's panel, by the client's number.
static PANELS: Mutex<BTreeMap<u64, Panel>> = Mutex::new(BTreeMap::new());

/// How often `device_prefs.json` is looked at.
const PREFS_EVERY: Duration = Duration::from_millis(500);

fn panels() -> std::sync::MutexGuard<'static, BTreeMap<u64, Panel>> {
    PANELS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `client`'s account panel shows `account`.
pub fn put(client: u64, account: u64) {
    let mut panels = panels();
    // Said again now and then: only another account is a change.
    if panels.get(&client).is_none_or(|(was, _)| *was != account) {
        panels.insert(client, (account, Instant::now()));
    }
}

/// `client` is gone.
pub fn gone(client: u64) {
    panels().remove(&client);
}

/// The accounts on screen among the `known` ones; `asked` is the account of the client's newest
/// request about a channel.
pub fn shown(known: &BTreeSet<u64>, asked: Option<u64>) -> Vec<u64> {
    let panels: Vec<Panel> = panels().values().copied().collect();
    decide(&panels, main_account, asked, known)
}

/// `prefs` is the account the file names, and when it was seen to change to it (`None`: it said
/// so from the start).
fn decide(
    panels: &[Panel],
    prefs: impl FnOnce() -> Option<(u64, Option<Instant>)>,
    asked: Option<u64>,
    known: &BTreeSet<u64>,
) -> Vec<u64> {
    let panels: Vec<Panel> = panels
        .iter()
        .copied()
        .filter(|(account, _)| known.contains(account))
        .collect();
    let mut shown: Vec<u64> = panels.iter().map(|(account, _)| *account).collect();
    if panels.len() < 2 {
        let file = prefs().filter(|(account, _)| known.contains(account));
        match (panels.first(), file) {
            (Some((_, since)), Some((account, Some(changed)))) if changed > *since => {
                shown = vec![account];
            }
            (Some(_), _) => {}
            (None, Some((account, _))) => shown.push(account),
            (None, None) => shown.extend(asked.filter(|a| known.contains(a))),
        }
    }
    shown.sort_unstable();
    shown.dedup();
    shown
}

/// What `device_prefs.json` said last.
struct Read {
    dir: PathBuf,
    /// When it was looked at.
    at: Instant,
    stamp: Option<(SystemTime, u64)>,
    account: Option<u64>,
    /// When another account was seen there.
    changed: Option<Instant>,
}

/// `desktop.main_account` and when it changed, read again only when the file did.
fn main_account() -> Option<(u64, Option<Instant>)> {
    static LAST: Mutex<Option<Read>> = Mutex::new(None);
    let dir = crate::phoenix_store::only_data_dir()?;
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let before = last.take().filter(|l| l.dir == dir);
    let read = match before {
        Some(before) if before.at.elapsed() < PREFS_EVERY => before,
        before => look(dir, before),
    };
    let answer = read.account.map(|account| (account, read.changed));
    *last = Some(read);
    answer
}

fn look(dir: PathBuf, before: Option<Read>) -> Read {
    let at = Instant::now();
    let stamp = std::fs::metadata(dir.join("device_prefs.json"))
        .ok()
        .and_then(|m| Some((m.modified().ok()?, m.len())));
    if let Some(before) = &before
        && before.stamp == stamp
    {
        return Read {
            dir,
            at,
            stamp,
            ..*before
        };
    }
    let account = crate::phoenix_store::main_account(&dir).and_then(|id| id.parse().ok());
    let changed = match &before {
        Some(before) if before.account != account => Some(at),
        Some(before) => before.changed,
        None => None,
    };
    Read {
        dir,
        at,
        stamp,
        account,
        changed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_is_surer_than_the_file_and_the_file_than_the_last_request() {
        let known = BTreeSet::from([1, 2]);
        let t0 = Instant::now();
        let later = t0 + Duration::from_secs(1);
        assert_eq!(decide(&[(2, t0)], || Some((1, None)), Some(1), &known), [2]);
        assert_eq!(decide(&[], || Some((2, None)), Some(1), &known), [2]);
        assert_eq!(decide(&[], || None, Some(1), &known), [1]);
        assert!(decide(&[], || None, None, &known).is_empty());
        // The newer of the two when they differ, with one client.
        let file = |at| move || Some((1, Some(at)));
        assert_eq!(decide(&[(2, t0)], file(later), None, &known), [1]);
        assert_eq!(decide(&[(2, later)], file(t0), None, &known), [2]);
        assert_eq!(decide(&[(2, t0), (2, t0)], file(later), None, &known), [2]);
    }

    #[test]
    fn an_account_nobody_signed_in_here_says_nothing() {
        let known = BTreeSet::from([1, 2]);
        let nine = (9, Instant::now());
        assert_eq!(decide(&[nine], || Some((1, None)), None, &known), [1]);
        assert_eq!(decide(&[], || Some((9, None)), Some(2), &known), [2]);
        assert!(decide(&[nine], || Some((9, None)), Some(9), &known).is_empty());
    }

    #[test]
    fn the_file_is_followed_when_another_account_is_written_to_it() {
        let dir = std::env::temp_dir().join(format!("phoecord-shown-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |text: &str| std::fs::write(dir.join("device_prefs.json"), text).unwrap();
        write(r#"{"desktop.main_account":"1"}"#);
        let first = look(dir.clone(), None);
        assert_eq!((first.account, first.changed), (Some(1), None));
        write(r#"{"desktop.main_account":"1","a":1}"#);
        let other_key = look(dir.clone(), Some(first));
        assert_eq!((other_key.account, other_key.changed), (Some(1), None));
        write(r#"{"desktop.main_account":"22","a":1}"#);
        let switched = look(dir.clone(), Some(other_key));
        assert_eq!(switched.account, Some(22));
        assert!(switched.changed.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_clients_show_two_accounts_until_one_closes() {
        let known = BTreeSet::from([71, 72, 73]);
        put(u64::MAX, 71);
        put(u64::MAX - 1, 72);
        assert_eq!(shown(&known, Some(73)), [71, 72]);
        // The account switcher in one of them.
        put(u64::MAX, 73);
        assert_eq!(shown(&known, None), [72, 73]);
        gone(u64::MAX - 1);
        assert_eq!(shown(&known, None), [73]);
        gone(u64::MAX);
    }
}
