//! "Import plugins from Vencord" on the Plugins tab: finds the settings of Vencord, Equicord or
//! Vesktop, switches on the PhoeCord plugins whose Vencord counterpart is on and copies the
//! settings that fit. The logic is `phoecord_installer::vencord`; this is the window around it.

use crate::app::{App, Dialog, button_row};
use crate::theme;
use crate::widgets::{self, Button, Kind, Tone};
use eframe::egui;
use egui_phosphor::regular as icon;
use phoecord_installer::vencord::{self, Known};
use phoecord_proxy::config::Config;
use std::path::PathBuf;

/// How many unavailable plugin names the result lists before "and N more".
const NAMES_SHOWN: usize = 12;

impl App {
    /// The button: look for the settings in the usual places, or read the file the user picked.
    pub(crate) fn import_from_vencord(&mut self, ctx: &egui::Context, picked: Option<PathBuf>) {
        let found = match picked {
            Some(p) => Some(p),
            None => {
                let config = dirs::config_dir().unwrap_or_default();
                let home = dirs::home_dir();
                vencord::find(&config, home.as_deref())
                    .into_iter()
                    .next()
                    .map(|(_, p)| p)
            }
        };
        let Some(file) = found else {
            self.open_dialog(Dialog::VencordNone);
            return;
        };
        match self.run_vencord_import(&file) {
            Ok(text) => {
                self.reload_plugins();
                self.open_dialog(Dialog::VencordDone(text));
            }
            Err(e) => {
                let t = self
                    .tr
                    .f("gui-vencord-failed", &[("why", &format!("{e:#}"))]);
                self.toast(ctx, t, Tone::Danger);
            }
        }
    }

    fn run_vencord_import(&self, file: &std::path::Path) -> anyhow::Result<String> {
        let text = std::fs::read_to_string(file)
            .map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?;
        let mut cfg = Config::load_or_init(&self.store.config)?;
        let known: Vec<Known> = self
            .builtin
            .iter()
            .map(|m| Known {
                id: m.id.clone(),
                name: m.name.clone(),
                vencord: m.vencord.clone(),
                on: cfg.is_enabled(&m.id),
                settings: m.settings.clone(),
            })
            .collect();
        let imp = vencord::import(&text, &known)?;
        if !imp.enable.is_empty() || !imp.settings.is_empty() {
            vencord::apply(&mut cfg, &imp)?;
            cfg.save(&self.store.config)?;
        }
        Ok(self.vencord_summary(&imp))
    }

    fn vencord_summary(&self, imp: &vencord::Imported) -> String {
        let names: Vec<&str> = imp.enable.iter().map(|(_, n)| n.as_str()).collect();
        let mut out = if names.is_empty() {
            self.tr.f(
                "gui-vencord-none-new",
                &[("already", &imp.already_on.len().to_string())],
            )
        } else {
            self.tr.f(
                "gui-vencord-on",
                &[
                    ("count", &names.len().to_string()),
                    ("names", &names.join(", ")),
                ],
            )
        };
        if !imp.unmatched.is_empty() {
            let mut shown: Vec<String> = imp.unmatched.iter().take(NAMES_SHOWN).cloned().collect();
            if imp.unmatched.len() > NAMES_SHOWN {
                shown.push("…".into());
            }
            out.push(' ');
            out.push_str(&self.tr.f(
                "gui-vencord-missing",
                &[
                    ("names", &shown.join(", ")),
                    ("count", &imp.unmatched.len().to_string()),
                ],
            ));
        }
        if !names.is_empty() {
            out.push(' ');
            out.push_str(&self.tr.t("gui-vencord-restart"));
        }
        out
    }

    /// The result and the "nothing found" dialogs; false when the dialog should close.
    pub(crate) fn vencord_dialog(&mut self, ui: &mut egui::Ui, d: &Dialog) -> bool {
        widgets::title(ui, self.tr.t("gui-vencord-title"));
        ui.add_space(theme::S2);
        match d {
            Dialog::VencordDone(text) => {
                widgets::muted(ui, text.clone());
                ui.add_space(theme::S5);
                let close = self.tr.t("gui-close");
                button_row(ui, vec![Button::new(&close, Kind::Primary)]).is_none()
            }
            _ => {
                widgets::muted(ui, self.tr.t("gui-vencord-not-found"));
                ui.add_space(theme::S5);
                let pick = self.tr.t("gui-vencord-pick");
                let cancel = self.tr.t("gui-cancel");
                match button_row(
                    ui,
                    vec![
                        Button::new(&pick, Kind::Primary).icon(icon::FOLDER_OPEN),
                        Button::new(&cancel, Kind::Ghost),
                    ],
                ) {
                    Some(0) => {
                        let file = rfd::FileDialog::new()
                            .set_title(self.tr.t("gui-vencord-pick-title"))
                            .add_filter("settings.json", &["json"])
                            .pick_file();
                        match file {
                            Some(p) => {
                                let ctx = ui.ctx().clone();
                                self.import_from_vencord(&ctx, Some(p));
                                // The result dialog replaces this one; a failure only toasts.
                                self.dialog.is_some()
                            }
                            None => true,
                        }
                    }
                    Some(_) => false,
                    None => true,
                }
            }
        }
    }
}
