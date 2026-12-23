//! The "Updating PhoeCord to x.y.z" splash (owner, 2026-12-13): a small borderless window that
//! `phoecord launch` opens while the setup of a downloaded update runs, so the user can see that
//! PhoeCord is updating instead of waiting for a Discord that starts late. Started as
//! `phoecord-installer --update-splash <version> --data <folder> --lang <code>` (from a copy of
//! this exe: the setup replaces the real one); the protocol that ends it is
//! `phoecord_installer::update_splash`.
//!
//! The look is the logo's: the flame in its orange gradient on the window's near-black, a soft
//! orange light behind it, the line under it and a bar that slides in the same gradient. It
//! fades in over [`FADE`] and out the same way, centred on the primary screen. It can be dragged
//! by its body, closed with the cross or Esc (the start goes on), minimised from the taskbar, and
//! it never stays above other windows. No web view, no network.

use crate::motion::{in_out_cubic, out_cubic};
use crate::text::Tr;
use crate::theme::{self, color};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, epaint::Mesh, pos2, vec2};
use phoecord_installer::update_splash::{self as proto, Next};
use std::path::PathBuf;
use std::time::Instant;

/// The window of its own (no PhoeCord window open), points: compact.
const SIZE: [f32; 2] = [380.0, 300.0];
/// Fade in and out, seconds.
const FADE: f32 = 0.3;
/// How long the "did not install" line stays, seconds.
const FAILED_HOLD: f32 = 2.5;
/// How often the end file is looked at, seconds.
const POLL: f32 = 0.25;
/// One sweep of the bar, seconds.
const SWEEP: f32 = 1.5;

/// `Some` when `args` ask for the splash: runs it and gives its result.
pub fn maybe_run(args: &[String]) -> Option<eframe::Result<()>> {
    let at = args.iter().position(|a| a == proto::FLAG)?;
    let version = args.get(at + 1)?.clone();
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let data = PathBuf::from(value("--data")?);
    let lang = value("--lang");
    let viewport = egui::ViewportBuilder::default()
        .with_title("PhoeCord")
        .with_app_id("dev.phoecord.update-splash")
        .with_inner_size(SIZE);
    // macOS: a real window with the system's rounded corners, its title bar hidden and its
    // buttons off, instead of a borderless square one.
    #[cfg(target_os = "macos")]
    let viewport = viewport
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false)
        .with_close_button(false)
        .with_minimize_button(false)
        .with_maximize_button(false);
    #[cfg(not(target_os = "macos"))]
    let viewport = viewport.with_decorations(false);
    let options = eframe::NativeOptions {
        viewport: viewport
            .with_transparent(false)
            .with_resizable(false)
            .with_taskbar(true)
            .with_icon(theme::icon_data()),
        centered: true,
        persist_window: false,
        // macOS: an accessory app has no Dock icon and no menu bar of its own.
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            builder.with_activation_policy(ActivationPolicy::Accessory);
        })),
        ..Default::default()
    };
    Some(eframe::run_native(
        "PhoeCord update",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(Splash {
                version,
                data,
                tr: Tr::new(lang.as_deref()),
                born: Instant::now(),
                last_poll: None,
                closing: None,
                fade_from: None,
                window_seen: None,
            }))
        }),
    ))
}

struct Splash {
    version: String,
    data: PathBuf,
    tr: Tr,
    born: Instant,
    last_poll: Option<Instant>,
    /// When the fade out starts and whether the line says it failed.
    closing: Option<(Instant, bool)>,
    /// When the fade out starts (set once the hold after `closing` is over).
    fade_from: Option<Instant>,
    /// Since when the client's window has been visible.
    window_seen: Option<Instant>,
}

impl Splash {
    fn poll(&mut self) {
        if self
            .last_poll
            .is_some_and(|t| t.elapsed().as_secs_f32() < POLL)
        {
            return;
        }
        self.last_poll = Some(Instant::now());
        if client_window_visible() {
            self.window_seen.get_or_insert_with(Instant::now);
        }
        if let Some((at, failed)) = self.closing {
            if self.fade_from.is_none() {
                let over = if failed {
                    at.elapsed().as_secs_f32() >= FAILED_HOLD
                } else if self.version == proto::PREPARING {
                    proto::settle_over(
                        at.elapsed().as_secs_f32(),
                        self.window_seen.map(|t| t.elapsed().as_secs_f32()),
                    )
                } else {
                    true
                };
                if over {
                    self.fade_from = Some(Instant::now());
                }
            }
            return;
        }
        let end = proto::read_end(&self.data);
        // The client's window is up: the preparation is over for the user, whatever the file says.
        let end = end.or_else(|| {
            (self.version == proto::PREPARING && self.window_seen.is_some())
                .then_some(proto::Outcome::Started)
        });
        match proto::next(&self.version, end.as_ref(), self.born.elapsed().as_secs()) {
            Next::Wait => {}
            Next::Close => self.closing = Some((Instant::now(), false)),
            Next::Failed => self.closing = Some((Instant::now(), true)),
        }
    }

    /// Opacity of everything now, and whether the window should close.
    fn alpha(&self) -> (f32, bool) {
        let a_in = out_cubic((self.born.elapsed().as_secs_f32() / FADE).clamp(0.0, 1.0));
        match self.fade_from {
            None => (a_in, false),
            Some(at) => {
                let out = (at.elapsed().as_secs_f32() / FADE).clamp(0.0, 1.0);
                (a_in * (1.0 - out), out >= 1.0)
            }
        }
    }
}

impl eframe::App for Splash {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll();
        // Closing the splash never stops the start: it only hides this window.
        let quit = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let (a, done) = self.alpha();
        if quit {
            proto::clear(&self.data);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if done {
            proto::clear(&self.data);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        ctx.request_repaint();
        let failed = self.closing.is_some_and(|(_, f)| f);
        let line = if failed {
            self.tr.t("gui-splash-failed")
        } else if self.version == proto::PREPARING {
            self.tr.t("gui-splash-preparing")
        } else {
            self.tr
                .f("gui-splash-updating", &[("version", &self.version)])
        };
        let t = self.born.elapsed().as_secs_f32();
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let area = ui.max_rect();
                paint(ui.painter(), area, &line, t, a, failed);
                // The whole body drags the window.
                let body = ui.interact(area, egui::Id::new("splash-drag"), egui::Sense::drag());
                if body.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if close_button(ui, area) {
                    proto::clear(&self.data);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
    }
}

/// A small cross in the top right corner; true when it is clicked.
fn close_button(ui: &mut egui::Ui, area: Rect) -> bool {
    let r = Rect::from_min_size(
        pos2(area.right() - 34.0, area.top() + 6.0),
        vec2(28.0, 28.0),
    );
    let resp = ui.interact(r, egui::Id::new("splash-close"), egui::Sense::click());
    let col = if resp.hovered() {
        color::TEXT
    } else {
        color::MUTED
    };
    let c = r.center();
    let s = egui::Stroke::new(1.5_f32, col);
    ui.painter()
        .line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], s);
    ui.painter()
        .line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], s);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Whether the client's own window is on screen (Discord 2.0.x draws a `Zed::Window`). Only
/// Windows; elsewhere the hold after the start runs out by itself.
#[cfg(windows)]
fn client_window_visible() -> bool {
    use std::ffi::c_void;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(f: unsafe extern "system" fn(*mut c_void, isize) -> i32, l: isize) -> i32;
        fn IsWindowVisible(h: *mut c_void) -> i32;
        fn GetClassNameW(h: *mut c_void, buf: *mut u16, max: i32) -> i32;
    }
    unsafe extern "system" fn each(h: *mut c_void, found: isize) -> i32 {
        let mut buf = [0u16; 64];
        // SAFETY: `h` comes from EnumWindows, `buf` is 64 wide, `found` is our `bool`.
        let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), 64) };
        if n > 0 && unsafe { IsWindowVisible(h) } != 0 {
            let name = String::from_utf16_lossy(&buf[..n as usize]);
            if name == "Zed::Window" {
                unsafe { *(found as *mut bool) = true };
                return 0;
            }
        }
        1
    }
    let mut found = false;
    // SAFETY: the callback only runs during this call and writes through the pointer to `found`.
    unsafe { EnumWindows(each, &mut found as *mut bool as isize) };
    found
}

#[cfg(not(windows))]
fn client_window_visible() -> bool {
    false
}

/// The app's own launch screen, held: the installer window's near-black with its garnet light,
/// the mark and the name where the opening puts them, and under them what is going on and a bar
/// that slides in the app's rose.
/// The first-start splash inside an open PhoeCord window: while `<data>/updates/splash.json` says
/// PhoeCord is preparing (the loader's scan after an update), the splash covers the window, and
/// it fades out when the client has started. Call last in `update`.
pub fn overlay(ctx: &egui::Context, data: &std::path::Path, tr: &Tr) {
    #[derive(Clone, Copy)]
    struct State {
        since: Instant,
        last_poll: Instant,
        up: bool,
        closing: Option<Instant>,
        seen: Option<Instant>,
        fade: Option<Instant>,
    }
    let id = egui::Id::new("first-start-overlay");
    let now = Instant::now();
    let mut st = ctx.data(|d| d.get_temp::<State>(id)).unwrap_or(State {
        since: now,
        last_poll: now - std::time::Duration::from_secs(10),
        up: false,
        closing: None,
        seen: None,
        fade: None,
    });
    if now.duration_since(st.last_poll).as_secs_f32() >= POLL {
        st.last_poll = now;
        proto::touch_window(data, phoecord_installer::update::now());
        let on = proto::current(data, phoecord_installer::update::now())
            .is_some_and(|s| s.version == proto::PREPARING);
        if on && !st.up {
            st = State {
                since: now,
                last_poll: now,
                up: true,
                closing: None,
                seen: None,
                fade: None,
            };
        }
        if st.up && client_window_visible() {
            st.seen.get_or_insert(now);
        }
        if st.up && st.closing.is_none() {
            // The window's own clock, so the limit holds even if the file is written again.
            let over = proto::read_end(data).is_some()
                || st.seen.is_some()
                || !on
                || st.since.elapsed().as_secs() >= proto::PREPARING_MAX_SECS;
            if over {
                st.closing = Some(now);
                // Also so that the same start does not bring it back.
                proto::clear(data);
            }
        }
    }
    if !st.up {
        ctx.data_mut(|d| d.insert_temp(id, st));
        // Poll slowly while idle: a launch is rare.
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        return;
    }
    // Esc hides the cover at once; the start goes on behind it.
    if st.closing.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        st.closing = Some(now);
        st.fade = Some(now);
        proto::clear(data);
    }
    let fade_in = out_cubic((st.since.elapsed().as_secs_f32() / FADE).clamp(0.0, 1.0));
    let (alpha, done) = match st.closing {
        None => (fade_in, false),
        Some(at) => {
            if st.fade.is_none()
                && proto::settle_over(
                    at.elapsed().as_secs_f32(),
                    st.seen.map(|t| t.elapsed().as_secs_f32()),
                )
            {
                st.fade = Some(now);
            }
            match st.fade {
                None => (fade_in, false),
                Some(f) => {
                    let out = (f.elapsed().as_secs_f32() / FADE).clamp(0.0, 1.0);
                    (fade_in * (1.0 - out), out >= 1.0)
                }
            }
        }
    };
    if done {
        st.up = false;
        st.closing = None;
        st.fade = None;
        ctx.data_mut(|d| d.insert_temp(id, st));
        return;
    }
    ctx.request_repaint();
    let screen = ctx.content_rect();
    let line = tr.t("gui-splash-preparing");
    egui::Area::new(egui::Id::new("first-start-layer"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            // Takes the clicks while it is up, so nothing hidden under it is pressed.
            ui.allocate_rect(screen, egui::Sense::click_and_drag());
            let mut painter = ui.painter().clone();
            painter.set_opacity(alpha);
            paint(
                &painter,
                screen,
                &line,
                st.since.elapsed().as_secs_f32(),
                1.0,
                false,
            );
        });
    ctx.data_mut(|d| d.insert_temp(id, st));
}

fn paint(p: &egui::Painter, area: Rect, line: &str, t: f32, a: f32, failed: bool) {
    crate::backdrop::paint_at(p, area, crate::backdrop::Light::new(0.5, 0.42, 0.9));
    let c = area.center() - vec2(0.0, 18.0);
    // The mark rises into place and rests, a very slow breath in its tint.
    let rise = 22.0 * (1.0 - out_cubic((t / 0.7).clamp(0.0, 1.0)));
    let breath = 0.5 + 0.5 * (t * 1.6).sin();
    let size = 88.0;
    let tint = theme::lerp_color(color::ACCENT, Color32::WHITE, 0.85 + 0.15 * breath);
    theme::paint_mark_tinted(
        p,
        Rect::from_center_size(c + vec2(0.0, rise), vec2(size, size)),
        tint.gamma_multiply(out_cubic((t / 0.5).clamp(0.0, 1.0))),
    );
    p.text(
        pos2(c.x, c.y + 66.0),
        Align2::CENTER_CENTER,
        "PhoeCord",
        theme::semibold(22.0),
        color::TEXT,
    );
    let text_col = if failed { color::WARN } else { color::MUTED };
    p.text(
        pos2(c.x, c.y + 106.0),
        Align2::CENTER_CENTER,
        line,
        FontId::proportional(theme::T_BODY),
        text_col,
    );
    bar(
        p,
        Rect::from_center_size(pos2(c.x, c.y + 132.0), vec2(160.0, 3.0)),
        t,
        1.0,
        failed,
    );
    // Opening and closing: the whole screen fades through black.
    if a < 1.0 {
        p.rect_filled(area, 0.0, Color32::BLACK.gamma_multiply(1.0 - a));
    }
}

/// The track and the gradient piece sliding over it: it eases out of the left edge, across, and
/// off the right edge, then again.
fn bar(p: &egui::Painter, track: Rect, t: f32, a: f32, failed: bool) {
    p.rect_filled(track, 2.0, theme::fade(color::LINE, a));
    if failed {
        return;
    }
    let (from, to) = piece(t, track.width());
    let (x0, x1) = (
        track.left() + from.max(0.0),
        track.left() + to.min(track.width()),
    );
    if x1 <= x0 {
        return;
    }
    let width = to - from;
    let colour_at = |x: f32| {
        let k = ((x - track.left() - from) / width).clamp(0.0, 1.0);
        theme::lerp_color(color::ACCENT, color::ROSE, k)
    };
    let mut m = Mesh::default();
    let steps = 24;
    for i in 0..=steps {
        let x = x0 + (x1 - x0) * i as f32 / steps as f32;
        let c = theme::fade(colour_at(x), a);
        m.colored_vertex(Pos2::new(x, track.top()), c);
        m.colored_vertex(Pos2::new(x, track.bottom()), c);
    }
    for i in 0..steps {
        let k = 2 * i;
        m.add_triangle(k, k + 1, k + 2);
        m.add_triangle(k + 1, k + 3, k + 2);
    }
    p.add(m);
}

/// Where the sliding piece of a track `w` wide is at `t` seconds: `(left, right)` relative to the
/// track's left edge, and either may be outside `0..w` while it enters or leaves.
fn piece(t: f32, w: f32) -> (f32, f32) {
    let len = w * 0.42;
    let k = in_out_cubic((t % SWEEP) / SWEEP);
    let left = -len + (w + len) * k;
    (left, left + len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_piece_enters_crosses_and_leaves() {
        let (l0, r0) = piece(0.0, 200.0);
        assert!(r0 <= 0.0 && l0 < 0.0, "starts off the left edge");
        let (l, r) = piece(SWEEP * 0.5, 200.0);
        assert!(l > 0.0 && r < 200.0, "in the middle at half time: {l} {r}");
        let (l1, _) = piece(SWEEP * 0.999, 200.0);
        assert!(l1 > 190.0, "off the right edge at the end of a sweep");
    }

    #[test]
    fn the_flag_needs_a_version_and_a_data_folder() {
        let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // Missing `--data`: not the splash (and not run here, which would open a window).
        assert!(a(&[proto::FLAG, "1.0.3"]).iter().all(|x| x != "--data"));
        assert!(
            maybe_run(&a(&["phoecord-installer"])).is_none(),
            "no flag: the normal window"
        );
        assert!(maybe_run(&a(&[proto::FLAG, "1.0.3"])).is_none());
    }
}
