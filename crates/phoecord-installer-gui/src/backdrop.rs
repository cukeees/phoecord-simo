//! The window's background: near-black with a garnet light that sits in a different place for
//! every tab and onboarding step, and glides there when the place changes. It gives each screen
//! its own atmosphere without an image, and the glide tells the eye that the screen changed.
//!
//! Nothing moves while the window is idle: the light is still until the next change, so the
//! background costs no repaints (and with "Reduce motion" it jumps instead of gliding).
//!
//! The light is faint on purpose: text keeps its contrast over its brightest point (tested below).

use crate::motion::{self, dur};
use crate::theme::{self, color};
use eframe::egui::{self, Color32, Id, Pos2, Rect, epaint::Mesh, vec2};

/// Where the light sits, in fractions of the area (x, y), and how wide it is (fraction of the
/// area's width).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Light {
    pub x: f32,
    pub y: f32,
    pub size: f32,
}

impl Light {
    pub const fn new(x: f32, y: f32, size: f32) -> Light {
        Light { x, y, size }
    }
}

/// The brightest the main light gets (alpha of [`color::ACCENT`]).
const MAIN: f32 = 0.17;
/// The deep counter-light on the opposite side.
const DEEP: Color32 = Color32::from_rgb(0x4A, 0x08, 0x16);
const DEEP_A: f32 = 0.45;
/// A small warm core inside the main light.
const CORE: f32 = 0.06;

/// Paint the background of `area` with the light heading for `to`.
pub fn paint(ctx: &egui::Context, p: &egui::Painter, area: Rect, id: &str, to: Light) {
    let id = Id::new(("backdrop", id));
    let ease = motion::in_out_cubic;
    let x = motion::tween(ctx, id.with("x"), to.x, dur::BACKDROP, ease);
    let y = motion::tween(ctx, id.with("y"), to.y, dur::BACKDROP, ease);
    let s = motion::tween(ctx, id.with("s"), to.size, dur::BACKDROP, ease);
    paint_at(p, area, Light::new(x, y, s));
}

/// [`paint`] without the glide (the splash and tests).
pub fn paint_at(p: &egui::Painter, area: Rect, l: Light) {
    p.rect_filled(area, 0.0, color::BG);
    let w = area.width().max(1.0);
    let at = |fx: f32, fy: f32| area.min + vec2(area.width() * fx, area.height() * fy);
    // The deep light mirrors the main one through the middle, larger and dimmer.
    let r = w * l.size;
    glow(
        p,
        at(1.0 - l.x, 1.0 - l.y * 0.6),
        vec2(r * 1.15, r * 0.8),
        theme::fade(DEEP, DEEP_A),
    );
    glow(
        p,
        at(l.x, l.y),
        vec2(r, r * 0.62),
        theme::fade(color::ACCENT, MAIN),
    );
    glow(
        p,
        at(l.x, l.y),
        vec2(r * 0.35, r * 0.22),
        theme::fade(color::ROSE, CORE),
    );
    vignette(p, area);
}

/// Darker edges, so the light reads as coming from inside the window.
fn vignette(p: &egui::Painter, area: Rect) {
    let edge = theme::fade(color::SCRIM, 0.55);
    let clear = Color32::TRANSPARENT;
    let d = (area.width().min(area.height()) * 0.22).max(40.0);
    // Top and bottom bands; the sides get narrower ones.
    for (outer, inner) in [
        (
            [area.left_top(), area.right_top()],
            [
                area.left_top() + vec2(0.0, d),
                area.right_top() + vec2(0.0, d),
            ],
        ),
        (
            [area.left_bottom(), area.right_bottom()],
            [
                area.left_bottom() - vec2(0.0, d),
                area.right_bottom() - vec2(0.0, d),
            ],
        ),
        (
            [area.left_top(), area.left_bottom()],
            [
                area.left_top() + vec2(d * 0.6, 0.0),
                area.left_bottom() + vec2(d * 0.6, 0.0),
            ],
        ),
        (
            [area.right_top(), area.right_bottom()],
            [
                area.right_top() - vec2(d * 0.6, 0.0),
                area.right_bottom() - vec2(d * 0.6, 0.0),
            ],
        ),
    ] {
        let mut m = Mesh::default();
        m.colored_vertex(outer[0], edge);
        m.colored_vertex(outer[1], edge);
        m.colored_vertex(inner[1], clear);
        m.colored_vertex(inner[0], clear);
        m.add_triangle(0, 1, 2);
        m.add_triangle(0, 2, 3);
        p.add(m);
    }
}

/// A soft elliptical light: `col` in the middle, transparent at the edge, with a smoother falloff
/// than a plain fan (a middle ring at a third of the colour).
pub fn glow(p: &egui::Painter, c: Pos2, r: egui::Vec2, col: Color32) {
    let mut m = Mesh::default();
    let steps = 64u32;
    m.colored_vertex(c, col);
    let mid = theme::fade(col, 0.38);
    for i in 0..=steps {
        let a = i as f32 / steps as f32 * std::f32::consts::TAU;
        let d = vec2(a.cos() * r.x, a.sin() * r.y);
        m.colored_vertex(c + d * 0.5, mid);
        m.colored_vertex(c + d, Color32::TRANSPARENT);
    }
    for i in 0..steps {
        let k = 1 + 2 * i;
        m.add_triangle(0, k, k + 2);
        m.add_triangle(k, k + 1, k + 2);
        m.add_triangle(k + 1, k + 3, k + 2);
    }
    p.add(m);
}

/// The light of each main tab (by index): it moves across the top as the tabs go down the
/// sidebar, so the window's light follows the selection.
pub fn tab_light(i: usize) -> Light {
    const L: [Light; 6] = [
        Light::new(0.78, 0.10, 0.95),
        Light::new(0.92, 0.32, 0.85),
        Light::new(0.55, 0.02, 1.05),
        Light::new(0.25, 0.12, 0.85),
        Light::new(0.80, 0.24, 0.95),
        Light::new(0.50, 0.42, 0.90),
    ];
    L[i.min(L.len() - 1)]
}

/// The light of each onboarding step: it rises from the bottom to the top as the steps go on.
pub fn step_light(step: u8) -> Light {
    const L: [Light; 4] = [
        Light::new(0.22, 0.35, 0.95),
        Light::new(0.80, 0.05, 0.80),
        Light::new(0.70, 0.30, 0.90),
        Light::new(0.50, 0.15, 1.10),
    ];
    L[(step as usize).min(L.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colour at the brightest point: every layer's centre over the background.
    fn brightest() -> Color32 {
        let over = |under: Color32, top: Color32, a: f32| theme::lerp_color(under, top, a);
        let c = over(color::BG, DEEP, DEEP_A);
        let c = over(c, color::ACCENT, MAIN);
        over(c, color::ROSE, CORE)
    }

    #[test]
    fn text_stays_readable_over_the_light() {
        let bg = brightest();
        assert!(theme::contrast(color::TEXT, bg) >= 7.0, "{bg:?}");
        assert!(theme::contrast(color::MUTED, bg) >= 4.5, "{bg:?}");
    }

    #[test]
    fn every_tab_and_step_has_a_light() {
        for i in 0..5 {
            let l = tab_light(i);
            assert!((0.0..=1.0).contains(&l.x) && (0.0..=1.0).contains(&l.y));
        }
        for s in 0..4 {
            assert!(step_light(s).size > 0.5);
        }
        // Neighbouring tabs differ, so a switch always moves the light.
        for i in 0..5 {
            assert_ne!(tab_light(i), tab_light(i + 1));
        }
    }
}
