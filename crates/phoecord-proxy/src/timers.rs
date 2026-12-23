//! The proxy's timer driver: a task that sleeps until the earliest plugin timer
//! (`Host::schedule`) is due and fires it through [`Proxy::fire_timer_as`]. The store of pending
//! timers is [`phoecord_transport::timers::Timers`].
//!
//! One plugin's timers fire in order, one after the other, but no plugin waits for another's: a
//! timer that asks Discord or downloads a list takes as long as the answer does (ValidUser's
//! lookups held up to 2.5 s in a real session), and what the user just clicked in another plugin
//! often runs from a timer too. Only the timers of [`late`] wait for each other, since their
//! updates build on each other.

use crate::Proxy;
use phoecord_plugins::late;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Instant;

pub use phoecord_transport::timers::*;

/// Whose timers fire right now. Their next ones stay in the store until these are done, so a
/// running timer can still cancel them.
#[derive(Default)]
struct Running {
    plugins: HashSet<String>,
    late: bool,
}

type Shared = Arc<Mutex<Running>>;

fn lock(running: &Shared) -> MutexGuard<'_, Running> {
    running.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Timers taken from the store that fire one after the other: one plugin's, or those of every
/// plugin with a [`late`] one.
#[derive(Default)]
struct Batch {
    plugins: Vec<String>,
    late: bool,
    /// The account, the plugin and the tag of each.
    due: Vec<(Option<u64>, String, String)>,
}

/// What is due, in batches that need not wait for each other.
fn batches(due: Vec<(Option<u64>, String, String)>) -> Vec<Batch> {
    let with_late: HashSet<String> = due
        .iter()
        .filter(|(_, _, tag)| tag.starts_with(late::TAG))
        .map(|(_, plugin, _)| plugin.clone())
        .collect();
    let mut all: Vec<Batch> = Vec::new();
    for timer in due {
        let plugin = &timer.1;
        let late = with_late.contains(plugin);
        let at = all
            .iter()
            .position(|b| (late && b.late) || b.plugins.contains(plugin));
        let at = at.unwrap_or_else(|| {
            all.push(Batch::default());
            all.len() - 1
        });
        let batch = &mut all[at];
        batch.late |= late;
        if !batch.plugins.contains(plugin) {
            batch.plugins.push(plugin.clone());
        }
        batch.due.push(timer);
    }
    all
}

/// A batch is firing; dropped, the next timers of its plugins may.
struct Firing {
    running: Shared,
    plugins: Vec<String>,
    late: bool,
    timers: Arc<Timers>,
}

impl Firing {
    fn begin(running: &Shared, batch: &Batch, timers: &Arc<Timers>) -> Firing {
        let mut r = lock(running);
        r.plugins.extend(batch.plugins.iter().cloned());
        r.late |= batch.late;
        Firing {
            running: running.clone(),
            plugins: batch.plugins.clone(),
            late: batch.late,
            timers: timers.clone(),
        }
    }
}

impl Drop for Firing {
    fn drop(&mut self) {
        let mut r = lock(&self.running);
        for plugin in &self.plugins {
            r.plugins.remove(plugin);
        }
        if self.late {
            r.late = false;
        }
        drop(r);
        self.timers.wake();
    }
}

/// The driver: sleeps until the earliest timer is due (or until the store changes), then fires
/// what is due, each batch on a task of its own. Ends when the proxy is gone.
pub(crate) async fn drive(proxy: Weak<Proxy>, timers: Arc<Timers>) {
    let running = Shared::default();
    let may_fire = |plugin: &str, tag: &str| {
        let r = lock(&running);
        !r.plugins.contains(plugin) && !(r.late && tag.starts_with(late::TAG))
    };
    loop {
        let changed = timers.changed();
        tokio::pin!(changed);
        // Take the permit of a change made before this point, so it is not missed.
        changed.as_mut().enable();
        match timers.next_due_of(may_fire) {
            None => changed.await,
            Some(due) => {
                tokio::select! {
                    _ = tokio::time::sleep_until(tokio::time::Instant::from_std(due)) => {}
                    _ = &mut changed => {}
                }
            }
        }
        let Some(proxy) = proxy.upgrade() else { return };
        for batch in batches(timers.take_due_of(Instant::now(), may_fire)) {
            let firing = Firing::begin(&running, &batch, &timers);
            let proxy = proxy.clone();
            tokio::spawn(async move {
                let _firing = firing;
                for (account, plugin, tag) in batch.due {
                    proxy.fire_timer_as(account, &plugin, &tag);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_fire_apart_but_the_late_updates_together() {
        let due = [
            ("a", "x"),
            ("b", "late:5"),
            ("a", "y"),
            ("c", "z"),
            ("c", "late:5"),
        ]
        .map(|(plugin, tag)| (None, plugin.to_string(), tag.to_string()));
        let got: Vec<(bool, Vec<String>)> = batches(due.to_vec())
            .into_iter()
            .map(|b| {
                let tags = b.due.into_iter().map(|(_, p, t)| format!("{p} {t}"));
                (b.late, tags.collect())
            })
            .collect();
        let of = |tags: &[&str]| tags.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            got,
            [
                (false, of(&["a x", "a y"])),
                (true, of(&["b late:5", "c z", "c late:5"])),
            ]
        );
    }
}
