//! One pending redraw per view, for a surface whose every render asks to be rendered again a
//! while later ([`Frames::request_in`]).
//!
//! A request notifies its view when it comes due, and that render asks again. A view is also
//! rendered for reasons of its own, so without a guard each such render starts one more chain
//! that never ends, and an idle window drifts towards a redraw per frame. [`PendingRedraws`] remembers
//! when each view's request is due and lets the renders before that pass.
//!
//! The guard is per view (its entity id): a view built anew has a new id, and the request of the
//! old one never renders it, so it asks at once. A view that was not rendered when its request
//! came due asks again at its next render.

use crate::hooks::abi::Memory;
use crate::hooks::frames::{FrameError, Frames, entity_of, has_come, now_ms};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// The views with a request on its way, and when it is due ([`now_ms`]).
#[derive(Default)]
pub struct PendingRedraws(Mutex<Vec<(u64, u32)>>);

impl PendingRedraws {
    pub const fn new() -> PendingRedraws {
        PendingRedraws(Mutex::new(Vec::new()))
    }

    /// Asks for the view of this render to be rendered again `delay` from now, unless a request
    /// for it has not come due yet. `Ok(true)` when it asked.
    ///
    /// # Safety
    /// As [`Frames::request_in`].
    pub unsafe fn request_in(
        &self,
        frames: &Frames,
        mem: &dyn Memory,
        window: usize,
        cx: usize,
        delay: Duration,
    ) -> Result<bool, FrameError> {
        let entity = entity_of(mem, cx).ok_or(FrameError::NoEntity)?;
        self.ask(entity, now_ms(), delay, || {
            // SAFETY: forwarded from the caller's contract.
            unsafe { frames.request_in(mem, window, cx, delay) }
        })
    }

    /// [`PendingRedraws::request_in`] at `now`, with `push` making the request. One that failed is not
    /// remembered, so the next render tries again.
    fn ask(
        &self,
        entity: u64,
        now: u32,
        delay: Duration,
        push: impl FnOnce() -> Result<(), FrameError>,
    ) -> Result<bool, FrameError> {
        let mut views = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // What has come due is over, whether or not its view was rendered.
        views.retain(|&(_, due)| !has_come(now, due));
        if views.iter().any(|&(view, _)| view == entity) {
            return Ok(false);
        }
        push()?;
        views.push((entity, now.wrapping_add(delay.as_millis() as u32)));
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFRESH: Duration = Duration::from_secs(3);
    const VIEW: u64 = 1 << 32 | 7;

    /// Renders `view` at `now`; whether it asked.
    fn render(pending: &PendingRedraws, view: u64, now: u32) -> bool {
        pending.ask(view, now, REFRESH, || Ok(())).unwrap()
    }

    #[test]
    fn many_renders_leave_one_request_and_a_minute_of_them_one_chain() {
        let pending = PendingRedraws::new();
        // Rendered at every frame for a minute, the worst an active window does.
        let asked = (0..60_000)
            .step_by(16)
            .filter(|&now| render(&pending, VIEW, now))
            .count();
        assert_eq!(asked, 20, "one request each 3 s");
        assert_eq!(pending.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_render_a_request_brings_asks_for_the_next() {
        let pending = PendingRedraws::new();
        assert!(render(&pending, VIEW, 100));
        assert!(!render(&pending, VIEW, 3_099));
        assert!(render(&pending, VIEW, 3_100));
    }

    #[test]
    fn a_view_not_rendered_for_a_while_asks_at_its_next_render() {
        let pending = PendingRedraws::new();
        assert!(render(&pending, VIEW, 0));
        assert!(render(&pending, VIEW, 3_600_000));
        assert!(!render(&pending, VIEW, 3_600_016));
    }

    #[test]
    fn a_view_built_anew_asks_at_once_and_the_old_one_is_forgotten() {
        let pending = PendingRedraws::new();
        let rebuilt = 3 << 32 | 7;
        assert!(render(&pending, VIEW, 0));
        assert!(render(&pending, rebuilt, 500));
        assert!(!render(&pending, rebuilt, 600));
        assert!(render(&pending, rebuilt, 3_500));
        assert_eq!(pending.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_refused_request_is_tried_again_at_the_next_render() {
        let pending = PendingRedraws::new();
        let refused = pending.ask(VIEW, 0, REFRESH, || Err(FrameError::Busy));
        assert_eq!(refused, Err(FrameError::Busy));
        assert!(render(&pending, VIEW, 16));
    }

    #[test]
    fn the_guard_holds_across_the_clocks_wrap() {
        let pending = PendingRedraws::new();
        assert!(render(&pending, VIEW, u32::MAX - 1_000));
        assert!(!render(&pending, VIEW, 1_000));
        assert!(render(&pending, VIEW, 2_000));
    }
}
