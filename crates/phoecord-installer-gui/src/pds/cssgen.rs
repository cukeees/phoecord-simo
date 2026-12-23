//! Turn a project's settings into a ready-to-use Vencord / Vesktop theme, the same stylesheet
//! PDSTheme exports for the same settings, byte for byte.
//!
//! Ported from PDSTheme by PrikolProvider (https://github.com/PrikolProvider/PDSTheme),
//! `pds/cssgen.py` at commit ef6e60d. PDSTheme is under the MIT licence; its notice is kept in
//! `NOTICE`.
//!
//! The colour math in [`derive`] is the single source of truth shared by the live preview and
//! the exported stylesheet, so what the preview shows is what Discord renders. The CSS drives
//! Discord's own semantic CSS variables first and only adds direct selectors for the large
//! structural panels, which keeps it working across Discord updates.

use super::color::{hex_to_rgb, mix, readable_on, rgba};
use super::css_template::TEMPLATE;
use super::model::Settings;
use super::py;
use std::path::Path;

pub const APP_URL: &str = "https://github.com/PrikolProvider/PDSTheme";

fn avatar_radius(shape: &str) -> &'static str {
    match shape {
        "squircle" => "32%",
        "square" => "8%",
        _ => "50%",
    }
}

fn image_fit(fit: &str) -> &'static str {
    match fit {
        "contain" => "contain",
        "stretch" => "100% 100%",
        _ => "cover",
    }
}

fn speed_ms(speed: &str) -> u32 {
    match speed {
        "fast" => 120,
        "slow" => 320,
        _ => 200,
    }
}

/// Text safe inside a `/* */` comment, on one line.
fn comment(text: &str) -> String {
    py::collapse_spaces(&text.replace("*/", "* /"))
}

/// A font name safe inside CSS quotes.
fn font(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| *c != '"' && *c != '\\').collect();
    let cleaned = py::strip(&cleaned);
    if cleaned.is_empty() {
        "gg sans".into()
    } else {
        cleaned.into()
    }
}

/// `mimetypes.guess_type` for the image types a wallpaper can be.
fn image_mime(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        "ico" => "image/vnd.microsoft.icon",
        "tif" | "tiff" => "image/tiff",
        "heic" => "image/heic",
        _ => "image/png",
    }
}

fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `Path(path).resolve().as_posix()` with a leading `/` (for `C:/...` on Windows).
fn file_url_path(path: &str) -> String {
    let resolved = std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.into());
    let text = resolved.to_string_lossy();
    let text = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        text.strip_prefix(r"\\?\").unwrap_or(&text).to_string()
    };
    let posix = if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text
    };
    if posix.starts_with('/') {
        posix
    } else {
        format!("/{posix}")
    }
}

/// The wallpaper's CSS `url(...)`; empty when the image is missing or unreadable (the
/// stylesheet then falls back to the gradient). Embedded as base64 unless `embedImage` is off,
/// which links the local file instead (works on this machine only).
fn image_url(s: &Settings) -> String {
    let path = s.bg_image.as_str();
    if path.is_empty() || !Path::new(path).is_file() {
        return String::new();
    }
    if !s.embed_image {
        return format!("url(\"file://{}\")", file_url_path(path));
    }
    match std::fs::read(path) {
        Ok(data) => format!(
            "url(\"data:{};base64,{}\")",
            image_mime(path),
            base64(&data)
        ),
        Err(_) => String::new(),
    }
}

/// Surface alpha, never below 0.25 (also the preview's floor).
fn clamp_a(a: f64) -> f64 {
    a.clamp(0.25, 1.0)
}

/// A derived colour: `#rrggbb` and an alpha in 0..1.
#[derive(Clone, Debug, PartialEq)]
pub struct Shade {
    pub hex: String,
    pub alpha: f64,
}

fn shade(hex: impl Into<String>, alpha: f64) -> Shade {
    Shade {
        hex: hex.into(),
        alpha,
    }
}

/// The canonical derived surface colours, shared by the stylesheet and the live preview.
#[derive(Clone, Debug, PartialEq)]
pub struct Derived {
    // main surfaces
    pub window: Shade,
    pub titlebar: Shade,
    pub rail: Shade,
    pub sidebar: Shade,
    pub chat: Shade,
    pub members: Shade,
    // headers & chrome
    pub chat_header: Shade,
    pub server_header: Shade,
    pub user_panel: Shade,
    pub composer: Shade,
    // chat content
    pub bubble: Shade,
    pub bubble_hover: Shade,
    pub embed: Shade,
    pub search: Shade,
    // accents
    pub selected: Shade,
    pub mention: Shade,
    pub hover: Shade,
    pub row_hover: Shade,
    pub floating: Shade,
}

impl Derived {
    #[cfg_attr(not(test), allow(dead_code))]
    // used by the tests only: saving as a PhoeCord theme
    // (3.1.3, `phoecord_theme::color_tokens`) reads `chat`, `sidebar` and `rail` straight off
    // `Derived`'s fields instead — Phoenix's palette (2.3.1) has a token for only those three
    // of these 19 surfaces (`background-base-low/lower/lowest`), so the full ordered list has
    // no PhoeCord use.
    /// Every surface under PDSTheme's name for it, in its order.
    pub fn entries(&self) -> [(&'static str, &Shade); 19] {
        [
            ("window", &self.window),
            ("titlebar", &self.titlebar),
            ("rail", &self.rail),
            ("sidebar", &self.sidebar),
            ("chat", &self.chat),
            ("members", &self.members),
            ("chatHeader", &self.chat_header),
            ("serverHeader", &self.server_header),
            ("userPanel", &self.user_panel),
            ("composer", &self.composer),
            ("bubble", &self.bubble),
            ("bubbleHover", &self.bubble_hover),
            ("embed", &self.embed),
            ("search", &self.search),
            ("selected", &self.selected),
            ("mention", &self.mention),
            ("hover", &self.hover),
            ("rowHover", &self.row_hover),
            ("floating", &self.floating),
        ]
    }
}

pub fn derive(s: &Settings) -> Derived {
    let accent = s.accent.as_str();
    let bg_primary = s.bg_primary.as_str();
    let bg_secondary = s.bg_secondary.as_str();
    let bg_tertiary = s.bg_tertiary.as_str();
    let text = s.text_color.as_str();

    let a = clamp_a(s.surface_opacity as f64 / 100.0);
    let bubble = mix(bg_secondary, text, 0.055);
    let up = |d: f64| (a + d).min(1.0);

    Derived {
        window: shade(&s.bg_color, up(0.02)),
        titlebar: shade(bg_tertiary, up(0.12)),
        rail: shade(bg_tertiary, up(0.06)),
        sidebar: shade(bg_secondary, a),
        chat: shade(bg_primary, a),
        members: shade(bg_secondary, a),
        chat_header: shade(bg_primary, up(0.04)),
        server_header: shade(bg_secondary, up(0.04)),
        user_panel: shade(bg_tertiary, up(0.10)),
        composer: shade(mix(bg_secondary, text, 0.05), up(0.06)),
        bubble_hover: shade(mix(&bubble, accent, 0.07), up(0.14)),
        bubble: shade(bubble, up(0.08)),
        embed: shade(mix(bg_secondary, text, 0.05), up(0.08)),
        search: shade(text, 0.08),
        selected: shade(accent, 0.14),
        mention: shade(accent, 0.18),
        hover: shade(accent, 0.08),
        row_hover: shade(text, 0.05),
        floating: shade(mix(bg_secondary, text, 0.03), up(0.08)),
    }
}

pub fn css_color(item: &Shade) -> String {
    rgba(&item.hex, item.alpha)
}

#[cfg_attr(not(test), allow(dead_code))]
// used by the tests only: `theme.toml` (3.1.3) takes
// `color::rgba`'s `rgba(r, g, b, a)` text, the form `phoecord_loader::theme::parse_color` reads,
// not Qt's own `#AARRGGBB`.
/// Qt's `#AARRGGBB` spelling of a shade (PDSTheme's preview format).
pub fn qt_color(item: &Shade) -> String {
    let (r, g, b) = hex_to_rgb(&item.hex);
    let alpha = (item.alpha.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8;
    format!("#{alpha:02X}{r:02X}{g:02X}{b:02X}")
}

/// An ordered `name: value` list with Python's `dict.update` semantics: a known name keeps its
/// place and takes the new value, a new one goes at the end.
struct Vars(Vec<(&'static str, String)>);

impl Vars {
    fn update(&mut self, items: Vec<(&'static str, String)>) {
        for (k, v) in items {
            match self.0.iter_mut().find(|(name, _)| *name == k) {
                Some(slot) => slot.1 = v,
                None => self.0.push((k, v)),
            }
        }
    }
}

/// The design tokens: PDSTheme's own `--pds-*` surfaces and every Discord variable it themes.
fn variables(s: &Settings, ui: &Derived) -> Vec<(&'static str, String)> {
    let accent = s.accent.clone();
    let accent_on = readable_on(&accent).to_string();
    let text = s.text_color.clone();
    let muted = s.muted_color.clone();
    let bg_primary = s.bg_primary.clone();
    let bg_secondary = s.bg_secondary.clone();
    let bg_tertiary = s.bg_tertiary.clone();
    let a = clamp_a(s.surface_opacity as f64 / 100.0);

    let faint = mix(&muted, &bg_tertiary, 0.38);
    let line = rgba(&text, 0.075);
    let line_soft = rgba(&text, 0.045);
    let line_strong = rgba(&text, 0.14);
    let sidebar_high = rgba(&mix(&bg_secondary, &text, 0.035), (a + 0.10).min(1.0));

    let mut v = Vars(vec![
        // PDSTheme derived surfaces (mirror the preview exactly)
        ("--pds-window", css_color(&ui.window)),
        ("--pds-titlebar", css_color(&ui.titlebar)),
        ("--pds-rail", css_color(&ui.rail)),
        ("--pds-sidebar", css_color(&ui.sidebar)),
        ("--pds-chat", css_color(&ui.chat)),
        ("--pds-members", css_color(&ui.members)),
        ("--pds-chat-header", css_color(&ui.chat_header)),
        ("--pds-server-header", css_color(&ui.server_header)),
        ("--pds-user-panel", css_color(&ui.user_panel)),
        ("--pds-composer", css_color(&ui.composer)),
        ("--pds-bubble", css_color(&ui.bubble)),
        ("--pds-bubble-hover", css_color(&ui.bubble_hover)),
        ("--pds-embed", css_color(&ui.embed)),
        ("--pds-search", css_color(&ui.search)),
        ("--pds-selected", css_color(&ui.selected)),
        ("--pds-mention", css_color(&ui.mention)),
        ("--pds-hover", css_color(&ui.hover)),
        ("--pds-row-hover", css_color(&ui.row_hover)),
        ("--pds-floating", css_color(&ui.floating)),
        ("--pds-accent", accent.clone()),
        ("--pds-accent-ink", accent_on.clone()),
        ("--pds-radius", format!("{}px", s.radius)),
        ("--pds-anim", format!("{}ms", speed_ms(&s.animation_speed))),
        ("--pds-glow", rgba(&accent, 0.45)),
        // Typography
        (
            "--font-primary",
            format!(
                r#""{}", "gg sans", "Noto Sans", "Helvetica Neue", Helvetica, Arial, sans-serif"#,
                font(&s.font_family)
            ),
        ),
        (
            "--font-display",
            format!(
                r#""{}", "gg sans", "Noto Sans", "Helvetica Neue", Helvetica, Arial, sans-serif"#,
                font(&s.font_family)
            ),
        ),
        (
            "--font-headline",
            format!(
                r#""{}", "gg sans", "Noto Sans", "Helvetica Neue", Helvetica, Arial, sans-serif"#,
                font(&s.font_family)
            ),
        ),
        (
            "--font-code",
            format!(
                r#""{}", "gg mono", "Source Code Pro", Consolas, "Courier New", monospace"#,
                font(&s.code_font)
            ),
        ),
        // Modern Midnight-style token layer
        ("--bg-1", mix(&bg_tertiary, "#000000", 0.16)),
        ("--bg-2", bg_tertiary.clone()),
        ("--bg-3", bg_secondary.clone()),
        ("--bg-4", bg_primary.clone()),
        ("--hover", rgba(&text, 0.06)),
        ("--active", rgba(&accent, 0.15)),
        ("--active-2", rgba(&accent, 0.24)),
        ("--message-hover", rgba(&text, 0.04)),
        (
            "--mention",
            format!(
                "linear-gradient(90deg, {}, transparent 72%)",
                rgba(&accent, 0.16)
            ),
        ),
        (
            "--mention-hover",
            format!(
                "linear-gradient(90deg, {}, transparent 72%)",
                rgba(&accent, 0.22)
            ),
        ),
        (
            "--reply",
            format!(
                "linear-gradient(90deg, {}, transparent 72%)",
                rgba(&text, 0.075)
            ),
        ),
        (
            "--reply-hover",
            format!(
                "linear-gradient(90deg, {}, transparent 72%)",
                rgba(&text, 0.11)
            ),
        ),
        ("--text-0", accent_on.clone()),
        ("--text-1", text.clone()),
        ("--text-2", text.clone()),
        ("--text-3", text.clone()),
        ("--text-4", muted.clone()),
        ("--text-5", faint.clone()),
        ("--accent-1", accent.clone()),
        ("--accent-2", accent.clone()),
        ("--accent-3", accent.clone()),
        ("--accent-4", mix(&accent, "#000000", 0.10)),
        ("--accent-5", mix(&accent, "#000000", 0.20)),
        ("--accent-new", accent.clone()),
        ("--border-light", line_soft.clone()),
        ("--border", line.clone()),
        ("--border-hover", rgba(&accent, 0.34)),
        ("--button-border", line_strong.clone()),
        // Status colours
        ("--online", "#3ddc97".to_string()),
        ("--dnd", "#ff6b81".to_string()),
        ("--idle", "#f5c66b".to_string()),
        ("--streaming", "#b18cff".to_string()),
        ("--offline", mix(&muted, &bg_tertiary, 0.30)),
        // Classic surfaces
        ("--background-primary", css_color(&ui.chat)),
        ("--background-secondary", css_color(&ui.sidebar)),
        ("--background-secondary-alt", css_color(&ui.rail)),
        ("--background-tertiary", css_color(&ui.rail)),
        ("--background-accent", rgba(&accent, 0.16)),
        ("--background-floating", css_color(&ui.floating)),
        ("--background-mobile-primary", css_color(&ui.chat)),
        ("--background-mobile-secondary", css_color(&ui.sidebar)),
        ("--background-nested-floating", css_color(&ui.floating)),
        ("--background-message-hover", rgba(&text, 0.04)),
        ("--background-modifier-hover", rgba(&text, 0.06)),
        ("--background-modifier-active", rgba(&accent, 0.14)),
        ("--background-modifier-selected", css_color(&ui.selected)),
        ("--background-modifier-accent", line.clone()),
        ("--background-modifier-border", line.clone()),
        (
            "--background-modifier-cover",
            "rgba(0, 0, 0, 0.72)".to_string(),
        ),
        ("--channeltextarea-background", css_color(&ui.composer)),
        ("--input-background", css_color(&ui.composer)),
        ("--bg-overlay-app-frame", css_color(&ui.window)),
        ("--bg-overlay-chat", css_color(&ui.chat)),
        ("--bg-overlay-home", css_color(&ui.chat)),
        ("--bg-overlay-home-card", css_color(&ui.sidebar)),
        ("--bg-overlay-floating", css_color(&ui.floating)),
        ("--home-background", css_color(&ui.chat)),
        ("--home-card-background", css_color(&ui.sidebar)),
        // 2025 visual refresh surfaces
        ("--background-base-lowest", css_color(&ui.rail)),
        ("--background-base-lower", css_color(&ui.sidebar)),
        ("--background-base-low", css_color(&ui.chat)),
        ("--background-base-high", sidebar_high.clone()),
        ("--background-base-higher", sidebar_high.clone()),
        ("--background-base-highest", css_color(&ui.floating)),
        ("--bg-base-primary", css_color(&ui.chat)),
        ("--bg-base-secondary", css_color(&ui.sidebar)),
        ("--bg-base-tertiary", css_color(&ui.rail)),
        ("--background-surface-high", sidebar_high.clone()),
        ("--background-surface-higher", sidebar_high.clone()),
        ("--background-surface-highest", css_color(&ui.floating)),
        ("--app-frame-background", css_color(&ui.window)),
        ("--app-frame-border", line_soft.clone()),
        ("--chat-background-default", css_color(&ui.chat)),
        ("--card-background-default", sidebar_high.clone()),
        ("--card-secondary-bg", css_color(&ui.rail)),
        (
            "--background-code",
            rgba(&mix(&bg_secondary, "#000000", 0.16), (a + 0.16).min(1.0)),
        ),
        ("--background-code-addition", rgba("#3ddc97", 0.16)),
        ("--background-code-deletion", rgba("#ff6b81", 0.16)),
        ("--embed-background", css_color(&ui.embed)),
        ("--input-background-default", css_color(&ui.composer)),
        ("--input-text-default", text.clone()),
        ("--input-placeholder-text-default", faint.clone()),
        ("--modal-background", css_color(&ui.floating)),
        ("--modal-footer-background", css_color(&ui.sidebar)),
        ("--background-scrim", "rgba(0, 0, 0, 0.72)".to_string()),
        (
            "--background-scrim-lightbox",
            "rgba(0, 0, 0, 0.90)".to_string(),
        ),
        ("--background-mod-muted", rgba(&text, 0.06)),
        ("--background-mod-normal", css_color(&ui.sidebar)),
        ("--background-mod-strong", css_color(&ui.rail)),
        ("--background-mod-subtle", rgba(&text, 0.04)),
        ("--bg-surface-overlay-tmp", css_color(&ui.floating)),
        ("--bg-surface-raised", css_color(&ui.floating)),
        ("--user-profile-overlay-background", css_color(&ui.floating)),
        ("--user-profile-overlay-background-hover", rgba(&text, 0.06)),
        ("--user-profile-toolbar-background", css_color(&ui.sidebar)),
        ("--user-profile-toolbar-border", line.clone()),
        ("--user-profile-border", line.clone()),
        ("--user-profile-background-hover", rgba(&text, 0.06)),
        ("--user-profile-note-background-focus", css_color(&ui.chat)),
        ("--profile-gradient-overlay", rgba(&accent, 0.10)),
        ("--profile-gradient-section-box", rgba(&text, 0.04)),
        // Text and icons
        ("--text-normal", text.clone()),
        ("--text-muted", muted.clone()),
        ("--text-default", text.clone()),
        ("--text-strong", text.clone()),
        ("--text-subtle", muted.clone()),
        ("--text-link", accent.clone()),
        ("--text-brand", accent.clone()),
        ("--text-invert", accent_on.clone()),
        ("--header-primary", text.clone()),
        ("--header-secondary", muted.clone()),
        ("--channels-default", muted.clone()),
        ("--channel-icon", muted.clone()),
        ("--chat-text-muted", faint.clone()),
        ("--interactive-normal", muted.clone()),
        ("--interactive-hover", text.clone()),
        ("--interactive-active", text.clone()),
        ("--interactive-muted", rgba(&text, 0.35)),
        ("--interactive-background-active", rgba(&accent, 0.16)),
        ("--interactive-background-hover", rgba(&text, 0.06)),
        ("--interactive-background-selected", css_color(&ui.selected)),
        ("--interactive-icon-default", muted.clone()),
        ("--interactive-icon-hover", text.clone()),
        ("--interactive-icon-active", text.clone()),
        ("--interactive-text-default", muted.clone()),
        ("--interactive-text-hover", text.clone()),
        ("--interactive-text-active", text.clone()),
        ("--icon-default", muted.clone()),
        ("--icon-muted", faint.clone()),
        ("--icon-strong", text.clone()),
        ("--icon-subtle", muted.clone()),
        ("--icon-link", accent.clone()),
        ("--icon-invert", accent_on.clone()),
        ("--icon-status-online", "var(--online)".to_string()),
        ("--icon-status-idle", "var(--idle)".to_string()),
        ("--icon-status-dnd", "var(--dnd)".to_string()),
        ("--icon-status-offline", "var(--offline)".to_string()),
        ("--white", text.clone()),
        ("--white-500", text.clone()),
        // Mentions and messages
        ("--mention-background", rgba(&accent, 0.14)),
        ("--mention-foreground", accent.clone()),
        ("--message-background-hover", rgba(&text, 0.04)),
        (
            "--message-highlight-background-default",
            "var(--reply)".to_string(),
        ),
        (
            "--message-highlight-background-hover",
            "var(--reply-hover)".to_string(),
        ),
        (
            "--message-mentioned-background-default",
            "var(--mention)".to_string(),
        ),
        (
            "--message-mentioned-background-hover",
            "var(--mention-hover)".to_string(),
        ),
        ("--message-reacted-background-default", rgba(&accent, 0.16)),
        ("--message-reacted-text-default", text.clone()),
        (
            "--message-automod-background-default",
            rgba("#f5c66b", 0.14),
        ),
        ("--message-automod-background-hover", rgba("#f5c66b", 0.20)),
        // Reactions
        ("--reaction-background-default", rgba(&text, 0.055)),
        ("--reaction-background-hover", rgba(&accent, 0.14)),
        ("--reaction-background-active", rgba(&accent, 0.18)),
        ("--reaction-background-reacted-default", rgba(&accent, 0.16)),
        ("--reaction-background-reacted-hover", rgba(&accent, 0.24)),
        ("--reaction-border-default", "transparent".to_string()),
        ("--reaction-border-hover", rgba(&accent, 0.30)),
        ("--reaction-border-active", rgba(&accent, 0.40)),
        ("--reaction-border-reacted-default", rgba(&accent, 0.40)),
        ("--reaction-text-default", text.clone()),
        ("--reaction-text-hover", text.clone()),
        ("--reaction-text-active", text.clone()),
        ("--reaction-text-reacted-default", text.clone()),
        // Controls
        ("--switch-background-default", rgba(&text, 0.10)),
        ("--switch-background-hover", rgba(&text, 0.15)),
        ("--switch-background-active", rgba(&text, 0.15)),
        ("--switch-background-selected-default", accent.clone()),
        (
            "--switch-background-selected-hover",
            mix(&accent, "#000000", 0.10),
        ),
        ("--switch-border-default", line.clone()),
        ("--switch-border-hover", line_strong.clone()),
        (
            "--switch-border-selected-default",
            "transparent".to_string(),
        ),
        ("--switch-border-selected-hover", "transparent".to_string()),
        ("--switch-thumb-background-default", text.clone()),
        (
            "--switch-thumb-background-selected-default",
            accent_on.clone(),
        ),
        ("--radio-background-default", rgba(&text, 0.06)),
        ("--radio-background-hover", rgba(&text, 0.10)),
        ("--radio-background-active", rgba(&accent, 0.18)),
        ("--radio-background-selected-default", accent.clone()),
        (
            "--radio-background-selected-hover",
            mix(&accent, "#000000", 0.10),
        ),
        ("--radio-border-default", line.clone()),
        ("--radio-border-hover", rgba(&text, 0.22)),
        ("--radio-border-active", accent.clone()),
        ("--radio-border-selected-default", "transparent".to_string()),
        ("--radio-border-selected-hover", "transparent".to_string()),
        ("--checkbox-background-default", rgba(&text, 0.06)),
        ("--checkbox-background-hover", rgba(&text, 0.10)),
        ("--checkbox-background-active", rgba(&accent, 0.18)),
        ("--checkbox-background-selected-default", accent.clone()),
        (
            "--checkbox-background-selected-hover",
            mix(&accent, "#000000", 0.10),
        ),
        ("--checkbox-border-default", line.clone()),
        ("--checkbox-border-hover", rgba(&text, 0.22)),
        ("--checkbox-border-active", accent.clone()),
        (
            "--checkbox-border-selected-default",
            "transparent".to_string(),
        ),
        (
            "--checkbox-border-selected-hover",
            "transparent".to_string(),
        ),
        ("--checkbox-icon-active", accent_on.clone()),
        ("--slider-track-background", rgba(&text, 0.12)),
        // Borders / focus
        ("--border-focus", accent.clone()),
        ("--border-muted", line_soft.clone()),
        ("--border-normal", line.clone()),
        ("--border-strong", line_strong.clone()),
        ("--border-subtle", line_soft.clone()),
        ("--input-border-default", line.clone()),
        ("--input-border-hover", rgba(&text, 0.20)),
        ("--input-border-active", accent.clone()),
        ("--input-border-error-default", "#ff6b81".to_string()),
        ("--textbox-markdown-syntax", muted.clone()),
        // Brand scale
        ("--brand-experiment", accent.clone()),
        ("--brand-experiment-360", accent.clone()),
        ("--brand-experiment-500", accent.clone()),
        ("--brand-experiment-560", mix(&accent, "#000000", 0.12)),
        ("--brand-experiment-600", mix(&accent, "#000000", 0.24)),
        ("--brand-260", mix(&accent, "#ffffff", 0.55)),
        ("--brand-360", mix(&accent, "#ffffff", 0.24)),
        ("--brand-500", accent.clone()),
        ("--brand-560", mix(&accent, "#000000", 0.12)),
        ("--brand-600", mix(&accent, "#000000", 0.24)),
        ("--blurple-50", accent.clone()),
        ("--control-brand-foreground", accent.clone()),
        ("--control-brand-foreground-new", accent.clone()),
        ("--background-brand", accent.clone()),
        ("--logo-primary", accent.clone()),
        // Scrollbars
        ("--scrollbar-thin-thumb", rgba(&accent, 0.50)),
        ("--scrollbar-thin-track", "transparent".to_string()),
        ("--scrollbar-auto-thumb", rgba(&accent, 0.50)),
        ("--scrollbar-auto-track", "transparent".to_string()),
        (
            "--scrollbar-auto-scrollbar-background",
            "transparent".to_string(),
        ),
        (
            "--scrollbar-auto-scrollbar-color-thumb",
            rgba(&accent, 0.50),
        ),
        (
            "--scrollbar-auto-scrollbar-color-track",
            "transparent".to_string(),
        ),
        // Status semantics
        ("--status-online", "var(--online)".to_string()),
        ("--status-positive", "var(--online)".to_string()),
        ("--status-positive-background", "var(--online)".to_string()),
        ("--status-danger", "var(--dnd)".to_string()),
        ("--status-warning", "var(--idle)".to_string()),
        ("--status-warning-background", "var(--idle)".to_string()),
        ("--status-speaking", "var(--online)".to_string()),
        ("--text-status-online", "var(--online)".to_string()),
        ("--text-status-idle", "var(--idle)".to_string()),
        ("--text-status-dnd", "var(--dnd)".to_string()),
        ("--text-status-offline", "var(--offline)".to_string()),
        // Feedback and notices
        ("--background-feedback-positive", rgba("#3ddc97", 0.16)),
        ("--background-feedback-info", rgba("#7cb8ff", 0.16)),
        ("--background-feedback-warning", rgba("#f5c66b", 0.16)),
        ("--background-feedback-critical", rgba("#ff6b81", 0.16)),
        ("--background-feedback-notification", accent.clone()),
        ("--text-feedback-positive", "#3ddc97".to_string()),
        ("--text-feedback-info", "#7cb8ff".to_string()),
        ("--text-feedback-warning", "#f5c66b".to_string()),
        ("--text-feedback-critical", "#ff6b81".to_string()),
        ("--icon-feedback-positive", "#3ddc97".to_string()),
        ("--icon-feedback-info", "#7cb8ff".to_string()),
        ("--icon-feedback-warning", "#f5c66b".to_string()),
        ("--icon-feedback-critical", "#ff6b81".to_string()),
        ("--border-feedback-positive", rgba("#3ddc97", 0.32)),
        ("--border-feedback-info", rgba("#7cb8ff", 0.32)),
        ("--border-feedback-warning", rgba("#f5c66b", 0.32)),
        ("--border-feedback-critical", rgba("#ff6b81", 0.32)),
        ("--notice-background-info", rgba("#7cb8ff", 0.20)),
        ("--notice-background-positive", rgba("#3ddc97", 0.20)),
        ("--notice-background-warning", rgba("#f5c66b", 0.20)),
        ("--notice-background-critical", rgba("#ff6b81", 0.20)),
        // Badges, progress, polls, spoilers
        ("--badge-background-default", accent.clone()),
        ("--badge-text-default", accent_on.clone()),
        ("--badge-notification-background", accent.clone()),
        ("--badge-expressive-background-default", accent.clone()),
        ("--badge-expressive-text-default", accent_on.clone()),
        ("--gradient-progress-pill-background", rgba(&accent, 0.30)),
        ("--progressbar-indicator-background", accent.clone()),
        ("--progressbar-track-background", rgba(&text, 0.10)),
        ("--polls-victor-fill", rgba("#3ddc97", 0.20)),
        ("--polls-voted-fill", rgba(&accent, 0.22)),
        ("--polls-normal-image-background", rgba(&text, 0.08)),
        ("--spoiler-hidden-background", rgba(&text, 0.10)),
        ("--spoiler-hidden-background-hover", rgba(&text, 0.18)),
        ("--spoiler-revealed-background", rgba(&text, 0.045)),
        ("--control-secondary-background-default", rgba(&text, 0.06)),
        ("--control-secondary-background-hover", rgba(&text, 0.10)),
        ("--control-secondary-background-active", rgba(&text, 0.14)),
        ("--control-secondary-text-default", text.clone()),
        ("--control-secondary-text-hover", text.clone()),
        ("--control-secondary-text-active", text.clone()),
        ("--control-secondary-icon-default", muted.clone()),
        ("--control-secondary-icon-hover", text.clone()),
        ("--control-secondary-icon-active", text.clone()),
        ("--control-secondary-border-default", line.clone()),
        ("--control-secondary-border-hover", rgba(&text, 0.18)),
        ("--control-secondary-border-active", rgba(&text, 0.24)),
        ("--control-icon-only-background-hover", rgba(&text, 0.06)),
        ("--control-icon-only-background-active", rgba(&text, 0.10)),
        ("--control-icon-only-icon-default", muted.clone()),
        ("--control-icon-only-icon-hover", text.clone()),
        ("--control-icon-only-icon-active", text.clone()),
    ]);

    // Filled buttons are Discord's default; the other styles override the same semantic
    // control tokens the client uses for every primary button.
    match s.button_style.as_str() {
        "soft" => {
            v.update(vec![
                ("--control-primary-background-default", rgba(&accent, 0.18)),
                ("--control-primary-background-hover", rgba(&accent, 0.26)),
                ("--control-primary-background-active", rgba(&accent, 0.34)),
                ("--control-primary-text-default", accent.clone()),
                ("--control-primary-text-hover", accent.clone()),
                ("--control-primary-text-active", accent.clone()),
                ("--control-primary-icon-default", accent.clone()),
                ("--control-primary-icon-hover", accent.clone()),
                ("--control-primary-icon-active", accent.clone()),
                ("--redesign-button-primary-background", rgba(&accent, 0.18)),
                (
                    "--redesign-button-primary-pressed-background",
                    rgba(&accent, 0.30),
                ),
                ("--redesign-button-primary-text", accent.clone()),
            ]);
        }
        "outline" => {
            v.update(vec![
                (
                    "--control-primary-background-default",
                    "transparent".to_string(),
                ),
                ("--control-primary-background-hover", rgba(&accent, 0.10)),
                ("--control-primary-background-active", rgba(&accent, 0.18)),
                ("--control-primary-border-default", accent.clone()),
                ("--control-primary-border-hover", accent.clone()),
                ("--control-primary-border-active", accent.clone()),
                ("--control-primary-text-default", accent.clone()),
                ("--control-primary-text-hover", accent.clone()),
                ("--control-primary-text-active", accent.clone()),
                ("--control-primary-icon-default", accent.clone()),
                ("--control-primary-icon-hover", accent.clone()),
                ("--control-primary-icon-active", accent.clone()),
                (
                    "--redesign-button-primary-background",
                    "transparent".to_string(),
                ),
                (
                    "--redesign-button-primary-pressed-background",
                    rgba(&accent, 0.18),
                ),
                ("--redesign-button-primary-text", accent.clone()),
                ("--button-border", rgba(&accent, 0.40)),
            ]);
        }
        "glass" => {
            let glass_surface = rgba(&mix(&bg_secondary, &text, 0.055), (a + 0.10).min(1.0));

            v.update(vec![
                (
                    "--control-primary-background-default",
                    glass_surface.clone(),
                ),
                (
                    "--control-primary-background-hover",
                    rgba(&mix(&bg_secondary, &text, 0.085), (a + 0.16).min(1.0)),
                ),
                (
                    "--control-primary-background-active",
                    rgba(&mix(&bg_secondary, &text, 0.11), (a + 0.20).min(1.0)),
                ),
                ("--control-primary-border-default", rgba(&text, 0.14)),
                ("--control-primary-border-hover", rgba(&accent, 0.45)),
                ("--control-primary-border-active", rgba(&accent, 0.60)),
                ("--control-primary-text-default", text.clone()),
                ("--control-primary-text-hover", text.clone()),
                ("--control-primary-text-active", text.clone()),
                ("--control-primary-icon-default", text.clone()),
                ("--control-primary-icon-hover", text.clone()),
                ("--control-primary-icon-active", text.clone()),
                (
                    "--redesign-button-primary-background",
                    glass_surface.clone(),
                ),
                (
                    "--redesign-button-primary-pressed-background",
                    rgba(&mix(&bg_secondary, &text, 0.11), (a + 0.20).min(1.0)),
                ),
                ("--redesign-button-primary-text", text.clone()),
            ]);
        }
        _ => {}
    }
    v.0
}

/// Python's `string.Template.substitute`: `$$` is `$`, `$name` and `${name}` are looked up.
/// Every name the template uses is passed in, so a missing one is a bug in this file.
fn substitute(template: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(template.len() * 2);
    let mut rest = template;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if let Some(tail) = after.strip_prefix('$') {
            out.push('$');
            rest = tail;
            continue;
        }
        let (braced, body) = match after.strip_prefix('{') {
            Some(b) => (true, b),
            None => (false, after),
        };
        let len = body
            .char_indices()
            .find(|&(j, c)| !(c == '_' || c.is_ascii_alphabetic() || (j > 0 && c.is_ascii_digit())))
            .map_or(body.len(), |(j, _)| j);
        let name = &body[..len];
        assert!(!name.is_empty(), "invalid placeholder in the template");
        let value = lookup(name).unwrap_or_else(|| panic!("template name ${name} has no value"));
        out.push_str(&value);
        rest = &body[len..];
        if braced {
            rest = rest.strip_prefix('}').expect("unclosed ${ in the template");
        }
    }
    out.push_str(rest);
    out
}

/// The complete theme stylesheet for these settings.
pub fn build_css(s: &Settings) -> String {
    let or = |v: &str, d: &str| {
        if v.is_empty() {
            d.to_string()
        } else {
            v.to_string()
        }
    };
    let name = comment(&or(&s.theme_name, "PDSTheme Theme"));
    let description = comment(&or(
        &s.theme_description,
        "A Discord theme made with PDSTheme.",
    ));
    let author = comment(&or(&s.theme_author, "Anonymous"));
    let version = comment(&or(&s.theme_version, "1.0.0"));

    let accent = s.accent.as_str();
    let accent_on = readable_on(accent);
    let text = s.text_color.as_str();
    let muted = s.muted_color.as_str();
    let bg_secondary = s.bg_secondary.as_str();
    let ui = derive(s);

    let a = clamp_a(s.surface_opacity as f64 / 100.0);
    let radius = s.radius;
    let glass = s.glass_blur;
    let button_style = s.button_style.as_str();

    let line = rgba(text, 0.075);
    let line_soft = rgba(text, 0.045);
    let accent_30 = rgba(accent, 0.30);

    // ------------------------------------------------------------- background
    let mut bg_type = s.bg_type.as_str();
    let image_url = if bg_type == "image" {
        image_url(s)
    } else {
        String::new()
    };
    if bg_type == "image" && image_url.is_empty() {
        bg_type = "gradient";
    }
    let bg_color = s.bg_color.as_str();
    let bg_block = match bg_type {
        "image" => {
            let fit = image_fit(&s.image_fit);
            let blur = s.image_blur;
            let bright = s.image_brightness;
            let inset = -blur.max(0) * 2;
            format!(
                r#"/* Wallpaper — applied behind the whole app. */
html {{
    background-color: {bg_color} !important;
}}

body {{
    background-color: {bg_color} !important;
}}

body::before {{
    content: "";
    position: fixed;
    inset: {inset}px;
    z-index: -1;
    background: {image_url} center / {fit} no-repeat;
    filter: blur({blur}px) brightness({bright}%);
    transform: scale(1.02);
    pointer-events: none;
}}"#
            )
        }
        "gradient" => {
            let angle = s.grad_angle;
            let (g1, g2) = (&s.grad_color1, &s.grad_color2);
            format!(
                r#"html,
body {{
    background: linear-gradient({angle}deg, {g1}, {g2}) fixed !important;
    background-color: {bg_color} !important;
}}"#
            )
        }
        _ => format!(
            r#"html,
body {{
    background: {bg_color} !important;
    background-color: {bg_color} !important;
}}"#
        ),
    };

    // ------------------------------------------------------------------ glass
    let glass_block = if glass > 0 {
        format!(
            r#"/* Frosted panels — blur the wallpaper behind translucent surfaces. */
[class^="sidebar_"],
[class*=" sidebar_"],
[class^="sidebarList_"],
[class*=" sidebarList_"],
[class^="members_"],
[class*=" members_"],
[class^="membersWrap_"],
[class*=" membersWrap_"],
[class^="channelTextArea_"],
[class*=" channelTextArea_"],
[class^="panels_"],
[class*=" panels_"],
[class^="subtitleContainer_"],
[class*=" subtitleContainer_"],
[class^="titleBar_"],
[class*=" titleBar_"],
[class^="standardSidebarView_"],
[class*=" standardSidebarView_"] {{
    backdrop-filter: blur({glass}px) saturate(1.08);
    -webkit-backdrop-filter: blur({glass}px) saturate(1.08);
}}"#
        )
    } else {
        String::new()
    };

    // ---------------------------------------------------------------- buttons
    let primary_btn = concat!(
        r#"[class*="lookFilled"][class*="colorBrand"], "#,
        r#"[class*="lookFilled"][class*="colorGreen"], "#,
        r#"[class*="lookFilled"][class*="colorRed"]"#,
    );
    let mut button_block = match button_style {
        "soft" => {
            let (c18, c26, c34) = (rgba(accent, 0.18), rgba(accent, 0.26), rgba(accent, 0.34));
            format!(
                r#"{primary_btn} {{
    background-color: {c18} !important;
    color: {accent} !important;
    border-color: transparent !important;
}}

{primary_btn}:hover {{
    background-color: {c26} !important;
}}

{primary_btn}:active {{
    background-color: {c34} !important;
}}"#
            )
        }
        "outline" => {
            let (c10, c18) = (rgba(accent, 0.10), rgba(accent, 0.18));
            format!(
                r#"{primary_btn} {{
    background-color: transparent !important;
    box-shadow: inset 0 0 0 1px {accent} !important;
    color: {accent} !important;
}}

{primary_btn}:hover {{
    background-color: {c10} !important;
}}

{primary_btn}:active {{
    background-color: {c18} !important;
}}"#
            )
        }
        "glass" => {
            let glass_surface = rgba(&mix(bg_secondary, text, 0.055), (a + 0.10).min(1.0));
            let glass_hover = rgba(&mix(bg_secondary, text, 0.085), (a + 0.16).min(1.0));
            let (border, border_hover) = (rgba(text, 0.14), rgba(accent, 0.45));
            format!(
                r#"{primary_btn} {{
    background-color: {glass_surface} !important;
    border: 1px solid {border} !important;
    color: {text} !important;
    backdrop-filter: blur(10px);
    -webkit-backdrop-filter: blur(10px);
}}

{primary_btn}:hover {{
    background-color: {glass_hover} !important;
    border-color: {border_hover} !important;
}}"#
            )
        }
        _ => {
            let darker = mix(accent, "#000000", 0.12);
            format!(
                r#"{primary_btn} {{
    background-color: {accent} !important;
    color: {accent_on} !important;
    border-color: transparent !important;
}}

{primary_btn}:hover {{
    background-color: {darker} !important;
}}"#
            )
        }
    };

    if s.accent_glow {
        let glow = rgba(accent, 0.42);
        button_block.push_str(&format!(
            r#"

[class*="lookFilled"][class*="colorBrand"]:hover {{
    box-shadow: 0 0 22px {glow} !important;
}}"#
        ));
    }

    // --------------------------------------------------------------- messages
    let message_sel = r#"[class^="message_"], [class*=" message_"]"#;
    let message_block = if s.message_style == "bubble" {
        format!(
            r#"/* Chat bubbles — mirrors the PDSTheme preview. */
{message_sel} {{
    background-color: var(--pds-bubble) !important;
    border-radius: var(--pds-radius) !important;
    margin: 2px 10px 2px 8px !important;
    padding: 5px 12px 5px 10px !important;
    box-shadow: none !important;
    position: relative;
}}

{message_sel}:hover {{
    background-color: var(--pds-bubble-hover) !important;
}}

li[id^="chat-messages-"],
[class^="messageListItem_"],
[class*=" messageListItem_"] {{
    margin: 1px 0 !important;
}}"#
        )
    } else {
        format!(
            r#"/* Flat chat. */
{message_sel} {{
    background: transparent !important;
    border-radius: var(--pds-radius) !important;
}}

{message_sel}:hover {{
    background-color: var(--pds-row-hover) !important;
}}

li[id^="chat-messages-"],
[class^="messageListItem_"],
[class*=" messageListItem_"] {{
    padding: 1px 8px !important;
    margin: 0 !important;
}}"#
        )
    };

    // ------------------------------------------------------------- scrollbars
    let scroll_block = match s.scrollbar_style.as_str() {
        "hidden" => "::-webkit-scrollbar {
    width: 0 !important;
    height: 0 !important;
}"
        .to_string(),
        "minimal" => {
            let (thumb, thumb_hover) = (rgba(text, 0.18), rgba(text, 0.32));
            format!(
                r#"::-webkit-scrollbar {{
    width: 8px;
    height: 8px;
}}

::-webkit-scrollbar-track {{
    background: transparent;
}}

::-webkit-scrollbar-thumb {{
    background: {thumb};
    border-radius: 999px;
}}

::-webkit-scrollbar-thumb:hover {{
    background: {thumb_hover};
}}"#
            )
        }
        _ => {
            let thumb = rgba(accent, 0.45);
            format!(
                r#"::-webkit-scrollbar {{
    width: 10px;
    height: 10px;
}}

::-webkit-scrollbar-track {{
    background: transparent;
}}

::-webkit-scrollbar-thumb {{
    background: {thumb};
    border: 2px solid transparent;
    background-clip: padding-box;
    border-radius: 999px;
}}

::-webkit-scrollbar-thumb:hover {{
    background: {accent};
    border: 2px solid transparent;
    background-clip: padding-box;
}}"#
            )
        }
    };

    // ----------------------------------------------------------------- motion
    let motion_block = if s.hover_animations {
        r#"button,
a,
[class^="button_"],
[class*=" button_"],
[class^="link_"],
[class*=" link_"],
[class^="menuItem_"],
[class*=" menuItem_"],
[class^="reaction_"],
[class*=" reaction_"],
[class^="message_"],
[class*=" message_"],
[class^="lookFilled_"],
[class*=" lookFilled_"],
[class^="lookOutlined_"],
[class*=" lookOutlined_"] {
    transition:
        background-color var(--pds-anim) ease,
        color var(--pds-anim) ease,
        border-color var(--pds-anim) ease,
        box-shadow var(--pds-anim) ease,
        opacity var(--pds-anim) ease;
}

/* A tiny lift on icon buttons keeps the UI tactile without moving layout. */
[class^="button_"]:hover,
[class*=" button_"]:hover {
    filter: brightness(1.04);
}

[class^="button_"]:active,
[class*=" button_"]:active {
    filter: brightness(0.96);
}"#
    } else {
        "/* Hover animations are disabled. */"
    };

    let custom = py::strip(&s.custom_css);

    let var_lines = variables(s, &ui)
        .iter()
        .map(|(key, value)| format!("    {key}: {value};"))
        .collect::<Vec<_>>()
        .join("\n");

    let int = |x: f64| x as i64; // Python's int(): towards zero.
    let mut css = substitute(TEMPLATE, |key| {
        Some(match key {
            "name" => name.clone(),
            "description" => description.clone(),
            "author" => author.clone(),
            "version" => version.clone(),
            "app_url" => APP_URL.into(),
            "var_lines" => var_lines.clone(),
            "base_size" => s.base_size.to_string(),
            "message_size" => s.message_size.to_string(),
            "weight" => s.font_weight.to_string(),
            "spacing" => py::float_repr(s.letter_spacing),
            "bg_block" => bg_block.clone(),
            "rail" => css_color(&ui.rail),
            "sidebar" => css_color(&ui.sidebar),
            "chat" => css_color(&ui.chat),
            "members" => css_color(&ui.members),
            "chat_header" => css_color(&ui.chat_header),
            "server_header" => css_color(&ui.server_header),
            "user_panel" => css_color(&ui.user_panel),
            "composer" => css_color(&ui.composer),
            "search" => css_color(&ui.search),
            "titlebar" => css_color(&ui.titlebar),
            "line" => line.clone(),
            "line_soft" => line_soft.clone(),
            "glass_block" => glass_block.clone(),
            "radius_xs" => 4.max(int(radius as f64 * 0.4)).to_string(),
            "radius_sm" => 4.max(int(radius as f64 * 0.6)).to_string(),
            "radius_md" => radius.to_string(),
            "radius_lg" => int(radius as f64 * 1.2).to_string(),
            "radius_xl" => int(radius as f64 * 1.5).to_string(),
            "avatar_radius" => avatar_radius(&s.avatar_shape).into(),
            "button_block" => button_block.clone(),
            "message_block" => message_block.clone(),
            "scroll_block" => scroll_block.clone(),
            "motion_block" => motion_block.into(),
            "accent" => accent.into(),
            "accent_on" => accent_on.into(),
            "accent_30" => accent_30.clone(),
            "text" => text.into(),
            "muted" => muted.into(),
            "hover" => css_color(&ui.hover),
            _ => return None,
        })
    });

    if custom.is_empty() {
        css.push_str(
            "

/* ---------------------------------------------------------------------------
 *  12. Custom CSS — add your own rules in PDSTheme → Effects.
 * ------------------------------------------------------------------------ */
",
        );
    } else {
        css.push_str(&format!(
            "

/* ---------------------------------------------------------------------------
 *  12. Custom CSS
 * ------------------------------------------------------------------------ */

{custom}
"
        ));
    }
    css
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn template_substitution() {
        let f = |k: &str| Some(k.to_uppercase());
        assert_eq!(substitute("a $b_1 ${c}d $$e", f), "a B_1 Cd $e");
    }

    #[test]
    fn every_template_name_has_a_value() {
        // build_css panics on a name it does not fill.
        let css = build_css(&Settings::default());
        assert!(!css.contains("$"), "an unfilled placeholder is left");
    }

    #[test]
    fn comments_and_fonts_are_made_safe() {
        assert_eq!(comment(" a */ b\n\tc "), "a * / b c");
        assert_eq!(font(" \"Evil\\\" "), "Evil");
        assert_eq!(font("\"\""), "gg sans");
    }

    #[test]
    fn unlinked_image_points_at_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wall paper.png");
        std::fs::write(&path, b"x").unwrap();
        let s = Settings {
            bg_type: "image".into(),
            bg_image: path.to_string_lossy().into_owned(),
            embed_image: false,
            ..Settings::default()
        };
        let css = build_css(&s);
        let line = css
            .lines()
            .find(|l| l.contains("url(\"file://"))
            .expect("a file:// url");
        assert!(line.contains("wall paper.png\") center / cover no-repeat;"));
        assert!(line.contains("file:///"));
    }
}
