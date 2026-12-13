//! The game and folder navigator.

use super::{FolderView, GameTab, SaveUiApp, View, dialogs::Dialog, settings::CloseTarget};
use crate::{
    hub::{AutoStatus, KEYS_HIDDEN_HELP},
    icons::{self, Icon, IconButton, Tone},
    jobs::Job,
    theme,
};
use eframe::egui::{self, AtomExt as _, RichText};
use savecore::{
    locations,
    types::{ListFoldersResult, LocationInfo},
};

impl SaveUiApp {
    pub(super) fn navigator(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("navigator_footer")
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.navigator_footer(ui));

        ui.heading(crate::APP_NAME);
        ui.separator();
        ui.strong("Games");
        if self.games.is_empty() {
            ui.label("No supported games found in your Steam libraries.");
            ui.weak(crate::APP_TAGLINE);
            return;
        }

        let show_folders = self.view == View::Game && self.selected_game().is_some();
        let height = ui.available_height();
        egui::ScrollArea::vertical()
            .id_salt("game_list")
            .max_height(if show_folders { height * 0.5 } else { height })
            .show(ui, |ui| self.game_list(ui));
        if show_folders {
            ui.separator();
            self.folder_navigator(ui);
        }
    }

    fn navigator_footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.jobs.busy(), IconButton::new(Icon::Refresh, "Refresh"))
                .clicked()
            {
                self.jobs.spawn(Job::Refresh);
            }
            let (label, tooltip) = if self.view == View::Settings {
                ("Close settings", "Close settings (Esc)")
            } else {
                ("Settings", "Settings (Ctrl+,)")
            };
            if ui
                .add(IconButton::new(Icon::Gear, label).tooltip(tooltip))
                .clicked()
            {
                if self.view == View::Settings {
                    self.request_close_settings(CloseTarget::Game);
                } else {
                    self.open_settings();
                }
            }
        });
    }

    fn game_list(&mut self, ui: &mut egui::Ui) {
        let settings = self.settings();
        let (auto, running, keys_hidden) = {
            let state = self.deps.hub.state.lock().unwrap();
            (
                state.auto.clone(),
                state.running.clone(),
                state.keys_hidden.clone(),
            )
        };
        let mut picked_game = None;
        for game in &self.games {
            let selected = self.selected_game.as_deref() == Some(&game.slug);
            let is_running = running.contains(&game.slug);
            let is_hotkey_target = settings.active_game.as_deref() == Some(&game.slug);
            let auto_status = auto.get(&game.slug);
            let is_watching = matches!(auto_status, Some(AutoStatus::Watching { .. }));
            let keys_blocked = settings.hotkeys_enabled && keys_hidden.contains(&game.slug);
            let mut problems = Vec::new();
            if keys_blocked {
                problems.push(format!(
                    "hotkeys blocked: The game runs as administrator. {KEYS_HIDDEN_HELP}"
                ));
            }
            if let Some(AutoStatus::Failed(reason)) = auto_status {
                problems.push(format!("auto-backup off: {reason}"));
            }
            // `None` is the running dot. The flame is kept for the quick slot marker.
            let badges: [Option<(Option<Icon>, Tone, String)>; 4] = [
                is_running.then(|| {
                    (
                        None,
                        Tone::Good,
                        "RUNNING: Hotkeys act on this game while it's the only one running.".into(),
                    )
                }),
                is_hotkey_target.then(|| (Some(Icon::Check), Tone::Dim, "hotkey target".into())),
                is_watching.then(|| (Some(Icon::Refresh), Tone::Dim, "auto-backup".into())),
                (!problems.is_empty())
                    .then(|| (Some(Icon::Warning), Tone::Warn, problems.join("\n"))),
            ];
            let badge_atoms: egui::Atoms<'_> = badges
                .iter()
                .flatten()
                .map(|(icon, _, _)| {
                    egui::Atom::custom(egui::IdSalt::new(icon), egui::Vec2::splat(icons::SIZE))
                })
                .collect();
            let name_id = egui::IdSalt::new("game_name");
            let name = RichText::new(game.name.replace(['\n', '\r'], " "))
                .strong()
                .atom_id(name_id);
            let row = ui
                .push_id(&game.slug, |ui| {
                    egui::Button::selectable(selected, name)
                        .right_text(badge_atoms)
                        .gap(4.0)
                        .min_size(egui::vec2(
                            ui.available_width(),
                            ui.spacing().interact_size.y,
                        ))
                        .truncate()
                        .atom_ui(ui)
                })
                .inner;
            if let Some(rect) = row.rect(name_id) {
                ui.interact(rect, row.id.with(name_id), egui::Sense::hover())
                    .on_hover_text(&game.name);
            }
            for (icon, tone, tooltip) in badges.into_iter().flatten() {
                if let Some(rect) = row.rect(egui::IdSalt::new(icon)) {
                    match icon {
                        Some(icon) => icons::paint_toned(ui, rect, icon, tone),
                        None => {
                            ui.painter().circle_filled(
                                rect.center(),
                                rect.width() * 0.22,
                                tone.color(&theme::tokens(ui.ctx())),
                            );
                        }
                    }
                    let badge = ui.interact(rect, row.id.with(icon), egui::Sense::hover());
                    badge.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Label, true, &tooltip)
                    });
                    badge.on_hover_text(tooltip);
                }
            }
            if row.clicked() {
                picked_game = Some(game.slug.clone());
            }
        }
        if let Some(slug) = picked_game {
            if self.view == View::Settings {
                self.request_close_settings(CloseTarget::SelectGame(slug));
            } else {
                self.select_game(slug);
            }
        }
    }

    fn folder_navigator(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Folders");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        IconButton::new(Icon::FolderPlus, "New folder")
                            .tooltip("New folder (Ctrl+Shift+N)"),
                    )
                    .clicked()
                {
                    self.open_folder_dialog(Dialog::name(None));
                }
            });
        });
        let mut rows = folder_rows(
            self.folders.as_ref(),
            self.snapshots.len(),
            self.trash.len(),
        );
        // Trash comes last, after the locations.
        let trash = rows.pop();
        let locations = location_rows(&locations::summarize(&self.snapshots));
        egui::ScrollArea::vertical()
            .id_salt(("folder_list", self.selected_game.as_deref()))
            .show(ui, |ui| {
                for (view, count) in rows {
                    self.folder_row(ui, view, count);
                }
                if !locations.is_empty() {
                    ui.add_space(4.0);
                    ui.strong("Locations");
                    for (view, count) in locations {
                        self.folder_row(ui, view, count);
                    }
                    ui.add_space(4.0);
                }
                if let Some((view, count)) = trash {
                    self.folder_row(ui, view, count);
                }
            });
    }

    fn folder_row(&mut self, ui: &mut egui::Ui, view: FolderView, count: usize) {
        let selected = self.tab == GameTab::Snapshots && self.folder_view == view;
        let name = match &view {
            FolderView::All => "All snapshots",
            FolderView::Unfiled => "Unfiled",
            FolderView::Folder(name) | FolderView::Location(name) => name,
            FolderView::Trash => "Trash",
        };
        let button = match &view {
            FolderView::Folder(_) => {
                egui::Button::selectable(selected, (icons::atom(Icon::Folder), name))
            }
            FolderView::Trash => {
                egui::Button::selectable(selected, (icons::atom(Icon::Trash), name))
            }
            _ => egui::Button::selectable(selected, name),
        };
        let response = ui
            .push_id(&view, |ui| {
                ui.add(
                    button
                        .right_text(RichText::new(count.to_string()).weak())
                        .min_size(egui::vec2(
                            ui.available_width(),
                            ui.spacing().interact_size.y,
                        ))
                        .truncate(),
                )
            })
            .inner;
        let clicked = response.clicked();
        match &view {
            FolderView::Folder(name) => {
                let response = response
                    .accessible_name(format!("Folder {name}, {count} snapshots"))
                    .on_hover_text(name);
                response.context_menu(|ui| self.folder_menu(ui, name));
            }
            FolderView::Location(name) => {
                let unit = if count == 1 { "snapshot" } else { "snapshots" };
                let response = response
                    .accessible_name(format!("Location {name}, {count} {unit}"))
                    .on_hover_text(name);
                response.context_menu(|ui| {
                    if ui.button("Rename…").clicked() {
                        ui.close();
                        self.open_rename_location(name.clone());
                    }
                });
            }
            _ => {}
        }
        if clicked {
            self.select_folder_view(view);
        }
    }

    pub(super) fn select_folder_view(&mut self, view: FolderView) {
        self.tab = GameTab::Snapshots;
        if self.folder_view != view {
            self.folder_view = view;
        }
    }

    fn folder_menu(&mut self, ui: &mut egui::Ui, name: &str) {
        if ui.button("Rename…").clicked() {
            ui.close();
            self.open_folder_dialog(Dialog::name(Some(name.into())));
        }
        if ui.button("Remove…").clicked() {
            ui.close();
            self.open_folder_dialog(Dialog::remove(name.into()));
        }
    }
}

/// The navigator's Locations section: each location in use with its count,
/// in the core's order (first used first).
fn location_rows(locations: &[LocationInfo]) -> Vec<(FolderView, usize)> {
    locations
        .iter()
        .map(|location| {
            (
                FolderView::Location(location.name.clone()),
                location.snapshot_count,
            )
        })
        .collect()
}

fn folder_rows(
    folders: Option<&ListFoldersResult>,
    all: usize,
    trash: usize,
) -> Vec<(FolderView, usize)> {
    let mut rows = vec![
        (FolderView::All, all),
        (
            FolderView::Unfiled,
            folders.map_or(0, |folders| folders.unfiled_count),
        ),
    ];
    if let Some(folders) = folders {
        rows.extend(folders.folders.iter().map(|folder| {
            (
                FolderView::Folder(folder.name.clone()),
                folder.snapshot_count,
            )
        }));
    }
    rows.push((FolderView::Trash, trash));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::types::FolderInfo;

    #[test]
    fn folder_rows_keep_core_order_and_counts_and_distinguish_named_folders_from_views() {
        let folders = ListFoldersResult {
            game_slug: "ds3".into(),
            folders: vec![
                FolderInfo {
                    name: "Trash".into(),
                    snapshot_count: 2,
                },
                FolderInfo {
                    name: "Bosses".into(),
                    snapshot_count: 0,
                },
            ],
            unfiled_count: 5,
        };
        assert_eq!(
            folder_rows(Some(&folders), 7, 3),
            [
                (FolderView::All, 7),
                (FolderView::Unfiled, 5),
                (FolderView::Folder("Trash".into()), 2),
                (FolderView::Folder("Bosses".into()), 0),
                (FolderView::Trash, 3),
            ]
        );
    }

    #[test]
    fn location_rows_name_each_location_in_use_with_its_count() {
        assert!(location_rows(&[]).is_empty(), "hidden when none is in use");
        let rows = location_rows(&[
            LocationInfo {
                name: "Stormhill".into(),
                snapshot_count: 5,
            },
            LocationInfo {
                name: "Altus Plateau".into(),
                snapshot_count: 2,
            },
        ]);
        assert_eq!(
            rows,
            [
                (FolderView::Location("Stormhill".into()), 5),
                (FolderView::Location("Altus Plateau".into()), 2),
            ]
        );
    }

    #[test]
    fn built_in_views_are_visible_before_folders_load() {
        assert_eq!(
            folder_rows(None, 0, 0),
            [
                (FolderView::All, 0),
                (FolderView::Unfiled, 0),
                (FolderView::Trash, 0),
            ]
        );
    }
}
