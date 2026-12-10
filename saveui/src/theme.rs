//! Themes: three colors each, from which every color in the window is worked
//! out.
//!
//! One recipe ([`Tokens::derive`]) serves every theme, so there are no tables
//! of hand-tuned colors. Everything here is pure except [`apply`], which puts
//! a theme on an [`egui::Context`]. Widgets then take their colors from egui's
//! visuals, or from [`tokens`] for the ones egui has no slot for; the rest of
//! the app never names a fixed color.

use eframe::egui::{self, Color32, Stroke};

/// Contrast every text color needs on every surface (WCAG AA).
pub const MIN_TEXT_CONTRAST: f32 = 4.5;
/// Contrast the accent needs: it draws outlines and the text cursor, not text.
pub const MIN_ACCENT_CONTRAST: f32 = 3.0;

/// The three colors a theme is made of. All opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeColors {
    pub background: Color32,
    pub text: Color32,
    pub accent: Color32,
}

impl ThemeColors {
    const fn new(background: u32, text: u32, accent: u32) -> Self {
        Self {
            background: rgb(background),
            text: rgb(text),
            accent: rgb(accent),
        }
    }

    /// Light or dark, from the background.
    pub fn scheme(&self) -> egui::Theme {
        if luminance(self.background) > 0.4 {
            egui::Theme::Light
        } else {
            egui::Theme::Dark
        }
    }

    /// Why the theme would be hard to read; empty when it's fine.
    pub fn problems(&self) -> Vec<String> {
        let surfaces = Surfaces::derive(self);
        let mut problems = Vec::new();
        let text = surfaces.worst_contrast(self.text);
        if text < MIN_TEXT_CONTRAST {
            problems.push(format!(
                "Text is hard to read on this background ({}:1, needs {MIN_TEXT_CONTRAST}:1).",
                floor_tenth(text)
            ));
        }
        let accent =
            contrast(self.accent, surfaces.base).min(contrast(self.accent, surfaces.panel));
        if accent < MIN_ACCENT_CONTRAST {
            problems.push(format!(
                "The accent doesn't stand out from the background ({}:1, needs {MIN_ACCENT_CONTRAST}:1).",
                floor_tenth(accent)
            ));
        }
        problems
    }
}

/// What **System** uses on a dark desktop.
pub const SYSTEM_DARK: ThemeColors = ThemeColors::new(0x18181b, 0xf4f4f5, 0xa3e635);
/// What **System** uses on a light desktop.
pub const SYSTEM_LIGHT: ThemeColors = ThemeColors::new(0xffffff, 0x18181b, 0x15803d);

/// Everything text is drawn on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Surfaces {
    /// The window.
    pub base: Color32,
    /// Menus, tooltips and text fields.
    pub panel: Color32,
    /// Buttons and checkboxes.
    pub raised: Color32,
    /// Pressed or focused controls.
    pub pressed: Color32,
    /// Selected rows and selected text.
    pub selection: Color32,
}

impl Surfaces {
    fn derive(colors: &ThemeColors) -> Self {
        let toward_text = |t| mix(colors.background, colors.text, t);
        Self {
            base: colors.background,
            panel: toward_text(0.06),
            raised: toward_text(0.11),
            pressed: toward_text(0.16),
            selection: mix(colors.background, colors.accent, 0.20),
        }
    }

    pub fn all(&self) -> [Color32; 5] {
        [
            self.base,
            self.panel,
            self.raised,
            self.pressed,
            self.selection,
        ]
    }

    /// `color`'s contrast on the surface where it's hardest to read.
    pub fn worst_contrast(&self, color: Color32) -> f32 {
        self.all()
            .into_iter()
            .map(|surface| contrast(color, surface))
            .fold(f32::INFINITY, f32::min)
    }
}

/// Every color of a theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tokens {
    pub surfaces: Surfaces,
    pub accent: Color32,
    /// Separators and outlines.
    pub line: Color32,
    /// Strong text, and text on controls.
    pub ink: Color32,
    /// Normal text.
    pub body: Color32,
    /// Secondary text.
    pub dim: Color32,
    /// A running game, a verified checksum.
    pub good: Color32,
    /// Text on a `good` background.
    pub on_good: Color32,
    pub warn: Color32,
    /// Errors, and buttons that delete for good.
    pub bad: Color32,
}

impl Tokens {
    pub fn derive(colors: &ThemeColors) -> Self {
        let surfaces = Surfaces::derive(colors);
        let ink = colors.text;
        // Moves a color toward the text color until it's readable on every
        // surface. The text color itself is when the theme has no problems.
        let readable = |color: Color32| {
            (0..=20)
                .map(|step| mix(color, ink, step as f32 * 0.05))
                .find(|color| surfaces.worst_contrast(*color) >= MIN_TEXT_CONTRAST)
                .unwrap_or(ink)
        };
        // Never from the accent: an orange or pink one would read as a
        // warning or an error.
        let (good, warn, bad) = match colors.scheme() {
            egui::Theme::Dark => (0x4ade80, 0xfbbf24, 0xf87171),
            egui::Theme::Light => (0x15803d, 0xb45309, 0xb91c1c),
        };
        let good = readable(rgb(good));
        Self {
            surfaces,
            accent: colors.accent,
            line: mix(colors.background, ink, 0.20),
            ink,
            body: readable(mix(colors.background, ink, 0.88)),
            dim: readable(mix(colors.background, ink, 0.70)),
            good,
            on_good: black_or_white_on(good),
            warn: readable(rgb(warn)),
            bad: readable(rgb(bad)),
        }
    }

    fn visuals(&self, scheme: egui::Theme) -> egui::Visuals {
        let Surfaces {
            base,
            panel,
            raised,
            pressed,
            selection,
        } = self.surfaces;
        let mut visuals = scheme.default_visuals();
        visuals.panel_fill = base;
        visuals.window_fill = panel;
        visuals.window_stroke.color = self.line;
        visuals.extreme_bg_color = panel;
        visuals.faint_bg_color = panel;
        visuals.code_bg_color = raised;
        visuals.weak_text_color = Some(self.dim);
        visuals.warn_fg_color = self.warn;
        visuals.error_fg_color = self.bad;
        visuals.hyperlink_color = self.ink;
        visuals.text_cursor.stroke.color = self.accent;
        // Not the accent itself: selected rows keep their own text color,
        // such as a warning's, which has to stay readable.
        visuals.selection.bg_fill = selection;
        visuals.selection.stroke.color = self.ink;

        let widgets = &mut visuals.widgets;
        for (widget, fill, outline, text) in [
            (&mut widgets.noninteractive, base, self.line, self.body),
            (&mut widgets.inactive, raised, self.line, self.ink),
            (&mut widgets.hovered, raised, self.accent, self.ink),
            (&mut widgets.active, pressed, self.accent, self.ink),
            (&mut widgets.open, pressed, self.line, self.ink),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0, outline);
            widget.fg_stroke.color = text;
        }
        visuals
    }
}

/// The tokens on an [`egui::Context`], by scheme.
#[derive(Clone, Copy)]
struct Applied {
    dark: Tokens,
    light: Tokens,
}

fn applied_id() -> egui::Id {
    egui::Id::unique("soft_souls_theme")
}

/// Follows the system's light or dark mode with [`SYSTEM_DARK`] and
/// [`SYSTEM_LIGHT`].
pub fn apply_system(ctx: &egui::Context) {
    let dark = Tokens::derive(&SYSTEM_DARK);
    let light = Tokens::derive(&SYSTEM_LIGHT);
    ctx.set_visuals_of(egui::Theme::Dark, dark.visuals(egui::Theme::Dark));
    ctx.set_visuals_of(egui::Theme::Light, light.visuals(egui::Theme::Light));
    ctx.data_mut(|data| data.insert_temp(applied_id(), Applied { dark, light }));
    ctx.set_theme(egui::ThemePreference::System);
}

/// The colors on screen now. Most are in egui's visuals already; this is for
/// the ones that aren't.
pub fn tokens(ctx: &egui::Context) -> Tokens {
    let applied = ctx.data(|data| data.get_temp::<Applied>(applied_id()));
    match (applied, ctx.theme()) {
        (Some(applied), egui::Theme::Dark) => applied.dark,
        (Some(applied), egui::Theme::Light) => applied.light,
        (None, egui::Theme::Dark) => Tokens::derive(&SYSTEM_DARK),
        (None, egui::Theme::Light) => Tokens::derive(&SYSTEM_LIGHT),
    }
}

// ---- color math ----

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// `a` moved `t` (0 to 1) of the way toward `b`, per sRGB channel.
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgb(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
    )
}

/// WCAG relative luminance, 0 to 1.
fn luminance(color: Color32) -> f32 {
    let linear = |channel: u8| {
        let value = f32::from(channel) / 255.0;
        if value <= 0.03928 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

/// WCAG contrast ratio, 1 to 21.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn black_or_white_on(background: Color32) -> Color32 {
    if contrast(Color32::BLACK, background) >= contrast(Color32::WHITE, background) {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

/// Rounds down, so a ratio just under its limit never reads as the limit.
fn floor_tenth(ratio: f32) -> f32 {
    (ratio * 10.0).floor() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_readable(name: &str, colors: &ThemeColors) {
        let tokens = Tokens::derive(colors);
        for (token, color) in [
            ("ink", tokens.ink),
            ("body", tokens.body),
            ("dim", tokens.dim),
            ("good", tokens.good),
            ("warn", tokens.warn),
            ("bad", tokens.bad),
        ] {
            let worst = tokens.surfaces.worst_contrast(color);
            assert!(worst >= MIN_TEXT_CONTRAST, "{name}: {token} is {worst}:1");
        }
        let on_good = contrast(tokens.on_good, tokens.good);
        assert!(on_good >= MIN_TEXT_CONTRAST, "{name}: on_good {on_good}:1");
    }

    #[test]
    fn color_math() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        assert_eq!(contrast(rgb(0x777777), rgb(0x777777)), 1.0);
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 0.5), rgb(0x808080));
        assert_eq!(black_or_white_on(rgb(0xa3e635)), Color32::BLACK);
        assert_eq!(black_or_white_on(rgb(0x15803d)), Color32::WHITE);
    }

    #[test]
    fn system_themes_are_readable() {
        for (name, colors, scheme) in [
            ("dark", SYSTEM_DARK, egui::Theme::Dark),
            ("light", SYSTEM_LIGHT, egui::Theme::Light),
        ] {
            assert_eq!(colors.scheme(), scheme);
            assert_eq!(colors.problems(), Vec::<String>::new(), "{name}");
            assert_readable(name, &colors);
        }
    }

    /// Pins the recipe's results, so a change to it is a decision.
    #[test]
    fn recipe_results() {
        let dark = Tokens::derive(&SYSTEM_DARK);
        assert_eq!(dark.good, rgb(0x4ade80));
        assert_eq!(dark.bad, rgb(0xf78b8b));
        let light = Tokens::derive(&SYSTEM_LIGHT);
        assert_eq!(light.good, rgb(0x166b36));
        assert_eq!(light.warn, rgb(0x95470d));
    }

    #[test]
    fn unreadable_colors_are_refused_with_reasons() {
        let grey = ThemeColors::new(0x777777, 0x888888, 0x7a7a7a).problems();
        assert_eq!(grey.len(), 2, "{grey:?}");
        assert!(grey[0].contains("hard to read"), "{grey:?}");
        assert!(grey[1].contains("accent"), "{grey:?}");
    }

    #[test]
    fn text_has_to_be_readable_on_more_than_the_background() {
        let colors = ThemeColors::new(0x000000, 0x7a7a7a, 0xffffff);
        assert!(contrast(colors.text, colors.background) >= MIN_TEXT_CONTRAST);
        assert_eq!(colors.problems().len(), 1);
    }

    #[test]
    fn every_theme_without_problems_is_readable_throughout() {
        let channel = [0x00, 0x55, 0xaa, 0xff];
        let grid = || {
            channel.into_iter().flat_map(move |r| {
                channel
                    .into_iter()
                    .flat_map(move |g| channel.map(|b| Color32::from_rgb(r, g, b)))
            })
        };
        let mut accepted = 0;
        for background in grid() {
            for text in grid() {
                for accent in grid() {
                    let colors = ThemeColors {
                        background,
                        text,
                        accent,
                    };
                    if colors.problems().is_empty() {
                        accepted += 1;
                        assert_readable(&format!("{colors:?}"), &colors);
                    }
                }
            }
        }
        assert!(accepted > 1000, "{accepted}");
    }

    #[test]
    fn system_fills_both_schemes_and_follows() {
        let ctx = egui::Context::default();
        apply_system(&ctx);
        assert_eq!(
            ctx.options(|options| options.theme_preference),
            egui::ThemePreference::System
        );
        for (scheme, colors) in [
            (egui::Theme::Dark, SYSTEM_DARK),
            (egui::Theme::Light, SYSTEM_LIGHT),
        ] {
            let visuals = &ctx.style_of(scheme).visuals;
            assert_eq!(visuals.panel_fill, colors.background);
            assert_eq!(visuals.strong_text_color(), colors.text);
            ctx.options_mut(|options| options.fallback_theme = scheme);
            assert_eq!(tokens(&ctx), Tokens::derive(&colors));
        }
    }
}
