//! Shows every painted glyph in every built-in theme, to check them by eye:
//! `cargo run -p saveui --example icons`. Ctrl and +/- zoom, so 150% can be
//! checked on a 100% screen.

use eframe::egui;
use saveui::icons::{self, Icon, IconButton};

fn main() -> eframe::Result {
    eframe::run_native(
        "Bonfire icons",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([520.0, 900.0]),
            ..Default::default()
        },
        Box::new(|_| Ok(Box::new(Gallery))),
    )
}

struct Gallery;

impl eframe::App for Gallery {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                let zoom = ui.ctx().zoom_factor();
                for (label, factor) in [("100%", 1.0), ("150%", 1.5)] {
                    if ui.selectable_label(zoom == factor, label).clicked() {
                        ui.ctx().set_zoom_factor(factor);
                    }
                }
                ui.separator();
                for icon in Icon::ALL {
                    ui.add(IconButton::new(icon, icon.name()));
                }
            });
            ui.add(egui::Button::new((
                icons::atom(Icon::FolderPlus),
                "A glyph in a button",
            )));
            egui::ScrollArea::vertical().show(ui, icons::gallery);
        });
    }
}
