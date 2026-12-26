//! Shows every painted glyph in every built-in theme, to check them by eye:
//! `cargo run -p saveui --example icons`. Ctrl and +/- zoom, so 150% can be
//! checked on a 100% screen.

use eframe::egui;
use saveui::{
    icons::{self, Icon, IconButton, Tone},
    theme::{self, Tokens},
};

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
                    ui.add(IconButton::new(icon, format!("{icon:?}")));
                }
            });
            ui.add(egui::Button::new((
                icons::atom(Icon::FolderPlus),
                "A glyph in a button",
            )));
            egui::ScrollArea::vertical().show(ui, gallery);
        });
    }
}

/// Every glyph in every built-in theme.
fn gallery(ui: &mut egui::Ui) {
    for size in [icons::SIZE, 20.0] {
        for theme in theme::BUILT_IN {
            let tokens = Tokens::derive(&theme.colors);
            egui::Frame::new()
                .fill(tokens.surfaces.base)
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [96.0, size],
                            egui::Label::new(
                                egui::RichText::new(format!("{} {size}", theme.label))
                                    .color(tokens.dim),
                            ),
                        );
                        for icon in Icon::ALL {
                            let tone = match icon {
                                Icon::Flame
                                | Icon::Bonfire
                                | Icon::Grace
                                | Icon::Idol
                                | Icon::Lantern
                                | Icon::Checkpoint => Tone::Accent,
                                Icon::Warning => Tone::Warn,
                                _ => Tone::Ink,
                            };
                            let (rect, _) = ui
                                .allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
                            icons::paint(ui.painter(), rect, icon, tone.color(&tokens));
                        }
                    });
                });
        }
    }
}
