//! Centred guidance for an empty view.

use crate::icons::{self, Icon, Tone};
use eframe::egui::{self, Align, Layout, RichText, UiBuilder};

/// Draws an icon, headline, explanation and optional controls in the space
/// left by the view's toolbar. The controls closure is also called in an
/// invisible sizing pass and should only draw widgets and return responses.
pub(super) fn show<R>(
    ui: &mut egui::Ui,
    icon: Icon,
    headline: &str,
    detail: &str,
    mut controls: impl FnMut(&mut egui::Ui) -> R,
) -> R {
    let layout = Layout::top_down(Align::Center);
    let draw = |ui: &mut egui::Ui, controls: &mut dyn FnMut(&mut egui::Ui) -> R| {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(28.0), egui::Sense::hover());
        icons::paint_toned(ui, rect, icon, Tone::Dim);
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(headline).heading()).halign(Align::Center));
        ui.add(egui::Label::new(RichText::new(detail).weak()).halign(Align::Center));
        controls(ui)
    };
    let mut measure = ui.new_child(
        UiBuilder::new()
            .id_salt("empty_state_measure")
            .layout(layout)
            .sizing_pass()
            .invisible(),
    );
    draw(&mut measure, &mut controls);
    ui.add_space(((ui.available_height() - measure.min_size().y) * 0.5).max(0.0));
    ui.scope_builder(
        UiBuilder::new().id_salt("empty_state").layout(layout),
        |ui| draw(ui, &mut controls),
    )
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centres_the_content_below_the_toolbar() {
        for width in [250.0, 440.0] {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 440.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    let toolbar = ui.label("Toolbar");
                    let area = ui.available_rect_before_wrap();
                    let (button, content) = show(
                        ui,
                        Icon::Search,
                        "No matches",
                        "Clear the text filter to see snapshots in this view.",
                        |ui| {
                            let button = ui.button("Clear filter");
                            (button, ui.min_rect())
                        },
                    );
                    assert!(toolbar.rect.bottom() < area.center().y);
                    assert!((button.rect.center().x - area.center().x).abs() < 1.0);
                    assert!(button.rect.top() > area.center().y);
                    assert!((content.center().y - area.center().y).abs() < 1.0);
                });
            });
            output.textures_delta.clear();
        }
    }
}
