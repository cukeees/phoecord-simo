//! The "PhoeCord themes" section at the top of the themes tab: PhoeCord's own built-in Phoenix
//! themes (`themes/*.toml`, `phoecord_loader::ui::themes::SHIPPED`) and the user's saved ones
//! ("Save to PhoeCord"), a card each, with Apply, Open in editor and (saved ones) Delete.
//!
//! Apply is the in-Discord Themes page's own call, `phoecord_loader::ui::themes::select`: the
//! chosen file's bytes are copied onto `theme.toml`, which the loader's theme watcher polls, so
//! it takes effect in a running Discord within the watcher's interval with nothing else to do.
//! This file only reads and lists; the drawing is in [`App::phoecord_themes_section`].

use crate::app::{App, Dialog};
use crate::motion;
use crate::pds::phoecord_theme;
use crate::sound::Sfx;
use crate::theme::{self, color};
use crate::widgets::{self, Button, Kind, Tone};
use eframe::egui::{self, Color32, Id, Rect, Sense, StrokeKind, pos2, vec2};
use egui_phosphor::regular as icon;
use phoecord_loader::theme::Theme;
use phoecord_loader::ui::themes::{self as loader_themes, SHIPPED};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How many colours a card's swatch strip shows.
pub const SWATCH_COUNT: usize = 6;

/// The tokens a swatch strip takes first, darkest surface to accent to text: what a theme looks
/// like at a glance. A theme that sets fewer of them (Midnight has no `background-base-*` gap
/// but other themes might) is filled up from its other colours.
const MAIN_TOKENS: [&str; SWATCH_COUNT] = [
    "background-base-lowest",
    "background-base-lower",
    "background-base-low",
    "background-brand",
    "text-default",
    "text-link",
];

/// How often the folder is read again while the tab is shown (a theme saved or applied in
/// Discord shows up without a click).
const REFRESH: Duration = Duration::from_secs(2);

/// One theme, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// The file stem (`midnight` for `midnight.toml`).
    pub id: String,
    pub name: String,
    /// One of PhoeCord's shipped themes (its id is in `SHIPPED`); the others are the user's.
    pub builtin: bool,
    /// The one `theme.toml` holds now.
    pub active: bool,
    /// `[r, g, b, a]` of up to [`SWATCH_COUNT`] main colours.
    pub swatches: Vec<[u8; 4]>,
    /// Who made it, for the shipped ones.
    pub credit: Option<&'static str>,
}

/// Credit line of a shipped theme. The `.toml` has no author field (its comments carry the
/// attribution), so the setup knows them by id: PhoeCord's own, Midnight and system24 by refact0r (MIT,
/// `LICENSES/MIT-midnight-discord.txt`, `LICENSES/MIT-system24.txt`) and ClearVision by the ClearVision Team (Apache-2.0,
/// `LICENSES/Apache-2.0-clearvision.txt`). Cyberpunk is PhoeCord's own, after bielak's look (its
/// docs say so; nothing of that theme is copied); so is Modern Glass, after Alexis Modern.
pub fn credit(id: &str) -> Option<&'static str> {
    match id {
        "midnight" | "system24" => Some("refact0r (MIT)"),
        "catppuccin-latte" | "catppuccin-frappe" | "catppuccin-macchiato" | "catppuccin-mocha" => {
            Some("Catppuccin (MIT)")
        }
        "clearvision" => Some("ClearVision Team (Apache-2.0)"),
        "default" | "light" | "high-contrast" => Some("PhoeCord"),
        "cyberpunk" => Some("PhoeCord, after bielak's Cyberpunk 2077"),
        "modern-glass" | "modern-glass-light" => {
            Some("PhoeCord, after Alexis Modern by AlexisJonsson and hxntxihero")
        }
        _ => None,
    }
}

/// The main colours of `theme` for a swatch strip: the [`MAIN_TOKENS`] it sets, in that order,
/// then (when fewer than [`SWATCH_COUNT`]) other fully opaque colours in token-name order that
/// differ from the ones already taken.
pub fn swatches(theme: &Theme) -> Vec<[u8; 4]> {
    let rgba = |c: &phoecord_loader::theme::Hsla| {
        let p = c.to_packed_rgba();
        [
            (p >> 24) as u8,
            (p >> 16) as u8,
            (p >> 8) as u8,
            (p & 0xff) as u8,
        ]
    };
    let mut out: Vec<[u8; 4]> = MAIN_TOKENS
        .iter()
        .filter_map(|t| theme.colors.get(*t))
        .map(rgba)
        .collect();
    for c in theme.colors.values() {
        if out.len() >= SWATCH_COUNT {
            break;
        }
        let c = rgba(c);
        if c[3] == 255 && !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// A theme file read by id: the file in `dir`, or for a shipped theme the loader has not written
/// there yet (a first run before Discord has started) the copy built into the loader.
fn read_theme(dir: &Path, id: &str) -> Option<Theme> {
    let path = dir.join(format!("{id}.toml"));
    if let Ok((theme, _)) = Theme::load(&path) {
        return Some(theme);
    }
    if path.is_file() {
        // Present but unreadable as a theme: not shown.
        return None;
    }
    let (_, text) = SHIPPED.iter().find(|(i, _)| *i == id)?;
    Theme::from_toml(text, id).ok().map(|(t, _)| t)
}

/// The shipped themes first (in their own order), then the user's, each as a [`Card`]. `dir` is
/// PhoeCord's themes folder and `active_file` the `theme.toml` next to `config.toml`; which card
/// is active is the loader's own rule (`ui::themes::page`: the file whose bytes `theme.toml`
/// holds; with no `theme.toml` at all, the default theme).
pub fn cards(dir: &Path, active_file: &Path) -> Vec<Card> {
    let page = loader_themes::page(dir, active_file);
    let nothing_applied = !active_file.exists();
    let mut out = Vec::new();
    for (id, _) in SHIPPED {
        let Some(theme) = read_theme(dir, id) else {
            continue;
        };
        let listed = page.entries.iter().find(|e| e.id == *id);
        out.push(Card {
            id: (*id).to_string(),
            name: theme.name.clone(),
            builtin: true,
            active: listed.is_some_and(|e| e.active)
                || (listed.is_none() && nothing_applied && *id == "default"),
            swatches: swatches(&theme),
            credit: credit(id),
        });
    }
    for e in &page.entries {
        if SHIPPED.iter().any(|(id, _)| *id == e.id) {
            continue;
        }
        let Some(theme) = read_theme(dir, &e.id) else {
            continue;
        };
        out.push(Card {
            id: e.id.clone(),
            name: e.name.clone(),
            builtin: false,
            active: e.active,
            swatches: swatches(&theme),
            credit: None,
        });
    }
    out
}

/// Makes `id` the active theme: the same call the in-Discord page makes
/// (`loader_themes::select`). A shipped theme whose file the loader has not written yet is
/// written first, the way the loader does it itself at start (`load_missing` only creates what
/// is absent and never touches an edited file).
pub fn apply(dir: &Path, id: &str, active_file: &Path) -> Result<(), loader_themes::ThemeError> {
    if SHIPPED.iter().any(|(i, _)| *i == id) && !dir.join(format!("{id}.toml")).is_file() {
        loader_themes::load_missing(dir)?;
    }
    loader_themes::select(dir, id, active_file)
}

/// Deletes a saved theme: its file and the `<id>.bg.png` "Save to PhoeCord" bakes next to it.
/// A shipped theme (the loader would only write it again) or an id that is not a bare file stem
/// is refused. The active `theme.toml` is a copy and is left as it is.
pub fn delete(dir: &Path, id: &str) -> std::io::Result<()> {
    let bare = !id.is_empty() && !id.starts_with('.') && !id.contains(['/', '\\', ':', '\0']);
    if !bare || SHIPPED.iter().any(|(i, _)| *i == id) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a saved theme",
        ));
    }
    std::fs::remove_file(dir.join(format!("{id}.toml")))?;
    let _ = std::fs::remove_file(dir.join(format!("{id}.bg.png")));
    Ok(())
}

/// What the section keeps between frames.
pub struct State {
    pub open: bool,
    cards: Vec<Card>,
    loaded: Option<Instant>,
    /// Folder the cards were read from (the sandbox changes it).
    from: Option<PathBuf>,
}

impl Default for State {
    fn default() -> State {
        State {
            open: true,
            cards: Vec::new(),
            loaded: None,
            from: None,
        }
    }
}

impl State {
    /// Read the folder again on the next frame.
    pub fn stale(&mut self) {
        self.loaded = None;
    }
}

/// What a card asks for.
pub enum Pick {
    Apply(String),
    Edit(String),
    Delete(String),
}

const CARD_W: f32 = 330.0;
const CARD_H: f32 = 132.0;

impl App {
    fn themes_dir(&self) -> PathBuf {
        self.backend.mode.paths().data.join("themes")
    }

    fn active_theme_file(&self) -> PathBuf {
        phoecord_loader::theme::user_theme_path(&self.backend.mode.paths().config)
    }

    /// The section: a header line (fold, title, count) and a row of cards.
    pub(crate) fn phoecord_themes_section(&mut self, ui: &mut egui::Ui) {
        let dir = self.themes_dir();
        let active_file = self.active_theme_file();
        let fresh = self
            .themes
            .cards
            .loaded
            .is_some_and(|t| t.elapsed() < REFRESH)
            && self.themes.cards.from.as_deref() == Some(dir.as_path());
        if !fresh {
            self.themes.cards.cards = cards(&dir, &active_file);
            self.themes.cards.loaded = Some(Instant::now());
            self.themes.cards.from = Some(dir.clone());
        }
        ui.ctx().request_repaint_after(REFRESH);

        let count = self.themes.cards.cards.len();
        let open = self.themes.cards.open;
        ui.horizontal(|ui| {
            let chevron = if open {
                icon::CARET_DOWN
            } else {
                icon::CARET_RIGHT
            };
            let title = self.tr.t("gui-pt-title");
            let label = format!("{title}  ({count})");
            if Button::new(&label, Kind::Ghost)
                .icon(chevron)
                .show(ui)
                .clicked()
            {
                self.themes.cards.open = !open;
                self.sounds.play(Sfx::Tick);
            }
            if open {
                widgets::caption(ui, self.tr.t("gui-pt-hint"));
            }
        });
        // The strip folds with a short slide; "Reduce motion" makes it instant (`motion::tween`).
        let k = motion::tween(
            ui.ctx(),
            Id::new("pt-fold"),
            open as u8 as f32,
            motion::dur::TAB,
            motion::out_cubic,
        );
        if k <= 0.001 {
            return;
        }
        let height = (CARD_H + 18.0) * k;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let mut strip = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        strip.set_clip_rect(rect);
        let mut pick = None;
        egui::ScrollArea::horizontal()
            .id_salt("pt-strip")
            .auto_shrink([false, false])
            .show(&mut strip, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = theme::S3;
                    for (i, card) in self.themes.cards.cards.iter().enumerate() {
                        // Cards come in one after another, like the app's other lists.
                        let t = motion::stagger_in(ui.ctx(), Id::new("pt-in"), i);
                        if let Some(p) = card_ui(ui, &self.tr, card, t) {
                            pick = Some(p);
                        }
                    }
                });
            });
        if let Some(p) = pick {
            self.phoecord_theme_pick(ui.ctx(), p, &dir, &active_file);
        }
    }

    fn phoecord_theme_pick(
        &mut self,
        ctx: &egui::Context,
        pick: Pick,
        dir: &Path,
        active_file: &Path,
    ) {
        match pick {
            Pick::Apply(id) => {
                self.sounds.play(Sfx::Click);
                let name = self.card_name(&id);
                match apply(dir, &id, active_file) {
                    Ok(()) => {
                        self.sounds.play(Sfx::Success);
                        self.themes.cards.stale();
                        let t = self.tr.f("gui-pt-applied", &[("name", name.as_str())]);
                        self.toast(ctx, t, Tone::Ok);
                    }
                    Err(e) => {
                        self.sounds.play(Sfx::Error);
                        let t = self.tr.f("gui-pt-failed", &[("error", &e.to_string())]);
                        self.toast(ctx, t, Tone::Danger);
                    }
                }
            }
            Pick::Edit(id) => {
                let name = self.card_name(&id);
                let Some(theme) = read_theme(dir, &id) else {
                    return;
                };
                let s = &mut self.themes.project.settings;
                let read = phoecord_theme::from_theme(s, &theme);
                self.themes.clear_hex();
                self.sounds.play(Sfx::Select);
                let t = self.tr.f(
                    "gui-pt-opened",
                    &[("name", name.as_str()), ("n", &read.len().to_string())],
                );
                self.toast(ctx, t, Tone::Ok);
            }
            Pick::Delete(id) => {
                let name = self.card_name(&id);
                self.open_dialog(Dialog::DeleteTheme { id, name });
            }
        }
    }

    fn card_name(&self, id: &str) -> String {
        self.themes
            .cards
            .cards
            .iter()
            .find(|c| c.id == id)
            .map_or_else(|| id.to_string(), |c| c.name.clone())
    }

    /// The "delete this saved theme" confirmation; false when it should close.
    pub(crate) fn delete_theme_dialog(&mut self, ui: &mut egui::Ui, id: &str, name: &str) -> bool {
        widgets::title(ui, self.tr.t("gui-pt-delete-title"));
        ui.add_space(theme::S2);
        widgets::muted(ui, self.tr.f("gui-pt-delete-body", &[("name", name)]));
        ui.add_space(theme::S5);
        let del = self.tr.t("gui-pt-delete-confirm");
        let cancel = self.tr.t("gui-cancel");
        match crate::app::button_row(
            ui,
            vec![
                Button::new(&del, Kind::Danger).icon(icon::TRASH),
                Button::new(&cancel, Kind::Ghost),
            ],
        ) {
            Some(0) => {
                let dir = self.themes_dir();
                let ctx = ui.ctx().clone();
                match delete(&dir, id) {
                    Ok(()) => {
                        self.sounds.play(Sfx::Success);
                        let t = self.tr.f("gui-pt-deleted", &[("name", name)]);
                        self.toast(&ctx, t, Tone::Neutral);
                    }
                    Err(e) => {
                        self.sounds.play(Sfx::Error);
                        let t = self.tr.f("gui-pt-failed", &[("error", &e.to_string())]);
                        self.toast(&ctx, t, Tone::Danger);
                    }
                }
                self.themes.cards.stale();
                false
            }
            Some(1) => false,
            _ => true,
        }
    }
}

/// One card: swatch strip, name and credit, the active mark, and the buttons.
fn card_ui(ui: &mut egui::Ui, tr: &crate::text::Tr, card: &Card, enter: f32) -> Option<Pick> {
    let (rect, _) = ui.allocate_exact_size(vec2(CARD_W, CARD_H), Sense::hover());
    let p = ui.painter();
    let fade = |c: Color32| theme::fade(c, enter);
    p.rect(
        rect,
        theme::radius(theme::R_TILE),
        fade(if card.active {
            color::SELECTED
        } else {
            color::SURFACE
        }),
        theme::stroke(
            1.0,
            fade(if card.active {
                color::ROSE
            } else {
                color::LINE
            }),
        ),
        StrokeKind::Inside,
    );
    // Swatches: equal blocks along the top edge.
    let strip = Rect::from_min_size(
        rect.min + vec2(theme::S3, theme::S3),
        vec2(rect.width() - theme::S3 * 2.0, 22.0),
    );
    if card.swatches.is_empty() {
        // The default theme sets nothing: Discord keeps its own colours.
        p.rect_stroke(
            strip,
            theme::radius(5),
            theme::stroke(1.0, fade(color::LINE_STRONG)),
            StrokeKind::Inside,
        );
        p.text(
            strip.center(),
            egui::Align2::CENTER_CENTER,
            tr.t("gui-pt-none"),
            theme::regular(theme::T_CAPTION),
            fade(color::MUTED),
        );
    } else {
        let w = strip.width() / card.swatches.len() as f32;
        for (i, c) in card.swatches.iter().enumerate() {
            let r =
                Rect::from_min_size(strip.min + vec2(w * i as f32, 0.0), vec2(w, strip.height()));
            let r = r.shrink2(vec2(0.5, 0.0));
            let round = theme::radius(5);
            let rr = egui::CornerRadius {
                nw: if i == 0 { round.nw } else { 0 },
                sw: if i == 0 { round.sw } else { 0 },
                ne: if i + 1 == card.swatches.len() {
                    round.ne
                } else {
                    0
                },
                se: if i + 1 == card.swatches.len() {
                    round.se
                } else {
                    0
                },
            };
            // Over the card's own fill, so a translucent colour shows as the client would.
            p.rect_filled(r, rr, fade(Color32::from_rgb(0x10, 0x10, 0x12)));
            p.rect_filled(
                r,
                rr,
                fade(Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])),
            );
        }
        p.rect_stroke(
            strip,
            theme::radius(5),
            theme::stroke(1.0, fade(color::LINE_STRONG)),
            StrokeKind::Inside,
        );
    }
    // Name, credit, active mark.
    let text_top = strip.bottom() + theme::S2;
    let name_galley = p.layout_no_wrap(
        card.name.clone(),
        theme::semibold(theme::T_BODY),
        fade(color::TEXT),
    );
    let name_pos = pos2(strip.left(), text_top);
    p.galley(name_pos, name_galley.clone(), fade(color::TEXT));
    let sub = match (card.builtin, card.credit) {
        (true, Some(c)) => tr.f("gui-pt-by", &[("who", c)]),
        (true, None) => tr.t("gui-pt-builtin"),
        (false, _) => tr.t("gui-pt-saved"),
    };
    p.text(
        pos2(strip.left(), name_pos.y + name_galley.size().y + 1.0),
        egui::Align2::LEFT_TOP,
        sub,
        theme::regular(theme::T_CAPTION),
        fade(color::MUTED),
    );
    // Buttons along the bottom.
    let row = Rect::from_min_max(
        pos2(strip.left(), rect.bottom() - theme::S3 - 32.0),
        pos2(strip.right(), rect.bottom() - theme::S3),
    );
    let mut row_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(row)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let mut pick = None;
    row_ui.spacing_mut().item_spacing.x = theme::S2;
    let apply = if card.active {
        tr.t("gui-pt-active")
    } else {
        tr.t("gui-pt-apply")
    };
    if Button::new(
        &apply,
        if card.active {
            Kind::Secondary
        } else {
            Kind::Primary
        },
    )
    .icon(if card.active {
        icon::CHECK
    } else {
        icon::PAINT_BRUSH
    })
    .enabled(!card.active)
    .show(&mut row_ui)
    .clicked()
    {
        pick = Some(Pick::Apply(card.id.clone()));
    }
    if widgets::icon_button(
        &mut row_ui,
        icon::PENCIL_SIMPLE,
        &tr.t("gui-pt-edit"),
        false,
    )
    .clicked()
    {
        pick = Some(Pick::Edit(card.id.clone()));
    }
    if !card.builtin
        && widgets::icon_button(&mut row_ui, icon::TRASH, &tr.t("gui-pt-delete"), true).clicked()
    {
        pick = Some(Pick::Delete(card.id.clone()));
    }
    pick
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped(id: &str) -> Theme {
        let (_, text) = SHIPPED.iter().find(|(i, _)| *i == id).unwrap();
        Theme::from_toml(text, id).unwrap().0
    }

    #[test]
    fn midnight_swatches_are_its_main_colours() {
        let t = shipped("midnight");
        let s = swatches(&t);
        assert_eq!(s.len(), SWATCH_COUNT);
        // `background-brand = "#46aec5"`, fourth of the main tokens.
        assert_eq!(s[3], [0x46, 0xae, 0xc5, 0xff]);
        // `background-base-lowest = hsla(220, 15%, 10%, 1)`: a dark blue grey.
        assert!(s[0][2] > s[0][0] && s[0][0] < 40);
    }

    #[test]
    fn a_theme_with_few_tokens_is_filled_from_its_other_colours() {
        let (t, _) = Theme::from_toml(
            "[colors]\nbackground-brand = \"#112233\"\nchat-text-muted = \"#445566\"\nborder-normal = \"#00000000\"\n",
            "x",
        )
        .unwrap();
        let s = swatches(&t);
        assert_eq!(s[0], [0x11, 0x22, 0x33, 0xff]);
        assert!(s.contains(&[0x44, 0x55, 0x66, 0xff]));
        assert!(
            !s.iter()
                .any(|c| c[3] != 255 && *c != [0x11, 0x22, 0x33, 0xff]),
            "translucent fillers are skipped"
        );
    }

    #[test]
    fn every_shipped_theme_has_swatches_and_a_credit() {
        for (id, _) in SHIPPED {
            // `default` sets no colour at all (Discord's own show), so it has no swatches.
            assert_eq!(swatches(&shipped(id)).is_empty(), *id == "default", "{id}");
            assert!(credit(id).is_some(), "{id}");
        }
    }

    #[test]
    fn cards_list_shipped_first_then_saved_and_mark_the_active_one() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("themes");
        let active = tmp.path().join("theme.toml");
        // Nothing written yet: the shipped ones come from the loader's copies, default active.
        let c = cards(&dir, &active);
        assert_eq!(c.len(), SHIPPED.len());
        assert!(c.iter().all(|c| c.builtin));
        assert_eq!(c.iter().filter(|c| c.active).count(), 1);
        assert!(c.iter().find(|c| c.id == "default").unwrap().active);

        // A saved theme, then apply Midnight (written on demand).
        loader_themes::save_new(
            &dir,
            "Mine",
            "name = \"Mine\"\n[colors]\ntext-link = \"#fff\"\n",
        )
        .unwrap();
        apply(&dir, "midnight", &active).unwrap();
        let c = cards(&dir, &active);
        assert_eq!(c.last().unwrap().id, "mine");
        assert!(!c.last().unwrap().builtin);
        let active_ids: Vec<_> = c.iter().filter(|c| c.active).map(|c| &c.id).collect();
        assert_eq!(active_ids, ["midnight"]);
        assert_eq!(std::fs::read_to_string(&active).unwrap(), {
            let (_, text) = SHIPPED.iter().find(|(i, _)| *i == "midnight").unwrap();
            (*text).to_string()
        });
    }

    #[test]
    fn apply_a_saved_theme_copies_its_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("themes");
        let active = tmp.path().join("theme.toml");
        let text = "name = \"Mine\"\n[colors]\ntext-link = \"#fff\"\n";
        let id = loader_themes::save_new(&dir, "Mine", text).unwrap();
        apply(&dir, &id, &active).unwrap();
        assert_eq!(std::fs::read_to_string(&active).unwrap(), text);
        assert!(apply(&dir, "../etc", &active).is_err());
        assert!(apply(&dir, "nope", &active).is_err());
    }

    #[test]
    fn delete_removes_a_saved_theme_and_its_picture_only() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("themes");
        let id = loader_themes::save_new(&dir, "Mine", "name = \"Mine\"\n[colors]\n").unwrap();
        std::fs::write(dir.join(format!("{id}.bg.png")), b"x").unwrap();
        loader_themes::load_missing(&dir).unwrap();
        delete(&dir, &id).unwrap();
        assert!(!dir.join(format!("{id}.toml")).exists());
        assert!(!dir.join(format!("{id}.bg.png")).exists());
        // Shipped themes and paths are refused; the files stay.
        assert!(delete(&dir, "midnight").is_err());
        assert!(delete(&dir, "../theme").is_err());
        assert!(delete(&dir, "").is_err());
        assert!(dir.join("midnight.toml").is_file());
    }
}
