//! Answers asked of the proxy off the UI thread. On the proxy transport the plugins run in the
//! proxy, so what a surface draws has to be asked for over the pipe: [`Asked::get`] returns what
//! was last answered, at once, and queues the question when that answer is missing or old.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The most keys kept; past it the answers start over.
const MAX_KEYS: usize = 10_000;
/// How long [`Asked::get_waiting`] stops waiting after a wait that ran out.
const PAUSE: Duration = Duration::from_secs(5);

/// The answer, if there is one, when it was last asked and whether it ever was answered.
type Entry<V> = (Option<V>, Instant, bool);

/// What is known about each key asked for.
pub struct Asked<K, V> {
    known: Mutex<HashMap<K, Entry<V>>>,
    ask: Mutex<Sender<K>>,
    /// How old an answer gets before it is asked again.
    stale: Duration,
    /// How soon a key with no answer is asked about again.
    retry: Duration,
    answered: Condvar,
    /// No waiting before this: the proxy was too slow.
    paused: Mutex<Option<Instant>>,
}

impl<K: Copy + Eq + Hash, V: Copy> Asked<K, V> {
    /// The store and the questions it will send.
    pub fn new(stale: Duration, retry: Duration) -> (Asked<K, V>, Receiver<K>) {
        let (ask, asked) = channel();
        let store = Asked {
            known: Mutex::new(HashMap::new()),
            ask: Mutex::new(ask),
            stale,
            retry,
            answered: Condvar::new(),
            paused: Mutex::new(None),
        };
        (store, asked)
    }

    /// The last answer for `key`; asks again when there is none or it is old.
    pub fn get(&self, key: K, now: Instant) -> Option<V> {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let (answer, due, answered) = match known.get(&key) {
            Some(&(answer, asked, answered)) => {
                let wait = if answer.is_some() {
                    self.stale
                } else {
                    self.retry
                };
                let due = now.saturating_duration_since(asked) >= wait;
                (answer, due, answered)
            }
            None => (None, true, false),
        };
        if due {
            if known.len() >= MAX_KEYS {
                known.clear();
            }
            known.insert(key, (answer, now, answered));
            let ask = self.ask.lock().unwrap_or_else(PoisonError::into_inner);
            // A closed channel only means nobody answers.
            let _ = ask.send(key);
        }
        answer
    }

    /// [`Asked::get`], waiting up to `limit` for the first answer about `key`: for what must be
    /// there the first time it is drawn (a message row's height is measured once). A wait that
    /// runs out stops the waiting for a while, so a stuck proxy costs one `limit`, not one a row.
    pub fn get_waiting(&self, key: K, now: Instant, limit: Duration) -> Option<V> {
        let first = !self
            .known
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&key);
        let answer = self.get(key, now);
        let mut paused = self.paused.lock().unwrap_or_else(PoisonError::into_inner);
        if !first || paused.is_some_and(|until| now < until) {
            return answer;
        }
        // `get` left the entry with the time of this question; an answer marks it.
        let known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let (known, waited) = self
            .answered
            .wait_timeout_while(known, limit, |known| {
                !known.get(&key).is_some_and(|entry| entry.2)
            })
            .unwrap_or_else(PoisonError::into_inner);
        if waited.timed_out() {
            *paused = Some(now + PAUSE);
        }
        known.get(&key).and_then(|entry| entry.0)
    }

    /// Keeps an answer; `None` forgets the last one. Returns the one it replaced.
    pub fn answer(&self, key: K, answer: Option<V>) -> Option<V> {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let (last, asked) = known
            .get(&key)
            .map_or_else(|| (None, Instant::now()), |&(last, at, _)| (last, at));
        known.insert(key, (answer, asked, true));
        self.answered.notify_all();
        last
    }
}

/// A single question the UI thread waits for, with the same pause: after a wait that ran out
/// nothing is asked for a while, so a stuck proxy costs one `limit`, not one a click.
pub struct Wait {
    paused: Mutex<Option<Instant>>,
}

impl Wait {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Wait {
        Wait {
            paused: Mutex::new(None),
        }
    }

    /// `question`'s answer, asked on a thread named `name` and waited for at most `limit`.
    pub fn ask<T: Send + 'static>(
        &self,
        name: &str,
        now: Instant,
        limit: Duration,
        question: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, String> {
        let mut paused = self.paused.lock().unwrap_or_else(PoisonError::into_inner);
        if paused.is_some_and(|until| now < until) {
            return Err("the proxy was too slow a moment ago; not asked".into());
        }
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _ = tx.send(question());
            })
            .map_err(|e| format!("no thread ({e})"))?;
        rx.recv_timeout(limit).map_err(|_| {
            *paused = Some(now + PAUSE);
            format!("the proxy did not answer within {} ms", limit.as_millis())
        })
    }
}

/// Starts a thread named `name` that answers each question with `fetch`; its `None` (the proxy
/// could not be reached) keeps the last answer.
pub fn spawn<K, V>(
    name: &str,
    stale: Duration,
    retry: Duration,
    fetch: impl Fn(K) -> Option<Option<V>> + Send + 'static,
) -> std::io::Result<Arc<Asked<K, V>>>
where
    K: Copy + Eq + Hash + Send + 'static,
    V: Copy + Send + 'static,
{
    spawn_telling(name, stale, retry, fetch, |_, _, _| {})
}

/// [`spawn`], telling `kept` each answer after it is kept: the key, the answer before it and the
/// new one. What was drawn without the answer can then be drawn again.
pub fn spawn_telling<K, V>(
    name: &str,
    stale: Duration,
    retry: Duration,
    fetch: impl Fn(K) -> Option<Option<V>> + Send + 'static,
    kept: impl Fn(K, Option<V>, Option<V>) + Send + 'static,
) -> std::io::Result<Arc<Asked<K, V>>>
where
    K: Copy + Eq + Hash + Send + 'static,
    V: Copy + Send + 'static,
{
    let (store, asked) = Asked::new(stale, retry);
    let store = Arc::new(store);
    let answers = store.clone();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            for key in asked {
                if let Some(answer) = fetch(key) {
                    let last = answers.answer(key, answer);
                    kept(key, last, answer);
                }
            }
        })?;
    Ok(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STALE: Duration = Duration::from_secs(60);
    const RETRY: Duration = Duration::from_secs(5);

    #[test]
    fn a_wait_that_ran_out_pauses_the_next_ones() {
        let (wait, start) = (Wait::new(), Instant::now());
        let limit = Duration::from_secs(5);
        assert_eq!(wait.ask("wait-test", start, limit, || 6), Ok(6));
        let short = Duration::from_millis(10);
        let stuck = || std::thread::sleep(Duration::from_millis(300));
        assert!(wait.ask("wait-test", start, short, stuck).is_err());
        let asked = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = asked.clone();
        let mark = move || seen.store(true, std::sync::atomic::Ordering::Relaxed);
        let before = Instant::now();
        assert!(wait.ask("wait-test", start, limit, mark).is_err());
        assert!(before.elapsed() < limit);
        assert!(!asked.load(std::sync::atomic::Ordering::Relaxed));
        assert_eq!(wait.ask("wait-test", start + PAUSE, limit, || 7), Ok(7));
    }

    #[test]
    fn it_asks_once_per_wait_and_keeps_the_answer() {
        let (store, asked) = Asked::<u64, u64>::new(STALE, RETRY);
        let start = Instant::now();
        assert_eq!(store.get(1, start), None);
        assert_eq!(store.get(1, start), None);
        assert_eq!(store.get(1, start + RETRY), None);
        assert_eq!(asked.try_iter().count(), 2);
        store.answer(1, Some(7));
        assert_eq!(store.get(1, start + RETRY), Some(7));
        assert_eq!(asked.try_iter().count(), 0);
        assert_eq!(store.get(1, start + RETRY + STALE), Some(7));
        assert_eq!(asked.try_iter().count(), 1);
        store.answer(1, None);
        assert_eq!(store.get(1, start + RETRY + STALE), None);
    }

    #[test]
    fn the_first_question_waits_for_its_answer_and_gives_up_in_time() {
        let limit = Duration::from_secs(5);
        let store = spawn("ask-test", STALE, RETRY, |key: u64| Some(Some(key * 2))).unwrap();
        assert_eq!(store.get_waiting(3, Instant::now(), limit), Some(6));
        // What was kept is told, with the answer before it.
        let (tell, told) = channel();
        let store = spawn_telling(
            "ask-test-told",
            STALE,
            RETRY,
            |key: u64| Some(Some(key * 2)),
            move |key, last, now| tell.send((key, last, now)).unwrap(),
        )
        .unwrap();
        store.get(3, Instant::now());
        assert_eq!(told.recv_timeout(limit), Ok((3, None, Some(6))));
        // Nobody answers: one wait runs out, and the next key is not waited for.
        let (stuck, _asked) = Asked::<u64, u64>::new(STALE, RETRY);
        let short = Duration::from_millis(10);
        let start = Instant::now();
        assert_eq!(stuck.get_waiting(1, start, short), None);
        assert_eq!(stuck.get_waiting(2, start, limit), None);
        assert!(start.elapsed() < limit);
    }
}
