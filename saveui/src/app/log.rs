//! The status bar and Activity drawer. Errors from the log surface as
//! persistent error toasts in `toasts.rs`.

use super::SaveUiApp;
use crate::{
    file_manager,
    hub::{Hub, LogEntry, LogLevel},
    icons::{self, Icon, Tone},
    theme,
};
use eframe::egui::{self, RichText};

impl SaveUiApp {
    pub(super) fn log_error(&mut self, error: impl Into<String>) {
        self.deps.hub.log(LogLevel::Error, error);
        self.sync_hub_error();
    }

    pub(super) fn bottom_panels(&mut self, root: &mut egui::Ui) {
        if activity_shortcut(root.ctx()) {
            self.activity_open = !self.activity_open;
        }

        let settings = self.settings();
        let target = self.deps.hub.hotkey_target(settings.active_game.as_deref());
        let (busy, latest, unread, error, resting) = {
            let mut state = self.deps.hub.state.lock().unwrap();
            if state.log.take_first_error() {
                self.activity_open = true;
            }
            (
                state.busy || self.jobs.busy(),
                state.log.entries.last().cloned(),
                state.log.unread_warnings,
                state.log.pending_error.clone(),
                // With no game running the hotkeys are off.
                state.running.is_empty(),
            )
        };
        self.toasts.sync_hub_error(error);

        let colors = theme::tokens(root.ctx());
        let hotkeys = self.deps.hotkeys.borrow();
        let (keys, warn) = if !settings.hotkeys_enabled {
            ("Hotkeys off".into(), true)
        } else {
            let none = if resting {
                "waiting for a game"
            } else {
                "No target"
            };
            let (name, blocked) = target
                .as_ref()
                .map_or((none, false), |(name, blocked)| (name.as_str(), *blocked));
            let issue = if blocked {
                " · blocked"
            } else if !hotkeys.fully_registered() {
                " · unregistered"
            } else {
                ""
            };
            // "F5 · F9 for Elden Ring", "F5 · F9 · waiting for a game" or
            // "F5 · F9 · No target".
            let to = if target.is_some() { "for" } else { "·" };
            let quitout = settings.quitout_key.trim();
            let quitout = if quitout.is_empty() {
                String::new()
            } else {
                format!(" · {quitout}")
            };
            (
                format!(
                    "{} · {}{quitout} {to} {name}{issue}",
                    settings.quicksave_key, settings.quickload_key
                ),
                target.is_none() && !resting || !issue.is_empty(),
            )
        };
        let hotkey_details = hotkey_tooltip(
            &hotkeys.details(),
            settings.hotkeys_enabled,
            resting,
            target.as_ref().map(|(name, _)| name.as_str()),
        );
        drop(hotkeys);
        let (key_color, border_color) = if warn {
            (colors.warn, colors.warn)
        } else {
            (colors.body, colors.line)
        };
        let (result, result_color) = match latest {
            Some(entry) => (
                format!("{}  {}", entry.time, entry.text.replace(['\n', '\r'], " ")),
                level_color(entry.level, &colors),
            ),
            None => ("Loading games".into(), colors.dim),
        };

        egui::Panel::bottom("status_bar")
            .exact_size(24.0)
            .show(root, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let chevron = if self.activity_open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronUp
                    };
                    if ui
                        .add(
                            egui::Button::new(("Activity", icons::atom(chevron)))
                                .small()
                                .selected(self.activity_open),
                        )
                        .on_hover_text("Toggle Activity (Ctrl+`)")
                        .clicked()
                    {
                        self.activity_open = !self.activity_open;
                    }
                    if unread > 0 {
                        // Right to left: the count, then the glyph before it.
                        ui.scope(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            let count = ui.colored_label(colors.warn, unread.to_string());
                            let (rect, glyph) = ui
                                .allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
                            icons::paint_toned(ui, rect, Icon::Warning, Tone::Warn);
                            count
                                .union(glyph)
                                .on_hover_text(format!("Unread warnings: {unread}"));
                        });
                    }
                    if busy {
                        ui.add(egui::Spinner::new().size(14.0))
                            .on_hover_text("Working");
                    }

                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.scope(|ui| {
                            ui.set_max_width(ui.available_width() * 0.55);
                            egui::Frame::new()
                                .inner_margin(egui::Margin::symmetric(5, 0))
                                .corner_radius(8)
                                .stroke(egui::Stroke::new(1.0, border_color))
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(keys.replace(['\n', '\r'], " "))
                                                .color(key_color),
                                        )
                                        .truncate()
                                        .show_tooltip_when_elided(false),
                                    )
                                    .on_hover_text(hotkey_details);
                                });
                        });
                        ui.add(
                            egui::Label::new(RichText::new(result).color(result_color)).truncate(),
                        );
                    });
                });
            });

        self.activity_drawer(root);
        let bottom_inset = (root.ctx().content_rect().bottom()
            - root.available_rect_before_wrap().bottom())
        .max(0.0);
        self.toasts.set_bottom_inset(bottom_inset);
    }

    fn activity_drawer(&mut self, root: &mut egui::Ui) {
        let hub = &self.deps.hub;
        let filter = &mut self.activity_filter;
        let shown = egui::Panel::bottom("activity_drawer")
            .resizable(true)
            .drag_to_open(false)
            .default_size(160.0)
            .min_size(64.0)
            .max_size(root.available_height() * 0.6)
            .show_collapsible(root, &mut self.activity_open, |ui| {
                let (log, unread) = {
                    let state = hub.state.lock().unwrap();
                    (state.log.entries.clone(), state.log.unread_warnings)
                };
                draw_activity(ui, hub, &log, filter);
                unread
            });
        if self.activity_open
            && matches!(self.activity_filter, None | Some(LogLevel::Warning))
            && let Some(shown) = shown
            && shown.inner > 0
        {
            let mut state = hub.state.lock().unwrap();
            // Warnings that arrived after the drawer's snapshot are still unread.
            state.log.unread_warnings = state.log.unread_warnings.saturating_sub(shown.inner);
            root.ctx().request_repaint();
        }
    }
}

/// The hotkey chip's tooltip: what the keys are, then when they work.
fn hotkey_tooltip(details: &str, enabled: bool, resting: bool, target: Option<&str>) -> String {
    let when = if !enabled {
        return details.to_owned();
    } else if resting {
        "No supported game is running, so other programs get these keys. \
         They become hotkeys when a game starts."
            .to_owned()
    } else if let Some(game) = target {
        if cfg!(windows) {
            format!(
                "They are hotkeys while {game}'s window is in front. \
                 Other programs get them the rest of the time."
            )
        } else {
            format!("They are hotkeys while {game} runs.")
        }
    } else {
        "Several games are running. Turn on Hotkey target for the one to act on.".to_owned()
    };
    format!("{details}\n{when}")
}

fn activity_shortcut(ctx: &egui::Context) -> bool {
    ctx.input_mut(|input| {
        let mut toggle = false;
        input.events.retain(|event| {
            if let egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat,
                modifiers,
            } = event
                && (*key == egui::Key::Backtick || *physical_key == Some(egui::Key::Backtick))
                && modifiers.matches_exact(egui::Modifiers::CTRL)
            {
                toggle ^= !repeat;
                return false;
            }
            true
        });
        toggle
    })
}

fn level_color(level: LogLevel, colors: &theme::Tokens) -> egui::Color32 {
    match level {
        LogLevel::Info => colors.dim,
        LogLevel::Warning => colors.warn,
        LogLevel::Error => colors.bad,
    }
}

fn draw_activity(ui: &mut egui::Ui, hub: &Hub, log: &[LogEntry], filter: &mut Option<LogLevel>) {
    let colors = theme::tokens(ui.ctx());
    ui.horizontal(|ui| {
        ui.strong("Activity");
        egui::ComboBox::from_id_salt("activity_level")
            .selected_text(filter.map_or("All levels", LogLevel::label))
            .show_ui(ui, |ui| {
                ui.selectable_value(filter, None, "All levels");
                for level in [LogLevel::Info, LogLevel::Warning, LogLevel::Error] {
                    ui.selectable_value(filter, Some(level), level.label());
                }
            });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let log_file = savecore::Environment::from_process()
                .data_dir
                .map(|dir| dir.join(crate::LOG_FILE_NAME));
            if let Some(path) = log_file
                && ui
                    .small_button("Show log file")
                    .on_hover_text(path.as_str())
                    .clicked()
            {
                file_manager::show_item_in_background(hub.clone(), path);
            }
            if ui
                .small_button("Copy all")
                .on_hover_text("Copy all activity, including entries hidden by the level filter")
                .clicked()
            {
                ui.ctx().copy_text(log_text(log));
            }
        });
    });
    egui::ScrollArea::vertical()
        .id_salt(("activity_log", filter.map(LogLevel::label)))
        .stick_to_bottom(true)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // One label for the whole log, so a drag selects across
            // lines and Ctrl+C copies them.
            let mut job = egui::text::LayoutJob::default();
            let font = egui::TextStyle::Body.resolve(ui.style());
            for (i, entry) in log
                .iter()
                .filter(|entry| filter.is_none_or(|level| entry.level == level))
                .enumerate()
            {
                let color = match entry.level {
                    LogLevel::Info => ui.visuals().text_color(),
                    level => level_color(level, &colors),
                };
                let newline = if i == 0 { "" } else { "\n" };
                job.append(
                    &format!("{newline}{}  {}", entry.time, entry.text),
                    0.0,
                    egui::TextFormat::simple(font.clone(), color),
                );
            }
            job.wrap.max_width = ui.available_width();
            ui.add(egui::Label::new(job).selectable(true))
                .context_menu(|ui| {
                    if ui.button("Copy all").clicked() {
                        ui.ctx().copy_text(log_text(log));
                        ui.close();
                    }
                });
        });
}

fn log_text(log: &[LogEntry]) -> String {
    log.iter()
        .map(|entry| format!("{}  {}", entry.time, entry.text))
        .collect::<Vec<_>>()
        .join("\n")
}
