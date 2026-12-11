//! The Activity panel: status line, errors and the hub's log.

use super::SaveUiApp;
use crate::{
    hub::{LogEntry, LogLevel},
    theme,
};
use eframe::egui::{self, RichText};

impl SaveUiApp {
    pub(super) fn log_panel(&mut self, ui: &mut egui::Ui) {
        let colors = theme::tokens(ui.ctx());
        let log = self.deps.hub.state.lock().unwrap().log.clone();
        ui.horizontal(|ui| {
            ui.strong("Activity");
            ui.label(RichText::new(&self.status).weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let log_file = savecore::Environment::from_process()
                    .data_dir
                    .map(|dir| dir.join(crate::LOG_FILE_NAME));
                if let Some(path) = log_file
                    && ui
                        .small_button("Show log file")
                        .on_hover_text(path.as_str())
                        .clicked()
                {
                    reveal(&path);
                }
                if ui
                    .small_button("Copy")
                    .on_hover_text("Copy the activity shown here")
                    .clicked()
                {
                    ui.ctx().copy_text(log_text(&log));
                }
            });
        });
        if let Some(error) = self.error.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(colors.bad, &error);
                if ui.small_button("Dismiss").clicked() {
                    self.error = None;
                }
            });
        }
        egui::ScrollArea::vertical()
            .id_salt("log")
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // One label for the whole log, so a drag selects across
                // lines and Ctrl+C copies them.
                let mut job = egui::text::LayoutJob::default();
                let font = egui::TextStyle::Body.resolve(ui.style());
                for (i, entry) in log.iter().enumerate() {
                    let color = match entry.level {
                        LogLevel::Info => ui.visuals().text_color(),
                        LogLevel::Warning => colors.warn,
                        LogLevel::Error => colors.bad,
                    };
                    let newline = if i + 1 < log.len() { "\n" } else { "" };
                    job.append(
                        &format!("{}  {}{newline}", entry.time, entry.text),
                        0.0,
                        egui::TextFormat::simple(font.clone(), color),
                    );
                }
                job.wrap.max_width = ui.available_width();
                ui.add(egui::Label::new(job).selectable(true))
                    .context_menu(|ui| {
                        if ui.button("Copy all").clicked() {
                            ui.ctx().copy_text(log_text(&log));
                            ui.close();
                        }
                    });
            });
    }
}

fn log_text(log: &[LogEntry]) -> String {
    log.iter()
        .map(|entry| format!("{}  {}", entry.time, entry.text))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Shows `path` in the system file manager.
fn reveal(path: &camino::Utf8Path) {
    #[cfg(windows)]
    let result = std::process::Command::new("explorer")
        .arg(format!("/select,{}", path.as_str().replace('/', "\\")))
        .spawn();
    #[cfg(not(windows))]
    let result = std::process::Command::new("xdg-open")
        .arg(path.parent().unwrap_or(path).as_str())
        .spawn();
    if let Err(error) = result {
        eprintln!("can't open the file manager: {error}");
    }
}
