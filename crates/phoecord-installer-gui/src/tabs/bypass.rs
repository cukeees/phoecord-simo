//! The Bypass tab: reaching Discord on networks that block it (experimental, `docs/BYPASS.md`).
//! The whole of `[bypass]`, the Flow driver, and what PhoeCord says it is doing. The logic and
//! the texts' choice are in `crate::bypass`.

use crate::app::{App, Dialog, button_row};
use crate::backend::{FlowEvent, Proxy};
use crate::bypass::{self, Failure, File, Job, Known, Mood, Offer, Shown};
use crate::theme::{self, color};
use crate::widgets::{self, Button, Kind, Tone};
use eframe::egui::{self, Id, Sense, vec2};
use egui_phosphor::regular as icon;
use phoecord_bypass::{Mode, Phase, Settings};
use phoecord_installer::system::Os;

/// Flowseal's collection, whose strategies and fakes this is built on.
const FLOWSEAL: &str = "https://github.com/Flowseal/zapret-discord-youtube";
/// How often the status file is read while the tab is open, in seconds.
const EVERY: f64 = 1.0;

/// The tab's own state.
#[derive(Default)]
pub struct State {
    job: Job,
    /// The last job's failure.
    failed: Option<Failure>,
    /// The size of the Flow download, asked for once.
    size: Option<u64>,
    size_asked: bool,
    file: Option<File>,
    read_at: Option<f64>,
}

impl State {
    /// Debug pictures (`crate::devshot`): the card in a state that needs a real download.
    #[cfg(debug_assertions)]
    pub fn pretend(&mut self, what: &str) {
        match what {
            "downloading" => self.job = Job::Installing(35),
            "blocked" => self.failed = Some(Failure::Blocked("WinDivert64.sys".into())),
            _ => {}
        }
    }

    /// The driver is being installed or removed: the window waits before it closes.
    pub fn busy(&self) -> bool {
        self.job != Job::None
    }
}

fn windows() -> bool {
    Os::current() == Os::Windows
}

fn tone(m: Mood) -> Tone {
    match m {
        Mood::Good => Tone::Ok,
        Mood::Warn => Tone::Warn,
        Mood::Bad => Tone::Danger,
        Mood::Busy | Mood::Quiet => Tone::Neutral,
    }
}

fn mood_icon(m: Mood) -> &'static str {
    match m {
        Mood::Good => icon::CHECK_CIRCLE,
        Mood::Busy => icon::CIRCLE_NOTCH,
        Mood::Warn => icon::PAUSE_CIRCLE,
        Mood::Bad => icon::X_CIRCLE,
        Mood::Quiet => icon::MINUS_CIRCLE,
    }
}

impl App {
    pub(crate) fn bypass_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ctx.data_mut(|d| d.insert_temp(Id::new("setting-n"), 0usize));
        let shown = self.bypass_shown(&ctx);
        let s = self.config.bypass.clone();
        let on = s.mode != Mode::Off;
        let driver = self.status.as_ref().and_then(|s| s.flow_driver.clone());

        widgets::h1(ui, self.tr.t("gui-bypass-title"));
        ui.add_space(theme::S1);
        widgets::muted(ui, self.tr.t("gui-bypass-sub"));
        ui.add_space(theme::S4);
        widgets::banner(
            ui,
            Tone::Warn,
            icon::FLASK,
            &self.tr.t("gui-bypass-experimental"),
            &self.tr.t("gui-bypass-experimental-body"),
            None,
        );
        ui.add_space(theme::S5);

        ui.horizontal(|ui| {
            let label = self.tr.t("gui-bypass-switch");
            if widgets::switch(ui, on, &label).clicked() {
                let mode = if on {
                    Mode::Off
                } else {
                    bypass::mode_when_on(&s)
                };
                self.save_bypass(ui.ctx(), |b| b.mode = mode);
            }
            ui.add_space(theme::S2);
            widgets::text(ui, label, theme::semibold(theme::T_BUTTON_BIG), color::TEXT);
        });
        ui.add_space(theme::S4);
        // What else could be allowed when nothing worked.
        let more = windows() && self.actions.flow_driver && !(s.may_use_flow() && driver.is_some());
        self.bypass_state(ui, &shown, more);
        ui.add_space(theme::S5);

        let t = self.tr.t("gui-bypass-far");
        if windows() {
            let h = self.tr.t("gui-bypass-far-hint");
            self.setting(ui, &t, &h, |app, ui| {
                ui.add_enabled_ui(on, |ui| app.bypass_far(ui, s.mode));
            });
        } else {
            let h = self.tr.t("gui-bypass-far-hint-light");
            self.setting(ui, &t, &h, |app, ui| {
                widgets::caption(ui, app.tr.t("gui-bypass-windows-only"));
            });
        }
        if windows() {
            self.flow_card_view(ui, &shown, s.driver, driver.as_deref());
            ui.add_space(theme::S5);
        }
        if windows() && (s.mode == Mode::Auto || driver.is_some()) {
            let t = self.tr.t("gui-bypass-games");
            let h = self.tr.t("gui-bypass-games-hint");
            self.setting(ui, &t, &h, |app, ui| {
                ui.horizontal(|ui| {
                    let label = app.tr.t("gui-bypass-games-switch");
                    if widgets::switch(ui, s.pause_for_games, &label).clicked() {
                        app.save_bypass(ui.ctx(), |b| b.pause_for_games = !s.pause_for_games);
                    }
                    ui.add_space(theme::S2);
                    widgets::body(ui, label);
                });
            });
        }
        let t = self.tr.t("gui-bypass-pick");
        let h = self.tr.t("gui-bypass-pick-hint");
        self.setting(ui, &t, &h, |app, ui| {
            let label = app.tr.t("gui-bypass-pick-button");
            if Button::new(&label, Kind::Secondary)
                .icon(icon::ARROWS_CLOCKWISE)
                .enabled(on)
                .show(ui)
                .clicked()
                && app.save_bypass(ui.ctx(), |b| b.pick = b.pick.wrapping_add(1))
            {
                let t = app.tr.t("gui-bypass-pick-done");
                app.toast(ui.ctx(), t, Tone::Neutral);
            }
        });

        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(line, 0.0, color::LINE);
        ui.add_space(theme::S3);
        if Button::new(&self.tr.t("gui-bypass-credit"), Kind::Ghost)
            .icon(icon::GITHUB_LOGO)
            .show(ui)
            .clicked()
        {
            ctx.open_url(egui::OpenUrl::new_tab(FLOWSEAL));
        }
    }

    /// Reads the status file again when it is due.
    fn bypass_shown(&mut self, ctx: &egui::Context) -> Shown {
        let time = ctx.input(|i| i.time);
        if self.bypass.read_at.is_none_or(|t| time - t >= EVERY) {
            self.bypass.read_at = Some(time);
            self.bypass.file = bypass::read(&self.backend.mode.paths().data);
        }
        if self.config.bypass.mode != Mode::Off {
            ctx.request_repaint_after_secs(EVERY as f32);
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        bypass::shown(
            &self.config.bypass,
            self.config.upstream.as_deref(),
            self.status
                .as_ref()
                .map(|s| matches!(s.proxy, Proxy::Running(_))),
            self.bypass.file.clone(),
            now,
        )
    }

    /// Writes `[bypass]`; says why when it did not work. The proxy reads it again by itself.
    fn save_bypass(&mut self, ctx: &egui::Context, change: impl FnOnce(&mut Settings)) -> bool {
        let path = self.store.config.clone();
        let done =
            bypass::write(&path, change).and_then(|()| phoecord_proxy::config::Config::load(&path));
        match done {
            Ok(c) => {
                self.config = c;
                true
            }
            Err(e) => {
                let t = self.tr.f("gui-pkg-err-io", &[("why", &format!("{e:#}"))]);
                self.toast(ctx, t, Tone::Danger);
                false
            }
        }
    }

    /// The card with what PhoeCord is doing now.
    fn bypass_state(&mut self, ui: &mut egui::Ui, shown: &Shown, more: bool) {
        let w = bypass::words(shown, more);
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.state_row(ui, w.mood, |app, ui| {
                widgets::text(
                    ui,
                    app.tr.t(w.title),
                    theme::semibold(theme::T_BODY),
                    color::TEXT,
                );
            });
            let sub = match shown {
                Shown::Live(f) => self.tr.f(
                    w.sub,
                    &[("n", &f.tried.to_string()), ("total", &f.of.to_string())],
                ),
                _ => self.tr.t(w.sub),
            };
            widgets::caption(ui, sub);
            let Shown::Live(f) = shown else { return };
            if f.phase == Known::Is(Phase::Off) {
                return;
            }
            ui.add_space(theme::S3);
            for ((part, _, name), health) in bypass::PARTS.iter().zip(&f.health) {
                let (mood, words) = bypass::health_words(*part, health);
                self.state_row(ui, mood, |app, ui| {
                    let name = app.tr.t(name);
                    let words = app.tr.t(words);
                    ui.scope(|ui| {
                        ui.set_width(150.0);
                        widgets::body(ui, name);
                    });
                    widgets::text(
                        ui,
                        words,
                        theme::regular(theme::T_BODY),
                        tone(mood).colors().0,
                    );
                });
            }
            for (step, key) in [
                (&f.step, "gui-bypass-step"),
                (&f.voice_step, "gui-bypass-voice-step"),
            ] {
                if let Some(step) = step {
                    let (words, name) = bypass::step_words(step);
                    let words = self.tr.f(words, &[("name", name)]);
                    ui.add_space(theme::S1);
                    widgets::caption(ui, self.tr.f(key, &[("step", &words)]));
                }
            }
        });
    }

    /// An icon in the mood's colour and what comes after it.
    fn state_row(
        &mut self,
        ui: &mut egui::Ui,
        mood: Mood,
        rest: impl FnOnce(&mut App, &mut egui::Ui),
    ) {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 22.0), Sense::hover());
            let col = tone(mood).colors().0;
            if mood == Mood::Busy {
                let ctx = ui.ctx().clone();
                widgets::spinner(ui.painter(), r.center(), 6.0, color::ROSE, &ctx);
            } else {
                ui.painter().text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    mood_icon(mood),
                    theme::icon(17.0),
                    col,
                );
            }
            ui.add_space(theme::S1);
            rest(self, ui);
        });
    }

    /// How far PhoeCord may go.
    fn bypass_far(&mut self, ui: &mut egui::Ui, mode: Mode) {
        let labels = [
            self.tr.t("gui-bypass-far-light"),
            self.tr.t("gui-bypass-far-auto"),
        ];
        let idx = usize::from(mode == Mode::Auto);
        if let Some(i) = widgets::tabs(ui, Id::new("bypass-far"), &labels, idx, 16.0) {
            let mode = if i == 0 { Mode::Light } else { Mode::Auto };
            self.save_bypass(ui.ctx(), |b| b.mode = mode);
        }
    }

    /// The Flow card: download, progress, installed, what went wrong, all in one place.
    fn flow_card_view(
        &mut self,
        ui: &mut egui::Ui,
        shown: &Shown,
        allowed: bool,
        installed: Option<&str>,
    ) {
        if !self.bypass.size_asked {
            self.bypass.size_asked = true;
            self.backend.flow_size();
        }
        let failed = self.bypass.failed.clone();
        let c = if self.status.is_none() && self.bypass.job == Job::None {
            bypass::flow_card_unknown()
        } else {
            bypass::flow_card(self.bypass.job, installed, allowed, failed.as_ref(), shown)
        };
        let title = self.tr.f(c.title.0, &[("x", c.title.1)]);
        let sub = self.tr.f(c.sub.0, &[("x", c.sub.1)]);
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.state_row(ui, c.mood, |_, ui| {
                widgets::text(ui, &title, theme::semibold(theme::T_BODY), color::TEXT);
            });
            widgets::caption(ui, sub);
            if let Some(p) = c.progress {
                ui.add_space(theme::S3);
                ui.horizontal(|ui| {
                    ui.scope(|ui| {
                        ui.set_max_width(320.0f32.min(ui.available_width() - 60.0));
                        super::discord_build::bar(ui, f32::from(p) / 100.0, &title);
                    });
                    widgets::caption(ui, format!("{p}%"));
                });
            }
            // A portable PhoeCord puts no driver on the PC.
            let fetches = matches!(c.offer, Offer::Download | Offer::Again);
            if fetches && !self.actions.flow_driver {
                ui.add_space(theme::S2);
                widgets::caption(ui, self.tr.t("gui-portable-note"));
                return;
            }
            let label = match c.offer {
                Offer::Nothing => None,
                Offer::Download => Some(match self.bypass.size {
                    Some(b) => self.tr.f(
                        "gui-bypass-flow-download-mb",
                        &[("mb", &bypass::megabytes(b))],
                    ),
                    None => self.tr.t("gui-bypass-flow-download"),
                }),
                Offer::Again => Some(self.tr.t("gui-try-again")),
                Offer::Allow => Some(self.tr.t("gui-bypass-flow-allow")),
            };
            let remove = self.tr.t("gui-bypass-flow-remove");
            let glyph = match c.offer {
                Offer::Allow => icon::CHECK,
                Offer::Again => icon::ARROWS_CLOCKWISE,
                _ => icon::DOWNLOAD_SIMPLE,
            };
            let mut buttons: Vec<Button<'_>> = label
                .iter()
                .map(|l| Button::new(l, Kind::Secondary).icon(glyph))
                .collect();
            let first_is_offer = !buttons.is_empty();
            if c.remove {
                buttons.push(Button::new(&remove, Kind::Danger).icon(icon::TRASH));
            }
            if buttons.is_empty() {
                return;
            }
            ui.add_space(theme::S3);
            match button_row(ui, buttons) {
                Some(0) if first_is_offer => match c.offer {
                    Offer::Download => self.open_dialog(Dialog::FlowInstall),
                    // What it installs was agreed to a moment ago.
                    Offer::Again => self.flow_install(),
                    Offer::Allow => {
                        self.save_bypass(ui.ctx(), |b| {
                            b.driver = true;
                            b.mode = bypass::mode_with_flow(b.mode);
                        });
                    }
                    Offer::Nothing => {}
                },
                Some(_) => self.flow_remove(ui.ctx()),
                None => {}
            }
        });
    }

    fn flow_install(&mut self) {
        self.bypass.failed = None;
        self.bypass.job = Job::Installing(0);
        self.backend.flow_install();
    }

    /// PhoeCord lets go of Flow first (`driver = false`), then everything is taken off the PC.
    fn flow_remove(&mut self, ctx: &egui::Context) {
        if self.save_bypass(ctx, |b| b.driver = false) {
            self.bypass.failed = None;
            self.bypass.job = Job::Removing;
            self.backend.flow_remove();
        }
    }

    pub(crate) fn flow_driver(&mut self, ctx: &egui::Context, e: FlowEvent) {
        let (failed, now) = match e {
            FlowEvent::Size(b) => {
                self.bypass.size = b;
                return;
            }
            FlowEvent::Progress(p) => {
                if let Job::Installing(at) = &mut self.bypass.job {
                    *at = p.min(100);
                }
                return;
            }
            FlowEvent::Installed(r, now) => {
                if r.is_ok() {
                    self.save_bypass(ctx, |b| {
                        b.driver = true;
                        b.mode = bypass::mode_with_flow(b.mode);
                    });
                }
                (r.err(), now)
            }
            FlowEvent::Removed(r, now) => (r.err().map(Failure::Remove), now),
        };
        self.bypass.job = Job::None;
        // The buttons follow at once, not with the next look at the PC.
        if let Some(s) = &mut self.status {
            s.flow_driver = now;
        }
        self.bypass.failed = failed;
    }

    /// Says what will be installed before Windows asks for administrator rights.
    pub(crate) fn flow_install_dialog(&mut self, ui: &mut egui::Ui) -> bool {
        widgets::title(ui, self.tr.t("gui-bypass-ask-title"));
        ui.add_space(theme::S2);
        widgets::body(ui, self.tr.t("gui-bypass-ask-body"));
        ui.add_space(theme::S2);
        for key in [
            "gui-bypass-ask-service",
            "gui-bypass-ask-driver",
            "gui-bypass-ask-folder",
        ] {
            ui.horizontal_top(|ui| {
                widgets::muted(ui, "•");
                widgets::muted(ui, self.tr.t(key));
            });
        }
        ui.add_space(theme::S3);
        for key in [
            "gui-bypass-ask-antivirus",
            "gui-bypass-ask-games",
            "gui-bypass-ask-remove",
        ] {
            widgets::muted(ui, self.tr.t(key));
            ui.add_space(theme::S1);
        }
        ui.add_space(theme::S4);
        let install = self.tr.t("gui-bypass-ask-go");
        let cancel = self.tr.t("gui-cancel");
        match button_row(
            ui,
            vec![
                Button::new(&install, Kind::Primary).icon(icon::DOWNLOAD_SIMPLE),
                Button::new(&cancel, Kind::Ghost),
            ],
        ) {
            Some(0) => {
                self.flow_install();
                false
            }
            Some(1) => false,
            _ => true,
        }
    }
}

fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(color::SURFACE)
        .stroke(theme::stroke(1.0, color::LINE))
        .corner_radius(theme::radius(theme::R_TILE))
        .inner_margin(egui::Margin::same(16))
}
