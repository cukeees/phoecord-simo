//! The themes tab's live Discord preview (task 3.1.2): a small Discord window painted from the
//! theme project, redrawn on every change.
//!
//! The surface colours come from the theme core's `derive` (the same values the stylesheet
//! uses); the layout follows PDSTheme's preview (`qml/preview/DiscordPreview.qml`, PDSTheme by
//! PrikolProvider, MIT, commit ef6e60d). The setup cannot load the theme's fonts, so text is
//! drawn in the setup's own font at the theme's sizes, weight and letter spacing.

use crate::motion;
use crate::pds::color as pc;
use crate::pds::cssgen::{self, Shade};
use crate::pds::model::Settings;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Id, Painter, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextureHandle, Ui, pos2, vec2,
};

/// The background picture, decoded and blurred for the preview.
pub struct Picture<'a> {
    /// The window background (`imageBlur` applied).
    pub back: &'a TextureHandle,
    /// Seen through the panels when glass is on (`imageBlur` + `glassBlur`).
    pub glass: Option<&'a TextureHandle>,
}

/// Strings the preview shows that follow the setup's language.
pub struct Words {
    pub today: String,
    pub placeholder: String,
    pub members: String,
    pub send: String,
    pub channels: String,
    pub online: String,
    /// The three sample messages; the second follows an `@you` mention and ends with a
    /// `#showcase` link.
    pub messages: [String; 3],
}

/// `#rrggbb` and an alpha as a colour.
pub fn col(hex: &str, alpha: f64) -> Color32 {
    let (r, g, b) = pc::hex_to_rgb(hex);
    Color32::from_rgba_unmultiplied(r, g, b, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn shade(s: &Shade) -> Color32 {
    col(&s.hex, s.alpha)
}

fn cr(r: f32) -> CornerRadius {
    CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
}

/// The theme's weight in the setup's three weights.
fn font(size: f32, weight: i64) -> FontId {
    match weight {
        ..=400 => crate::theme::regular(size),
        401..=500 => crate::theme::medium(size),
        _ => crate::theme::semibold(size),
    }
}

/// How long a hover transition takes, as the stylesheet's `animationSpeed`.
fn hover_secs(s: &Settings) -> f32 {
    if !s.hover_animations {
        return 0.0;
    }
    match s.animation_speed.as_str() {
        "fast" => 0.12,
        "slow" => 0.32,
        _ => 0.2,
    }
}

/// Corner radius of an avatar of `size`, as PDSTheme's preview draws it.
fn avatar_radius(s: &Settings, size: f32) -> f32 {
    match s.avatar_shape.as_str() {
        "square" => size * 0.18,
        "squircle" => size * 0.34,
        _ => size / 2.0,
    }
}

struct Pen<'a> {
    p: &'a Painter,
    s: &'a Settings,
}

impl Pen<'_> {
    fn job(&self, text: &str, size: f32, weight: i64, color: Color32, wrap: f32) -> LayoutJob {
        let mut j = LayoutJob::default();
        j.append(
            text,
            0.0,
            TextFormat {
                font_id: font(size, weight),
                color,
                extra_letter_spacing: self.s.letter_spacing as f32,
                ..Default::default()
            },
        );
        j.wrap.max_width = wrap;
        j
    }

    /// One line (or a wrapped block) of text; returns its height.
    fn text(
        &self,
        pos: Pos2,
        text: &str,
        size: f32,
        weight: i64,
        color: Color32,
        wrap: f32,
    ) -> f32 {
        let g = self.p.layout_job(self.job(text, size, weight, color, wrap));
        let h = g.size().y;
        self.p.galley(pos, g, color);
        h
    }

    fn avatar(&self, rect: Rect, hex: &str, letter: &str) {
        let r = avatar_radius(self.s, rect.width());
        self.p.rect_filled(rect, cr(r), col(hex, 1.0));
        let on = col(pc::readable_on(hex), 1.0);
        self.p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            letter,
            crate::theme::semibold(rect.width() * 0.42),
            on,
        );
    }
}

/// Paint the window background into `rect` (clipped by the painter).
fn background(p: &Painter, rect: Rect, s: &Settings, tex: Option<&TextureHandle>) {
    match (s.bg_type.as_str(), tex) {
        ("solid", _) => {
            p.rect_filled(rect, 0.0, col(&s.bg_color, 1.0));
        }
        ("image", Some(t)) => {
            p.rect_filled(rect, 0.0, col(&s.bg_color, 1.0));
            let [w, h] = t.size();
            let (iw, ih) = (w as f32, h as f32);
            let (dest, uv) = match s.image_fit.as_str() {
                "stretch" => (rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))),
                "contain" => {
                    let k = (rect.width() / iw).min(rect.height() / ih);
                    (
                        Rect::from_center_size(rect.center(), vec2(iw * k, ih * k)),
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    )
                }
                _ => {
                    // cover: crop the picture to the rect's aspect.
                    let k = (rect.width() / iw).max(rect.height() / ih);
                    let (uw, uh) = (rect.width() / (iw * k), rect.height() / (ih * k));
                    (rect, Rect::from_center_size(pos2(0.5, 0.5), vec2(uw, uh)))
                }
            };
            let b = s.image_brightness as f32 / 100.0;
            let g = (b.min(1.0) * 255.0).round() as u8;
            p.image(t.id(), dest, uv, Color32::from_rgb(g, g, g));
            if b > 1.0 {
                let a = ((b - 1.0) * 0.6).min(1.0);
                p.rect_filled(dest, 0.0, Color32::from_white_alpha((a * 255.0) as u8));
            }
        }
        _ => gradient(p, rect, s),
    }
}

/// A CSS `linear-gradient(<angle>deg, A, B)` over `rect`.
fn gradient(p: &Painter, rect: Rect, s: &Settings) {
    let (a, b) = (col(&s.grad_color1, 1.0), col(&s.grad_color2, 1.0));
    let rad = (s.grad_angle as f32).to_radians();
    // CSS: 0deg points up, 90deg right; the gradient line spans the rect's corners.
    let dir = vec2(rad.sin(), -rad.cos());
    let len = (rect.width() * rad.sin()).abs() + (rect.height() * rad.cos()).abs();
    let at = |q: Pos2| -> Color32 {
        let t = ((q - rect.center()).dot(dir) / len.max(1.0) + 0.5).clamp(0.0, 1.0);
        crate::theme::lerp_color(a, b, t)
    };
    let mut m = egui::epaint::Mesh::default();
    for q in [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ] {
        m.colored_vertex(q, at(q));
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(m);
}

/// Draw the preview into `rect`. Hovering a channel or the send button shows the theme's hover
/// colours with its animation speed and accent glow.
pub fn show(ui: &mut Ui, rect: Rect, s: &Settings, pic: Option<Picture<'_>>, w: &Words) {
    let d = cssgen::derive(s);
    let outer = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let frame_r = 12.0;
    let painter = outer.clone();
    // The rounded window: background first, panels on top.
    let back = pic.as_ref().map(|p| p.back);
    let clip = outer.with_clip_rect(rect.shrink(0.5).intersect(outer.clip_rect()));
    background(&clip, rect, s, back);
    let pen = Pen { p: &clip, s };

    let glass = |panel: Rect, fill: &Shade| {
        if s.glass_blur > 0
            && let Some(g) = pic.as_ref().and_then(|p| p.glass)
        {
            let pc = clip.with_clip_rect(panel.intersect(clip.clip_rect()));
            background(&pc, rect, s, Some(g));
        }
        clip.rect_filled(panel, 0.0, shade(fill));
    };

    let accent = col(&s.accent, 1.0);
    let text = col(&s.text_color, 1.0);
    let muted = col(&s.muted_color, 1.0);
    let ui_size = s.base_size as f32 * 0.86;
    let msg_size = s.message_size as f32 * 0.86;
    let radius = s.radius as f32;
    let speed = hover_secs(s);

    // Title bar.
    let title = Rect::from_min_size(rect.min, vec2(rect.width(), 22.0));
    glass(title, &d.titlebar);
    pen.text(
        pos2(title.left() + 12.0, title.top() + 4.0),
        "Discord",
        11.0,
        500,
        muted,
        f32::INFINITY,
    );
    let body = Rect::from_min_max(pos2(rect.left(), title.bottom()), rect.max);

    // Server rail.
    let rail = Rect::from_min_size(body.min, vec2(58.0, body.height()));
    glass(rail, &d.rail);
    let icon = 38.0;
    let mut y = rail.top() + 10.0;
    let home = Rect::from_min_size(pos2(rail.center().x - icon / 2.0, y), vec2(icon, icon));
    clip.rect_filled(home, cr(radius.min(icon / 2.0)), accent);
    clip.text(
        home.center(),
        Align2::CENTER_CENTER,
        egui_phosphor::regular::CHATS_CIRCLE,
        crate::theme::icon(20.0),
        col(pc::readable_on(&s.accent), 1.0),
    );
    y += icon + 8.0;
    clip.rect_filled(
        Rect::from_center_size(pos2(rail.center().x, y), vec2(22.0, 2.0)),
        cr(1.0),
        col(&s.bg_secondary, 0.9),
    );
    y += 8.0;
    let servers = [
        (pc::mix(&s.accent, &s.bg_primary, 0.35), "N"),
        (pc::mix(&s.accent, &s.text_color, 0.45), "A"),
        (pc::mix(&s.bg_secondary, &s.text_color, 0.25), "D"),
    ];
    for (i, (hex, l)) in servers.iter().enumerate() {
        if y + icon > rail.bottom() - 6.0 {
            break;
        }
        let r = Rect::from_min_size(pos2(rail.center().x - icon / 2.0, y), vec2(icon, icon));
        pen.avatar(r, hex, l);
        if i == 0 {
            // The selected server's pill.
            clip.rect_filled(
                Rect::from_min_size(pos2(rail.left(), r.center().y - 10.0), vec2(4.0, 20.0)),
                cr(2.0),
                text,
            );
        }
        y += icon + 8.0;
    }

    // Members (only when there is room for the chat beside them).
    let members_w = if rect.width() >= 640.0 { 150.0 } else { 0.0 };
    let side_w = ((rect.width() - 58.0 - members_w) * 0.32).clamp(120.0, 190.0);

    // Channel sidebar.
    let side = Rect::from_min_size(pos2(rail.right(), body.top()), vec2(side_w, body.height()));
    glass(side, &d.sidebar);
    let head = Rect::from_min_size(side.min, vec2(side.width(), 40.0));
    clip.rect_filled(head, 0.0, shade(&d.server_header));
    let server = if s.theme_name.trim().is_empty() {
        "Nebula Lounge"
    } else {
        s.theme_name.as_str()
    };
    let g = clip.layout_job(pen.job(server, ui_size, 600, text, f32::INFINITY));
    let g = if g.size().x > head.width() - 24.0 {
        let mut j = pen.job(server, ui_size, 600, text, head.width() - 24.0);
        j.wrap.max_rows = 1;
        j.wrap.break_anywhere = true;
        j.wrap.overflow_character = Some('…');
        clip.layout_job(j)
    } else {
        g
    };
    clip.galley(
        pos2(head.left() + 12.0, head.center().y - g.size().y / 2.0),
        g,
        text,
    );
    clip.line_segment(
        [head.left_bottom(), head.right_bottom()],
        Stroke::new(1.0_f32, col(&s.bg_tertiary, 0.8)),
    );
    let user_h = 46.0;
    let mut cy = head.bottom() + 12.0;
    pen.text(
        pos2(side.left() + 12.0, cy),
        &w.channels,
        (ui_size * 0.72).max(8.0),
        600,
        muted,
        f32::INFINITY,
    );
    cy += 18.0;
    for (i, name) in ["welcome", "general", "showcase", "off-topic"]
        .iter()
        .enumerate()
    {
        let row_h = ui_size + 14.0;
        if cy + row_h > side.bottom() - user_h - 6.0 {
            break;
        }
        let row = Rect::from_min_size(
            pos2(side.left() + 8.0, cy),
            vec2(side.width() - 16.0, row_h),
        );
        let active = i == 1;
        let resp = ui.interact(row, Id::new(("pds-prev-ch", i)), Sense::hover());
        let h = motion::tween(
            ui.ctx(),
            resp.id,
            resp.hovered() as u8 as f32,
            speed,
            motion::out_cubic,
        );
        let r = cr(radius * 0.55);
        if active {
            clip.rect_filled(row, r, shade(&d.selected));
        } else if h > 0.0 {
            clip.rect_filled(row, r, shade(&d.row_hover).gamma_multiply(h));
        }
        let c = if active {
            text
        } else {
            crate::theme::lerp_color(muted, text, h)
        };
        pen.text(
            pos2(row.left() + 8.0, row.center().y - ui_size * 0.65),
            "#",
            ui_size,
            400,
            if active { accent } else { muted },
            f32::INFINITY,
        );
        pen.text(
            pos2(row.left() + 22.0, row.center().y - ui_size * 0.65),
            name,
            ui_size,
            if active { 600 } else { s.font_weight },
            c,
            row.width() - 26.0,
        );
        cy += row_h + 2.0;
    }
    // User panel.
    let user = Rect::from_min_max(pos2(side.left(), side.bottom() - user_h), side.max);
    clip.rect_filled(user, 0.0, shade(&d.user_panel));
    let av = Rect::from_min_size(
        pos2(user.left() + 10.0, user.center().y - 15.0),
        vec2(30.0, 30.0),
    );
    pen.avatar(av, &pc::mix(&s.accent, &s.text_color, 0.2), "Y");
    clip.circle_filled(
        av.right_bottom() - vec2(3.0, 3.0),
        4.5,
        col(&s.bg_tertiary, 1.0),
    );
    clip.circle_filled(
        av.right_bottom() - vec2(3.0, 3.0),
        3.0,
        Color32::from_rgb(0x3b, 0xa5, 0x5d),
    );
    pen.text(
        pos2(av.right() + 8.0, av.top() + 1.0),
        "you",
        ui_size * 0.92,
        600,
        text,
        f32::INFINITY,
    );
    pen.text(
        pos2(av.right() + 8.0, av.top() + 1.0 + ui_size + 1.0),
        &w.online,
        ui_size * 0.75,
        400,
        muted,
        f32::INFINITY,
    );

    // Chat.
    let chat = Rect::from_min_max(
        pos2(side.right(), body.top()),
        pos2(body.right() - members_w, body.bottom()),
    );
    glass(chat, &d.chat);
    let ch = Rect::from_min_size(chat.min, vec2(chat.width(), 40.0));
    clip.rect_filled(ch, 0.0, shade(&d.chat_header));
    clip.line_segment(
        [ch.left_bottom(), ch.right_bottom()],
        Stroke::new(1.0_f32, col(&s.bg_tertiary, 0.8)),
    );
    pen.text(
        pos2(ch.left() + 14.0, ch.center().y - ui_size * 0.65),
        "#",
        ui_size * 1.1,
        400,
        muted,
        f32::INFINITY,
    );
    pen.text(
        pos2(ch.left() + 30.0, ch.center().y - ui_size * 0.65),
        "general",
        ui_size,
        600,
        text,
        f32::INFINITY,
    );

    // Composer.
    let comp_h = (msg_size + 22.0).max(40.0);
    let comp = Rect::from_min_size(
        pos2(chat.left() + 14.0, chat.bottom() - comp_h - 14.0),
        vec2(chat.width() - 28.0, comp_h),
    );
    clip.rect_filled(comp, cr(radius * 0.85), shade(&d.composer));
    // The send button, in the theme's button style.
    let label_g = clip.layout_job(pen.job(&w.send, ui_size * 0.92, 600, text, f32::INFINITY));
    let btn = Rect::from_min_size(
        pos2(
            comp.right() - label_g.size().x - 28.0,
            comp.center().y - 14.0,
        ),
        vec2(label_g.size().x + 20.0, 28.0),
    );
    let resp = ui.interact(btn, Id::new("pds-prev-send"), Sense::hover());
    let h = motion::tween(
        ui.ctx(),
        resp.id,
        resp.hovered() as u8 as f32,
        speed,
        motion::out_cubic,
    );
    button(&clip, btn, s, h, &w.send, ui_size * 0.92);
    pen.text(
        pos2(comp.left() + 14.0, comp.center().y - msg_size * 0.62),
        &w.placeholder,
        msg_size,
        400,
        muted,
        (btn.left() - comp.left() - 24.0).max(10.0),
    );

    // Messages, bottom-up above the composer.
    let area = Rect::from_min_max(
        pos2(chat.left(), ch.bottom()),
        pos2(chat.right(), comp.top() - 8.0),
    );
    let mclip = clip.with_clip_rect(area.intersect(clip.clip_rect()));
    let mpen = Pen { p: &mclip, s };
    let bubble = s.message_style == "bubble";
    let pad = if bubble { 10.0 } else { 0.0 };
    let wrap = area.width() - 28.0 - 46.0 - pad * 2.0 - 10.0;
    let msgs: [(&str, String, usize); 3] = [
        ("Ava", pc::mix(&s.accent, &s.text_color, 0.15), 0),
        ("Leo", pc::mix(&s.text_color, &s.accent, 0.1), 1),
        ("Mia", pc::mix(&s.accent, &s.bg_primary, 0.2), 2),
    ];
    // Lay out the bodies first, to stack them from the bottom.
    let bodies: Vec<std::sync::Arc<egui::Galley>> = msgs
        .iter()
        .map(|(_, _, i)| {
            mclip.layout_job(message_job(
                *i,
                &w.messages[*i],
                s,
                msg_size,
                wrap.max(40.0),
            ))
        })
        .collect();
    let name_h = ui_size + 4.0;
    let mut heights: Vec<f32> = bodies
        .iter()
        .map(|g| name_h + g.size().y + pad * 2.0 + 6.0)
        .collect();
    // The last message carries a code block.
    let code_h = msg_size + 18.0;
    heights[2] += code_h + 6.0;
    let mut y = area.bottom() - 6.0 - heights.iter().sum::<f32>() - 10.0 * 2.0;
    let x0 = area.left() + 14.0;
    for (i, ((name, hex, _), g)) in msgs.iter().zip(bodies).enumerate() {
        let full = Rect::from_min_size(pos2(x0, y), vec2(area.width() - 28.0, heights[i]));
        if bubble {
            mclip.rect_filled(full, cr(radius.max(8.0)), shade(&d.bubble));
        }
        let av = Rect::from_min_size(
            pos2(full.left() + pad, full.top() + pad + 2.0),
            vec2(36.0, 36.0),
        );
        mpen.avatar(av, hex, &name[..1]);
        let tx = av.right() + 10.0;
        let nw = mclip
            .layout_job(mpen.job(name, ui_size, 600, accent, f32::INFINITY))
            .size()
            .x;
        mpen.text(
            pos2(tx, full.top() + pad),
            name,
            ui_size,
            600,
            if i == 0 { accent } else { text },
            f32::INFINITY,
        );
        mpen.text(
            pos2(tx + nw + 8.0, full.top() + pad + ui_size * 0.15),
            &format!("{} 18:0{}", w.today, i + 2),
            ui_size * 0.74,
            400,
            muted,
            f32::INFINITY,
        );
        let by = full.top() + pad + name_h;
        let gh = g.size().y;
        mclip.galley(pos2(tx, by), g, text);
        if i == 2 {
            let code = Rect::from_min_size(
                pos2(tx, by + gh + 6.0),
                vec2((full.right() - pad - tx).min(260.0), code_h),
            );
            mclip.rect(
                code,
                cr(radius.clamp(4.0, 10.0) * 0.6),
                shade(&d.embed),
                Stroke::new(1.0_f32, col(&s.bg_tertiary, 0.9)),
                StrokeKind::Inside,
            );
            mclip.text(
                pos2(code.left() + 10.0, code.center().y),
                Align2::LEFT_CENTER,
                format!("--pds-radius: {}px;", s.radius),
                FontId::monospace(msg_size * 0.86),
                text,
            );
        }
        y += heights[i] + 10.0;
    }

    // Scrollbar.
    let track = Rect::from_min_max(
        pos2(area.right() - 9.0, area.top() + 8.0),
        pos2(area.right() - 3.0, area.bottom() - 8.0),
    );
    match s.scrollbar_style.as_str() {
        "accent" => {
            clip.rect_filled(track, cr(3.0), col(&s.text_color, 0.06));
            let thumb = Rect::from_min_max(
                pos2(track.left(), track.bottom() - track.height() * 0.35),
                track.max,
            );
            clip.rect_filled(thumb, cr(3.0), col(&s.accent, 0.75));
        }
        "minimal" => {
            let thumb = Rect::from_min_max(
                pos2(track.right() - 3.0, track.bottom() - track.height() * 0.35),
                track.max,
            );
            clip.rect_filled(thumb, cr(2.0), col(&s.text_color, 0.22));
        }
        _ => {}
    }

    // Members.
    if members_w > 0.0 {
        let mem = Rect::from_min_max(pos2(chat.right(), body.top()), body.max);
        glass(mem, &d.members);
        let mut my = mem.top() + 16.0;
        pen.text(
            pos2(mem.left() + 14.0, my),
            &format!("{} — 3", w.members),
            (ui_size * 0.72).max(8.0),
            600,
            muted,
            mem.width() - 20.0,
        );
        my += 20.0;
        for (name, hex) in [
            ("Ava", pc::mix(&s.accent, &s.text_color, 0.15)),
            ("Leo", pc::mix(&s.text_color, &s.accent, 0.1)),
            ("Mia", pc::mix(&s.accent, &s.bg_primary, 0.2)),
        ] {
            let av = Rect::from_min_size(pos2(mem.left() + 12.0, my), vec2(28.0, 28.0));
            pen.avatar(av, &hex, &name[..1]);
            pen.text(
                pos2(av.right() + 8.0, av.center().y - ui_size * 0.62),
                name,
                ui_size,
                s.font_weight,
                text,
                f32::INFINITY,
            );
            my += 38.0;
        }
    }

    // The window's frame: rounded corners cut out with the tab background, and a hairline.
    let bg = crate::theme::color::BG;
    rounded_mask(&painter, rect, frame_r, bg);
    painter.rect_stroke(
        rect,
        cr(frame_r),
        Stroke::new(1.0_f32, crate::theme::color::LINE),
        StrokeKind::Inside,
    );
}

/// The message bodies, with an accent mention and a link where Discord would draw them.
fn message_job(i: usize, body: &str, s: &Settings, size: f32, wrap: f32) -> LayoutJob {
    let text = col(&s.text_color, 1.0);
    let accent = col(&s.accent, 1.0);
    let base = TextFormat {
        font_id: font(size, s.font_weight),
        color: text,
        extra_letter_spacing: s.letter_spacing as f32,
        ..Default::default()
    };
    let mut j = LayoutJob::default();
    match i {
        1 => {
            j.append(
                "@you",
                0.0,
                TextFormat {
                    color: accent,
                    background: col(&s.accent, 0.18),
                    ..base.clone()
                },
            );
            j.append(&format!(" {body} "), 0.0, base.clone());
            j.append(
                "#showcase",
                0.0,
                TextFormat {
                    color: accent,
                    underline: Stroke::new(1.0_f32, accent),
                    ..base
                },
            );
        }
        _ => j.append(body, 0.0, base),
    }
    j.wrap.max_width = wrap;
    j
}

/// The composer's button in the theme's `buttonStyle`, `hover` in 0..1.
fn button(p: &Painter, r: Rect, s: &Settings, hover: f32, label: &str, size: f32) {
    let accent = col(&s.accent, 1.0);
    let radius = if s.button_style == "filled" {
        s.radius as f32 * 0.75
    } else {
        s.radius as f32 * 0.6
    };
    let rr = cr(radius.min(r.height() / 2.0));
    let lift = if s.hover_animations { hover * 1.0 } else { 0.0 };
    let r = r.translate(vec2(0.0, -lift));
    if s.accent_glow && hover > 0.0 {
        let sh = egui::epaint::Shadow {
            offset: [0, 0],
            blur: 22,
            spread: 0,
            color: col(&s.accent, 0.42 * hover as f64),
        };
        p.add(sh.as_shape(r, rr));
    }
    let (fill, stroke, fg) = match s.button_style.as_str() {
        "soft" => (
            col(&s.accent, 0.20 + 0.08 * hover as f64),
            Stroke::NONE,
            accent,
        ),
        "outline" => (
            col(&s.accent, 0.10 * hover as f64),
            Stroke::new(1.5_f32, accent),
            accent,
        ),
        "glass" => (
            col(&s.text_color, 0.08 + 0.04 * hover as f64),
            Stroke::new(1.0_f32, col(&s.text_color, 0.18)),
            col(&s.text_color, 1.0),
        ),
        _ => (
            crate::theme::lerp_color(
                accent,
                col(&pc::mix(&s.accent, "#ffffff", 0.12), 1.0),
                hover,
            ),
            Stroke::NONE,
            col(pc::readable_on(&s.accent), 1.0),
        ),
    };
    p.rect(r, rr, fill, stroke, StrokeKind::Inside);
    p.text(
        r.center(),
        Align2::CENTER_CENTER,
        label,
        crate::theme::semibold(size),
        fg,
    );
}

/// Cover the four corners outside a rounded rect with `bg`.
fn rounded_mask(p: &Painter, rect: Rect, r: f32, bg: Color32) {
    let n = 8;
    for (corner, center, a0) in [
        (rect.left_top(), rect.left_top() + vec2(r, r), 180.0_f32),
        (rect.right_top(), rect.right_top() + vec2(-r, r), 270.0),
        (rect.right_bottom(), rect.right_bottom() + vec2(-r, -r), 0.0),
        (rect.left_bottom(), rect.left_bottom() + vec2(r, -r), 90.0),
    ] {
        let mut m = egui::epaint::Mesh::default();
        m.colored_vertex(corner, bg);
        for i in 0..=n {
            let a = (a0 + 90.0 * i as f32 / n as f32).to_radians();
            m.colored_vertex(center + vec2(a.cos(), a.sin()) * r, bg);
        }
        for i in 0..n {
            m.add_triangle(0, 1 + i, 2 + i);
        }
        p.add(m);
    }
}
