//! The Settings screen: section list, sticky Save/Revert bar, hotkey
//! recorders, and immediate theme saving.

use super::{SaveUiApp, View};
use crate::{
    app_config::{self, AppSettings},
    autostart, file_manager,
    hub::{HubCommand, LogLevel},
    icons::{Icon, IconButton},
    jobs::Job,
    numpad, overlay, theme,
    theme_settings::{ThemeChange, ThemeSettings, Themes},
};
use eframe::egui::{self, RichText};
use global_hotkey::hotkey::HotKey;
use savecore::config::{ConfigDocument, CoreConfig, Retention};

/// The sections shown in the Settings section list, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SettingsSection {
    #[default]
    Appearance,
    Practice,
    Backups,
    Trash,
    Notifications,
    Window,
    Locations,
}

impl SettingsSection {
    const ALL: [Self; 7] = [
        Self::Appearance,
        Self::Practice,
        Self::Backups,
        Self::Trash,
        Self::Notifications,
        Self::Window,
        Self::Locations,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Practice => "Practice & hotkeys",
            Self::Backups => "Backups & retention",
            Self::Trash => "Trash",
            Self::Notifications => "Notifications",
            Self::Window => "Window & tray",
            Self::Locations => "Locations on disk",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeySlot {
    Quicksave,
    Quickload,
    Quitout,
}

/// Where to navigate once the user confirms closing a dirty Settings form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CloseTarget {
    Game,
    SelectGame(String),
}

/// The subset of form fields governed by Save / Revert.
///
/// Theme picks (`app.theme`, `app.themes`) are deliberately excluded: they
/// apply and save immediately, so changing them never dirties the form and
/// Revert never undoes them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct SettingsSnapshot {
    backup_root: Option<String>,
    steam_root_override: Option<String>,
    retention: Option<Retention>,
    app: AppSettings,
}

pub(super) struct SettingsForm {
    doc: ConfigDocument,
    /// The core sections, or the core's error, in which case the core
    /// fields are read-only until the file is fixed.
    core: Result<CoreConfig, String>,
    /// `paths.backup_root` and `paths.steam_root_override` as typed; empty
    /// removes the key.
    backup_root: String,
    steam_root_override: String,
    app: AppSettings,
    baseline: SettingsSnapshot,
    section: SettingsSection,
    recording: Option<HotkeySlot>,
    confirm_close: Option<CloseTarget>,
    error: Option<String>,
}

impl SettingsForm {
    pub(super) fn new(doc: ConfigDocument) -> Self {
        let core = doc.core().map_err(|error| format!("{error:#}"));
        let path = |value: Option<&String>| value.cloned().unwrap_or_default();
        let (backup_root, steam_root_override) = match &core {
            Ok(core) => (
                path(core.paths.backup_root.as_ref()),
                path(core.paths.steam_root_override.as_ref()),
            ),
            Err(_) => Default::default(),
        };
        let app = app_config::app_settings(&doc);
        let mut form = Self {
            doc,
            core,
            backup_root,
            steam_root_override,
            app,
            baseline: SettingsSnapshot::default(),
            section: SettingsSection::default(),
            recording: None,
            confirm_close: None,
            error: None,
        };
        form.baseline = form.snapshot();
        form
    }

    fn snapshot(&self) -> SettingsSnapshot {
        SettingsSnapshot {
            backup_root: normalize_optional_path(&self.backup_root),
            steam_root_override: normalize_optional_path(&self.steam_root_override),
            retention: self.core.as_ref().ok().map(|core| core.retention),
            app: AppSettings {
                quicksave_key: self.app.quicksave_key.trim().to_string(),
                quickload_key: self.app.quickload_key.trim().to_string(),
                quitout_key: self.app.quitout_key.trim().to_string(),
                theme: String::new(),
                themes: Vec::new(),
                ..self.app.clone()
            },
        }
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.snapshot() != self.baseline
    }

    pub(super) fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    /// Restores all Save/Revert-managed fields to the last saved baseline,
    /// leaving immediately-saved theme choices intact.
    fn revert(&mut self) {
        self.backup_root = self.baseline.backup_root.clone().unwrap_or_default();
        self.steam_root_override = self
            .baseline
            .steam_root_override
            .clone()
            .unwrap_or_default();
        if let (Ok(core), Some(retention)) = (&mut self.core, self.baseline.retention) {
            core.retention = retention;
        }
        self.app = AppSettings {
            theme: std::mem::take(&mut self.app.theme),
            themes: std::mem::take(&mut self.app.themes),
            ..self.baseline.app.clone()
        };
        self.recording = None;
        self.confirm_close = None;
        self.error = None;
    }

    fn mark_saved(&mut self) {
        self.backup_root = normalize_optional_path(&self.backup_root).unwrap_or_default();
        self.steam_root_override =
            normalize_optional_path(&self.steam_root_override).unwrap_or_default();
        self.app.quicksave_key = self.app.quicksave_key.trim().to_string();
        self.app.quickload_key = self.app.quickload_key.trim().to_string();
        self.app.quitout_key = self.app.quitout_key.trim().to_string();
        self.baseline = self.snapshot();
        self.recording = None;
        self.confirm_close = None;
        self.error = None;
    }

    /// The first two actions sharing a key, such as "Quicksave and
    /// quickload". An unbound quitout clashes with nothing.
    fn key_clash(&self) -> Option<String> {
        let keys = [
            ("Quicksave", self.app.quicksave_key.as_str()),
            ("Quickload", self.app.quickload_key.as_str()),
            ("Quitout", self.app.quitout_key.as_str()),
        ];
        keys.iter().enumerate().find_map(|(index, (first, a))| {
            keys[index + 1..]
                .iter()
                .find(|(_, b)| !a.trim().is_empty() && !b.trim().is_empty() && hotkeys_equal(a, b))
                .map(|(second, _)| format!("{first} and {}", second.to_lowercase()))
        })
    }

    fn hotkey_mut(&mut self, slot: HotkeySlot) -> &mut String {
        match slot {
            HotkeySlot::Quicksave => &mut self.app.quicksave_key,
            HotkeySlot::Quickload => &mut self.app.quickload_key,
            HotkeySlot::Quitout => &mut self.app.quitout_key,
        }
    }
}

fn normalize_optional_path(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// True when two hotkey strings refer to the same key combination.
pub(super) fn hotkeys_equal(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    match (a.parse::<HotKey>(), b.parse::<HotKey>()) {
        (Ok(first), Ok(second)) => first == second,
        _ => a.eq_ignore_ascii_case(b),
    }
}

/// True for standalone modifier keys that should not complete a recording on
/// their own.
fn is_modifier_key(key: egui::Key) -> bool {
    matches!(
        key,
        egui::Key::ShiftLeft
            | egui::Key::ShiftRight
            | egui::Key::ControlLeft
            | egui::Key::ControlRight
            | egui::Key::AltLeft
            | egui::Key::AltRight
            | egui::Key::SuperLeft
            | egui::Key::SuperRight
    )
}

/// Maps an [`egui::Key`] to its canonical name in the `global-hotkey` string
/// format. Returns `None` for Escape, modifiers, and shifted-only symbols
/// (which fall back to `physical_key`).
fn hotkey_key_name(key: egui::Key) -> Option<&'static str> {
    use egui::Key::*;
    Some(match key {
        ArrowDown => "ArrowDown",
        ArrowLeft => "ArrowLeft",
        ArrowRight => "ArrowRight",
        ArrowUp => "ArrowUp",
        OpenBracket => "BracketLeft",
        CloseBracket => "BracketRight",
        Backtick => "Backquote",
        Equals => "Equal",
        Menu => "ContextMenu",
        Escape | Clear | Colon | Pipe | Questionmark | Exclamationmark | OpenCurlyBracket
        | CloseCurlyBracket | Plus | ShiftLeft | ShiftRight | ControlLeft | ControlRight
        | AltLeft | AltRight | SuperLeft | SuperRight => return None,
        _ => key.name(),
    })
}

fn modifier_names(modifiers: egui::Modifiers) -> Vec<&'static str> {
    [
        (modifiers.ctrl, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
        (modifiers.mac_cmd, "Super"),
    ]
    .into_iter()
    .filter_map(|(held, name)| held.then_some(name))
    .collect()
}

/// Formats a captured key press into the config string format (e.g. `F5`,
/// `Ctrl+F9`, `Alt+Shift+Q`). Returns `None` for Escape, standalone modifiers,
/// or keys that cannot be bound as global hotkeys.
pub(super) fn format_hotkey(
    modifiers: egui::Modifiers,
    key: egui::Key,
    physical_key: Option<egui::Key>,
) -> Option<String> {
    // Clear is the numpad's 5 without Num Lock (or with Shift), which can't
    // be bound; its physical key would read as the main row's 5.
    if matches!(key, egui::Key::Escape | egui::Key::Clear) || is_modifier_key(key) {
        return None;
    }
    // By position, only the numpad has a Plus key: the main row's is Equals.
    let key_name = if physical_key == Some(egui::Key::Plus) {
        numpad::allowed_with(modifiers).then_some("NumpadAdd")?
    } else {
        hotkey_key_name(key).or_else(|| physical_key.and_then(hotkey_key_name))?
    };
    let mut parts = modifier_names(modifiers);
    parts.push(key_name);
    Some(parts.join("+"))
}

/// Label shown inside an active hotkey recorder button while waiting for a key.
fn format_recording_prompt(modifiers: egui::Modifiers) -> String {
    let mut parts = modifier_names(modifiers);
    if parts.is_empty() {
        "Press a key…".into()
    } else {
        parts.push("…");
        parts.join("+")
    }
}

enum CaptureOutcome {
    None,
    Cancel,
    Captured(String),
}

/// Consumes a single non-repeat key press while a hotkey recorder is
/// listening. `numpad` is the numpad key just pressed, where that is known.
fn capture_recorded_hotkey(ctx: &egui::Context, numpad: Option<numpad::Press>) -> CaptureOutcome {
    ctx.input_mut(|input| {
        if let Some(numpad) = numpad {
            // As they were at the press: a quick tap, such as a macro key's,
            // lets go of them within the frame.
            let modifiers = input
                .events
                .iter()
                .rev()
                .find_map(|event| match event {
                    egui::Event::Key {
                        pressed: true,
                        modifiers,
                        ..
                    } => Some(*modifiers),
                    _ => None,
                })
                .unwrap_or(input.modifiers);
            // egui calls it a main-row key.
            input.events.retain(|event| {
                !matches!(event, egui::Event::Key { key, pressed: true, .. } if *key != egui::Key::Escape)
            });
            if !numpad.repeat && numpad::allowed_with(modifiers) {
                let mut parts = modifier_names(modifiers);
                parts.push(numpad.key);
                return CaptureOutcome::Captured(parts.join("+"));
            }
        }
        let mut outcome = CaptureOutcome::None;
        let mut consumed_index = None;
        for (index, event) in input.events.iter().enumerate() {
            let egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat: false,
                modifiers,
            } = event
            else {
                continue;
            };
            if *key == egui::Key::Escape && !modifiers.any() {
                outcome = CaptureOutcome::Cancel;
                consumed_index = Some(index);
                break;
            }
            if let Some(binding) = format_hotkey(*modifiers, *key, *physical_key) {
                outcome = CaptureOutcome::Captured(binding);
                consumed_index = Some(index);
                break;
            }
        }
        if let Some(index) = consumed_index {
            input.events.remove(index);
        }
        outcome
    })
}

impl SaveUiApp {
    /// Lets go of the hotkeys while a recorder waits for a key, so pressing
    /// one that is already bound is recorded instead of carried out. Call it
    /// once Settings is drawn.
    pub(super) fn pause_hotkeys_while_recording(&self, ctx: &egui::Context) {
        let mut hotkeys = self.deps.hotkeys.borrow_mut();
        let form = self.settings_form.as_ref();
        let recording = form.is_some_and(SettingsForm::is_recording);
        let (focused, held) = ctx.input(|input| (input.focused, !input.keys_down.is_empty()));
        // The key just recorded must be let go first: taking the hotkeys back
        // while it is held would count as pressing it.
        if focused && (recording || hotkeys.is_paused() && held) {
            hotkeys.pause();
        } else if hotkeys.is_paused() {
            hotkeys.apply(&self.settings());
        }
    }

    /// Stops waiting for a key and takes the hotkeys back.
    pub(super) fn stop_recording(&mut self) {
        if let Some(form) = &mut self.settings_form {
            form.recording = None;
        }
        let mut hotkeys = self.deps.hotkeys.borrow_mut();
        if hotkeys.is_paused() {
            hotkeys.apply(&self.settings());
        }
    }

    /// Opens Settings from the Game view.
    pub(super) fn open_settings(&mut self) {
        self.open_settings_section(SettingsSection::default());
    }

    pub(super) fn open_settings_section(&mut self, section: SettingsSection) {
        self.view = View::Settings;
        self.settings_form = None;
        self.settings_open_section = section;
        self.theme_settings = ThemeSettings::default();
    }

    /// Requests closing Settings, prompting first if there are unsaved changes.
    pub(super) fn request_close_settings(&mut self, target: CloseTarget) {
        if let Some(form) = &mut self.settings_form
            && form.is_dirty()
        {
            form.recording = None;
            form.confirm_close = Some(target);
            return;
        }
        self.close_settings(target);
    }

    fn close_settings(&mut self, target: CloseTarget) {
        self.settings_form = None;
        self.theme_settings = ThemeSettings::default();
        self.view = View::Game;
        if let CloseTarget::SelectGame(slug) = target {
            self.select_game(slug);
        }
    }

    /// Changes themes and saves right away, unlike the rest of the Settings
    /// screen.
    fn change_theme(&mut self, change: &ThemeChange) {
        let edit = |doc: &mut ConfigDocument| -> anyhow::Result<()> {
            match change {
                ThemeChange::Pick(id) => app_config::set_theme(doc, id),
                ThemeChange::Save { original, theme } => {
                    app_config::save_custom_theme(doc, original.as_deref(), theme)?;
                }
                ThemeChange::Delete(name) => app_config::delete_custom_theme(doc, name),
            }
            Ok(())
        };
        let result = (|| -> anyhow::Result<AppSettings> {
            let mut doc = ConfigDocument::load(&self.config_path()?)?;
            edit(&mut doc)?;
            doc.save()?;
            // The open form holds its own copy of the file, which its Save
            // would put back.
            if let Some(form) = &mut self.settings_form {
                edit(&mut form.doc)?;
                let updated = app_config::app_settings(&form.doc);
                form.app.theme = updated.theme;
                form.app.themes = updated.themes;
            }
            Ok(app_config::app_settings(&doc))
        })();
        match result {
            Ok(saved) => {
                self.theme_settings.saved();
                let mut settings = self.deps.hub.settings.lock().unwrap();
                settings.theme = saved.theme;
                settings.themes = saved.themes;
            }
            Err(error) => {
                let error = format!("couldn't save the theme: {error:#}");
                if let Some(error) = self.theme_settings.failed(error) {
                    self.log_error(error);
                }
            }
        }
    }

    pub(super) fn settings_view(&mut self, ui: &mut egui::Ui) {
        let colors = theme::tokens(ui.ctx());
        if self.settings_form.is_none() {
            match self
                .config_path()
                .and_then(|path| ConfigDocument::load(&path))
            {
                Ok(doc) => {
                    let mut form = SettingsForm::new(doc);
                    form.section = self.settings_open_section;
                    self.settings_form = Some(form);
                }
                Err(error) => {
                    self.settings_header(ui);
                    ui.add_space(8.0);
                    ui.colored_label(
                        colors.bad,
                        format!("Can't open the settings file: {error:#}"),
                    );
                    if !egui::Popup::is_any_open(ui.ctx())
                        && ui
                            .ctx()
                            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                    {
                        self.close_settings(CloseTarget::Game);
                    }
                    return;
                }
            }
        }

        // Capture a pressed key before any widget or Esc handler sees it.
        // Taken even when nothing records, so that an earlier press is gone.
        let numpad = numpad::take();
        if let Some(form) = &mut self.settings_form
            && let Some(slot) = form.recording
        {
            match capture_recorded_hotkey(ui.ctx(), numpad) {
                CaptureOutcome::Cancel => form.recording = None,
                CaptureOutcome::Captured(binding) => {
                    *form.hotkey_mut(slot) = binding;
                    form.recording = None;
                    form.error = None;
                }
                CaptureOutcome::None => {}
            }
        }

        // Esc handling: modal handles its own Esc; otherwise cancel theme
        // builder or request closing Settings.
        let modal_open = self
            .settings_form
            .as_ref()
            .is_some_and(|form| form.confirm_close.is_some());
        if !modal_open
            && !egui::Popup::is_any_open(ui.ctx())
            && ui
                .ctx()
                .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            if self.theme_settings.building() {
                self.theme_settings.cancel();
            } else {
                self.request_close_settings(CloseTarget::Game);
            }
        }

        if self.view != View::Settings || self.settings_form.is_none() {
            return;
        }

        // Top header: title and close button.
        let mut close_clicked = false;
        egui::Panel::top("settings_header")
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                left: 0,
                right: 0,
                top: 0,
                bottom: 8,
            }))
            .show_separator_line(true)
            .show(ui, |ui| {
                close_clicked = self.settings_header(ui);
            });

        // Bottom About line (always anchored at the bottom edge).
        egui::Panel::bottom("settings_about")
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                left: 0,
                right: 0,
                top: 6,
                bottom: 0,
            }))
            .show_separator_line(true)
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} {} — {} · {}",
                        crate::APP_NAME,
                        env!("CARGO_PKG_VERSION"),
                        crate::APP_SUBTITLE,
                        crate::APP_TAGLINE,
                    ))
                    .small()
                    .color(colors.dim),
                );
            });

        // Sticky unsaved-changes bar (shown only when dirty and not building a theme).
        let building = self.theme_settings.building();
        let is_dirty = self
            .settings_form
            .as_ref()
            .is_some_and(SettingsForm::is_dirty);
        let mut save_clicked = false;
        let mut revert_clicked = false;
        if is_dirty && !building {
            let (error, key_clash) = {
                let form = self.settings_form.as_ref().expect("loaded above");
                (form.error.clone(), form.key_clash())
            };
            egui::Panel::bottom("settings_unsaved_bar")
                .frame(
                    egui::Frame::new()
                        .fill(colors.surfaces.panel)
                        .stroke(egui::Stroke::new(1.0, colors.line))
                        .corner_radius(6.0)
                        .inner_margin(egui::vec2(12.0, 8.0))
                        .outer_margin(egui::Margin {
                            left: 0,
                            right: 0,
                            top: 6,
                            bottom: 4,
                        }),
                )
                .show_separator_line(false)
                .show(ui, |ui| {
                    if let Some(error) = &error {
                        ui.colored_label(colors.bad, error);
                        ui.add_space(4.0);
                    }
                    ui.horizontal(|ui| {
                        ui.strong("Unsaved changes");
                        if let Some(clash) = &key_clash {
                            ui.colored_label(
                                colors.warn,
                                format!("· {} keys match", clash.to_lowercase()),
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let save = ui
                                .add_enabled(key_clash.is_none(), egui::Button::new("Save"))
                                .on_disabled_hover_text(format!(
                                    "{} need different keys.",
                                    key_clash.as_deref().unwrap_or_default()
                                ));
                            save_clicked = save.clicked();
                            revert_clicked = ui
                                .button("Revert")
                                .on_hover_text(
                                    "Discard unsaved changes (saved theme picks stay as they are)",
                                )
                                .clicked();
                        });
                    });
                });
        }

        // Theme builder takes the whole Settings body so there is only one
        // Save button in sight.
        if building {
            egui::CentralPanel::no_frame().show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("settings_theme_builder")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(8.0);
                        self.theme_controls(ui);
                    });
            });
        } else {
            // Left section list.
            egui::Panel::left("settings_sections")
                .resizable(false)
                .exact_size(176.0)
                .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                    left: 0,
                    right: 12,
                    top: 8,
                    bottom: 8,
                }))
                .show_separator_line(true)
                .show(ui, |ui| {
                    let form = self.settings_form.as_mut().expect("loaded above");
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for section in SettingsSection::ALL {
                        let selected = form.section == section;
                        let button = egui::Button::selectable(selected, section.label());
                        if ui.add_sized([ui.available_width(), 28.0], button).clicked()
                            && form.section != section
                        {
                            form.section = section;
                            form.recording = None;
                        }
                    }
                });

            // Right section content.
            egui::CentralPanel::no_frame().show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("settings_content")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(8.0);
                        let section = self.settings_form.as_ref().expect("loaded above").section;
                        ui.label(RichText::new(section.label()).size(16.0).strong());
                        ui.add_space(8.0);
                        match section {
                            SettingsSection::Appearance => self.section_appearance(ui, colors),
                            SettingsSection::Practice => self.section_practice(ui, colors),
                            SettingsSection::Backups => self.section_backups(ui, colors),
                            SettingsSection::Trash => self.section_trash(ui, colors),
                            SettingsSection::Notifications => self.section_notifications(ui),
                            SettingsSection::Window => self.section_window(ui),
                            SettingsSection::Locations => self.section_locations(ui, colors),
                        }
                    });
            });
        }

        if revert_clicked && let Some(form) = &mut self.settings_form {
            form.revert();
        } else if save_clicked {
            self.save_settings_form();
        }

        if close_clicked {
            if self.theme_settings.building() {
                self.theme_settings.cancel();
            } else {
                self.request_close_settings(CloseTarget::Game);
            }
        }

        self.show_unsaved_close_modal(ui.ctx(), colors);
    }

    fn settings_header(&self, ui: &mut egui::Ui) -> bool {
        let mut close_clicked = false;
        ui.horizontal(|ui| {
            ui.heading("Settings");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let close = IconButton::new(Icon::Close, "Close settings")
                    .tooltip("Close settings (Esc)")
                    .frame(true);
                close_clicked = ui.add(close).clicked();
            });
        });
        close_clicked
    }

    fn theme_controls(&mut self, ui: &mut egui::Ui) {
        let settings = self.settings();
        let form = self.settings_form.as_ref().expect("loaded above");
        let themes = Themes {
            current: &settings.theme,
            custom: &settings.themes,
            problems: &app_config::custom_themes(&form.doc).1,
        };
        if let Some(change) = self.theme_settings.show(ui, &themes) {
            self.change_theme(&change);
        }
        self.show_theme(ui.ctx());
    }

    fn section_appearance(&mut self, ui: &mut egui::Ui, colors: theme::Tokens) {
        self.theme_controls(ui);
        ui.add_space(6.0);
        ui.label(RichText::new("Theme choices apply and save immediately.").color(colors.dim));
        ui.add_space(14.0);
        let form = self.settings_form.as_mut().expect("loaded above");
        ui.checkbox(&mut form.app.show_game_art, "Show game art")
            .on_hover_text(
                "Show the game's locally cached Steam library hero behind the checkpoint card.",
            );
        ui.label(
            RichText::new(
                "Uses only images your Steam client already has on disk; nothing is downloaded.",
            )
            .small()
            .color(colors.dim),
        );
    }

    fn section_practice(&mut self, ui: &mut egui::Ui, colors: theme::Tokens) {
        let form = self.settings_form.as_mut().expect("loaded above");
        ui.checkbox(&mut form.app.hotkeys_enabled, "Enable global hotkeys");
        ui.add_space(8.0);

        let held_modifiers = ui.ctx().input(|input| input.modifiers);
        let mut any_recorder_hovered = false;
        egui::Grid::new("settings_hotkeys")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                for (label, slot) in [
                    ("Quicksave", HotkeySlot::Quicksave),
                    ("Quickload", HotkeySlot::Quickload),
                    ("Quitout", HotkeySlot::Quitout),
                ] {
                    ui.label(label);
                    let recording = form.recording == Some(slot);
                    let text = if recording {
                        format_recording_prompt(held_modifiers)
                    } else {
                        let current = form.hotkey_mut(slot);
                        if current.is_empty() {
                            "Unset".into()
                        } else {
                            current.to_string()
                        }
                    };
                    let mut button = egui::Button::new(RichText::new(text).monospace())
                        .min_size(egui::vec2(140.0, 26.0));
                    if recording {
                        button = button
                            .fill(colors.surfaces.pressed)
                            .stroke(egui::Stroke::new(1.5, colors.accent));
                    }
                    let response = ui.add(button).on_hover_text(if recording {
                        "Press a key combination, or Esc to cancel"
                    } else {
                        "Click, then press a key combination to change"
                    });
                    if response.hovered() || response.is_pointer_button_down_on() {
                        any_recorder_hovered = true;
                    }
                    if response.clicked() {
                        form.recording = if recording { None } else { Some(slot) };
                    }
                    // Only quitout may be left without a key.
                    if slot == HotkeySlot::Quitout
                        && !recording
                        && !form.hotkey_mut(slot).is_empty()
                    {
                        let clear = ui
                            .small_button("Clear")
                            .on_hover_text("Leave instant quitout without a key");
                        if clear.hovered() {
                            any_recorder_hovered = true;
                        }
                        if clear.clicked() {
                            form.hotkey_mut(slot).clear();
                        }
                    }
                    // Windows records numpad keys as such.
                    if !cfg!(windows)
                        && !recording
                        && let Some(other) = numpad::counterpart(form.hotkey_mut(slot))
                    {
                        let label = if other.contains("Numpad") {
                            "Use numpad"
                        } else {
                            "Use main row"
                        };
                        let switch = ui
                            .small_button(label)
                            .on_hover_text(format!("Change it to {other}"));
                        if switch.clicked() {
                            *form.hotkey_mut(slot) = other;
                        }
                    }
                    ui.end_row();
                }
            });

        // Clicking outside the recorders cancels an active capture.
        if form.recording.is_some()
            && !any_recorder_hovered
            && ui.ctx().input(|input| input.pointer.any_pressed())
        {
            form.recording = None;
        }

        if form.recording.is_some() {
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Press a key or modifier combination. Numpad keys need Ctrl or Alt. \
                     Press Esc to cancel.",
                )
                .color(colors.dim),
            );
        }

        if let Some(clash) = form.key_clash() {
            ui.add_space(6.0);
            ui.colored_label(
                colors.warn,
                format!("{clash} use the same key. Pick different keys before saving."),
            );
        }

        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "On Wayland desktops with a shortcut portal, you may also need to confirm or bind \
                 them in the desktop's settings.",
            )
            .color(colors.dim),
        );

        ui.add_space(14.0);
        ui.strong("Instant quitout");
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "Quits the game to the title screen at once by setting its own quit request in \
                 its memory. Works in Dark Souls Remastered, Dark Souls II, Scholar of the \
                 First Sin, Dark Souls III, Sekiro and Elden Ring. Play offline: Bonfire \
                 refuses a game running with Easy Anti-Cheat.",
            )
            .small()
            .color(colors.dim),
        );
        ui.add_space(4.0);
        ui.checkbox(
            &mut form.app.quickload_quits_out,
            "Quickload quits out first",
        )
        .on_hover_text(
            "In game, quickload quits to the title screen, waits for the game's save, then \
             loads. At the title screen it loads at once.",
        );
        if cfg!(target_os = "linux") {
            ui.label(
                RichText::new(
                    "On Linux the kernel may refuse access to the game's memory; see \
                     \"Instant quitout\" in the user guide.",
                )
                .small()
                .color(colors.dim),
            );
        }

        ui.add_space(14.0);
        ui.checkbox(&mut form.app.show_attempt_count, "Show attempt count")
            .on_hover_text("Show the attempt count on the checkpoint card after quickloading.");
        ui.label(
            RichText::new(
                "Shows \"attempt n\" on the checkpoint card. Attempts still appear in the \
                 snapshot table and details.",
            )
            .small()
            .color(colors.dim),
        );
    }

    fn section_backups(&mut self, ui: &mut egui::Ui, colors: theme::Tokens) {
        let form = self.settings_form.as_mut().expect("loaded above");
        match &mut form.core {
            Ok(core) => {
                let retention = &mut core.retention;
                egui::Grid::new("settings_retention")
                    .num_columns(2)
                    .spacing([16.0, 8.0])
                    .show(ui, |ui| {
                        for (label, count) in [
                            ("Quicksaves", &mut retention.quick),
                            ("Auto-backups", &mut retention.auto),
                            ("Safety snapshots", &mut retention.safety),
                        ] {
                            ui.label(label);
                            ui.add(
                                egui::DragValue::new(count)
                                    .range(0..=500)
                                    .suffix(" per game"),
                            );
                            ui.end_row();
                        }
                    });
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "0 keeps all. Manual, labeled and filed snapshots are never removed.",
                    )
                    .color(colors.dim),
                );
            }
            Err(error) => {
                ui.colored_label(
                    colors.bad,
                    format!(
                        "{error}\nRetention settings are read-only until this is fixed in the file."
                    ),
                );
            }
        }
    }

    fn section_trash(&mut self, ui: &mut egui::Ui, colors: theme::Tokens) {
        let form = self.settings_form.as_mut().expect("loaded above");
        match &mut form.core {
            Ok(core) => {
                egui::Grid::new("settings_trash")
                    .num_columns(2)
                    .spacing([16.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Keep deleted snapshots");
                        ui.add(
                            egui::DragValue::new(&mut core.retention.trash_days)
                                .range(0..=3650)
                                .suffix(" days"),
                        );
                        ui.end_row();
                    });
                ui.add_space(8.0);
                ui.label(
                    RichText::new("0 keeps deleted snapshots until you empty the trash.")
                        .color(colors.dim),
                );
            }
            Err(error) => {
                ui.colored_label(
                    colors.bad,
                    format!(
                        "{error}\nTrash settings are read-only until this is fixed in the file."
                    ),
                );
            }
        }
    }

    fn section_notifications(&mut self, ui: &mut egui::Ui) {
        let form = self.settings_form.as_mut().expect("loaded above");
        ui.checkbox(
            &mut form.app.notifications,
            "Desktop notification after quicksave and quickload",
        );
        ui.checkbox(
            &mut form.app.sounds,
            "Play a sound too (fullscreen games hide notifications)",
        );
        if overlay::SUPPORTED {
            ui.checkbox(&mut form.app.overlay, "Show what happened over the game")
                .on_hover_text(
                    "A band across the screen after a quicksave or quickload, and a small \
                     notice in the top right corner for the rest. They can't show over a \
                     game in exclusive fullscreen.",
                );
        }
    }

    fn section_window(&mut self, ui: &mut egui::Ui) {
        let form = self.settings_form.as_mut().expect("loaded above");
        ui.checkbox(
            &mut form.app.close_to_tray,
            "Closing keeps the app running in the tray",
        );
        ui.checkbox(&mut form.app.start_minimized, "Start in the tray");
        ui.checkbox(&mut form.app.start_on_login, "Start when I log in");
    }

    fn section_locations(&mut self, ui: &mut egui::Ui, colors: theme::Tokens) {
        let default_backup_root = self
            .core_settings
            .as_ref()
            .map(|settings| settings.backup_root.as_str())
            .unwrap_or("default");
        let form = self.settings_form.as_mut().expect("loaded above");
        if let Err(error) = &form.core {
            ui.colored_label(
                colors.bad,
                format!("{error}\nFolder settings are read-only until this is fixed in the file."),
            );
            ui.add_space(8.0);
        }
        let core_ok = form.core.is_ok();
        let field_width = (ui.available_width() - 140.0).clamp(180.0, 420.0);
        egui::Grid::new("settings_locations")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label("Backup root");
                ui.add_enabled(
                    core_ok,
                    egui::TextEdit::singleline(&mut form.backup_root)
                        .hint_text(default_backup_root)
                        .desired_width(field_width),
                );
                ui.end_row();

                ui.label("Steam folder");
                ui.add_enabled(
                    core_ok,
                    egui::TextEdit::singleline(&mut form.steam_root_override)
                        .hint_text("detect automatically")
                        .desired_width(field_width),
                );
                ui.end_row();

                ui.label("Config file");
                ui.horizontal(|ui| {
                    let path = form.doc.path().to_owned();
                    ui.add(
                        egui::Label::new(RichText::new(path.as_str()).color(colors.dim))
                            .selectable(true),
                    );
                    if ui
                        .small_button("Show")
                        .on_hover_text("Show in file manager")
                        .clicked()
                    {
                        file_manager::show_item_in_background(self.deps.hub.clone(), path);
                    }
                });
                ui.end_row();
            });
    }

    fn show_unsaved_close_modal(&mut self, ctx: &egui::Context, colors: theme::Tokens) {
        let Some(target) = self
            .settings_form
            .as_ref()
            .and_then(|form| form.confirm_close.clone())
        else {
            return;
        };
        let key_clash = self
            .settings_form
            .as_ref()
            .and_then(SettingsForm::key_clash);
        let mut save_and_close = false;
        let mut discard = false;
        let mut keep_editing = false;

        let modal = egui::Modal::new(egui::Id::unique("settings_unsaved_modal")).show(ctx, |ui| {
            ui.set_max_width(360.0);
            ui.heading("Unsaved changes");
            ui.add_space(6.0);
            ui.label("Save your settings changes before closing Settings?");
            ui.label(
                RichText::new("Theme picks are already saved and won't be undone.")
                    .small()
                    .color(colors.dim),
            );
            if let Some(clash) = &key_clash {
                ui.add_space(4.0);
                ui.colored_label(
                    colors.warn,
                    format!("{clash} use the same key, so these changes can't be saved yet."),
                );
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                save_and_close = ui
                    .add_enabled(key_clash.is_none(), egui::Button::new("Save & close"))
                    .clicked();
                discard = ui.button("Discard").clicked();
                keep_editing = ui.button("Keep editing").clicked();
            });
        });

        if modal.should_close() || keep_editing {
            if let Some(form) = &mut self.settings_form {
                form.confirm_close = None;
            }
        } else if discard {
            self.close_settings(target);
        } else if save_and_close {
            if self.save_settings_form() {
                self.close_settings(target);
            } else if let Some(form) = &mut self.settings_form {
                form.confirm_close = None;
            }
        }
    }

    fn save_settings_form(&mut self) -> bool {
        let Some(form) = self.settings_form.as_mut() else {
            return false;
        };
        let before = self.deps.hub.settings.lock().unwrap().clone();
        let settings = form.app.clone();
        // The core sections are only written when they could be read.
        // Writing them also moves an older `[app].steam_ids` to
        // `[steam_ids]`.
        let core = form.core.as_ref().ok().map(|core| {
            let mut core = core.clone();
            core.paths.backup_root = normalize_optional_path(&form.backup_root);
            core.paths.steam_root_override = normalize_optional_path(&form.steam_root_override);
            core
        });
        let result =
            app_config::save_settings(&mut form.doc, core.as_ref(), &settings).and_then(|()| {
                if settings.start_on_login != before.start_on_login {
                    autostart::set_enabled(settings.start_on_login)?;
                }
                Ok(())
            });
        match result {
            Ok(()) => {
                *self.deps.hub.settings.lock().unwrap() = settings.clone();
                self.deps.hotkeys.borrow_mut().apply(&settings);
                self.deps.hub.send(HubCommand::ReloadSettings);
                form.mark_saved();
                self.deps.hub.log(LogLevel::Info, "Settings saved");
                self.jobs.spawn(Job::Refresh);
                true
            }
            Err(error) => {
                form.error = Some(format!("{error:#}"));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::window_tests::Window;
    use savecore::test_support::{TestDir, temp_dir};
    use std::fs;

    fn temp_form(contents: &str) -> (TestDir, SettingsForm) {
        let dir = temp_dir();
        let path = dir.join("config.toml");
        if !contents.is_empty() {
            fs::write(&path, contents).unwrap();
        }
        let doc = ConfigDocument::load(&path).unwrap();
        (dir, SettingsForm::new(doc))
    }

    #[test]
    fn formats_key_recorder_strings_and_parses_back_as_hotkeys() {
        let cases = [
            (egui::Modifiers::NONE, egui::Key::F5, None, "F5"),
            (egui::Modifiers::CTRL, egui::Key::F9, None, "Ctrl+F9"),
            (
                egui::Modifiers::ALT | egui::Modifiers::SHIFT,
                egui::Key::Q,
                None,
                "Alt+Shift+Q",
            ),
            (
                egui::Modifiers::CTRL | egui::Modifiers::ALT | egui::Modifiers::SHIFT,
                egui::Key::Num1,
                None,
                "Ctrl+Alt+Shift+1",
            ),
            (egui::Modifiers::MAC_CMD, egui::Key::F12, None, "Super+F12"),
            (
                egui::Modifiers::SHIFT,
                egui::Key::Exclamationmark,
                Some(egui::Key::Num1),
                "Shift+1",
            ),
            (
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                egui::Key::Plus,
                Some(egui::Key::Equals),
                "Ctrl+Shift+Equal",
            ),
            (
                egui::Modifiers::CTRL,
                egui::Key::Plus,
                Some(egui::Key::Plus),
                "Ctrl+NumpadAdd",
            ),
            (
                egui::Modifiers::NONE,
                egui::Key::Backtick,
                None,
                "Backquote",
            ),
            (
                egui::Modifiers::ALT,
                egui::Key::ArrowUp,
                None,
                "Alt+ArrowUp",
            ),
            (egui::Modifiers::CTRL, egui::Key::Space, None, "Ctrl+Space"),
            (egui::Modifiers::NONE, egui::Key::Menu, None, "ContextMenu"),
        ];
        for (mods, key, physical, expected) in cases {
            let formatted = format_hotkey(mods, key, physical).unwrap();
            assert_eq!(formatted, expected);
            assert!(
                formatted.parse::<HotKey>().is_ok(),
                "generated hotkey '{formatted}' should parse with global-hotkey"
            );
        }
    }

    #[test]
    fn key_recorder_ignores_escape_and_bare_modifiers() {
        assert_eq!(
            format_hotkey(egui::Modifiers::NONE, egui::Key::Escape, None),
            None
        );
        assert_eq!(
            format_hotkey(egui::Modifiers::CTRL, egui::Key::Escape, None),
            None
        );
        for modifier_key in [
            egui::Key::ShiftLeft,
            egui::Key::ShiftRight,
            egui::Key::ControlLeft,
            egui::Key::ControlRight,
            egui::Key::AltLeft,
            egui::Key::AltRight,
            egui::Key::SuperLeft,
            egui::Key::SuperRight,
        ] {
            assert_eq!(
                format_hotkey(egui::Modifiers::CTRL, modifier_key, Some(modifier_key)),
                None
            );
        }
        // The numpad's plus, alone.
        let plus = egui::Key::Plus;
        assert_eq!(format_hotkey(egui::Modifiers::NONE, plus, Some(plus)), None);
        // The numpad's 5 without Num Lock.
        assert_eq!(
            format_hotkey(
                egui::Modifiers::CTRL,
                egui::Key::Clear,
                Some(egui::Key::Num5)
            ),
            None
        );
        // Shifted-only symbol with no physical fallback is rejected.
        assert_eq!(
            format_hotkey(egui::Modifiers::SHIFT, egui::Key::Exclamationmark, None),
            None
        );
    }

    #[test]
    fn every_mapped_egui_key_parses_with_global_hotkey() {
        for &key in egui::Key::ALL {
            if let Some(name) = hotkey_key_name(key) {
                assert!(
                    name.parse::<HotKey>().is_ok(),
                    "key {key:?} mapped to '{name}' failed to parse as HotKey"
                );
            }
        }
    }

    #[test]
    fn recording_prompt_reflects_held_modifiers() {
        assert_eq!(
            format_recording_prompt(egui::Modifiers::NONE),
            "Press a key…"
        );
        assert_eq!(format_recording_prompt(egui::Modifiers::CTRL), "Ctrl+…");
        assert_eq!(
            format_recording_prompt(egui::Modifiers::CTRL | egui::Modifiers::SHIFT),
            "Ctrl+Shift+…"
        );
    }

    #[test]
    fn detects_matching_hotkeys_across_spellings() {
        assert!(hotkeys_equal("F5", "f5"));
        assert!(hotkeys_equal("Ctrl+F9", "Control+f9"));
        assert!(hotkeys_equal("Alt+Shift+Q", "Shift+Alt+KeyQ"));
        assert!(!hotkeys_equal("F5", "F9"));
        assert!(!hotkeys_equal("F5", "Ctrl+F5"));
    }

    #[test]
    fn dirty_detection_tracks_every_form_setting_and_ignores_whitespace_noops() {
        let (_dir, mut form) = temp_form("");
        assert!(!form.is_dirty());

        // Whitespace-only edit on an unset path is not dirty.
        form.backup_root = "   ".into();
        assert!(!form.is_dirty());

        form.backup_root = "/tmp/backups".into();
        assert!(form.is_dirty());
        form.backup_root.clear();
        assert!(!form.is_dirty());

        let app = form.app.clone();
        let retention = form.core.as_ref().unwrap().retention;
        let changes: [fn(&mut SettingsForm); 15] = [
            |form| form.steam_root_override = "/tmp/steam".into(),
            |form| form.core.as_mut().unwrap().retention.quick = 42,
            |form| form.app.hotkeys_enabled = false,
            |form| form.app.quicksave_key = "Ctrl+F5".into(),
            |form| form.app.quickload_key = "Ctrl+F9".into(),
            |form| form.app.quitout_key = "F8".into(),
            |form| form.app.quickload_quits_out = true,
            |form| form.app.notifications = false,
            |form| form.app.sounds = false,
            |form| form.app.overlay = false,
            |form| form.app.close_to_tray = false,
            |form| form.app.start_minimized = true,
            |form| form.app.start_on_login = true,
            |form| form.app.show_game_art = false,
            |form| form.app.show_attempt_count = false,
        ];
        for (index, change) in changes.iter().enumerate() {
            change(&mut form);
            assert!(form.is_dirty(), "change {index}");
            form.revert();
            assert!(!form.is_dirty(), "change {index}");
            assert_eq!(form.app, app);
            assert_eq!(form.core.as_ref().unwrap().retention, retention);
        }
    }

    #[test]
    fn theme_changes_never_dirty_form_and_survive_revert() {
        let (_dir, mut form) = temp_form("[app]\ntheme = \"system\"\n");
        assert!(!form.is_dirty());

        // Picking a theme saves immediately; it must not dirty the form.
        form.app.theme = "ember".into();
        assert!(!form.is_dirty());

        // Dirty another setting, then revert: theme stays "ember".
        form.app.sounds = false;
        assert!(form.is_dirty());
        form.revert();
        assert!(!form.is_dirty());
        assert!(form.app.sounds);
        assert_eq!(form.app.theme, "ember");
    }

    #[test]
    fn key_clash_names_the_actions_and_ignores_an_unbound_quitout() {
        let (_dir, mut form) = temp_form("");
        assert_eq!(form.key_clash(), None);
        form.app.quickload_key = "F5".into();
        assert_eq!(form.key_clash().as_deref(), Some("Quicksave and quickload"));
        form.app.quickload_key = "F9".into();
        form.app.quitout_key = " f9 ".into();
        assert_eq!(form.key_clash().as_deref(), Some("Quickload and quitout"));
        form.app.quitout_key = "F8".into();
        assert_eq!(form.key_clash(), None);
    }

    #[test]
    fn mark_saved_resets_dirty_baseline_and_normalizes_paths() {
        let (_dir, mut form) = temp_form("");
        form.backup_root = "  /tmp/backups  ".into();
        form.app.quickload_key = " Ctrl+F9 ".into();
        assert!(form.is_dirty());

        form.mark_saved();
        assert!(!form.is_dirty());
        assert_eq!(form.backup_root, "/tmp/backups");
        assert_eq!(form.app.quickload_key, "Ctrl+F9");
    }

    #[test]
    fn broken_core_config_tracks_app_dirty_state_cleanly() {
        let (_dir, mut form) = temp_form("[retention]\nquick = \"oops\"\n[app]\nsounds = true\n");
        assert!(form.core.is_err());
        assert!(!form.is_dirty());

        form.app.sounds = false;
        assert!(form.is_dirty());

        form.revert();
        assert!(!form.is_dirty());
        assert!(form.app.sounds);
        assert!(form.core.is_err());
    }

    #[cfg(windows)]
    #[test]
    fn records_a_numpad_key_held_with_a_modifier() {
        use windows_sys::Win32::UI::{
            Input::KeyboardAndMouse::{VK_MULTIPLY, VK_NUMPAD5},
            WindowsAndMessaging::WM_KEYDOWN,
        };
        let (mut window, _) = Window::open();
        // The main-row key egui reports; it has none for the multiply key.
        let press = |window: &mut Window, vk, key: Option<egui::Key>, modifiers| {
            numpad::see(WM_KEYDOWN, vk, 0);
            let event = |pressed| {
                key.map(|key| egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers,
                })
            };
            let modifiers = egui::Event::ModifiersChanged(modifiers);
            window.frame(
                [Some(modifiers), event(true)]
                    .into_iter()
                    .flatten()
                    .collect(),
            );
            window.frame(event(false).into_iter().collect());
        };
        let five = Some(egui::Key::Num5);
        // Pressed before the recorder listens: not recorded.
        numpad::see(WM_KEYDOWN, VK_NUMPAD5, 0);
        window.app.open_settings_section(SettingsSection::Practice);
        window.settle();
        let mut record = |vk, key, modifiers| {
            let form = window.app.settings_form.as_mut().unwrap();
            form.recording = Some(HotkeySlot::Quicksave);
            *form.hotkey_mut(HotkeySlot::Quicksave) = "F5".into();
            window.settle();
            press(&mut window, vk, key, modifiers);
            let form = window.app.settings_form.as_mut().unwrap();
            (
                form.is_recording(),
                form.hotkey_mut(HotkeySlot::Quicksave).clone(),
            )
        };

        let ctrl = egui::Modifiers::CTRL;
        assert_eq!(
            record(VK_NUMPAD5, five, ctrl),
            (false, "Ctrl+Numpad5".into())
        );
        assert_eq!(
            record(VK_MULTIPLY, None, ctrl),
            (false, "Ctrl+NumpadMultiply".into())
        );
        // Alone it keeps waiting, rather than taking the main row's 5.
        assert_eq!(
            record(VK_NUMPAD5, five, egui::Modifiers::NONE),
            (true, "F5".into())
        );

        let key = |key, pressed| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: ctrl,
        };
        let recorded = |window: &mut Window| {
            let form = window.app.settings_form.as_mut().unwrap();
            let binding = form.hotkey_mut(HotkeySlot::Quicksave).clone();
            (form.is_recording(), binding)
        };
        // Still recording. The key was already down: not a new press.
        numpad::see(WM_KEYDOWN, VK_NUMPAD5, 1 << 30);
        window.frame(vec![
            egui::Event::ModifiersChanged(ctrl),
            key(egui::Key::Num5, true),
        ]);
        assert_eq!(recorded(&mut window), (true, "F5".into()));
        window.frame(vec![key(egui::Key::Num5, false)]);
        // Pressed and let go within one frame, as macro keys do.
        numpad::see(WM_KEYDOWN, VK_NUMPAD5, 0);
        window.frame(vec![
            egui::Event::ModifiersChanged(ctrl),
            key(egui::Key::Num5, true),
            key(egui::Key::Num5, false),
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        ]);
        assert_eq!(recorded(&mut window), (false, "Ctrl+Numpad5".into()));
    }

    #[test]
    fn hotkeys_pause_until_a_recorded_key_is_let_go() {
        let (mut window, _) = Window::open();
        let hotkeys = window.app.deps.hotkeys.clone();
        let paused = || hotkeys.borrow().is_paused();
        let f9 = |pressed| egui::Event::Key {
            key: egui::Key::F9,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        window.app.open_settings_section(SettingsSection::Practice);
        window.settle();
        assert!(!paused());

        let record = |window: &mut Window| {
            let form = window.app.settings_form.as_mut().unwrap();
            form.recording = Some(HotkeySlot::Quicksave);
            window.settle();
            assert!(paused());
        };
        record(&mut window);
        window.frame(vec![f9(true)]);
        let form = window.app.settings_form.as_mut().unwrap();
        assert!(!form.is_recording());
        assert_eq!(form.hotkey_mut(HotkeySlot::Quicksave), "F9");
        assert!(paused(), "F9 is still held");
        window.frame(vec![f9(false)]);
        assert!(!paused());

        record(&mut window);
        window.app.stop_recording();
        window.settle();
        assert!(!paused());
    }
}
