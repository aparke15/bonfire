//! The theme part of the Settings screen. It only says what the player asked
//! for; the window saves it and puts it on screen.

use crate::theme::{self, BUILT_IN, SYSTEM, ThemeColors, Tokens};
use eframe::egui::{self, RichText, Sense, vec2};

const SWATCH: egui::Vec2 = vec2(34.0, 16.0);

/// Draws the picker, and returns the theme to switch to when one was picked.
pub fn show(ui: &mut egui::Ui, current: &str) -> Option<String> {
    let mut picked = None;
    let known = theme::built_in(current);
    ui.horizontal(|ui| {
        ui.label("Theme");
        swatch(ui, &colors_of(ui.ctx(), current));
        egui::ComboBox::from_id_salt("theme")
            .selected_text(known.map_or("System", |theme| theme.label))
            .width(170.0)
            .height(420.0)
            // Stays open, so several can be tried in a row.
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                let mut row = |ui: &mut egui::Ui, id: &str, label: &str, colors: &ThemeColors| {
                    ui.horizontal(|ui| {
                        let shown = if id == SYSTEM {
                            known.is_none()
                        } else {
                            id == current
                        };
                        let clicked = swatch(ui, colors).clicked();
                        if ui.selectable_label(shown, label).clicked() || clicked {
                            picked = Some(id.to_string());
                        }
                    });
                };
                let system = theme::system_colors(system_scheme(ui.ctx()));
                row(ui, SYSTEM, "System", &system);
                for (heading, scheme) in
                    [("Dark", egui::Theme::Dark), ("Light", egui::Theme::Light)]
                {
                    ui.separator();
                    ui.label(RichText::new(heading).weak());
                    for theme in BUILT_IN.iter().filter(|t| t.colors.scheme() == scheme) {
                        row(ui, theme.id, theme.label, &theme.colors);
                    }
                }
            });
        if current == SYSTEM {
            ui.label(RichText::new("follows your desktop's light or dark mode").weak());
        }
    });
    if known.is_none() && current != SYSTEM {
        ui.colored_label(
            theme::tokens(ui.ctx()).warn,
            format!("There is no theme called \"{current}\", so this is System."),
        );
    }
    picked.filter(|id| id != current)
}

fn colors_of(ctx: &egui::Context, id: &str) -> ThemeColors {
    theme::built_in(id).map_or_else(
        || theme::system_colors(system_scheme(ctx)),
        |theme| theme.colors,
    )
}

/// What the system asks for, also while a theme is pinned.
fn system_scheme(ctx: &egui::Context) -> egui::Theme {
    ctx.system_theme()
        .unwrap_or_else(|| ctx.options(|options| options.fallback_theme))
}

/// A theme in miniature: its background with a line of text and one of the
/// accent.
fn swatch(ui: &mut egui::Ui, colors: &ThemeColors) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(SWATCH, Sense::click());
    let painter = ui.painter();
    painter.rect(
        rect,
        3.0,
        colors.background,
        egui::Stroke::new(1.0, Tokens::derive(colors).line),
        egui::StrokeKind::Inside,
    );
    let bar = |x: f32, width: f32, color| {
        let min = egui::pos2(rect.left() + x, rect.center().y - 2.0);
        painter.rect_filled(egui::Rect::from_min_size(min, vec2(width, 4.0)), 2.0, color);
    };
    bar(6.0, 12.0, colors.text);
    bar(21.0, 7.0, colors.accent);
    response
}
