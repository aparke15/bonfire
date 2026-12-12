//! The Settings screen.

use super::{SaveUiApp, View};
use crate::{
    app_config::{self, AppSettings},
    autostart,
    hub::{HubCommand, LogLevel},
    jobs::Job,
    theme,
    theme_settings::{ThemeChange, Themes},
};
use eframe::egui::{self, RichText};
use savecore::config::{ConfigDocument, CoreConfig};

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
        Self {
            app: app_config::app_settings(&doc),
            doc,
            core,
            backup_root,
            steam_root_override,
            error: None,
        }
    }
}

impl SaveUiApp {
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
                form.app.theme = app_config::app_settings(&form.doc).theme;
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
                Ok(doc) => self.settings_form = Some(SettingsForm::new(doc)),
                Err(error) => {
                    ui.colored_label(
                        colors.bad,
                        format!("Can't open the settings file: {error:#}"),
                    );
                    return;
                }
            }
        }
        ui.heading("Settings");
        ui.add_space(6.0);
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
        if self.theme_settings.building() {
            return;
        }
        ui.separator();
        let form = self.settings_form.as_mut().expect("loaded above");
        ui.label(RichText::new(format!("Saved to {}", form.doc.path())).weak());
        ui.add_space(6.0);
        if let Err(error) = &form.core {
            ui.colored_label(colors.bad, format!("{error}\nThe folder and retention settings are read-only until this is fixed in the file."));
            ui.add_space(6.0);
        }
        let core_ok = form.core.is_ok();
        egui::Grid::new("settings").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            ui.label("Backup folder");
            ui.add_enabled(core_ok, egui::TextEdit::singleline(&mut form.backup_root).hint_text(
                self.core_settings.as_ref().map(|s| s.backup_root.as_str()).unwrap_or("default"),
            ).desired_width(420.0));
            ui.end_row();
            ui.label("Steam folder");
            ui.add_enabled(core_ok, egui::TextEdit::singleline(&mut form.steam_root_override).hint_text("detect automatically").desired_width(420.0));
            ui.end_row();
            match &mut form.core {
                Ok(core) => {
                    let retention = &mut core.retention;
                    ui.label("Keep per game");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut retention.quick).range(0..=500).prefix("quick "));
                        ui.add(egui::DragValue::new(&mut retention.auto).range(0..=500).prefix("auto "));
                        ui.add(egui::DragValue::new(&mut retention.safety).range(0..=500).prefix("safety "));
                        ui.label(RichText::new("(0 keeps all; manual, labeled and filed snapshots are never removed)").weak());
                    });
                    ui.end_row();
                    ui.label("Trash");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut retention.trash_days).range(0..=3650).prefix("keep deleted snapshots ").suffix(" days"));
                        ui.label(RichText::new("(0 keeps them until you empty the trash)").weak());
                    });
                    ui.end_row();
                }
                Err(_) => {
                    ui.label("Keep per game");
                    ui.label(RichText::new("unavailable (see the error above)").weak());
                    ui.end_row();
                }
            }
            ui.label("Hotkeys");
            ui.horizontal(|ui| {
                ui.checkbox(&mut form.app.hotkeys_enabled, "on");
                ui.label("quicksave");
                ui.add(egui::TextEdit::singleline(&mut form.app.quicksave_key).desired_width(90.0));
                ui.label("quickload");
                ui.add(egui::TextEdit::singleline(&mut form.app.quickload_key).desired_width(90.0));
            });
            ui.end_row();
            ui.label("");
            ui.label(RichText::new("Examples: F5, Ctrl+F9, Alt+Shift+KeyQ. On Wayland desktops with a shortcut portal, you may also need to confirm or bind them in the desktop's settings.").weak());
            ui.end_row();
            ui.label("Notifications");
            ui.vertical(|ui| {
                ui.checkbox(&mut form.app.notifications, "after quicksave and quickload");
                ui.checkbox(&mut form.app.sounds, "play a sound too (fullscreen games hide notifications)");
            });
            ui.end_row();
            ui.label("Window");
            ui.vertical(|ui| {
                ui.checkbox(&mut form.app.close_to_tray, "closing keeps the app running in the tray");
                ui.checkbox(&mut form.app.start_minimized, "start in the tray");
                ui.checkbox(&mut form.app.start_on_login, "start when I log in");
            });
            ui.end_row();
        });
        if let Some(error) = &form.error {
            ui.colored_label(colors.bad, error);
        }
        ui.add_space(8.0);
        let mut save = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            save = ui.button("Save").clicked();
            cancel = ui.button("Cancel").clicked();
        });
        if cancel {
            self.settings_form = None;
            self.view = View::Game;
        } else if save {
            self.save_settings_form();
        }
    }

    fn save_settings_form(&mut self) {
        let Some(form) = self.settings_form.as_mut() else {
            return;
        };
        let before = self.deps.hub.settings.lock().unwrap().clone();
        let settings = form.app.clone();
        // The core sections are only written when they could be read.
        // Writing them also moves an older `[app].steam_ids` to
        // `[steam_ids]`.
        let core = form.core.as_ref().ok().map(|core| {
            let path = |text: &str| Some(text.trim().to_string()).filter(|text| !text.is_empty());
            let mut core = core.clone();
            core.paths.backup_root = path(&form.backup_root);
            core.paths.steam_root_override = path(&form.steam_root_override);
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
                self.settings_form = None;
                self.view = View::Game;
                self.deps.hub.log(LogLevel::Info, "Settings saved");
                self.jobs.spawn(Job::Refresh);
            }
            Err(error) => form.error = Some(format!("{error:#}")),
        }
    }
}
