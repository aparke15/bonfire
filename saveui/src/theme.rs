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

/// A theme that ships with the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltIn {
    /// What `config.toml` calls it.
    pub id: &'static str,
    pub label: &'static str,
    pub colors: ThemeColors,
}

impl BuiltIn {
    const fn new(
        id: &'static str,
        label: &'static str,
        background: u32,
        text: u32,
        accent: u32,
    ) -> Self {
        Self {
            id,
            label,
            colors: ThemeColors::new(background, text, accent),
        }
    }

    pub fn is_called(&self, name: &str) -> bool {
        self.id.eq_ignore_ascii_case(name) || self.label.eq_ignore_ascii_case(name)
    }
}

/// The built-in themes, dark ones first. The espresso to cocoa and cream to
/// wheat ones are after gruvbox's palette.
#[rustfmt::skip]
pub const BUILT_IN: &[BuiltIn] = &[
    BuiltIn::new("midnight", "Midnight", 0x000000, 0xfafafa, 0xa3e635),
    BuiltIn::new("graphite", "Graphite", 0x18181b, 0xf4f4f5, 0xa3e635),
    BuiltIn::new("navy", "Navy", 0x0b1220, 0xe8eefc, 0x5eead4),
    BuiltIn::new("forest", "Forest", 0x0b1510, 0xe7f3ec, 0x6ee7b7),
    BuiltIn::new("plum", "Plum", 0x150c1d, 0xf4ecfb, 0xf0abfc),
    BuiltIn::new("ember", "Ember", 0x17100d, 0xfaeee7, 0xfb923c),
    BuiltIn::new("espresso", "Espresso", 0x1d2021, 0xebdbb2, 0xb8bb26),
    BuiltIn::new("walnut", "Walnut", 0x282828, 0xebdbb2, 0xb8bb26),
    BuiltIn::new("cocoa", "Cocoa", 0x32302f, 0xebdbb2, 0xb8bb26),
    BuiltIn::new("wine", "Wine", 0x2a0e1c, 0xfbeaf0, 0xf9a8d4),
    BuiltIn::new("rosewood", "Rosewood", 0x2b1411, 0xfbecea, 0xfda4af),
    BuiltIn::new("cherry", "Cherry", 0x260a10, 0xffeef0, 0xfb7185),
    BuiltIn::new("contrast", "High contrast", 0x000000, 0xffffff, 0x22d3ee),
    BuiltIn::new("paper", "Paper", 0xffffff, 0x18181b, 0x15803d),
    BuiltIn::new("sand", "Sand", 0xfbf7f0, 0x292017, 0x3f7d20),
    BuiltIn::new("mist", "Mist", 0xf5f8fc, 0x0f1a2b, 0x0f766e),
    BuiltIn::new("sage", "Sage", 0xf4f7f2, 0x18241b, 0x2f6b3a),
    BuiltIn::new("blush", "Blush", 0xfff7f9, 0x2b1219, 0xbe185d),
    BuiltIn::new("lilac", "Lilac", 0xf9f7fe, 0x1d1631, 0x6d28d9),
    BuiltIn::new("cream", "Cream", 0xf9f5d7, 0x3c3836, 0x79740e),
    BuiltIn::new("parchment", "Parchment", 0xfbf1c7, 0x3c3836, 0x79740e),
    BuiltIn::new("wheat", "Wheat", 0xf2e5bc, 0x3c3836, 0x79740e),
    BuiltIn::new("rose", "Rose", 0xfff5f6, 0x2a0f15, 0xbe123c),
    BuiltIn::new("petal", "Petal", 0xfdf4fb, 0x2a0f26, 0xa21caf),
    BuiltIn::new("peony", "Peony", 0xfbf3f7, 0x2b1020, 0x9d174d),
    BuiltIn::new("daylight", "Daylight", 0xffffff, 0x000000, 0x1d4ed8),
];

/// The setting that follows the system's light or dark mode.
pub const SYSTEM: &str = "system";
const SYSTEM_DARK: &str = "graphite";
const SYSTEM_LIGHT: &str = "paper";

pub fn built_in(id: &str) -> Option<&'static BuiltIn> {
    BUILT_IN.iter().find(|theme| theme.id == id)
}

/// The theme **System** uses on a desktop in `scheme`.
pub fn system_colors(scheme: egui::Theme) -> ThemeColors {
    let id = match scheme {
        egui::Theme::Dark => SYSTEM_DARK,
        egui::Theme::Light => SYSTEM_LIGHT,
    };
    built_in(id).expect("system themes are built in").colors
}

/// A theme the player made, named by them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomTheme {
    pub name: String,
    pub colors: ThemeColors,
}

pub const MAX_NAME_CHARS: usize = 40;

/// Why a new theme can't be called `name`; `None` when it can. Built-in
/// names are taken, so `config.toml` never means two themes with one word.
pub fn name_problem(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return Some("Give the theme a name.".into());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Some(format!(
            "Use at most {MAX_NAME_CHARS} characters for the name."
        ));
    }
    if name.eq_ignore_ascii_case(SYSTEM) || BUILT_IN.iter().any(|theme| theme.is_called(name)) {
        return Some(format!(
            "\"{name}\" is a built-in theme. Pick another name."
        ));
    }
    None
}

/// The colors `id` stands for in the settings; `None` for [`SYSTEM`] and for
/// a theme that doesn't exist. The player's own come first, in case a newer
/// version adds a built-in theme with the same name.
pub fn find(id: &str, custom: &[CustomTheme]) -> Option<ThemeColors> {
    custom
        .iter()
        .find(|theme| theme.name == id)
        .map(|theme| theme.colors)
        .or_else(|| built_in(id).map(|theme| theme.colors))
}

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

/// Puts a theme on the window: `colors`, or with `None` whatever the system's
/// light or dark mode asks for.
pub fn apply(ctx: &egui::Context, colors: Option<&ThemeColors>) {
    let of = |scheme| {
        let colors = colors.copied().unwrap_or_else(|| system_colors(scheme));
        let tokens = Tokens::derive(&colors);
        ctx.set_visuals_of(scheme, tokens.visuals(colors.scheme()));
        tokens
    };
    let applied = Applied {
        dark: of(egui::Theme::Dark),
        light: of(egui::Theme::Light),
    };
    ctx.data_mut(|data| data.insert_temp(applied_id(), applied));
    // Also what egui tells the title bar to look like.
    ctx.set_theme(match colors.map(ThemeColors::scheme) {
        None => egui::ThemePreference::System,
        Some(egui::Theme::Dark) => egui::ThemePreference::Dark,
        Some(egui::Theme::Light) => egui::ThemePreference::Light,
    });
}

/// The colors on screen now. Most are in egui's visuals already; this is for
/// the ones that aren't.
pub fn tokens(ctx: &egui::Context) -> Tokens {
    let scheme = ctx.theme();
    match ctx.data(|data| data.get_temp::<Applied>(applied_id())) {
        Some(applied) if scheme == egui::Theme::Dark => applied.dark,
        Some(applied) => applied.light,
        None => Tokens::derive(&system_colors(scheme)),
    }
}

// ---- color math ----

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Reads `#rrggbb`.
pub fn parse_hex(text: &str) -> Option<Color32> {
    let digits = text.trim().strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok().map(rgb)
}

pub fn to_hex(color: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())
}

/// `a` moved `t` (0 to 1) of the way toward `b`, per sRGB channel.
pub(crate) fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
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

pub(crate) fn black_or_white_on(background: Color32) -> Color32 {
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
    fn hex_colors() {
        assert_eq!(parse_hex(" #A3e635 "), Some(rgb(0xa3e635)));
        assert_eq!(to_hex(rgb(0x0a0b0c)), "#0a0b0c");
        for bad in ["", "a3e635", "#fff", "#+12345", "#12345g", "#1234567"] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
    }

    #[test]
    fn names_are_short_and_not_built_in() {
        assert_eq!(name_problem("Blood moon"), None);
        for bad in ["", "  ", "SYSTEM", "Ember", "contrast", "high contrast"] {
            assert!(name_problem(bad).is_some(), "{bad}");
        }
        assert_eq!(name_problem(&"é".repeat(MAX_NAME_CHARS)), None);
        assert!(name_problem(&"é".repeat(MAX_NAME_CHARS + 1)).is_some());
    }

    #[test]
    fn the_players_theme_wins_over_a_built_in_with_its_name() {
        let colors = ThemeColors::new(0x1a0808, 0xf5e6e0, 0xe5484d);
        let custom = [CustomTheme {
            name: "ember".into(),
            colors,
        }];
        assert_eq!(find("ember", &custom), Some(colors));
        assert_eq!(
            find("navy", &custom),
            Some(built_in("navy").unwrap().colors)
        );
        assert_eq!(find(SYSTEM, &custom), None);
        assert_eq!(find("gone", &custom), None);
    }

    #[test]
    fn built_in_themes_are_readable() {
        for theme in BUILT_IN {
            assert_eq!(
                theme.colors.problems(),
                Vec::<String>::new(),
                "{}",
                theme.id
            );
            assert_readable(theme.id, &theme.colors);
        }
    }

    #[test]
    fn built_in_themes_are_dark_then_light_with_their_own_names() {
        let (dark, light) = BUILT_IN.split_at(13);
        for (themes, scheme) in [(dark, egui::Theme::Dark), (light, egui::Theme::Light)] {
            assert_eq!(themes.len(), 13);
            for theme in themes {
                assert_eq!(theme.colors.scheme(), scheme, "{}", theme.id);
                assert_eq!(built_in(theme.id), Some(theme));
            }
            assert_eq!(system_colors(scheme).scheme(), scheme);
        }
        assert_eq!(built_in(SYSTEM), None);
    }

    /// Pins the recipe's results, so a change to it is a decision.
    #[test]
    fn recipe_results() {
        let dark = Tokens::derive(&built_in("graphite").unwrap().colors);
        assert_eq!(dark.good, rgb(0x4ade80));
        assert_eq!(dark.bad, rgb(0xf78b8b));
        let light = Tokens::derive(&built_in("paper").unwrap().colors);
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
    fn system_follows_and_a_picked_theme_stays() {
        let ctx = egui::Context::default();
        let see = |scheme| ctx.options_mut(|options| options.fallback_theme = scheme);
        apply(&ctx, None);
        for scheme in [egui::Theme::Dark, egui::Theme::Light] {
            see(scheme);
            let colors = system_colors(scheme);
            assert_eq!(tokens(&ctx), Tokens::derive(&colors));
            let visuals = &ctx.global_style().visuals;
            assert_eq!(visuals.panel_fill, colors.background);
            assert_eq!(visuals.strong_text_color(), colors.text);
        }

        let ember = built_in("ember").unwrap().colors;
        apply(&ctx, Some(&ember));
        see(egui::Theme::Light);
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        assert_eq!(tokens(&ctx), Tokens::derive(&ember));

        apply(&ctx, None);
        assert_eq!(ctx.theme(), egui::Theme::Light);
    }
}
