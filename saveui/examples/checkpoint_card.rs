//! Shows the checkpoint card in every state, theme, zoom level (100% / 150%)
//! and width (wide / narrow), to check it by eye:
//! `cargo run -p saveui --example checkpoint_card`.

use eframe::egui;
use saveui::{
    app::checkpoint_card::{self, CardAction},
    theme,
};
use std::time::Instant;

fn main() -> eframe::Result {
    eframe::run_native(
        "Bonfire checkpoint card",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([820.0, 860.0]),
            ..Default::default()
        },
        Box::new(|_| Ok(Box::new(Preview::default()))),
    )
}

struct Preview {
    theme_id: &'static str,
    narrow: bool,
    flash_at: Option<Instant>,
    last_action: String,
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            theme_id: "ember",
            narrow: false,
            flash_at: None,
            last_action: String::new(),
        }
    }
}

impl eframe::App for Preview {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Some(built_in) = theme::built_in(self.theme_id) {
            theme::apply(ui.ctx(), Some(&built_in.colors));
        }

        let live_flash = self
            .flash_at
            .map(|at| checkpoint_card::flash_intensity(at.elapsed()))
            .unwrap_or(0.0);
        if live_flash == 0.0 {
            self.flash_at = None;
        }

        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_label("Theme")
                    .selected_text(self.theme_id)
                    .show_ui(ui, |ui| {
                        for built_in in theme::BUILT_IN {
                            ui.selectable_value(&mut self.theme_id, built_in.id, built_in.label);
                        }
                    });
                ui.separator();
                let zoom = ui.ctx().zoom_factor();
                for (label, factor) in [("100%", 1.0), ("150%", 1.5)] {
                    if ui
                        .selectable_label((zoom - factor).abs() < 0.01, label)
                        .clicked()
                    {
                        ui.ctx().set_zoom_factor(factor);
                    }
                }
                ui.separator();
                for (label, narrow) in [("Wide (720 px)", false), ("Narrow (460 px)", true)] {
                    if ui.selectable_label(self.narrow == narrow, label).clicked() {
                        self.narrow = narrow;
                    }
                }
                ui.separator();
                if ui.button("Trigger flash").clicked() {
                    self.flash_at = Some(Instant::now());
                }
            });

            if !self.last_action.is_empty() {
                ui.label(egui::RichText::new(format!("Last action: {}", self.last_action)).weak());
            }
            ui.separator();

            let width = if self.narrow { 460.0 } else { 720.0 };
            let models = checkpoint_card::preview_models(chrono::Local::now().date_naive());
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.set_max_width(width);
                for (i, (title, model, static_flash)) in models.iter().enumerate() {
                    ui.label(egui::RichText::new(*title).small().weak());
                    let flash = if i == 0 {
                        live_flash.max(*static_flash)
                    } else {
                        *static_flash
                    };
                    if let Some(action) = checkpoint_card::show(ui, model, flash, None) {
                        self.last_action = format!("{action:?}");
                        if matches!(action, CardAction::Quicksave | CardAction::Quickload) {
                            self.flash_at = Some(Instant::now());
                        }
                    }
                    ui.add_space(10.0);
                }
            });
        });
    }
}
