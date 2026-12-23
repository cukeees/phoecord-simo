//! The settings pages' own transitions: the modal fading and growing in and out, the filter's
//! list fading in. [`super::motion`] times an element's entrance once; here something also
//! leaves, and opens again, so each [`Transition`] follows whether it is wanted now.
//!
//! The client draws only when asked, so while [`Frame::moving`] the page asks for the next frame
//! and stops once everything is at rest. Without a way to ask ([`Transitions::new`] with
//! `frames: false`) everything is at its end at once.

use super::motion::Ease;
use super::section::{Modal, SectionPage};
use std::time::{Duration, Instant};

pub const OPEN: Duration = Duration::from_millis(180);
pub const CLOSE: Duration = Duration::from_millis(120);

/// How far something is in view: 0 gone, 1 there.
#[derive(Clone, Copy, Debug, Default)]
pub struct Transition {
    wanted: bool,
    /// Where the running change started, and from how far.
    since: Option<(Instant, f32)>,
}

impl Transition {
    /// The eased progress at `now`, and whether it is still changing.
    pub fn step(&mut self, wanted: bool, now: Instant) -> (f32, bool) {
        if wanted != self.wanted {
            let from = self.linear(now).0;
            self.wanted = wanted;
            self.since = Some((now, from));
        }
        let (linear, moving) = self.linear(now);
        let eased = if self.wanted {
            Ease::OutCubic.at(linear)
        } else {
            linear
        };
        (eased, moving)
    }

    fn linear(&self, now: Instant) -> (f32, bool) {
        let end = if self.wanted { 1.0 } else { 0.0 };
        let Some((start, from)) = self.since else {
            return (end, false);
        };
        let whole = if self.wanted { OPEN } else { CLOSE };
        let moved = now.saturating_duration_since(start).as_secs_f32() / whole.as_secs_f32();
        let at = if self.wanted {
            (from + moved).min(1.0)
        } else {
            (from - moved).max(0.0)
        };
        (at, at != end)
    }
}

/// What a draw of a page shows of its moving parts.
#[derive(Debug)]
pub struct Frame {
    /// The modal to draw and how far in it is: the open one, or the one just closed while it
    /// leaves.
    pub modal: Option<(Modal, f32)>,
    /// How far in the filter's open list is.
    pub list: f32,
    pub moving: bool,
}

/// The transitions of the pages.
#[derive(Debug, Default)]
pub struct Transitions {
    frames: bool,
    page: Option<SectionPage>,
    modal: Transition,
    /// The modal last open, drawn while it leaves.
    last: Option<Modal>,
    list: Transition,
    moving: bool,
}

impl Transitions {
    pub fn new(frames: bool) -> Transitions {
        Transitions {
            frames,
            ..Transitions::default()
        }
    }

    /// Whether the last frame was still changing.
    pub fn moving(&self) -> bool {
        self.moving
    }

    /// A draw of `page`, which has `modal` open and its filter's list `list_open`.
    pub fn frame(
        &mut self,
        page: SectionPage,
        modal: Option<&Modal>,
        list_open: bool,
        now: Instant,
    ) -> Frame {
        if !self.frames {
            return Frame {
                modal: modal.map(|m| (m.clone(), 1.0)),
                list: 1.0,
                moving: false,
            };
        }
        // Another page: nothing of the last one leaves over it.
        if self.page.replace(page).is_some_and(|last| last != page) {
            *self = Transitions {
                page: Some(page),
                ..Transitions::new(true)
            };
        }
        let (shown, modal_moving) = self.modal.step(modal.is_some(), now);
        if let Some(modal) = modal {
            self.last = Some(modal.clone());
        } else if shown <= 0.0 {
            self.last = None;
        }
        let (list, list_moving) = self.list.step(list_open, now);
        self.moving = modal_moving || (list_open && list_moving);
        Frame {
            modal: self.last.clone().map(|m| (m, shown)),
            list,
            moving: self.moving,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::section::Press;

    fn modal() -> Modal {
        Modal {
            title: "m".into(),
            close: Press::Close,
            links: Vec::new(),
            children: Vec::new(),
        }
    }

    #[test]
    fn a_transition_runs_both_ways_and_turns_round_where_it_is() {
        let t = Instant::now();
        let mut it = Transition::default();
        assert_eq!(it.step(false, t), (0.0, false), "at rest");
        assert_eq!(it.step(true, t), (0.0, true));
        let (half, moving) = it.step(true, t + OPEN / 2);
        assert!(moving && half > 0.5 && half < 1.0, "eased: {half}");
        assert_eq!(it.step(true, t + OPEN), (1.0, false));
        let at = t + OPEN * 2;
        assert_eq!(it.step(false, at), (1.0, true));
        assert_eq!(it.step(false, at + CLOSE), (0.0, false));
        // Turned round half way: it goes on from there, not from the start.
        let mut it = Transition::default();
        it.step(true, t);
        let (p, _) = it.step(false, t + OPEN / 2);
        assert!((p - 0.5).abs() < 0.01, "{p}");
    }

    #[test]
    fn a_closed_modal_is_drawn_until_it_is_gone_but_not_over_another_page() {
        let t = Instant::now();
        let page = SectionPage::Plugins;
        let m = modal();
        let mut all = Transitions::new(true);
        assert!(all.frame(page, None, false, t).modal.is_none());
        assert!(all.frame(page, Some(&m), false, t).moving);
        let done = all.frame(page, Some(&m), false, t + OPEN);
        assert!(!done.moving, "no more frames asked at rest");
        let leaving = all.frame(page, None, false, t + OPEN * 2);
        assert!(leaving.moving && leaving.modal.is_some());
        let gone = all.frame(page, None, false, t + OPEN * 2 + CLOSE);
        assert!(!gone.moving && gone.modal.is_none());
        all.frame(page, Some(&m), false, t);
        let other = all.frame(SectionPage::Themes, None, false, t);
        assert!(other.modal.is_none() && !other.moving);
    }

    #[test]
    fn without_frames_everything_is_at_its_end() {
        let mut all = Transitions::new(false);
        let m = modal();
        let f = all.frame(SectionPage::Plugins, Some(&m), true, Instant::now());
        assert_eq!(
            (f.modal.map(|(_, p)| p), f.list, f.moving),
            (Some(1.0), 1.0, false)
        );
    }
}
