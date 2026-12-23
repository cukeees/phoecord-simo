//! The Install tab's Discord build row (task 2.4.31): Stable or Canary, the build "Open Discord"
//! starts, the one-click download of the release's newest build with its progress and cancel, and
//! the builds on this PC. State and jobs: `crate::discord_build`.

use crate::app::{App, button_row};
use crate::discord_build::{Fail, Found, Step};
use crate::motion::{self, dur};
use crate::theme::{self, color};
use crate::widgets::{self, Button, Kind, Tone};
use eframe::egui::{self, Id, Rect, Sense, vec2};
use egui_phosphor::regular as icon;
use phoecord_installer::discord_build::Release;
use phoecord_installer::discover::Client;
use phoecord_installer::phoenix_release::{self as rules, PhoenixRelease};

const MB: f64 = 1_048_576.0;

fn mb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / MB)
}

impl App {
    pub(crate) fn discord_build_row(&mut self, ui: &mut egui::Ui, phoenix: &Client) {
        let release = self.config.phoenix.release;
        self.discord.refresh(&self.backend, phoenix, release);
        let step = self.discord.step.clone();
        let found = self.discord.found.clone().filter(|f| f.release == release);
        let newer = found.as_ref().and_then(|f| f.newer().cloned());
        let pick = found.as_ref().and_then(|f| f.pick.clone());
        let (pill, tone) = match &found {
            None => ("gui-dbuild-pill-checking", Tone::Neutral),
            Some(_) if newer.is_some() => ("gui-dbuild-pill-older", Tone::Warn),
            Some(f) if f.latest.is_err() => ("gui-dbuild-pill-unknown", Tone::Neutral),
            Some(f) => match &pick {
                Some(p) if p.gate_only || f.starts_gate_only(&p.build.version) => {
                    ("gui-dbuild-latest-gate-only", Tone::Warn)
                }
                _ => ("gui-dbuild-pill-newest", Tone::Ok),
            },
        };
        egui::Frame::new()
            .fill(color::SURFACE)
            .stroke(theme::stroke(1.0, color::LINE))
            .corner_radius(theme::radius(theme::R_TILE))
            .inner_margin(egui::Margin::symmetric(16, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    widgets::text(
                        ui,
                        self.tr.t("gui-dbuild-title"),
                        theme::semibold(theme::T_BODY),
                        color::TEXT,
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        widgets::pill(ui, Id::new("dbuild-pill"), &self.tr.t(pill), tone);
                    });
                });
                ui.add_space(theme::S2);
                self.discord_release_choice(ui, release);
                let installed = phoenix.version.as_deref();
                if installed
                    .is_some_and(|v| rules::release_of(&phoenix.exe, v) == Release::Development)
                {
                    widgets::text(
                        ui,
                        self.tr.t("gui-dbuild-development"),
                        theme::regular(theme::T_CAPTION),
                        color::WARN,
                    );
                }
                ui.add_space(theme::S3);
                self.discord_build_body(ui, phoenix, release, &step, found.as_deref());
                if !matches!(step, Step::Downloading { .. } | Step::Unpacking) {
                    self.discord_builds_here(ui, phoenix);
                }
            });
    }

    /// The card shown when there is no Phoenix at all: choose Stable or Canary and install it.
    pub(crate) fn phoenix_install_card(&mut self, ui: &mut egui::Ui) {
        let release = self.config.phoenix.release;
        let step = self.discord.step.clone();
        egui::Frame::new()
            .fill(color::SURFACE)
            .stroke(theme::stroke(1.0, color::LINE))
            .corner_radius(theme::radius(theme::R_TILE))
            .inner_margin(egui::Margin::symmetric(16, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // First the early access in Discord's own settings; PhoeCord's own install is the
                // fallback below.
                widgets::text(
                    ui,
                    self.tr.t("gui-phoenix-early-title"),
                    theme::semibold(theme::T_BODY),
                    color::TEXT,
                );
                widgets::caption(ui, self.tr.t("gui-phoenix-early-hint"));
                ui.add_space(theme::S2);
                let again = self.tr.t("gui-check-again");
                if button_row(
                    ui,
                    vec![Button::new(&again, Kind::Secondary).icon(icon::ARROWS_CLOCKWISE)],
                ) == Some(0)
                {
                    self.backend.refresh();
                }
                ui.add_space(theme::S3);
                ui.separator();
                ui.add_space(theme::S3);
                widgets::text(
                    ui,
                    self.tr.t("gui-phoenix-install-title"),
                    theme::semibold(theme::T_BODY),
                    color::TEXT,
                );
                widgets::caption(ui, self.tr.t("gui-phoenix-install-hint"));
                ui.add_space(theme::S3);
                // With no Phoenix nothing ever checks (that is the installed build's card), so the
                // step stays `Unchecked`: here it means "nothing running", not a bar to wait on.
                // Drawing the bar for it hid the install button for good (0.10.0, 0.10.1).
                if !matches!(step, Step::Unchecked) && self.discord_progress(ui, &step) {
                    return;
                }
                self.discord_release_choice(ui, release);
                if let Step::Failed(f) = &step {
                    let e = self.dbuild_fail(f, 230 << 20);
                    widgets::text(ui, e, theme::regular(theme::T_CAPTION), color::DANGER);
                }
                ui.add_space(theme::S3);
                let name = self.tr.t(&format!("gui-dbuild-channel-{}", release.name()));
                let label = self
                    .tr
                    .f("gui-phoenix-install-action", &[("channel", &name)]);
                if button_row(
                    ui,
                    vec![Button::new(&label, Kind::Primary).icon(icon::DOWNLOAD_SIMPLE)],
                ) == Some(0)
                {
                    self.discord.install(&self.backend, release);
                }
            });
    }

    /// The bar of a running step; `false` when nothing runs.
    fn discord_progress(&mut self, ui: &mut egui::Ui, step: &Step) -> bool {
        let ctx = ui.ctx().clone();
        let line = |ui: &mut egui::Ui, s: String| {
            ui.scope(|ui| {
                ui.set_max_width(620.0f32.min(ui.available_width()));
                widgets::caption(ui, s);
            });
        };
        match step {
            Step::Unchecked | Step::Checking => {
                indeterminate(ui, &ctx);
            }
            Step::Downloading {
                done,
                total,
                started,
            } => {
                let frac = if *total == 0 {
                    0.0
                } else {
                    *done as f32 / *total as f32
                };
                let shown = motion::tween(
                    &ctx,
                    Id::new("dbuild-bar"),
                    frac,
                    dur::SMALL,
                    motion::out_cubic,
                );
                let pct = format!("{:.0}", frac * 100.0);
                bar(
                    ui,
                    shown,
                    &self.tr.f("gui-dbuild-progress-a11y", &[("pct", &pct)]),
                );
                ui.add_space(theme::S2);
                let now = ctx.input(|i| i.time);
                let speed = started.and_then(|(t0, b0)| {
                    let secs = now - t0;
                    (secs > 0.5 && *done > b0).then(|| (*done - b0) as f64 / MB / secs)
                });
                let text = match speed {
                    Some(s) => self.tr.f(
                        "gui-dbuild-progress",
                        &[
                            ("done", &mb(*done)),
                            ("total", &mb(*total)),
                            ("speed", &format!("{s:.1}")),
                        ],
                    ),
                    None => self.tr.f(
                        "gui-dbuild-progress-start",
                        &[("done", &mb(*done)), ("total", &mb(*total))],
                    ),
                };
                // The numbers change every chunk: monospace digits keep the line from jittering.
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 36.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        widgets::text(
                            ui,
                            text,
                            egui::FontId::monospace(theme::T_CAPTION),
                            color::MUTED,
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let cancel = self.tr.t("gui-dbuild-cancel");
                            if Button::new(&cancel, Kind::Ghost)
                                .icon(icon::X)
                                .show(ui)
                                .clicked()
                            {
                                self.discord.cancel();
                            }
                        });
                    },
                );
            }
            Step::Unpacking => {
                indeterminate(ui, &ctx);
                ui.add_space(theme::S2);
                line(ui, self.tr.t("gui-dbuild-unpacking"));
            }
            Step::Idle | Step::Failed(_) => return false,
        }
        true
    }

    /// Stable or Canary, Stable first. Choosing one also unpins a single build.
    fn discord_release_choice(&mut self, ui: &mut egui::Ui, release: PhoenixRelease) {
        const CHOICES: [PhoenixRelease; 2] = [PhoenixRelease::Stable, PhoenixRelease::Canary];
        let labels = CHOICES.map(|r| self.tr.t(&format!("gui-dbuild-channel-{}", r.name())));
        let selected = CHOICES.iter().position(|r| *r == release).unwrap_or(0);
        if let Some(i) = widgets::tabs(ui, Id::new("dbuild-release"), &labels, selected, 14.0)
            && i != selected
            && let Err(e) = self.save_config(|c| {
                c.phoenix.release = CHOICES[i];
                c.phoenix.build = None;
            })
        {
            let t = self.tr.f("gui-pkg-err-io", &[("why", &e)]);
            self.toast(ui.ctx(), t, Tone::Danger);
        }
    }

    /// The Phoenix builds on this PC (2.4.30): the installed one and those kept beside it, each
    /// started from here, one of them pinned as the default if the user wants that, the kept
    /// ones removable.
    fn discord_builds_here(&mut self, ui: &mut egui::Ui, phoenix: &Client) {
        let beside = self
            .discord
            .found
            .as_ref()
            .map(|f| f.beside.clone())
            .unwrap_or_default();
        if beside.is_empty() {
            return;
        }
        let gate_only = self
            .discord
            .found
            .as_ref()
            .map(|f| f.gate_only.clone())
            .unwrap_or_default();
        ui.add_space(theme::S4);
        widgets::text(
            ui,
            self.tr.t("gui-dbuild-here-title"),
            theme::semibold(theme::T_CAPTION),
            color::TEXT,
        );
        widgets::caption(ui, self.tr.t("gui-dbuild-here-hint"));
        ui.add_space(theme::S2);
        let default = self.config.phoenix.build.clone();
        let unknown = self.tr.t("gui-dbuild-unknown-version");
        let mut rows = vec![(
            None,
            self.tr.f(
                "gui-dbuild-here-installed",
                &[("version", phoenix.version.as_deref().unwrap_or(&unknown))],
            ),
            phoenix.version.clone().unwrap_or_default(),
        )];
        for (v, _) in &beside {
            rows.push((
                Some(v.clone()),
                self.tr.f("gui-dbuild-here-beside", &[("version", v)]),
                v.clone(),
            ));
        }
        let mut start = None;
        let mut make_default = None;
        let mut remove = None;
        for (build, label, version) in rows {
            let value = build.clone().unwrap_or_else(|| "installed".into());
            let is_default = default.as_deref().is_some_and(|d| {
                d == value || phoecord_installer::discord_build::same_build(d, &value)
            });
            ui.horizontal(|ui| {
                widgets::body(ui, label);
                let (key, tone) = if gate_only.contains(&version) {
                    ("gui-dbuild-latest-gate-only", Tone::Warn)
                } else {
                    ("gui-dbuild-latest-supported", Tone::Ok)
                };
                widgets::pill(
                    ui,
                    Id::new(("dbuild-here", version.as_str())),
                    &self.tr.t(key),
                    tone,
                );
                let t = self.tr.t("gui-dbuild-here-start");
                if Button::new(&t, Kind::Ghost)
                    .icon(icon::PLAY)
                    .show(ui)
                    .clicked()
                {
                    start = Some(value.clone());
                }
                if is_default {
                    widgets::caption(ui, self.tr.t("gui-dbuild-here-default"));
                } else {
                    let t = self.tr.t("gui-dbuild-here-make-default");
                    if Button::new(&t, Kind::Ghost).show(ui).clicked() {
                        make_default = Some(value.clone());
                    }
                }
                if let Some(b) = &build {
                    let t = self.tr.t("gui-dbuild-here-remove");
                    if Button::new(&t, Kind::Ghost)
                        .icon(icon::TRASH)
                        .show(ui)
                        .clicked()
                    {
                        remove = Some(b.clone());
                    }
                }
            });
        }
        if let Some(e) = &self.discord.remove_error {
            widgets::text(
                ui,
                self.tr.f("gui-dbuild-here-error", &[("why", e)]),
                theme::regular(theme::T_CAPTION),
                color::DANGER,
            );
        }
        if let Some(build) = start {
            self.backend
                .launch_build(phoecord_installer::Channel::Phoenix, Some(build));
        }
        if let Some(build) = make_default
            && let Err(e) = self.save_config(|c| c.phoenix.build = Some(build))
        {
            let t = self.tr.f("gui-pkg-err-io", &[("why", &e)]);
            self.toast(ui.ctx(), t, Tone::Danger);
        }
        if let Some(version) = remove {
            if self
                .config
                .phoenix
                .build
                .as_deref()
                .is_some_and(|d| phoecord_installer::discord_build::same_build(d, &version))
            {
                let _ = self.save_config(|c| c.phoenix.build = None);
            }
            self.discord
                .remove_beside(&self.backend, phoenix.root.clone(), version);
        }
    }

    fn discord_build_body(
        &mut self,
        ui: &mut egui::Ui,
        phoenix: &Client,
        release: PhoenixRelease,
        step: &Step,
        found: Option<&Found>,
    ) {
        let line = |ui: &mut egui::Ui, s: String| {
            ui.scope(|ui| {
                ui.set_max_width(620.0f32.min(ui.available_width()));
                widgets::caption(ui, s);
            });
        };
        let name = self.tr.t(&format!("gui-dbuild-channel-{}", release.name()));
        if self.discord_progress(ui, step) {
            return;
        }
        let Some(found) = found else {
            return;
        };
        if let Err(why) = &found.latest {
            line(
                ui,
                self.tr.f(
                    "gui-dbuild-latest-failed",
                    &[("channel", &name), ("why", why)],
                ),
            );
        }
        match &found.pick {
            Some(p) => {
                line(
                    ui,
                    self.tr
                        .f("gui-dbuild-starts", &[("version", &p.build.version)]),
                );
                if let Some(new) = &p.held_back {
                    line(ui, self.tr.f("gui-dbuild-held-back", &[("new", new)]));
                } else if p.gate_only {
                    line(ui, self.tr.t("gui-dbuild-gate-only"));
                }
            }
            None => line(ui, self.tr.f("gui-dbuild-none", &[("channel", &name)])),
        }
        if self.config.phoenix.build.is_some() {
            line(ui, self.tr.t("gui-dbuild-pinned"));
        }
        if let Step::Failed(f) = step {
            let size = found.latest.as_ref().map_or(0, |d| d.size);
            let e = self.dbuild_fail(f, size);
            ui.add_space(theme::S2);
            ui.horizontal_top(|ui| {
                widgets::text(ui, icon::WARNING_CIRCLE, theme::icon(15.0), color::DANGER);
                ui.vertical(|ui| {
                    ui.set_max_width(600.0f32.min(ui.available_width()));
                    widgets::text(
                        ui,
                        e.as_str(),
                        theme::regular(theme::T_CAPTION),
                        color::DANGER,
                    );
                });
            });
        }
        if let Some(d) = found.newer() {
            ui.add_space(theme::S3);
            let label = self.tr.f(
                "gui-dbuild-update",
                &[
                    ("channel", &name),
                    ("version", &d.version),
                    ("mb", &format!("{:.0}", d.size as f64 / MB)),
                ],
            );
            if button_row(
                ui,
                vec![Button::new(&label, Kind::Secondary).icon(icon::DOWNLOAD_SIMPLE)],
            ) == Some(0)
            {
                // Following the release again, so the new build is the one started.
                if self.config.phoenix.build.is_some() {
                    let _ = self.save_config(|c| c.phoenix.build = None);
                }
                self.discord.update(&self.backend, phoenix, release);
            }
        }
    }

    /// Plain words for a failed download, with what to do next.
    fn dbuild_fail(&self, f: &Fail, size: u64) -> String {
        match f {
            Fail::Network => self.tr.t("gui-dbuild-err-network"),
            Fail::Hash => self.tr.t("gui-dbuild-err-hash"),
            // The package, then its unpacked files (about three times its size).
            Fail::DiskFull => self.tr.f(
                "gui-dbuild-err-disk",
                &[("mb", &format!("{:.0}", (size * 4) as f64 / MB))],
            ),
            Fail::Server => self.tr.t("gui-dbuild-err-server"),
            Fail::Refused => self.tr.t("gui-dbuild-err-refused"),
            Fail::Other(why) => self.tr.f("gui-dbuild-err-other", &[("why", why)]),
            Fail::Cancelled => String::new(),
        }
    }
}

/// A thin determinate bar, labelled for screen readers.
pub(super) fn bar(ui: &mut egui::Ui, frac: f32, label: &str) {
    let (r, resp) =
        ui.allocate_exact_size(vec2(ui.available_width().min(520.0), 4.0), Sense::hover());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::ProgressIndicator, true, label)
    });
    ui.painter().rect_filled(r, theme::radius(2), color::RAISED);
    let fill = Rect::from_min_size(r.min, vec2(r.width() * frac.clamp(0.0, 1.0), r.height()));
    ui.painter()
        .rect_filled(fill, theme::radius(2), color::ROSE);
}

/// The running bar of a step whose length is unknown (the install tab's phase rows use the same).
fn indeterminate(ui: &mut egui::Ui, ctx: &egui::Context) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().min(520.0), 4.0), Sense::hover());
    ui.painter().rect_filled(r, theme::radius(2), color::RAISED);
    let t = if motion::reduced(ctx) {
        0.3
    } else {
        (ctx.input(|i| i.time) as f32 * 0.9).fract()
    };
    let x0 = r.left() + (r.width() + 90.0) * motion::in_out_cubic(t) - 90.0;
    let seg = Rect::from_x_y_ranges(x0.max(r.left())..=(x0 + 90.0).min(r.right()), r.y_range());
    if seg.width() > 0.0 {
        ui.painter().rect_filled(seg, theme::radius(2), color::ROSE);
    }
    if !motion::reduced(ctx) {
        ctx.request_repaint();
    }
}
