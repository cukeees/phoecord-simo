//! The window's size: large enough by default that the themes tab shows its editor beside the
//! preview, and never larger than the screen it opens on.

use eframe::egui::{self, Vec2, vec2};

/// The size a first start opens at. At 960 × 640 the themes tab put its preview above the editor,
/// so the editor's fields started below the fold.
pub const DEFAULT: [f32; 2] = [1200.0, 780.0];

/// The default before 0.10: a saved window of exactly this size was never resized by hand, so it
/// grows once to [`DEFAULT`].
const OLD_DEFAULT: Vec2 = vec2(960.0, 640.0);

/// The share of the monitor the window may take at most.
const SCREEN_SHARE: f32 = 0.9;

/// The frames to wait for the monitor's size before giving up (Wayland may not report it).
const TRIES: u8 = 30;

/// Fits the window once, in the first frames: an old default size grows to [`DEFAULT`], and a
/// window larger than [`SCREEN_SHARE`] of the monitor shrinks to it. `tries` counts the frames
/// spent; at [`TRIES`] or after a fit it stops.
pub fn fit(ctx: &egui::Context, tries: &mut u8) {
    if *tries >= TRIES {
        return;
    }
    *tries += 1;
    let (inner, monitor) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().monitor_size));
    let (Some(inner), Some(monitor)) = (inner, monitor) else {
        return;
    };
    *tries = TRIES;
    if let Some(size) = wanted(inner.size(), monitor) {
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    }
}

/// The size to switch to, if the current one needs a change.
fn wanted(inner: Vec2, monitor: Vec2) -> Option<Vec2> {
    let max = monitor * SCREEN_SHARE;
    let base = if (inner - OLD_DEFAULT).length() < 1.0 {
        Vec2::from(DEFAULT)
    } else {
        inner
    };
    let size = base.min(max);
    ((size - inner).length() >= 1.0).then_some(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_default_window_grows_to_the_new_default() {
        assert_eq!(
            wanted(OLD_DEFAULT, vec2(1920.0, 1080.0)),
            Some(Vec2::from(DEFAULT))
        );
    }

    #[test]
    fn a_window_is_never_larger_than_the_screen() {
        assert_eq!(
            wanted(Vec2::from(DEFAULT), vec2(1366.0, 768.0)),
            Some(vec2(1200.0, 768.0 * SCREEN_SHARE))
        );
        assert_eq!(
            wanted(OLD_DEFAULT, vec2(1280.0, 720.0)),
            Some(vec2(1152.0, 648.0))
        );
    }

    #[test]
    fn a_size_the_user_chose_is_kept() {
        assert_eq!(wanted(vec2(1000.0, 700.0), vec2(1920.0, 1080.0)), None);
        assert_eq!(wanted(Vec2::from(DEFAULT), vec2(2560.0, 1440.0)), None);
    }
}
