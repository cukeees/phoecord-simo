//! ImageZoom in the client's own media viewer (task 2.3.18), the pure part: from the plugin's
//! settings and what the viewer shows (its zoom, its pan, the mouse, a wheel turn), it decides the
//! zoom to give the viewer and where the lens goes. It reads and writes nothing itself; the hook
//! (`hooks::image_zoom`) reads the viewer, asks [`Session::step`] and applies what it may.
//!
//! Ported from Vencord's ImageZoom (`src/plugins/imageZoom`, by Aria and Davri,
//! GPL-3.0-or-later): its settings keep their names and defaults ([`Settings`]), and its wheel
//! rules carry over: with the mouse held, the wheel changes the lens's size; otherwise it zooms.
//! Phoenix's viewer has a zoom of its own (`1.0` fits the picture, its button sets `2.5`), so the
//! wheel zooms the viewer here, not only the lens.
//!
//! ```toml
//! [plugins.image_zoom]
//! enabled = true
//! saveZoomValues = true     # keep the zoom and lens size between openings (this run only)
//! invertScroll = true       # wheel up zooms in
//! nearestNeighbour = false  # the lens shows pixels sharp, not smoothed
//! square = false            # a square lens instead of a round one
//! zoom = 2.0                # the lens's magnification, 1 to 50
//! size = 100.0              # the lens's side, 50 to 1000 logical px
//! zoomSpeed = 0.5           # how far one wheel notch zooms, 0.1 to 5
//! ```
//!
//! The **wheel** comes from a message hook on the client's window thread
//! (`hooks::image_zoom`): while the viewer renders, a `WM_MOUSEWHEEL` goes to [`WheelInbox`]
//! instead of the client (whose own wheel would pan a zoomed picture, and Ctrl+wheel zoom up to
//! 2.5), and the next render zooms by it.
//!
//! **Holding the left button** in the viewer shows the **lens**: the hook reads the button on
//! the render's thread, and `lens_window` draws the [`Lens`] asked for in a window of PhoeCord's
//! own over the client (the screen under the cursor, enlarged by [`Lens::magnification`]).
//!
//! **Not wired yet**:
//! - **saving** the values to `config.toml`: `saveZoomValues` keeps them for the run only.

use phoecord_transport::config::Config;

/// The plugin's table in `config.toml`.
pub const ID: &str = "image_zoom";

/// Phoenix's "fit" zoom.
pub const FIT: f32 = 1.0;
/// PhoeCord's own bound on the viewer's zoom: the client's button and Ctrl+wheel stop at `2.5`;
/// a write above that is not tried live yet (only `1.5` was), so the wheel does not go past this.
pub const MAX_VIEWER_ZOOM: f32 = 8.0;
/// A browser's wheel notch, the unit Vencord's `deltaY` counts in.
pub const NOTCH: f32 = 100.0;

/// The bounds of Vencord's sliders.
pub const LENS_ZOOM: (f32, f32) = (1.0, 50.0);
pub const LENS_SIZE: (f32, f32) = (50.0, 1000.0);
pub const ZOOM_SPEED: (f32, f32) = (0.1, 5.0);

/// The plugin's settings, Vencord's names and defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// `saveZoomValues`: a changed zoom or lens size stays for the next opening.
    pub save_zoom_values: bool,
    /// `invertScroll`: wheel up (a negative `deltaY`) zooms in.
    pub invert_scroll: bool,
    /// `nearestNeighbour`: the lens shows the picture's pixels without smoothing.
    pub nearest_neighbour: bool,
    /// `square`: a square lens.
    pub square: bool,
    /// `zoom`: the lens's magnification.
    pub zoom: f32,
    /// `size`: the lens's side, logical px.
    pub size: f32,
    /// `zoomSpeed`: what one wheel notch adds to the zoom.
    pub zoom_speed: f32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            save_zoom_values: true,
            invert_scroll: true,
            nearest_neighbour: false,
            square: false,
            zoom: 2.0,
            size: 100.0,
            zoom_speed: 0.5,
        }
    }
}

impl Settings {
    /// The settings in `cfg`, `None` unless the plugin is on. A missing or bad value takes the
    /// default; a number is held to its slider's bounds.
    pub fn from_config(cfg: &Config) -> Option<Settings> {
        if !cfg.is_enabled(ID) {
            return None;
        }
        let table = cfg.plugins.get(ID);
        let flag = |key: &str, default: bool| {
            table
                .and_then(|t| t.get(key))
                .and_then(|v| v.as_bool())
                .unwrap_or(default)
        };
        let number = |key: &str, default: f32, (low, high): (f32, f32)| {
            table
                .and_then(|t| t.get(key))
                .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
                .map(|n| n as f32)
                .filter(|n| n.is_finite())
                .unwrap_or(default)
                .clamp(low, high)
        };
        let d = Settings::default();
        Some(Settings {
            save_zoom_values: flag("saveZoomValues", d.save_zoom_values),
            invert_scroll: flag("invertScroll", d.invert_scroll),
            nearest_neighbour: flag("nearestNeighbour", d.nearest_neighbour),
            square: flag("square", d.square),
            zoom: number("zoom", d.zoom, LENS_ZOOM),
            size: number("size", d.size, LENS_SIZE),
            zoom_speed: number("zoomSpeed", d.zoom_speed, ZOOM_SPEED),
        })
    }
}

/// A point in the window, logical px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

/// A rectangle in the window, logical px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    /// The `side`×`side` square centred on `at`.
    pub fn around(at: Point, side: f32) -> Rect {
        Rect {
            x: at.x - side / 2.0,
            y: at.y - side / 2.0,
            width: side,
            height: side,
        }
    }
}

/// Windows' wheel notch (`WHEEL_DELTA`): `WM_MOUSEWHEEL` counts in these, positive away from
/// the user (up).
pub const WIN_NOTCH: f32 = 120.0;
/// How long after a render of the viewer a wheel turn is taken as meant for it, ms. The viewer
/// renders while the mouse moves over it; after this the wheel is the client's again.
pub const VIEWER_WINDOW_MS: u64 = 1000;

/// The wheel turns a message hook took for the viewer, until its next render reads them.
///
/// The hook asks [`WheelInbox::offer`] on every `WM_MOUSEWHEEL` and keeps the message from the
/// client when it says so (the client would pan as well); the render asks [`WheelInbox::take`].
/// With a button other than the left held the wheel stays the client's; with the left one held
/// it is taken, and the render sizes the lens by it, as Vencord does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelInbox {
    /// When the viewer last rendered, ms on the caller's clock.
    last_render: Option<u64>,
    /// The turns taken since the last render, as a browser's `deltaY`.
    delta_y: f32,
    /// When the last one was taken.
    taken_at: Option<u64>,
}

impl WheelInbox {
    pub const fn new() -> WheelInbox {
        WheelInbox {
            last_render: None,
            delta_y: 0.0,
            taken_at: None,
        }
    }

    /// The viewer rendered at `now`.
    pub fn rendered(&mut self, now: u64) {
        self.last_render = Some(now);
    }

    /// A wheel message at `now`, `raw` as `WM_MOUSEWHEEL` gives it: whether it is the viewer's
    /// (and so kept from the client).
    pub fn offer(&mut self, now: u64, raw: i16, button_held: bool) -> bool {
        if raw == 0 || button_held {
            return false;
        }
        if !self
            .last_render
            .is_some_and(|t| now.saturating_sub(t) <= VIEWER_WINDOW_MS)
        {
            return false;
        }
        // Up (positive) is a negative `deltaY`.
        self.delta_y -= f32::from(raw) / WIN_NOTCH * NOTCH;
        self.taken_at = Some(now);
        true
    }

    /// The turns taken since the last call, unless they are older than the viewer's window
    /// (taken for a viewer that has closed since).
    pub fn take(&mut self, now: u64) -> Option<Wheel> {
        let at = self.taken_at.take()?;
        let delta_y = std::mem::take(&mut self.delta_y);
        (now.saturating_sub(at) <= VIEWER_WINDOW_MS && delta_y != 0.0).then_some(Wheel { delta_y })
    }
}

/// One wheel turn, as a browser's `deltaY`: positive is down, [`NOTCH`] per notch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wheel {
    pub delta_y: f32,
}

/// What the viewer shows on one render.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    /// `Viewer`'s zoom.
    pub zoom: f32,
    /// `Viewer`'s pan, logical px.
    pub pan: (f32, f32),
    /// The mouse in the window, if it is known.
    pub mouse: Option<Point>,
    /// A wheel turn since the last render, if one is known.
    pub wheel: Option<Wheel>,
    /// Whether a mouse button is held on the picture.
    pub held: bool,
}

/// The lens: a magnified part of the picture under the mouse.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    /// Where the lens is drawn.
    pub rect: Rect,
    /// The part of the viewer it shows, enlarged to [`Lens::rect`].
    pub source: Rect,
    pub magnification: f32,
    /// Round (`false`) or square.
    pub square: bool,
    /// Sharp pixels (`nearestNeighbour`).
    pub nearest: bool,
}

/// What [`Session::step`] asks of the hook.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Decision {
    /// The zoom to write into the viewer, if it should change.
    pub zoom: Option<f32>,
    /// The pan to write with it, if it should change.
    pub pan: Option<(f32, f32)>,
    /// The lens to draw this frame.
    pub lens: Option<Lens>,
    /// Whether the wheel turn was used (an event source must keep it from the client).
    pub wheel_taken: bool,
}

/// What ImageZoom remembers while the client runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    /// The viewer last seen (its address): another one is a new opening.
    viewer: Option<usize>,
    /// The lens's magnification and size, as the wheel left them.
    lens_zoom: Option<f32>,
    lens_size: Option<f32>,
    /// The viewer's zoom to start the next opening at (`saveZoomValues`).
    kept_zoom: Option<f32>,
    /// The zoom the viewer had after the last step, to tell the client's own changes from ours.
    last_zoom: Option<f32>,
}

/// Whether `zoom` looks like `Viewer`'s zoom: anything else means the memory is not the field.
fn plausible(zoom: f32) -> bool {
    zoom.is_finite() && (0.01..=1000.0).contains(&zoom)
}

/// Equal within what an `f32` written and read back keeps.
fn same(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-4
}

impl Session {
    pub fn new() -> Session {
        Session::default()
    }

    /// The lens's magnification and size now.
    pub fn lens_values(&self, settings: &Settings) -> (f32, f32) {
        (
            self.lens_zoom.unwrap_or(settings.zoom),
            self.lens_size.unwrap_or(settings.size),
        )
    }

    /// One render of the viewer at `viewer` (its address, to tell openings apart), showing
    /// `seen`: what to change.
    pub fn step(&mut self, settings: &Settings, viewer: usize, seen: &Seen) -> Decision {
        let mut decision = Decision::default();
        if !plausible(seen.zoom) {
            // Not the field this was written for: change nothing, remember nothing.
            return decision;
        }
        let opened = self.viewer != Some(viewer);
        if opened {
            self.viewer = Some(viewer);
            self.last_zoom = None;
            if !settings.save_zoom_values {
                self.lens_zoom = None;
                self.lens_size = None;
                self.kept_zoom = None;
            }
        }
        // The zoom this frame starts from: a fresh opening at fit takes the kept one.
        let mut zoom = seen.zoom;
        if opened && same(seen.zoom, FIT) {
            if let Some(kept) = self.kept_zoom.filter(|k| !same(*k, seen.zoom)) {
                zoom = kept;
            }
        } else if settings.save_zoom_values && self.last_zoom.is_some_and(|z| !same(z, seen.zoom)) {
            // The client changed it (its button): that is the one to keep.
            self.kept_zoom = Some(seen.zoom);
        }

        if let Some(wheel) = seen
            .wheel
            .filter(|w| w.delta_y.is_finite() && w.delta_y != 0.0)
        {
            let toward = if settings.invert_scroll {
                -wheel.delta_y
            } else {
                wheel.delta_y
            };
            decision.wheel_taken = true;
            if seen.held {
                // Vencord: with the mouse held, the wheel sizes the lens, a pixel per unit.
                let (_, size) = self.lens_values(settings);
                self.lens_size = Some((size + toward).clamp(LENS_SIZE.0, LENS_SIZE.1));
            } else {
                zoom = (zoom + toward / NOTCH * settings.zoom_speed).clamp(FIT, MAX_VIEWER_ZOOM);
                if settings.save_zoom_values {
                    self.kept_zoom = Some(zoom);
                }
            }
        }

        if !same(zoom, seen.zoom) {
            decision.zoom = Some(zoom);
            // Back at fit the picture is whole: no pan left over.
            if same(zoom, FIT) && seen.pan != (0.0, 0.0) {
                decision.pan = Some((0.0, 0.0));
            }
        }
        self.last_zoom = Some(zoom);

        if seen.held
            && let Some(mouse) = seen.mouse.filter(|m| m.x.is_finite() && m.y.is_finite())
        {
            let (magnification, size) = self.lens_values(settings);
            decision.lens = Some(Lens {
                rect: Rect::around(mouse, size),
                source: Rect::around(mouse, size / magnification),
                magnification,
                square: settings.square,
                nearest: settings.nearest_neighbour,
            });
        }
        decision
    }
}

#[cfg(test)]
mod inbox_tests {
    use super::*;

    #[test]
    fn a_wheel_is_taken_only_near_a_render_of_the_viewer_and_not_with_a_button_held() {
        let mut inbox = WheelInbox::new();
        assert!(!inbox.offer(0, 120, false), "no viewer seen yet");
        inbox.rendered(1_000);
        assert!(inbox.offer(1_500, 120, false));
        assert!(
            !inbox.offer(1_500, 120, true),
            "a held button keeps it the client's"
        );
        assert!(!inbox.offer(1_500, 0, false));
        assert!(
            !inbox.offer(1_000 + VIEWER_WINDOW_MS + 1, 120, false),
            "the viewer is gone"
        );
    }

    #[test]
    fn turns_add_up_as_a_browsers_delta_y_until_the_render_takes_them() {
        let mut inbox = WheelInbox::new();
        inbox.rendered(0);
        assert!(inbox.offer(10, 120, false));
        assert!(inbox.offer(20, 240, false));
        assert!(inbox.offer(30, -120, false));
        // Two notches up in all: a `deltaY` of -200.
        assert_eq!(inbox.take(40), Some(Wheel { delta_y: -200.0 }));
        assert_eq!(inbox.take(50), None, "taken once");
    }

    #[test]
    fn turns_left_for_a_viewer_that_closed_are_dropped() {
        let mut inbox = WheelInbox::new();
        inbox.rendered(0);
        assert!(inbox.offer(500, -120, false));
        assert_eq!(inbox.take(500 + VIEWER_WINDOW_MS + 1), None);
        assert_eq!(inbox.take(500 + VIEWER_WINDOW_MS + 2), None);
    }

    #[test]
    fn a_taken_notch_zooms_the_viewer_by_zoom_speed() {
        let mut inbox = WheelInbox::new();
        let settings = Settings::default();
        let mut session = Session::new();
        inbox.rendered(0);
        assert!(inbox.offer(10, 120, false));
        let seen = Seen {
            zoom: FIT,
            pan: (0.0, 0.0),
            mouse: None,
            wheel: inbox.take(20),
            held: false,
        };
        let d = session.step(&settings, 1, &seen);
        assert!(d.wheel_taken);
        // `invertScroll` on: up zooms in, by `zoomSpeed` a notch.
        assert_eq!(d.zoom, Some(FIT + settings.zoom_speed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(body: &str, enabled: bool) -> Config {
        let text = format!("[plugins.image_zoom]\nenabled = {enabled}\n{body}");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, text).unwrap();
        Config::load(&file).unwrap()
    }

    fn seen(zoom: f32) -> Seen {
        Seen {
            zoom,
            pan: (0.0, 0.0),
            mouse: None,
            wheel: None,
            held: false,
        }
    }

    fn wheel(zoom: f32, delta_y: f32) -> Seen {
        Seen {
            wheel: Some(Wheel { delta_y }),
            ..seen(zoom)
        }
    }

    const VIEWER: usize = 0x1000;

    #[test]
    fn off_until_enabled_then_vencords_defaults() {
        assert_eq!(Settings::from_config(&Config::default()), None);
        assert_eq!(Settings::from_config(&config("", false)), None);
        assert_eq!(
            Settings::from_config(&config("", true)),
            Some(Settings::default())
        );
    }

    #[test]
    fn settings_are_read_by_vencords_names_and_held_to_the_sliders() {
        let s = Settings::from_config(&config(
            "saveZoomValues = false\ninvertScroll = false\nnearestNeighbour = true\nsquare = true\n\
             zoom = 4\nsize = 2000\nzoomSpeed = 0.01\n",
            true,
        ))
        .unwrap();
        assert!(!s.save_zoom_values && !s.invert_scroll && s.nearest_neighbour && s.square);
        assert_eq!((s.zoom, s.size, s.zoom_speed), (4.0, 1000.0, 0.1));
        let bad = Settings::from_config(&config("zoom = \"big\"\nsize = nan\nsquare = 3\n", true))
            .unwrap();
        assert_eq!(bad, Settings::default());
    }

    #[test]
    fn nothing_changes_without_a_wheel_or_a_kept_zoom() {
        let s = Settings::default();
        let mut session = Session::new();
        for zoom in [1.0, 1.0, 2.5, 2.5] {
            assert_eq!(session.step(&s, VIEWER, &seen(zoom)), Decision::default());
        }
    }

    #[test]
    fn memory_that_is_not_a_zoom_is_left_alone() {
        let s = Settings::default();
        let mut session = Session::new();
        for zoom in [f32::NAN, f32::INFINITY, 0.0, -1.0, 1e9] {
            let d = session.step(&s, VIEWER, &wheel(zoom, -100.0));
            assert_eq!(d, Decision::default(), "{zoom}");
        }
        assert_eq!(session, Session::new(), "nothing remembered");
    }

    #[test]
    fn the_wheel_zooms_by_the_speed_inverted_by_default_and_within_bounds() {
        let s = Settings::default();
        let mut session = Session::new();
        // Up one notch: in by `zoomSpeed`.
        let d = session.step(&s, VIEWER, &wheel(1.0, -100.0));
        assert_eq!(d.zoom, Some(1.5));
        assert!(d.wheel_taken);
        let d = session.step(&s, VIEWER, &wheel(1.5, -300.0));
        assert_eq!(d.zoom, Some(3.0));
        // Never past the bounds.
        assert_eq!(
            session.step(&s, VIEWER, &wheel(3.0, -10_000.0)).zoom,
            Some(MAX_VIEWER_ZOOM)
        );
        assert_eq!(
            session
                .step(&s, VIEWER, &wheel(MAX_VIEWER_ZOOM, -100.0))
                .zoom,
            None,
            "already at the top"
        );
        // Down: out, and at fit the pan goes.
        let mut at = seen(1.25);
        at.wheel = Some(Wheel { delta_y: 100.0 });
        at.pan = (30.0, -12.0);
        let d = session.step(&s, VIEWER, &at);
        assert_eq!((d.zoom, d.pan), (Some(FIT), Some((0.0, 0.0))));

        let plain = Settings {
            invert_scroll: false,
            ..s
        };
        assert_eq!(
            Session::new().step(&plain, VIEWER, &wheel(2.0, 100.0)).zoom,
            Some(2.5)
        );
        assert!(
            !Session::new()
                .step(&s, VIEWER, &wheel(2.0, 0.0))
                .wheel_taken
        );
    }

    #[test]
    fn a_kept_zoom_comes_back_on_the_next_opening_only_with_save_zoom_values() {
        let s = Settings::default();
        let mut session = Session::new();
        session.step(&s, VIEWER, &seen(1.0));
        // The client's own button: kept.
        session.step(&s, VIEWER, &seen(2.5));
        // The same viewer: nothing written.
        assert_eq!(session.step(&s, VIEWER, &seen(2.5)).zoom, None);
        // A new opening at fit starts at the kept zoom, once.
        assert_eq!(session.step(&s, 0x2000, &seen(1.0)).zoom, Some(2.5));
        assert_eq!(session.step(&s, 0x2000, &seen(2.5)).zoom, None);
        // Zoomed out by the user in this opening: that is kept next.
        session.step(&s, 0x2000, &seen(1.0));
        assert_eq!(session.step(&s, 0x3000, &seen(1.0)).zoom, None);

        let forget = Settings {
            save_zoom_values: false,
            ..s
        };
        let mut session = Session::new();
        session.step(&forget, VIEWER, &seen(1.0));
        session.step(&forget, VIEWER, &wheel(1.0, -200.0));
        assert_eq!(session.step(&forget, 0x2000, &seen(1.0)).zoom, None);
    }

    #[test]
    fn held_the_wheel_sizes_the_lens_and_the_lens_follows_the_mouse() {
        let s = Settings::default();
        let mut session = Session::new();
        let mut held = seen(2.5);
        held.held = true;
        // No mouse: no lens.
        assert_eq!(session.step(&s, VIEWER, &held).lens, None);
        held.mouse = Some(Point { x: 400.0, y: 300.0 });
        let lens = session.step(&s, VIEWER, &held).lens.unwrap();
        assert_eq!(lens.rect, Rect::around(Point { x: 400.0, y: 300.0 }, 100.0));
        assert_eq!(lens.source.width, 50.0, "the default zoom is 2");
        assert!(!lens.square && !lens.nearest);

        held.wheel = Some(Wheel { delta_y: -40.0 });
        let d = session.step(&s, VIEWER, &held);
        assert_eq!(d.zoom, None, "held, the viewer's zoom stays");
        assert!(d.wheel_taken);
        assert_eq!(d.lens.unwrap().rect.width, 140.0);
        held.wheel = Some(Wheel { delta_y: 10_000.0 });
        assert_eq!(
            session.step(&s, VIEWER, &held).lens.unwrap().rect.width,
            LENS_SIZE.0
        );
        // Kept for the next opening with saveZoomValues, the setting's own size without.
        held.wheel = None;
        assert_eq!(
            session.step(&s, 0x2000, &held).lens.unwrap().rect.width,
            LENS_SIZE.0
        );
        let forget = Settings {
            save_zoom_values: false,
            square: true,
            nearest_neighbour: true,
            ..s
        };
        let lens = session.step(&forget, 0x3000, &held).lens.unwrap();
        assert_eq!(lens.rect.width, 100.0);
        assert!(lens.square && lens.nearest);
    }
}
