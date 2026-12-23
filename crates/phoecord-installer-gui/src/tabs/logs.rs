//! For testers, on the main screen: the "verbose logs" switch and "Collect logs".

use crate::app::{App, button_row};
use crate::backend::Msg;
use crate::theme;
use crate::widgets::{self, Button, Kind, Tone};
use eframe::egui;
use egui_phosphor::regular as icon;
use phoecord_installer::system::Os;
use std::path::PathBuf;

impl App {
    /// The switch and the button, on macOS and Windows.
    pub(crate) fn testers_logs(&mut self, ui: &mut egui::Ui) {
        if !matches!(Os::current(), Os::MacOs | Os::Windows) {
            return;
        }
        ui.add_space(theme::S5);
        let data = self.backend.mode.paths().data;
        let on = phoecord_core::verbose::is_on(&data);
        ui.horizontal(|ui| {
            let label = self.tr.t("gui-logs-verbose");
            if widgets::switch(ui, on, &label).clicked()
                && let Err(e) = set_verbose(&data, !on)
            {
                let t = self.tr.f("gui-pkg-err-io", &[("why", &e)]);
                self.toast(ui.ctx(), t, Tone::Danger);
            }
            ui.add_space(theme::S2);
            widgets::body(ui, label);
        });
        ui.add_space(theme::S1);
        widgets::caption(ui, self.tr.t("gui-logs-hint"));
        ui.add_space(theme::S2);
        let collect = self.tr.t("gui-logs-collect");
        let button = Button::new(&collect, Kind::Secondary)
            .icon(icon::FILE_ZIP)
            .busy(self.collecting_logs);
        if button_row(ui, vec![button]) == Some(0) && !self.collecting_logs {
            self.collect_logs();
        }
    }

    fn collect_logs(&mut self) {
        self.collecting_logs = true;
        let paths = self.backend.mode.paths();
        self.backend.spawn("report", move |backend| {
            let sources =
                phoecord_installer::report::Sources::this_machine(paths.data, paths.config);
            let result = downloads()
                .and_then(|out| {
                    phoecord_installer::report::collect(&sources, &out)
                        .map_err(|e| format!("{e:#}"))
                })
                .inspect(|zip| {
                    // Shows the file in Finder or Explorer, ready to be dragged into a chat.
                    if cfg!(windows) {
                        let _ = std::process::Command::new("explorer")
                            .arg(format!("/select,{}", zip.display()))
                            .status();
                    } else {
                        let _ = std::process::Command::new("/usr/bin/open")
                            .arg("-R")
                            .arg(zip)
                            .status();
                    }
                });
            backend.send(Msg::LogsCollected(result));
        });
    }

    pub(crate) fn logs_collected(&mut self, ctx: &egui::Context, result: Result<PathBuf, String>) {
        self.collecting_logs = false;
        match result {
            Ok(zip) => {
                let name = zip
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let t = self.tr.f("gui-logs-done", &[("name", &name)]);
                self.toast(ctx, t, Tone::Ok);
            }
            Err(e) => {
                let t = self.tr.f("gui-logs-failed", &[("why", &e)]);
                self.toast(ctx, t, Tone::Danger);
            }
        }
    }
}

fn downloads() -> Result<PathBuf, String> {
    dirs::download_dir().ok_or_else(|| "no Downloads folder".to_string())
}

fn set_verbose(data: &std::path::Path, on: bool) -> Result<(), String> {
    let marker = phoecord_core::verbose::marker(data);
    let done = if on {
        std::fs::create_dir_all(data).and_then(|()| std::fs::write(&marker, ""))
    } else {
        std::fs::remove_file(&marker)
    };
    done.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_makes_and_removes_the_marker() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        set_verbose(&data, true).unwrap();
        assert!(phoecord_core::verbose::is_on(&data));
        set_verbose(&data, false).unwrap();
        assert!(!phoecord_core::verbose::is_on(&data));
    }
}
