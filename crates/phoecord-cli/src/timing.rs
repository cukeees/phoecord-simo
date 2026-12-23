//! Where the time of `phoecord launch` goes (2026-12-12: the "Discord Phoenix (PhoeCord)"
//! shortcut felt slow). Every step of a launch logs one `launch timing:` line to
//! `phoecord.log`, so a slow start shows which step took it: step time, and time since the
//! process started.

use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Set by the first copy of `run` / `launch` for the copy it starts without a window: when the
/// first copy began, in milliseconds since the Unix epoch.
pub const ENV_T0: &str = "PHOECORD_LAUNCH_T0";

struct Clock {
    start: Instant,
    last: Instant,
}

fn clock() -> &'static Mutex<Clock> {
    static CLOCK: OnceLock<Mutex<Clock>> = OnceLock::new();
    CLOCK.get_or_init(|| {
        let now = Instant::now();
        Mutex::new(Clock {
            start: now,
            last: now,
        })
    })
}

/// Starts the clock: call first thing in `main`.
pub fn begin() {
    let _ = clock();
}

/// Now, in milliseconds since the Unix epoch.
pub fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The line for a step that took `step_ms`, `total_ms` after the process started.
pub fn line(name: &str, step_ms: u128, total_ms: u128) -> String {
    format!("launch timing: {name}: {step_ms} ms (at {total_ms} ms)")
}

/// The line for the hidden copy: how long after the first copy began it began itself.
pub fn handover_line(first_ms: u64, now_ms: u64) -> String {
    format!(
        "launch timing: hidden copy started {} ms after the first process",
        now_ms.saturating_sub(first_ms)
    )
}

/// Logs the time since the previous step (or the start) as step `name`.
pub fn step(name: &str) {
    let Ok(mut c) = clock().lock() else { return };
    let now = Instant::now();
    let msg = line(
        name,
        now.duration_since(c.last).as_millis(),
        now.duration_since(c.start).as_millis(),
    );
    c.last = now;
    tracing::info!("{msg}");
}

/// The hidden copy tells how long the handover took (the first copy cannot: its output goes to
/// the console that closes).
pub fn report_handover() {
    let first = std::env::var(ENV_T0)
        .ok()
        .and_then(|v| v.parse::<u64>().ok());
    if let Some(first) = first {
        tracing::info!("{}", handover_line(first, epoch_ms()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_name_the_step_and_both_times() {
        assert_eq!(
            line("proxy listening", 12, 340),
            "launch timing: proxy listening: 12 ms (at 340 ms)"
        );
        assert_eq!(
            handover_line(1_000, 1_180),
            "launch timing: hidden copy started 180 ms after the first process"
        );
        assert!(
            handover_line(2_000, 1_000).contains(" 0 ms"),
            "never negative"
        );
    }
}
