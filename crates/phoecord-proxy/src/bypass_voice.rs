//! What the loader saw of voice on this network (experimental, `docs/BYPASS.md`): it sends each
//! outcome over the pipe, and the ladder reads the latest one here.

use std::sync::Mutex;
use std::time::Instant;

/// One voice connection's outcome.
#[derive(Clone, Copy, Debug)]
pub struct Outcome {
    /// Whether the voice server answered.
    pub works: bool,
    pub at: Instant,
}

static LATEST: Mutex<Option<Outcome>> = Mutex::new(None);

/// Keeps `works` as the latest outcome.
pub fn report(works: bool) {
    let mut latest = LATEST.lock().unwrap_or_else(|e| e.into_inner());
    *latest = Some(Outcome {
        works,
        at: Instant::now(),
    });
}

/// The latest outcome of this run.
pub fn latest() -> Option<Outcome> {
    *LATEST.lock().unwrap_or_else(|e| e.into_inner())
}
