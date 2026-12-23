//! Motion for what PhoeCord draws into the client's views (task 2.4.9): the part that does not
//! depend on GPUI. A surface asks, on each draw, how far along an element's entrance is, and
//! writes that into the element's style (opacity, a margin that slides it into place).
//!
//! GPUI has no CSS transitions: a frame is drawn only when the window is dirty, and every draw
//! builds the elements anew. So motion here is time-based: [`Motions`] remembers when each
//! element was first drawn in its current state, the style is computed from the time since, and
//! while anything is still moving the surface asks the client for one more frame
//! ([`Motions::moving`]). When the client cannot be asked ([`Motions::new`] with `frames: false`,
//! the redraw function not located), every motion is at its end at once: an element never stays
//! half faded in because no frame came to finish it.
//!
//! A key is the element and its state together ([`Key`]): when a message goes from
//! "translating" to "translated" its key changes, so the new state enters on its own.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// How a motion runs from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ease {
    Linear,
    /// Fast, then settling: the default for things that appear.
    OutCubic,
    /// Past the end a little and back: for a badge that pops in.
    OutBack,
    /// Slow at both ends: for colour changes.
    InOutSine,
}

impl Ease {
    /// The eased value of `t`, which is clamped to 0..=1. [`Ease::OutBack`] goes a little past 1
    /// on the way.
    pub fn at(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::OutCubic => 1.0 - (1.0 - t).powi(3),
            Ease::OutBack => {
                const C1: f32 = 1.70158;
                const C3: f32 = C1 + 1.0;
                1.0 + C3 * (t - 1.0).powi(3) + C1 * (t - 1.0).powi(2)
            }
            Ease::InOutSine => -((std::f32::consts::PI * t).cos() - 1.0) / 2.0,
        }
    }
}

/// One kind of motion: how long it takes and how it eases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Curve {
    pub duration: Duration,
    pub ease: Ease,
}

impl Curve {
    pub const fn new(ms: u64, ease: Ease) -> Curve {
        Curve {
            duration: Duration::from_millis(ms),
            ease,
        }
    }

    /// The eased progress `elapsed` into the motion.
    pub fn at(self, elapsed: Duration) -> f32 {
        if self.duration.is_zero() {
            return 1.0;
        }
        self.ease
            .at(elapsed.as_secs_f32() / self.duration.as_secs_f32())
    }
}

/// A line or a block that appears: fades in and slides up into place.
pub const ENTER: Curve = Curve::new(220, Ease::OutCubic);
/// A badge or a pill that pops in.
pub const POP: Curve = Curve::new(280, Ease::OutBack);
/// A colour that changes: a deleted message turning red.
pub const TINT: Curve = Curve::new(360, Ease::InOutSine);
/// A panel that opens: the history of a message.
pub const EXPAND: Curve = Curve::new(260, Ease::OutCubic);

/// How far an element slides into place while it enters, in pixels.
pub const SLIDE: f32 = 6.0;

/// Which element in which state. `surface` names the kind of element (a row's translation, a
/// platform pill); `id` the thing it is about (a message, a user); `state` the state it shows,
/// so that a new state enters again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub surface: &'static str,
    pub id: u64,
    pub state: u64,
}

impl Key {
    pub const fn new(surface: &'static str, id: u64, state: u64) -> Key {
        Key { surface, id, state }
    }
}

/// Where an entering element is: its opacity and how far it is still below its place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entrance {
    pub opacity: f32,
    /// Pixels; 0 at rest. Drawn as a top margin, taken back from the bottom so the row's
    /// height does not jump.
    pub offset: f32,
}

impl Entrance {
    pub const SETTLED: Entrance = Entrance {
        opacity: 1.0,
        offset: 0.0,
    };

    /// At progress `p` of [`ENTER`] (or any curve).
    pub fn at(p: f32) -> Entrance {
        let p = p.clamp(0.0, 1.0);
        Entrance {
            opacity: p,
            offset: SLIDE * (1.0 - p),
        }
    }

    pub fn is_settled(self) -> bool {
        self == Entrance::SETTLED
    }
}

/// The most elements whose start time is kept; past it the oldest are forgotten, and enter
/// again if they are drawn again.
pub const KEPT: usize = 4096;

/// When each element was first drawn in its state, and whether the client can be asked for a
/// frame.
pub struct Motions {
    frames: bool,
    /// Entrances are drawn at their end ([`Motions::end_entrances_at_once`]).
    still: bool,
    started: HashMap<Key, Instant>,
    order: VecDeque<Key>,
    /// The latest end of a motion asked for in this frame, to know whether to ask for another.
    busy_until: Option<Instant>,
}

impl Motions {
    /// `frames`: the client can be asked to draw again (else every motion ends at once).
    pub fn new(frames: bool) -> Motions {
        Motions {
            frames,
            still: false,
            started: HashMap::new(),
            order: VecDeque::new(),
            busy_until: None,
        }
    }

    /// For a surface that cannot ask for the frames of a motion but is drawn again for other
    /// reasons: what appears or changes is drawn at its end at once, and a loop
    /// ([`Motions::elapsed`]) still moves with each draw.
    pub fn end_entrances_at_once(&mut self) {
        self.still = true;
    }

    /// Whether motions run at all.
    pub fn animates(&self) -> bool {
        self.frames
    }

    /// The progress of `curve` for `key`, starting it at `now` the first time `key` is asked
    /// for. Always 1 when nothing animates.
    pub fn progress(&mut self, key: Key, curve: Curve, now: Instant) -> f32 {
        if !self.frames || self.still {
            return 1.0;
        }
        let start = *self.started.entry(key).or_insert_with(|| {
            self.order.push_back(key);
            now
        });
        if self.order.len() > KEPT
            && let Some(oldest) = self.order.pop_front()
        {
            self.started.remove(&oldest);
        }
        let end = start + curve.duration;
        if end > now {
            self.busy_until = Some(self.busy_until.map_or(end, |b| b.max(end)));
        }
        curve.at(now.saturating_duration_since(start))
    }

    /// [`Motions::progress`] of [`ENTER`], as an [`Entrance`].
    pub fn entrance(&mut self, key: Key, now: Instant) -> Entrance {
        Entrance::at(self.progress(key, ENTER, now))
    }

    /// How long `key` has been drawn, starting it at `now` the first time; zero when nothing
    /// animates. For a looping motion (a pulse), with [`Motions::hold`].
    pub fn elapsed(&mut self, key: Key, now: Instant) -> Duration {
        if !self.frames {
            return Duration::ZERO;
        }
        let start = *self.started.entry(key).or_insert_with(|| {
            self.order.push_back(key);
            now
        });
        now.saturating_duration_since(start)
    }

    /// Keeps asking for frames until `until`: something loops while it is drawn.
    pub fn hold(&mut self, until: Instant) {
        if self.frames {
            self.busy_until = Some(self.busy_until.map_or(until, |b| b.max(until)));
        }
    }

    /// Starts `key` again at its next [`Motions::progress`]: an element shown again after it
    /// was hidden.
    pub fn restart(&mut self, key: Key) {
        if self.started.remove(&key).is_some() {
            self.order.retain(|k| *k != key);
        }
    }

    /// Forgets every state of `id` on `surface`.
    pub fn forget(&mut self, surface: &'static str, id: u64) {
        self.started
            .retain(|k, _| !(k.surface == surface && k.id == id));
        self.order.retain(|k| !(k.surface == surface && k.id == id));
    }

    /// Whether something drawn so far is still moving at `now`: then the surface asks the client
    /// for another frame. Clears what is done.
    pub fn moving(&mut self, now: Instant) -> bool {
        match self.busy_until {
            Some(until) if until > now => true,
            _ => {
                self.busy_until = None;
                false
            }
        }
    }
}

/// `a` to `b` at `p`.
pub fn mix(a: f32, b: f32, p: f32) -> f32 {
    a + (b - a) * p
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn entrances_that_end_at_once_leave_a_loop_running() {
        let mut m = Motions::new(true);
        m.end_entrances_at_once();
        let (key, t0) = (Key::new("a", 1, 0), Instant::now());
        assert_eq!(m.entrance(key, t0), Entrance::SETTLED);
        assert!(!m.moving(t0));
        let pulse = Key::new("p", 1, 0);
        m.elapsed(pulse, t0);
        assert_eq!(m.elapsed(pulse, t0 + MS(300)), MS(300));
    }

    #[test]
    fn every_ease_starts_at_zero_and_ends_at_one() {
        for ease in [Ease::Linear, Ease::OutCubic, Ease::OutBack, Ease::InOutSine] {
            assert!(ease.at(0.0).abs() < 1e-6, "{ease:?}");
            assert!((ease.at(1.0) - 1.0).abs() < 1e-6, "{ease:?}");
            assert_eq!(ease.at(-3.0), ease.at(0.0));
            assert_eq!(ease.at(7.0), ease.at(1.0));
        }
    }

    #[test]
    fn out_back_overshoots_and_out_cubic_does_not() {
        let peak = (0..=100)
            .map(|i| Ease::OutBack.at(i as f32 / 100.0))
            .fold(0.0, f32::max);
        assert!(peak > 1.05, "{peak}");
        assert!((0..=100).all(|i| Ease::OutCubic.at(i as f32 / 100.0) <= 1.0));
        assert!(Ease::OutCubic.at(0.5) > 0.5, "front-loaded");
    }

    #[test]
    fn a_curve_runs_over_its_duration() {
        let curve = Curve::new(200, Ease::Linear);
        assert_eq!(curve.at(MS(0)), 0.0);
        assert!((curve.at(MS(100)) - 0.5).abs() < 1e-6);
        assert_eq!(curve.at(MS(500)), 1.0);
        assert_eq!(Curve::new(0, Ease::Linear).at(MS(0)), 1.0);
    }

    #[test]
    fn an_entrance_fades_in_and_slides_up() {
        assert_eq!(
            Entrance::at(0.0),
            Entrance {
                opacity: 0.0,
                offset: SLIDE
            }
        );
        assert!(Entrance::at(1.0).is_settled());
        let half = Entrance::at(0.5);
        assert_eq!(half.opacity, 0.5);
        assert_eq!(half.offset, SLIDE / 2.0);
    }

    #[test]
    fn progress_starts_on_the_first_draw_and_runs_with_time() {
        let mut m = Motions::new(true);
        let key = Key::new("t", 1, 0);
        let t0 = Instant::now();
        assert_eq!(m.progress(key, ENTER, t0), 0.0);
        assert!(m.moving(t0));
        let mid = m.progress(key, ENTER, t0 + MS(110));
        assert!(mid > 0.5 && mid < 1.0, "{mid}");
        assert_eq!(m.progress(key, ENTER, t0 + MS(400)), 1.0);
        assert!(!m.moving(t0 + MS(400)));
        // Drawn again later: already settled, nothing to ask for.
        assert_eq!(m.progress(key, ENTER, t0 + MS(900)), 1.0);
        assert!(!m.moving(t0 + MS(900)));
    }

    #[test]
    fn a_new_state_enters_again() {
        let mut m = Motions::new(true);
        let t0 = Instant::now();
        let translating = Key::new("t", 1, 0);
        let translated = Key::new("t", 1, 1);
        m.progress(translating, ENTER, t0);
        assert_eq!(m.progress(translating, ENTER, t0 + MS(500)), 1.0);
        assert_eq!(m.progress(translated, ENTER, t0 + MS(500)), 0.0);
        m.forget("t", 1);
        assert_eq!(m.progress(translating, ENTER, t0 + MS(600)), 0.0);
    }

    #[test]
    fn restart_plays_the_motion_again() {
        let mut m = Motions::new(true);
        let key = Key::new("h", 9, 0);
        let t0 = Instant::now();
        m.progress(key, EXPAND, t0);
        assert_eq!(m.progress(key, EXPAND, t0 + MS(1000)), 1.0);
        m.restart(key);
        assert_eq!(m.progress(key, EXPAND, t0 + MS(1000)), 0.0);
    }

    #[test]
    fn without_frames_everything_is_at_its_end() {
        let mut m = Motions::new(false);
        let now = Instant::now();
        assert!(!m.animates());
        assert_eq!(m.progress(Key::new("t", 1, 0), POP, now), 1.0);
        assert!(m.entrance(Key::new("t", 2, 0), now).is_settled());
        assert!(!m.moving(now));
    }

    #[test]
    fn moving_lasts_until_the_longest_motion_ends() {
        let mut m = Motions::new(true);
        let t0 = Instant::now();
        m.progress(Key::new("a", 1, 0), ENTER, t0);
        m.progress(Key::new("b", 1, 0), TINT, t0);
        assert!(m.moving(t0 + ENTER.duration));
        assert!(!m.moving(t0 + TINT.duration));
    }

    #[test]
    fn only_the_newest_start_times_are_kept() {
        let mut m = Motions::new(true);
        let t0 = Instant::now();
        for id in 0..(KEPT as u64 + 10) {
            m.progress(Key::new("x", id, 0), ENTER, t0);
        }
        assert_eq!(m.started.len(), KEPT);
        assert!(!m.started.contains_key(&Key::new("x", 0, 0)));
        assert!(m.started.contains_key(&Key::new("x", KEPT as u64 + 9, 0)));
    }

    #[test]
    fn a_held_loop_keeps_frames_coming() {
        let mut m = Motions::new(true);
        let t0 = Instant::now();
        let key = Key::new("p", 1, 0);
        assert_eq!(m.elapsed(key, t0), Duration::ZERO);
        assert_eq!(m.elapsed(key, t0 + MS(300)), MS(300));
        m.hold(t0 + MS(350));
        assert!(m.moving(t0 + MS(320)));
        assert!(!m.moving(t0 + MS(400)));
        let mut off = Motions::new(false);
        off.hold(t0 + MS(100));
        assert!(!off.moving(t0));
        assert_eq!(off.elapsed(key, t0 + MS(5)), Duration::ZERO);
    }

    #[test]
    fn mix_goes_from_a_to_b() {
        assert_eq!(mix(2.0, 4.0, 0.0), 2.0);
        assert_eq!(mix(2.0, 4.0, 0.5), 3.0);
        assert_eq!(mix(2.0, 4.0, 1.0), 4.0);
    }
}
