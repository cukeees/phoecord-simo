//! "Export list" and "Import list" on the Plugins tab: which plugins are on and their settings as
//! a `phoecord-plugins.toml`, and back. Import shows what would change and asks first. The logic
//! is `phoecord_installer::plugin_list`; this is the window around it.

use crate::app::{App, Dialog, button_row};
use crate::theme::{self, color};
use crate::widgets::{self, Button, Kind, Tone};
use eframe::egui;
use egui_phosphor::regular as icon;
use phoecord_installer::plugin_list::{self, KnownPlugin, Plan};
use phoecord_proxy::config::Config;
use std::path::Path;

/// How many change lines the confirm dialog lists before "and N more".
const LINES_SHOWN: usize = 14;

impl App {
    /// The plugins this install knows: built in and installed packages with a readable manifest.
    fn known_plugins(&self) -> Vec<KnownPlugin> {
        let mut out = plugin_list::known_of(&self.builtin);
        out.extend(plugin_list::known_of(
            self.packages
                .iter()
                .filter_map(|p| p.manifest.as_ref().map(|m| &m.manifest)),
        ));
        out
    }

    /// "Export list": pick a file, write the list.
    pub(crate) fn export_plugin_list(&mut self, ctx: &egui::Context) {
        let Some(file) = rfd::FileDialog::new()
            .set_title(self.tr.t("gui-plist-export-title"))
            .set_file_name(plugin_list::FILE_NAME)
            .add_filter(self.tr.t("gui-plist-filter"), &["toml"])
            .save_file()
        else {
            return;
        };
        let result = Config::load_or_init(&self.store.config)
            .map(|cfg| plugin_list::export(&cfg, &self.known_plugins()))
            .and_then(|text| {
                let count = text.matches("\n[plugins.").count();
                std::fs::write(&file, text)
                    .map(|()| count)
                    .map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))
            });
        match result {
            Ok(count) => {
                let t = self.tr.f(
                    "gui-plist-exported",
                    &[
                        ("count", &count.to_string()),
                        ("path", &file.display().to_string()),
                    ],
                );
                self.toast(ctx, t, Tone::Ok);
            }
            Err(e) => self.plist_failed(ctx, &e),
        }
    }

    fn plist_failed(&mut self, ctx: &egui::Context, e: &anyhow::Error) {
        let t = self.tr.f("gui-plist-failed", &[("why", &format!("{e:#}"))]);
        self.toast(ctx, t, Tone::Danger);
    }

    /// "Import list": pick a file, work out the changes, ask.
    pub(crate) fn import_plugin_list(&mut self, ctx: &egui::Context) {
        let Some(file) = rfd::FileDialog::new()
            .set_title(self.tr.t("gui-plist-import-title"))
            .add_filter(self.tr.t("gui-plist-filter"), &["toml"])
            .pick_file()
        else {
            return;
        };
        match self.plan_plugin_list(&file) {
            Ok(plan) => {
                let tr = &self.tr;
                let t = |key: &str, vars: &[(&str, &str)]| tr.f(key, vars);
                let lines = plugin_list::describe(&plan, &t);
                self.open_dialog(Dialog::PluginList {
                    plan: Box::new(plan),
                    lines,
                });
            }
            Err(e) => self.plist_failed(ctx, &e),
        }
    }

    fn plan_plugin_list(&self, file: &Path) -> anyhow::Result<Plan> {
        let text = std::fs::read_to_string(file)
            .map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?;
        let cfg = Config::load_or_init(&self.store.config)?;
        plugin_list::plan(&text, &cfg, &self.known_plugins())
    }

    /// The confirm dialog; false when it should close.
    pub(crate) fn plugin_list_dialog(
        &mut self,
        ui: &mut egui::Ui,
        plan: &Plan,
        lines: &[String],
    ) -> bool {
        widgets::title(ui, self.tr.t("gui-plist-confirm-title"));
        ui.add_space(theme::S2);
        widgets::muted(ui, self.tr.t("gui-plist-confirm-sub"));
        ui.add_space(theme::S3);
        for line in lines.iter().take(LINES_SHOWN) {
            widgets::text(
                ui,
                line.clone(),
                egui::FontId::monospace(theme::T_CAPTION),
                color::TEXT,
            );
        }
        if lines.len() > LINES_SHOWN {
            widgets::caption(ui, format!("… +{}", lines.len() - LINES_SHOWN));
        }
        ui.add_space(theme::S5);
        let apply = self.tr.t("gui-plist-apply");
        let cancel = self.tr.t("gui-cancel");
        match button_row(
            ui,
            vec![
                Button::new(&apply, Kind::Primary)
                    .icon(icon::CHECK)
                    .enabled(!plan.is_empty()),
                Button::new(&cancel, Kind::Ghost),
            ],
        ) {
            Some(0) => {
                let ctx = ui.ctx().clone();
                self.apply_plugin_list(&ctx, plan);
                false
            }
            Some(_) => false,
            None => true,
        }
    }

    fn apply_plugin_list(&mut self, ctx: &egui::Context, plan: &Plan) {
        let result = Config::load_or_init(&self.store.config).and_then(|mut cfg| {
            plugin_list::apply(&mut cfg, plan)?;
            cfg.save(&self.store.config)
        });
        match result {
            Ok(()) => {
                self.reload_plugins();
                let t = format!(
                    "{} {}",
                    self.tr.f(
                        "gui-plist-done",
                        &[("count", &plan.changes.len().to_string())]
                    ),
                    self.tr.t("plist-restart")
                );
                self.toast(ctx, t, Tone::Ok);
            }
            Err(e) => self.plist_failed(ctx, &e),
        }
    }
}
