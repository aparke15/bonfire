//! The theme part of the Settings screen: the picker, and the builder for
//! the player's own themes. It only says what the player asked for; the
//! window saves it and puts it on screen.

use crate::theme::{self, BUILT_IN, CustomTheme, SYSTEM, ThemeColors, Tokens};
use eframe::egui::{self, Color32, RichText, Sense, color_picker::Alpha, vec2};

const SWATCH: egui::Vec2 = vec2(34.0, 16.0);

/// What the player asked for. All of it is saved right away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeChange {
    Pick(String),
    /// Add the theme, or replace the one called `original`.
    Save {
        original: Option<String>,
        theme: CustomTheme,
    },
    Delete(String),
}

/// The themes there are, and the one in use.
pub struct Themes<'a> {
    pub current: &'a str,
    pub custom: &'a [CustomTheme],
    /// What's wrong with themes in the settings file that can't be used.
    pub problems: &'a [String],
}

/// A theme in a menu.
struct Row<'a> {
    id: &'a str,
    label: &'a str,
    colors: ThemeColors,
}

impl Themes<'_> {
    fn current_custom(&self) -> Option<&CustomTheme> {
        self.custom.iter().find(|theme| theme.name == self.current)
    }

    /// `None` for **System**, and for a theme that doesn't exist.
    fn current_label(&self) -> Option<&str> {
        self.current_custom()
            .map(|theme| theme.name.as_str())
            .or_else(|| theme::built_in(self.current).map(|theme| theme.label))
    }

    fn current_colors(&self, ctx: &egui::Context) -> ThemeColors {
        theme::find(self.current, self.custom)
            .unwrap_or_else(|| theme::system_colors(system_scheme(ctx)))
    }

    /// The themes for a menu, by heading.
    fn groups(&self) -> Vec<(&'static str, Vec<Row<'_>>)> {
        let built_in = |scheme| {
            BUILT_IN
                .iter()
                .filter(|theme| theme.colors.scheme() == scheme)
                .filter(|theme| !self.custom.iter().any(|own| theme.is_called(&own.name)))
                .map(|theme| Row {
                    id: theme.id,
                    label: theme.label,
                    colors: theme.colors,
                })
                .collect()
        };
        let own = self
            .custom
            .iter()
            .map(|theme| Row {
                id: &theme.name,
                label: &theme.name,
                colors: theme.colors,
            })
            .collect::<Vec<_>>();
        [
            ("Yours", own),
            ("Dark", built_in(egui::Theme::Dark)),
            ("Light", built_in(egui::Theme::Light)),
        ]
        .into_iter()
        .filter(|(_, rows)| !rows.is_empty())
        .collect()
    }
}

/// What the player is doing with themes, between frames.
#[derive(Default)]
pub struct ThemeSettings {
    builder: Option<Builder>,
    /// **Delete** was pressed for this theme, and not confirmed yet.
    confirm_delete: Option<String>,
}

impl ThemeSettings {
    /// The builder is open: it takes the whole Settings screen, so there's
    /// only one Save in sight.
    pub fn building(&self) -> bool {
        self.builder.is_some()
    }

    /// Closes the theme builder without saving.
    pub fn cancel(&mut self) {
        self.builder = None;
    }

    /// The colors in the builder, for the window to try on. `None` while they
    /// can't be read, so the builder itself always can.
    pub fn draft(&self) -> Option<ThemeColors> {
        self.builder
            .as_ref()?
            .colors()
            .filter(|colors| colors.problems().is_empty())
    }

    /// The change went through.
    pub fn saved(&mut self) {
        *self = Self::default();
    }

    /// The change didn't go through.
    pub fn failed(&mut self, error: String) -> Option<String> {
        match &mut self.builder {
            Some(builder) => {
                builder.error = Some(error);
                None
            }
            None => Some(error),
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, themes: &Themes<'_>) -> Option<ThemeChange> {
        match &mut self.builder {
            Some(builder) => {
                let (change, close) = builder.show(ui, themes);
                if close {
                    self.builder = None;
                }
                change
            }
            None => self.picker(ui, themes),
        }
    }

    fn picker(&mut self, ui: &mut egui::Ui, themes: &Themes<'_>) -> Option<ThemeChange> {
        let mut change = None;
        let colors = themes.current_colors(ui.ctx());
        let own = themes.current_custom();
        ui.horizontal(|ui| {
            ui.label("Theme");
            swatch(ui, &colors);
            egui::ComboBox::from_id_salt("theme")
                .selected_text(themes.current_label().unwrap_or("System"))
                .width(170.0)
                .height(420.0)
                // Stays open, so several can be tried in a row.
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show_ui(ui, |ui| {
                    let system = theme::system_colors(system_scheme(ui.ctx()));
                    if row(ui, themes.current_label().is_none(), "System", &system) {
                        change = Some(ThemeChange::Pick(SYSTEM.into()));
                    }
                    if let Some(id) = rows(ui, themes, Some(themes.current)) {
                        change = Some(ThemeChange::Pick(id));
                    }
                });
            if ui
                .button("New theme")
                .on_hover_text("Make your own, starting from the colors on screen")
                .clicked()
            {
                self.builder = Some(Builder::new(None, String::new(), &colors));
            }
            if let Some(own) = own {
                if ui.button("Edit").clicked() {
                    let name = own.name.clone();
                    self.builder = Some(Builder::new(Some(name.clone()), name, &colors));
                }
                if self.confirm_delete.as_ref() != Some(&own.name) {
                    if ui.button("Delete").clicked() {
                        self.confirm_delete = Some(own.name.clone());
                    }
                } else {
                    let bad = theme::tokens(ui.ctx()).bad;
                    if ui
                        .button(RichText::new("Delete for good").color(bad))
                        .clicked()
                    {
                        change = Some(ThemeChange::Delete(own.name.clone()));
                    }
                    if ui.button("Keep").clicked() {
                        self.confirm_delete = None;
                    }
                }
            } else if themes.current == SYSTEM {
                ui.label(RichText::new("follows your desktop's light or dark mode").weak());
            }
        });
        let warn = theme::tokens(ui.ctx()).warn;
        if themes.current_label().is_none() && themes.current != SYSTEM {
            ui.colored_label(
                warn,
                format!(
                    "There is no usable theme called \"{}\", so this is System.",
                    themes.current
                ),
            );
        }
        for problem in themes.problems {
            ui.colored_label(warn, problem);
        }
        change.filter(|change| *change != ThemeChange::Pick(themes.current.into()))
    }
}

/// One of the three colors, as picked and as typed.
struct ColorField {
    hex: String,
    /// `None` while what's typed isn't a color.
    color: Option<Color32>,
}

impl ColorField {
    fn new(color: Color32) -> Self {
        Self {
            hex: theme::to_hex(color),
            color: Some(color),
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, label: &str, hint: &str) {
        ui.label(label);
        ui.horizontal(|ui| {
            let mut color = self.color.unwrap_or(Color32::BLACK);
            if egui::color_picker::color_edit_button_srgba(ui, &mut color, Alpha::Opaque).changed()
            {
                *self = Self::new(color);
            }
            let edit = egui::TextEdit::singleline(&mut self.hex).desired_width(80.0);
            if ui.add(edit).changed() {
                self.color = theme::parse_hex(&self.hex);
            }
            ui.label(RichText::new(hint).weak());
        });
        ui.end_row();
    }
}

/// A theme being made or edited.
struct Builder {
    original: Option<String>,
    name: String,
    background: ColorField,
    text: ColorField,
    accent: ColorField,
    /// Why the last Save didn't work.
    error: Option<String>,
}

impl Builder {
    fn new(original: Option<String>, name: String, colors: &ThemeColors) -> Self {
        Self {
            original,
            name,
            background: ColorField::new(colors.background),
            text: ColorField::new(colors.text),
            accent: ColorField::new(colors.accent),
            error: None,
        }
    }

    fn colors(&self) -> Option<ThemeColors> {
        Some(ThemeColors {
            background: self.background.color?,
            text: self.text.color?,
            accent: self.accent.color?,
        })
    }

    fn problems(&self) -> Vec<String> {
        let renamed = self.original.as_deref() != Some(self.name.trim());
        let name = renamed.then(|| theme::name_problem(&self.name)).flatten();
        let colors = match self.colors() {
            Some(colors) => colors.problems(),
            None => vec!["Write colors as # and six digits, such as #1a2b3c.".into()],
        };
        name.into_iter().chain(colors).collect()
    }

    /// Returns what to save, and whether to close the builder.
    fn show(&mut self, ui: &mut egui::Ui, themes: &Themes<'_>) -> (Option<ThemeChange>, bool) {
        ui.strong(match &self.original {
            Some(name) => format!("Edit \"{name}\""),
            None => "New theme".into(),
        });
        ui.add_space(6.0);
        egui::Grid::new("theme_builder")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(200.0));
                ui.end_row();
                ui.label("Start from");
                egui::ComboBox::from_id_salt("start_from")
                    .selected_text("a theme's colors")
                    .width(170.0)
                    .height(320.0)
                    .show_ui(ui, |ui| {
                        if let Some(colors) =
                            rows(ui, themes, None).and_then(|id| theme::find(&id, themes.custom))
                        {
                            self.background = ColorField::new(colors.background);
                            self.text = ColorField::new(colors.text);
                            self.accent = ColorField::new(colors.accent);
                        }
                    });
                ui.end_row();
                self.background.show(ui, "Background", "");
                self.text.show(ui, "Text", "");
                self.accent
                    .show(ui, "Accent", "outlines, the text cursor and selected rows");
            });
        ui.add_space(6.0);
        if let Some(colors) = self.colors() {
            sample(ui, &colors);
            ui.add_space(6.0);
        }
        let bad = theme::tokens(ui.ctx()).bad;
        let problems = self.problems();
        for problem in problems.iter().chain(&self.error) {
            ui.colored_label(bad, problem);
        }
        let mut change = None;
        let mut close = false;
        ui.horizontal(|ui| {
            let save = ui.add_enabled(problems.is_empty(), egui::Button::new("Save theme"));
            if save.clicked()
                && let Some(colors) = self.colors()
            {
                self.error = None;
                change = Some(ThemeChange::Save {
                    original: self.original.clone(),
                    theme: CustomTheme {
                        name: self.name.trim().to_string(),
                        colors,
                    },
                });
            }
            close = ui.button("Cancel").clicked();
        });
        (change, close)
    }
}

/// The parts of the window that aren't on the Settings screen, in the colors
/// being tried, readable or not.
fn sample(ui: &mut egui::Ui, colors: &ThemeColors) {
    let tokens = Tokens::derive(colors);
    let text = |text: &str, color| RichText::new(text).color(color);
    egui::Frame::new()
        .fill(tokens.surfaces.base)
        .stroke(egui::Stroke::new(1.0, tokens.line))
        .corner_radius(6.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(380.0);
            ui.horizontal(|ui| {
                ui.label(text("ELDEN RING", tokens.good));
                ui.label(
                    text("RUNNING", tokens.on_good)
                        .small()
                        .background_color(tokens.good),
                );
                ui.label(text("hotkey target", tokens.dim));
            });
            ui.label(text("Normal text", tokens.body));
            egui::Frame::new()
                .fill(tokens.surfaces.selection)
                .corner_radius(4.0)
                .inner_margin(vec2(8.0, 2.0))
                .show(ui, |ui| {
                    ui.label(text("A selected snapshot  “before Margit”", tokens.ink))
                });
            ui.label(text("A warning: the game is running", tokens.warn));
            ui.label(text("An error: no quicksave yet", tokens.bad));
        });
}

/// The player's and the built-in themes under their headings; returns the id
/// of a clicked one.
fn rows(ui: &mut egui::Ui, themes: &Themes<'_>, selected: Option<&str>) -> Option<String> {
    let mut clicked = None;
    for (heading, group) in themes.groups() {
        ui.separator();
        ui.label(RichText::new(heading).weak());
        for Row { id, label, colors } in group {
            if row(ui, selected == Some(id), label, &colors) {
                clicked = Some(id.to_string());
            }
        }
    }
    clicked
}

fn row(ui: &mut egui::Ui, selected: bool, label: &str, colors: &ThemeColors) -> bool {
    ui.horizontal(|ui| {
        let swatch = swatch(ui, colors).clicked();
        ui.selectable_label(selected, label).clicked() || swatch
    })
    .inner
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

#[cfg(test)]
mod tests {
    use super::*;

    fn builder(original: Option<&str>, name: &str) -> Builder {
        let navy = theme::built_in("navy").unwrap().colors;
        Builder::new(original.map(str::to_string), name.into(), &navy)
    }

    #[test]
    fn unreadable_drafts_are_explained_and_not_put_on_the_window() {
        let mut settings = ThemeSettings::default();
        assert!(!settings.building());
        settings.builder = Some(builder(None, "Mine"));
        assert!(settings.draft().is_some());

        let draft = settings.builder.as_mut().unwrap();
        draft.text = ColorField::new(draft.background.color.unwrap());
        assert_eq!(draft.problems().len(), 1);
        assert_eq!(settings.draft(), None);

        let draft = settings.builder.as_mut().unwrap();
        draft.text.color = theme::parse_hex("#12");
        assert_eq!(draft.problems().len(), 1);
        assert_eq!(settings.draft(), None);
    }

    #[test]
    fn a_theme_may_keep_its_name_but_not_take_a_built_in_one() {
        assert_eq!(builder(Some("Ember"), "Ember").problems(), [""; 0]);
        assert_eq!(builder(Some("Mine"), "Ember").problems().len(), 1);
        assert_eq!(builder(None, "").problems().len(), 1);
    }

    #[test]
    fn a_failed_save_keeps_the_builder_open() {
        let mut settings = ThemeSettings {
            builder: Some(builder(None, "Mine")),
            ..Default::default()
        };
        assert_eq!(settings.failed("no".into()), None);
        assert!(settings.building());
        settings.saved();
        assert_eq!(settings.failed("no".into()), Some("no".into()));
    }

    #[test]
    fn a_built_in_with_the_name_of_an_own_theme_is_hidden() {
        let own = [CustomTheme {
            name: "EMBER".into(),
            colors: theme::built_in("navy").unwrap().colors,
        }];
        let themes = Themes {
            current: "EMBER",
            custom: &own,
            problems: &[],
        };
        let labels = themes
            .groups()
            .iter()
            .flat_map(|(_, rows)| rows.iter().map(|row| row.label.to_string()))
            .collect::<Vec<_>>();
        assert_eq!(labels.len(), BUILT_IN.len());
        assert_eq!(labels[0], "EMBER");
        assert!(!labels.contains(&"Ember".to_string()));
    }
}
