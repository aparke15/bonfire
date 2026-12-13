//! Folder, location and trash dialogs and their validation.

use super::{
    FolderView, SaveUiApp, View,
    format::short_snapshot_name,
    toasts::{
        build_delete_toast, build_move_back_message, build_move_toast, build_rename_location_toast,
        build_set_location_toast,
    },
};
use crate::{
    hub::LogLevel,
    jobs::{Job, Organize, Organized, Outcome},
    theme,
};
use chrono::Local;
use eframe::egui::{self, text::CCursorRange};
use savecore::{
    folders::{MAX_NAME_CHARS, normalize_name, same_name},
    locations,
    snapshot::SnapshotKind,
    types::{FolderInfo, LocationInfo, QuickSelection, SnapshotSummary},
};

const SHOW_COUNT_AT: usize = 48;
/// At most this many of the game's locations are suggested under the field.
const MAX_SUGGESTIONS: usize = 8;
/// What the Set location dialog says when a snapshot it sets would still
/// rotate out.
pub(super) const LOCATION_RETENTION_NOTE: &str = "Locations don't protect quick, auto or safety \
snapshots from retention: they still rotate out. Labels and folders keep them.";

pub(super) struct Dialog {
    kind: DialogKind,
    pending: bool,
    error: Option<String>,
}

enum DialogKind {
    Name {
        from: Option<String>,
        draft: String,
        focus_name: bool,
        /// From **Move to ▸ New folder…**: move this snapshot into the folder.
        snapshot: Option<String>,
    },
    Remove(String),
    DeleteForever {
        id: String,
        name: String,
        confirmed: bool,
    },
    EmptyTrash {
        count: usize,
        confirmed: bool,
    },
    /// Set (or, empty, clear) the location of one or more snapshots.
    SetLocation {
        /// `(snapshot_id, location before)`, in table order.
        previous: Vec<(String, Option<String>)>,
        draft: String,
        focus: bool,
        /// Some of them are quick, auto or safety snapshots.
        retention_note: bool,
        /// The game's locations, for suggestions.
        locations: Vec<LocationInfo>,
    },
    /// Rename a location on every snapshot of the game.
    RenameLocation {
        from: String,
        draft: String,
        focus: bool,
        /// The game's locations, to tell a rename from a merge.
        locations: Vec<LocationInfo>,
    },
}

#[derive(Debug)]
enum DialogAction {
    Open(String),
    Submit(Organize),
}

enum DialogResponse {
    Cancel,
    Confirm(DialogAction),
}

#[derive(Debug, PartialEq, Eq)]
enum Message {
    Hint(String),
    Warning(String),
}

impl Message {
    fn show(self, ui: &mut egui::Ui, colors: theme::Tokens) {
        let (text, color) = match self {
            Self::Hint(text) => (text, colors.dim),
            Self::Warning(text) => (text, colors.warn),
        };
        ui.colored_label(color, text);
    }
}

#[derive(Debug)]
struct Validation {
    button: String,
    action: Option<DialogAction>,
    message: Option<Message>,
    counter: Option<Message>,
}

fn validate_name(draft: &str, from: Option<&str>, folders: &[FolderInfo]) -> Validation {
    let draft = draft.trim();
    let count = draft.chars().count();
    let mut validation = Validation {
        button: if from.is_some() { "Rename" } else { "Create" }.into(),
        action: None,
        message: None,
        counter: (count >= SHOW_COUNT_AT).then(|| {
            let counter = format!("{count} / {MAX_NAME_CHARS}");
            if count > MAX_NAME_CHARS {
                Message::Warning(counter)
            } else {
                Message::Hint(counter)
            }
        }),
    };
    if draft.is_empty() {
        return validation;
    }
    let name = match normalize_name(draft) {
        Ok(name) => name,
        Err(error) => {
            if count <= MAX_NAME_CHARS {
                validation.message = Some(Message::Warning(error.to_string()));
            }
            return validation;
        }
    };
    if from == Some(name.as_str()) {
        return validation;
    }

    let existing = folders.iter().find(|folder| {
        same_name(&folder.name, &name) && from.is_none_or(|from| !same_name(&folder.name, from))
    });
    if let Some(folder) = existing {
        let target = &folder.name;
        if from.is_some() {
            let count = folder.snapshot_count;
            let unit = if count == 1 { "snapshot" } else { "snapshots" };
            validation.button = "Merge".into();
            validation.message = Some(Message::Hint(format!(
                "Merges into \"{target}\" ({count} {unit})"
            )));
        } else {
            validation.button = format!("Open \"{target}\"");
            validation.message = Some(Message::Hint(format!("\"{target}\" already exists")));
            validation.action = Some(DialogAction::Open(target.clone()));
            return validation;
        }
    } else if ["All", "Unfiled", "Trash"]
        .iter()
        .any(|view| same_name(view, &name))
    {
        validation.message = Some(Message::Hint(format!("\"{name}\" will show as a folder.")));
    }

    validation.action = Some(DialogAction::Submit(match from {
        Some(from) => Organize::RenameFolder {
            from: from.into(),
            to: name,
        },
        None => Organize::CreateFolder { name },
    }));
    validation
}

/// The game's locations to suggest for `draft`: those containing it, ignoring
/// letter case, leaving out the one it already names exactly.
pub(super) fn location_suggestions<'a>(draft: &str, locations: &'a [LocationInfo]) -> Vec<&'a str> {
    let needle = draft.trim().to_lowercase();
    locations
        .iter()
        .map(|location| location.name.as_str())
        .filter(|name| *name != draft.trim() && name.to_lowercase().contains(&needle))
        .take(MAX_SUGGESTIONS)
        .collect()
}

/// Setting `draft` (trimmed; empty clears) on the snapshots in `previous`.
/// Nothing to do when every one of them already has exactly that value.
fn validate_set_location(draft: &str, previous: &[(String, Option<String>)]) -> Validation {
    let location = locations::normalize(Some(draft));
    let mut validation = Validation {
        button: if location.is_some() {
            "Set location"
        } else {
            "Clear location"
        }
        .into(),
        action: None,
        message: None,
        counter: None,
    };
    let unchanged = previous
        .iter()
        .all(|(_, old)| locations::normalize(old.as_deref()) == location);
    if previous.is_empty() || unchanged {
        return validation;
    }
    validation.action = Some(DialogAction::Submit(Organize::SetLocation {
        changes: previous
            .iter()
            .map(|(id, _)| (id.clone(), location.clone()))
            .collect(),
        previous: previous.to_vec(),
    }));
    validation
}

/// Renaming location `from` to `draft` on every snapshot of the game, or
/// merging it into another location of `locations`.
fn validate_rename_location(draft: &str, from: &str, locations: &[LocationInfo]) -> Validation {
    let mut validation = Validation {
        button: "Rename".into(),
        action: None,
        message: None,
        counter: None,
    };
    let Some(name) = locations::normalize(Some(draft)) else {
        return validation;
    };
    if name == from {
        return validation;
    }
    if let Some(existing) = locations.iter().find(|location| {
        locations::same_name(&location.name, &name) && !locations::same_name(&location.name, from)
    }) {
        let count = existing.snapshot_count;
        let unit = if count == 1 { "snapshot" } else { "snapshots" };
        validation.button = "Merge".into();
        validation.message = Some(Message::Hint(format!(
            "Merges into \"{}\" ({count} {unit})",
            existing.name
        )));
    }
    validation.action = Some(DialogAction::Submit(Organize::RenameLocation {
        from: from.to_owned(),
        to: name,
        undo: false,
    }));
    validation
}

/// Some of `snapshots` are quick, auto or safety snapshots, which retention
/// removes in time unless they are labelled or filed: a location doesn't
/// keep them.
fn any_rotates_out(snapshots: &[&SnapshotSummary]) -> bool {
    snapshots.iter().any(|snapshot| {
        matches!(
            snapshot.kind,
            Some(SnapshotKind::Quick | SnapshotKind::Auto | SnapshotKind::Safety)
        )
    })
}

/// The value the Set location field starts with: the snapshots' shared
/// location, or empty when they differ.
fn shared_location(previous: &[(String, Option<String>)]) -> String {
    let mut values = previous
        .iter()
        .map(|(_, location)| locations::normalize(location.as_deref()));
    let first = values.next().flatten();
    if values.all(|value| value == first) {
        first.unwrap_or_default()
    } else {
        String::new()
    }
}

/// Draws a one-line name field that starts focused (with its text selected
/// when `select_all`). Returns whether it changed.
fn name_field(
    ui: &mut egui::Ui,
    label: &str,
    salt: &str,
    draft: &mut String,
    focus: &mut bool,
    select_all: bool,
    enabled: bool,
) -> bool {
    let label = ui.label(label);
    let edit = ui
        .add_enabled_ui(enabled, |ui| {
            egui::TextEdit::singleline(draft)
                .id_salt(salt)
                .desired_width(f32::INFINITY)
                .return_key(None)
                .show(ui)
        })
        .inner;
    let response = edit.response.response.labelled_by(label.id);
    if *focus && !ui.is_sizing_pass() {
        response.request_focus();
        if select_all {
            let mut state = edit.state;
            state
                .cursor
                .set_char_range(Some(CCursorRange::select_all_str(draft)));
            state.store(ui.ctx(), response.id);
        }
        *focus = false;
    }
    response.changed()
}

/// A new folder's name for moving snapshot `id` into it. An existing folder
/// isn't opened: the snapshot moves there.
fn validate_move(draft: &str, id: &str, folders: &[FolderInfo]) -> Validation {
    let mut validation = validate_name(draft, None, folders);
    let into = |folder| {
        DialogAction::Submit(Organize::Move {
            id: id.to_owned(),
            folder: Some(folder),
        })
    };
    validation.action = match validation.action {
        Some(DialogAction::Open(folder)) => {
            validation.button = format!("Move to \"{folder}\"");
            Some(into(folder))
        }
        Some(DialogAction::Submit(Organize::CreateFolder { name })) => Some(into(name)),
        other => other,
    };
    validation
}

impl Dialog {
    pub(super) fn name(from: Option<String>) -> Self {
        let draft = from.clone().unwrap_or_default();
        Self::new(DialogKind::Name {
            from,
            draft,
            focus_name: true,
            snapshot: None,
        })
    }

    /// A new folder that snapshot `id` moves into.
    pub(super) fn new_folder_for(id: String) -> Self {
        Self::new(DialogKind::Name {
            from: None,
            draft: String::new(),
            focus_name: true,
            snapshot: Some(id),
        })
    }

    /// Confirm permanently deleting one trashed snapshot.
    pub(super) fn delete_forever(id: String, name: String) -> Self {
        Self::new(DialogKind::DeleteForever {
            id,
            name,
            confirmed: false,
        })
    }

    /// Confirm permanently emptying a game's entire Trash.
    pub(super) fn empty_trash(count: usize) -> Self {
        Self::new(DialogKind::EmptyTrash {
            count,
            confirmed: false,
        })
    }

    /// Whether this dialog is waiting for `action` to finish.
    fn waits_for(&self, action: &Organize) -> bool {
        if !self.pending {
            return false;
        }
        match (&self.kind, action) {
            (
                DialogKind::Name {
                    snapshot: Some(snapshot),
                    ..
                },
                Organize::Move { id, .. },
            ) => snapshot == id,
            (DialogKind::Name { snapshot: None, .. } | DialogKind::Remove(_), action) => {
                action.changes_folders()
            }
            (DialogKind::DeleteForever { id, .. }, Organize::DeleteForever { ids: Some(ids) }) => {
                ids.as_slice() == [id.as_str()]
            }
            (DialogKind::EmptyTrash { .. }, Organize::DeleteForever { ids: None }) => true,
            (
                DialogKind::SetLocation { previous, .. },
                Organize::SetLocation {
                    changes,
                    previous: undo,
                },
            ) => {
                !undo.is_empty()
                    && changes.len() == previous.len()
                    && changes
                        .iter()
                        .zip(previous)
                        .all(|((change, _), (id, _))| change == id)
            }
            (
                DialogKind::RenameLocation { from, .. },
                Organize::RenameLocation {
                    from: renamed,
                    undo: false,
                    ..
                },
            ) => from == renamed,
            _ => false,
        }
    }

    /// Set the location of the snapshots in `previous` (`(id, location
    /// before)`), suggesting the game's `locations`.
    pub(super) fn set_location(
        previous: Vec<(String, Option<String>)>,
        retention_note: bool,
        locations: Vec<LocationInfo>,
    ) -> Self {
        Self::new(DialogKind::SetLocation {
            draft: shared_location(&previous),
            previous,
            focus: true,
            retention_note,
            locations,
        })
    }

    /// Rename location `from` across the game.
    pub(super) fn rename_location(from: String, locations: Vec<LocationInfo>) -> Self {
        Self::new(DialogKind::RenameLocation {
            draft: from.clone(),
            from,
            focus: true,
            locations,
        })
    }

    pub(super) fn remove(name: String) -> Self {
        Self::new(DialogKind::Remove(name))
    }

    fn new(kind: DialogKind) -> Self {
        Self {
            kind,
            pending: false,
            error: None,
        }
    }

    fn show(&mut self, ctx: &egui::Context, folders: &[FolderInfo]) -> Option<DialogResponse> {
        let colors = theme::tokens(ctx);
        let modal = egui::Modal::new(egui::Id::unique("folder_dialog")).show(ctx, |ui| {
            ui.set_width(360.0);
            let (button, action, allow_enter, destructive) = match &mut self.kind {
                DialogKind::Name {
                    from,
                    draft,
                    focus_name,
                    snapshot,
                } => {
                    ui.heading(if from.is_some() {
                        "Rename folder"
                    } else if snapshot.is_some() {
                        "New folder for 1 snapshot"
                    } else {
                        "New folder"
                    });
                    ui.add_space(6.0);
                    if name_field(
                        ui,
                        "Folder name",
                        "folder_name",
                        draft,
                        focus_name,
                        from.is_some(),
                        !self.pending,
                    ) {
                        self.error = None;
                    }
                    let validation = match snapshot {
                        Some(id) => validate_move(draft, id, folders),
                        None => validate_name(draft, from.as_deref(), folders),
                    };
                    if let Some(message) = validation.message {
                        message.show(ui, colors);
                    }
                    if let Some(counter) = validation.counter {
                        counter.show(ui, colors);
                    }
                    (validation.button, validation.action, true, false)
                }
                DialogKind::Remove(name) => {
                    ui.heading(format!("Remove \"{name}\"?"));
                    let count = folders
                        .iter()
                        .find(|folder| same_name(&folder.name, name))
                        .map_or(0, |folder| folder.snapshot_count);
                    ui.label(match count {
                        0 => "This folder is empty.".into(),
                        1 => "Its 1 snapshot stays, unfiled.".into(),
                        _ => format!("Its {count} snapshots stay, unfiled."),
                    });
                    (
                        "Remove".into(),
                        Some(DialogAction::Submit(Organize::RemoveFolder {
                            name: name.clone(),
                        })),
                        true,
                        false,
                    )
                }
                DialogKind::DeleteForever {
                    id,
                    name,
                    confirmed,
                } => {
                    ui.heading("Delete snapshot for good?");
                    ui.label(egui::RichText::new(name.as_str()).color(colors.dim));
                    ui.add_space(4.0);
                    ui.label("This permanently removes the snapshot from disk.");
                    ui.add_space(4.0);
                    ui.add_enabled(
                        !self.pending,
                        egui::Checkbox::new(confirmed, "I understand this can't be undone"),
                    );
                    (
                        "Delete for good".into(),
                        confirmed.then(|| {
                            DialogAction::Submit(Organize::DeleteForever {
                                ids: Some(vec![id.clone()]),
                            })
                        }),
                        false,
                        true,
                    )
                }
                DialogKind::EmptyTrash { count, confirmed } => {
                    ui.heading("Empty trash?");
                    ui.add_space(4.0);
                    ui.label(match *count {
                        1 => "This permanently removes 1 snapshot from the trash.".into(),
                        n => format!("This permanently removes {n} snapshots from the trash."),
                    });
                    ui.add_space(4.0);
                    ui.add_enabled(
                        !self.pending,
                        egui::Checkbox::new(confirmed, "I understand this can't be undone"),
                    );
                    (
                        "Empty trash".into(),
                        confirmed
                            .then(|| DialogAction::Submit(Organize::DeleteForever { ids: None })),
                        false,
                        true,
                    )
                }
                DialogKind::SetLocation {
                    previous,
                    draft,
                    focus,
                    retention_note,
                    locations,
                } => {
                    ui.heading(match previous.len() {
                        1 => "Set location".to_owned(),
                        n => format!("Set location for {n} snapshots"),
                    });
                    ui.add_space(6.0);
                    let select_all = !draft.is_empty();
                    if name_field(
                        ui,
                        "Location",
                        "location_name",
                        draft,
                        focus,
                        select_all,
                        !self.pending,
                    ) {
                        self.error = None;
                    }
                    ui.label(
                        egui::RichText::new("Leave it empty to clear the location.")
                            .small()
                            .color(colors.dim),
                    );
                    let suggestions = location_suggestions(draft, locations);
                    if !suggestions.is_empty() {
                        ui.add_space(4.0);
                        ui.add_enabled_ui(!self.pending, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for name in suggestions {
                                    if ui
                                        .small_button(name)
                                        .on_hover_text(format!("Use \"{name}\""))
                                        .clicked()
                                    {
                                        *draft = name.to_owned();
                                        *focus = true;
                                        self.error = None;
                                    }
                                }
                            });
                        });
                    }
                    if *retention_note {
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(LOCATION_RETENTION_NOTE).color(colors.dim),
                            )
                            .wrap(),
                        );
                    }
                    let validation = validate_set_location(draft, previous);
                    (validation.button, validation.action, true, false)
                }
                DialogKind::RenameLocation {
                    from,
                    draft,
                    focus,
                    locations,
                } => {
                    ui.heading("Rename location");
                    ui.add_space(6.0);
                    if name_field(
                        ui,
                        "Location name",
                        "location_rename",
                        draft,
                        focus,
                        true,
                        !self.pending,
                    ) {
                        self.error = None;
                    }
                    let validation = validate_rename_location(draft, from, locations);
                    match validation.message {
                        Some(message) => message.show(ui, colors),
                        None => {
                            ui.label(
                                egui::RichText::new(
                                    "Renames it on every snapshot of this game, Trash included.",
                                )
                                .small()
                                .color(colors.dim),
                            );
                        }
                    }
                    (validation.button, validation.action, true, false)
                }
            };
            if let Some(error) = &self.error {
                ui.colored_label(colors.bad, error);
            }
            ui.add_space(6.0);
            let (cancel, confirm) = ui
                .horizontal_wrapped(|ui| {
                    let cancel = ui
                        .add_enabled(!self.pending, egui::Button::new("Cancel"))
                        .clicked();
                    let confirm_enabled = !self.pending && action.is_some();
                    let button_text = if destructive && confirm_enabled {
                        egui::RichText::new(button).color(colors.bad)
                    } else {
                        egui::RichText::new(button)
                    };
                    let confirm = ui
                        .add_enabled(confirm_enabled, egui::Button::new(button_text))
                        .clicked();
                    if self.pending {
                        ui.spinner();
                    }
                    (cancel, confirm)
                })
                .inner;
            let enter =
                ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            if cancel {
                Some(DialogResponse::Cancel)
            } else if !self.pending && (confirm || (allow_enter && enter)) {
                action.map(DialogResponse::Confirm)
            } else {
                None
            }
        });
        if modal.should_close() && !self.pending {
            Some(DialogResponse::Cancel)
        } else {
            modal.inner
        }
    }
}

impl SaveUiApp {
    pub(super) fn folder_shortcut(&mut self, ctx: &egui::Context) {
        if self.view == View::Game
            && !self.modal_open()
            && self.selected_game().is_some()
            && !ctx.text_edit_focused()
            && !egui::Popup::is_any_open(ctx)
            && ctx.input_mut(|input| {
                input.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::N)
            })
        {
            self.open_folder_dialog(Dialog::name(None));
        }
    }

    pub(super) fn open_folder_dialog(&mut self, dialog: Dialog) {
        if !self.modal_open() {
            self.dialog = Some(dialog);
        }
    }

    /// Asks for the location of snapshots `ids` (a multi-selection sets them
    /// all), suggesting the game's locations.
    pub(super) fn open_set_location(&mut self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        let selected: Vec<&SnapshotSummary> = ids
            .iter()
            .filter_map(|id| self.snapshots.iter().find(|snapshot| &snapshot.id == id))
            .collect();
        let previous = ids
            .iter()
            .map(|id| {
                let location = selected
                    .iter()
                    .find(|snapshot| &snapshot.id == id)
                    .and_then(|snapshot| snapshot.location.clone());
                (id.clone(), location)
            })
            .collect();
        let retention_note = any_rotates_out(&selected);
        self.open_folder_dialog(Dialog::set_location(
            previous,
            retention_note,
            locations::summarize(&self.snapshots),
        ));
    }

    /// Asks for a new name for location `name`.
    pub(super) fn open_rename_location(&mut self, name: String) {
        let locations = locations::summarize(&self.snapshots);
        self.open_folder_dialog(Dialog::rename_location(name, locations));
    }

    pub(super) fn show_folder_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let folders = self
            .folders
            .as_ref()
            .map_or(&[][..], |folders| folders.folders.as_slice());
        match dialog.show(ctx, folders) {
            Some(DialogResponse::Cancel) => self.dialog = None,
            Some(DialogResponse::Confirm(DialogAction::Open(name))) => {
                self.dialog = None;
                self.select_folder_view(FolderView::Folder(name));
            }
            Some(DialogResponse::Confirm(DialogAction::Submit(action))) => {
                if let Some(game) = self.selected_game.clone() {
                    dialog.pending = true;
                    dialog.error = None;
                    if let Organize::Move { id, .. } = &action {
                        self.remember_move(id);
                    }
                    self.jobs.spawn(Job::Organize { game, action });
                }
            }
            None => {}
        }
    }

    pub(super) fn finish_organize(
        &mut self,
        game: &str,
        action: &Organize,
        result: Outcome<Organized>,
    ) {
        let same_game = self.selected_game.as_deref() == Some(game);
        let message = match result {
            Ok(Organized::Folder {
                selected_folder,
                message,
            }) => {
                if same_game {
                    self.dialog = None;
                    self.select_folder_view(
                        selected_folder.map_or(FolderView::All, FolderView::Folder),
                    );
                }
                self.toasts.push_info(message.clone());
                message
            }
            Ok(Organized::Moved {
                ids,
                folder,
                message,
            }) => {
                if same_game
                    && self
                        .dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.waits_for(action))
                {
                    self.dialog = None;
                }
                let previous = self.toasts.take_pending_moves(&ids);
                if let Some(details) = &mut self.details
                    && ids.iter().any(|id| id == &details.snapshot.id)
                {
                    details.snapshot.folder = folder.clone();
                }
                self.toasts
                    .push_undo(build_move_toast(game, previous, folder.as_deref()));
                message
            }
            Ok(Organized::MovedBack {
                moves,
                uniform_folder,
                message,
            }) => {
                if let Some(details) = &mut self.details
                    && let Some((_, folder)) =
                        moves.iter().find(|(id, _)| id == &details.snapshot.id)
                {
                    details.snapshot.folder = folder.clone();
                }
                let uniform = uniform_folder.as_ref().map(|folder| folder.as_deref());
                self.toasts
                    .push_info(build_move_back_message(moves.len(), uniform));
                message
            }
            Ok(Organized::Deleted {
                ids,
                deleted_quick_slot,
                quick_after,
                message,
            }) => {
                if let Some(id) = &deleted_quick_slot {
                    self.trash_state.mark_deleted_quick_slot(id);
                }
                let today = Local::now().date_naive();
                let spec = build_delete_toast(
                    game,
                    ids,
                    deleted_quick_slot,
                    quick_after.as_ref(),
                    &self.snapshots,
                    today,
                );
                if same_game && let Some(quick) = quick_after {
                    self.quick = Some(quick);
                }
                self.toasts.push_undo(spec);
                message
            }
            Ok(Organized::RestoredFromTrash {
                restored,
                restore_quick_slot,
                message,
            }) => {
                self.trash_state
                    .clear_ids(restored.iter().map(|snapshot| snapshot.id.as_str()));
                let count = restored.len();
                if let Some(quick_id) = restore_quick_slot {
                    let today = Local::now().date_naive();
                    let restored_name = restored
                        .iter()
                        .find(|snapshot| snapshot.id == quick_id)
                        .map(|snapshot| short_snapshot_name(snapshot, today));
                    let selection = QuickSelection::Snapshot(quick_id.clone());
                    if self.quick_change.start(game, selection.clone()) {
                        self.toasts.expect_quick_slot_restore(
                            game,
                            &quick_id,
                            count,
                            restored_name,
                        );
                        self.jobs.spawn(Job::SelectQuick {
                            game: game.to_owned(),
                            selection,
                        });
                    } else {
                        self.deps.hub.log(
                            LogLevel::Warning,
                            "Wait for the current quick slot change to finish",
                        );
                        self.toasts.push_info(match count {
                            1 => "Restored from Trash".to_owned(),
                            n => format!("Restored {n} snapshots from Trash"),
                        });
                    }
                } else {
                    self.toasts.push_info(match count {
                        1 => "Restored from Trash".to_owned(),
                        n => format!("Restored {n} snapshots from Trash"),
                    });
                }
                message
            }
            Ok(Organized::LocationSet {
                ids,
                changes,
                previous,
                message,
            }) => {
                if same_game
                    && self
                        .dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.waits_for(action))
                {
                    self.dialog = None;
                }
                // Shown at once; the reload below confirms it.
                if same_game {
                    for (id, location) in &changes {
                        let location = locations::normalize(location.as_deref());
                        if let Some(snapshot) = self.snapshots.iter_mut().find(|s| &s.id == id) {
                            snapshot.location = location.clone();
                        }
                        if let Some(details) = &mut self.details
                            && &details.snapshot.id == id
                        {
                            details.snapshot.location = location;
                        }
                    }
                }
                if previous.is_empty() {
                    self.toasts.push_info(match ids.len() {
                        1 => "Restored the location".to_owned(),
                        n => format!("Restored the locations of {n} snapshots"),
                    });
                } else {
                    let location = changes
                        .first()
                        .and_then(|(_, location)| locations::normalize(location.as_deref()));
                    self.toasts.push_undo(build_set_location_toast(
                        game,
                        previous,
                        location.as_deref(),
                    ));
                }
                message
            }
            Ok(Organized::LocationRenamed {
                from,
                to,
                merged,
                undo,
                message,
            }) => {
                if same_game {
                    if self
                        .dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.waits_for(action))
                    {
                        self.dialog = None;
                    }
                    // The view follows the location to its new name.
                    if let FolderView::Location(shown) = &self.folder_view
                        && locations::same_name(shown, &from)
                    {
                        self.folder_view = FolderView::Location(to.clone());
                    }
                }
                if undo {
                    self.toasts
                        .push_info(format!("Renamed the location back to \"{to}\""));
                } else {
                    self.toasts
                        .push_undo(build_rename_location_toast(game, &from, &to, merged));
                }
                message
            }
            Ok(Organized::Snapshot(message)) => {
                if same_game
                    && self
                        .dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.waits_for(action))
                {
                    self.dialog = None;
                }
                self.toasts.push_info(message.clone());
                message
            }
            Err(error) => {
                if let Organize::Move { id, .. } = action {
                    self.toasts.discard_pending_move(id);
                }
                if let Organize::MoveAll { ids, .. } = action {
                    for id in ids {
                        self.toasts.discard_pending_move(id);
                    }
                }
                if same_game
                    && let Some(dialog) = &mut self.dialog
                    && dialog.waits_for(action)
                {
                    dialog.pending = false;
                    dialog.error = Some(error.clone());
                }
                self.log_error(error);
                return;
            }
        };
        self.deps
            .hub
            .log(LogLevel::Info, format!("{game}: {message}"));
        if same_game {
            self.reload_snapshots();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bosses() -> FolderInfo {
        FolderInfo {
            name: "Bosses".into(),
            snapshot_count: 12,
        }
    }

    #[test]
    fn blank_names_are_disabled_without_a_message() {
        for draft in ["", "  \t "] {
            let validation = validate_name(draft, None, &[]);
            assert_eq!(validation.button, "Create");
            assert!(validation.action.is_none());
            assert_eq!(validation.message, None);
            assert_eq!(validation.counter, None);
        }
    }

    #[test]
    fn invalid_names_show_the_core_error() {
        for draft in ["a/b", r"a\b", "a\u{7}b", ".hidden"] {
            let validation = validate_name(draft, None, &[]);
            assert_eq!(validation.button, "Create");
            assert!(validation.action.is_none());
            assert_eq!(
                validation.message,
                Some(Message::Warning(
                    normalize_name(draft).unwrap_err().to_string()
                ))
            );
        }
    }

    #[test]
    fn the_counter_uses_trimmed_unicode_characters_and_warns_past_the_limit() {
        for (count, counter) in [
            (47, None),
            (48, Some(Message::Hint("48 / 64".into()))),
            (52, Some(Message::Hint("52 / 64".into()))),
            (64, Some(Message::Hint("64 / 64".into()))),
            (65, Some(Message::Warning("65 / 64".into()))),
        ] {
            let name = "é".repeat(count);
            let validation = validate_name(&format!(" {name} "), None, &[]);
            assert_eq!(validation.button, "Create");
            assert_eq!(validation.counter, counter);
            assert_eq!(validation.message, None);
            if count <= 64 {
                assert!(matches!(
                    validation.action,
                    Some(DialogAction::Submit(Organize::CreateFolder { name: submitted })) if submitted == name
                ));
            } else {
                assert!(validation.action.is_none());
            }
        }
    }

    #[test]
    fn duplicate_names_open_the_existing_folder() {
        let validation = validate_name("  bOSSES ", None, &[bosses()]);
        assert_eq!(validation.button, "Open \"Bosses\"");
        assert_eq!(
            validation.message,
            Some(Message::Hint("\"Bosses\" already exists".into()))
        );
        assert!(matches!(validation.action, Some(DialogAction::Open(name)) if name == "Bosses"));
    }

    #[test]
    fn new_folder_for_a_snapshot_moves_it_there() {
        let id = "ds3/20000101T000000.000Z";
        let created = validate_move(" Any% ", id, &[bosses()]);
        assert_eq!(created.button, "Create");
        assert!(matches!(
            created.action,
            Some(DialogAction::Submit(Organize::Move { id: moved, folder: Some(folder) }))
                if moved == id && folder == "Any%"
        ));

        let existing = validate_move("bosses", id, &[bosses()]);
        assert_eq!(existing.button, "Move to \"Bosses\"");
        assert_eq!(
            existing.message,
            Some(Message::Hint("\"Bosses\" already exists".into()))
        );
        assert!(matches!(
            existing.action,
            Some(DialogAction::Submit(Organize::Move { id: moved, folder: Some(folder) }))
                if moved == id && folder == "Bosses"
        ));

        assert!(validate_move("a/b", id, &[]).action.is_none());
        assert!(validate_move("", id, &[]).action.is_none());
    }

    #[test]
    fn a_new_folder_dialog_waits_only_for_its_own_move() {
        let mut dialog = Dialog::new_folder_for("ds3/a".into());
        let mine = Organize::Move {
            id: "ds3/a".into(),
            folder: Some("Bosses".into()),
        };
        let other = Organize::Move {
            id: "ds3/b".into(),
            folder: Some("Bosses".into()),
        };
        assert!(!dialog.waits_for(&mine));
        dialog.pending = true;
        assert!(dialog.waits_for(&mine));
        assert!(!dialog.waits_for(&other));
        assert!(!Dialog::name(None).waits_for(&mine));
    }

    #[test]
    fn view_names_are_allowed_with_a_hint() {
        for view in ["All", "Unfiled", "trash"] {
            let validation = validate_name(view, None, &[]);
            assert_eq!(validation.button, "Create");
            assert_eq!(
                validation.message,
                Some(Message::Hint(format!("\"{view}\" will show as a folder.")))
            );
            assert!(matches!(
                validation.action,
                Some(DialogAction::Submit(Organize::CreateFolder { name })) if name == view
            ));
        }
    }

    #[test]
    fn rename_offers_merge_only_for_a_different_folder() {
        let folders = [bosses()];
        let merge = validate_name("  bosses ", Some("Co-op"), &folders);
        assert_eq!(merge.button, "Merge");
        assert_eq!(
            merge.message,
            Some(Message::Hint(
                "Merges into \"Bosses\" (12 snapshots)".into()
            ))
        );
        assert!(matches!(
            merge.action,
            Some(DialogAction::Submit(Organize::RenameFolder { from, to })) if from == "Co-op" && to == "bosses"
        ));

        let case_only = validate_name("bosses", Some("Bosses"), &folders);
        assert_eq!(case_only.button, "Rename");
        assert_eq!(case_only.message, None);
        assert!(matches!(
            case_only.action,
            Some(DialogAction::Submit(Organize::RenameFolder { from, to })) if from == "Bosses" && to == "bosses"
        ));
        assert!(
            validate_name(" Bosses ", Some("Bosses"), &folders)
                .action
                .is_none()
        );
    }

    fn frame(
        ctx: &egui::Context,
        dialog: &mut Dialog,
        events: Vec<egui::Event>,
    ) -> Option<DialogResponse> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut response = None;
        let mut output = ctx.run_ui(input, |ui| {
            response = dialog.show(ui.ctx(), &[]).or(response.take())
        });
        output.textures_delta.clear();
        response
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn rename_focuses_and_selects_the_name_then_enter_confirms() {
        let ctx = egui::Context::default();
        let mut dialog = Dialog::name(Some("Bosses".into()));
        frame(&ctx, &mut dialog, vec![]);
        frame(&ctx, &mut dialog, vec![]);
        assert!(ctx.text_edit_focused());
        let response = frame(
            &ctx,
            &mut dialog,
            vec![egui::Event::Text("Co-op".into()), key(egui::Key::Enter)],
        );
        assert!(matches!(
            response,
            Some(DialogResponse::Confirm(DialogAction::Submit(Organize::RenameFolder { from, to })))
                if from == "Bosses" && to == "Co-op"
        ));
    }

    #[test]
    fn enter_does_not_confirm_an_empty_name_and_escape_cancels() {
        let ctx = egui::Context::default();
        let mut dialog = Dialog::name(None);
        frame(&ctx, &mut dialog, vec![]);
        frame(&ctx, &mut dialog, vec![]);
        assert!(ctx.text_edit_focused());
        assert!(frame(&ctx, &mut dialog, vec![key(egui::Key::Enter)]).is_none());
        assert!(matches!(
            frame(&ctx, &mut dialog, vec![key(egui::Key::Escape)]),
            Some(DialogResponse::Cancel)
        ));
    }

    #[test]
    fn clicking_the_backdrop_cancels_remove() {
        let ctx = egui::Context::default();
        let mut dialog = Dialog::remove("Co-op".into());
        let pos = egui::pos2(20.0, 20.0);
        let pointer = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&ctx, &mut dialog, vec![]);
        frame(&ctx, &mut dialog, vec![egui::Event::PointerMoved(pos)]);
        frame(&ctx, &mut dialog, vec![pointer(true)]);
        assert!(matches!(
            frame(&ctx, &mut dialog, vec![pointer(false)]),
            Some(DialogResponse::Cancel)
        ));
    }

    #[test]
    fn delete_forever_dialog_waits_for_its_snapshot_and_never_confirms_on_enter() {
        let mut dialog = Dialog::delete_forever("ds3/a".into(), "Quicksave · 12:00".into());
        let mine = Organize::DeleteForever {
            ids: Some(vec!["ds3/a".into()]),
        };
        let other = Organize::DeleteForever {
            ids: Some(vec!["ds3/b".into()]),
        };
        let all = Organize::DeleteForever { ids: None };
        assert!(!dialog.waits_for(&mine));
        dialog.pending = true;
        assert!(dialog.waits_for(&mine));
        assert!(!dialog.waits_for(&other));
        assert!(!dialog.waits_for(&all));

        let ctx = egui::Context::default();
        let mut dialog = Dialog::delete_forever("ds3/a".into(), "Quicksave · 12:00".into());
        frame(&ctx, &mut dialog, vec![]);
        // Enter never confirms, even if the checkbox is ticked.
        assert!(frame(&ctx, &mut dialog, vec![key(egui::Key::Enter)]).is_none());
        if let DialogKind::DeleteForever { confirmed, .. } = &mut dialog.kind {
            *confirmed = true;
        }
        assert!(frame(&ctx, &mut dialog, vec![key(egui::Key::Enter)]).is_none());
        assert!(matches!(
            frame(&ctx, &mut dialog, vec![key(egui::Key::Escape)]),
            Some(DialogResponse::Cancel)
        ));
    }

    #[test]
    fn empty_trash_dialog_waits_for_empty_and_never_confirms_on_enter() {
        let mut dialog = Dialog::empty_trash(3);
        let empty = Organize::DeleteForever { ids: None };
        let single = Organize::DeleteForever {
            ids: Some(vec!["ds3/a".into()]),
        };
        assert!(!dialog.waits_for(&empty));
        dialog.pending = true;
        assert!(dialog.waits_for(&empty));
        assert!(!dialog.waits_for(&single));

        let ctx = egui::Context::default();
        let mut dialog = Dialog::empty_trash(3);
        frame(&ctx, &mut dialog, vec![]);
        assert!(frame(&ctx, &mut dialog, vec![key(egui::Key::Enter)]).is_none());
        if let DialogKind::EmptyTrash { confirmed, .. } = &mut dialog.kind {
            *confirmed = true;
        }
        assert!(frame(&ctx, &mut dialog, vec![key(egui::Key::Enter)]).is_none());
        assert!(matches!(
            frame(&ctx, &mut dialog, vec![key(egui::Key::Escape)]),
            Some(DialogResponse::Cancel)
        ));
    }

    fn located(name: &str, snapshot_count: usize) -> LocationInfo {
        LocationInfo {
            name: name.into(),
            snapshot_count,
        }
    }

    fn previous(values: &[Option<&str>]) -> Vec<(String, Option<String>)> {
        values
            .iter()
            .enumerate()
            .map(|(index, value)| (format!("er/{index}"), value.map(str::to_owned)))
            .collect()
    }

    #[test]
    fn set_location_trims_sets_every_snapshot_and_keeps_the_old_values_for_undo() {
        let before = previous(&[Some("Stormhill"), None]);
        let validation = validate_set_location("  Liurnia ", &before);
        assert_eq!(validation.button, "Set location");
        assert_eq!(validation.message, None);
        let Some(DialogAction::Submit(Organize::SetLocation { changes, previous })) =
            validation.action
        else {
            panic!("expected SetLocation");
        };
        assert_eq!(
            changes,
            [
                ("er/0".to_owned(), Some("Liurnia".to_owned())),
                ("er/1".to_owned(), Some("Liurnia".to_owned())),
            ]
        );
        assert_eq!(previous, before);
    }

    #[test]
    fn an_empty_location_clears_it_and_an_unchanged_one_does_nothing() {
        let cleared = validate_set_location("   ", &previous(&[Some("Stormhill"), None]));
        assert_eq!(cleared.button, "Clear location");
        assert!(matches!(
            cleared.action,
            Some(DialogAction::Submit(Organize::SetLocation { changes, .. }))
                if changes.iter().all(|(_, location)| location.is_none())
        ));

        assert!(
            validate_set_location("", &previous(&[None, None]))
                .action
                .is_none()
        );
        assert!(
            validate_set_location(" Stormhill ", &previous(&[Some("Stormhill")]))
                .action
                .is_none()
        );
        // A new spelling is a change.
        assert!(
            validate_set_location("stormhill", &previous(&[Some("Stormhill")]))
                .action
                .is_some()
        );
        assert!(validate_set_location("Stormhill", &[]).action.is_none());
    }

    #[test]
    fn the_field_starts_with_the_shared_location_only() {
        assert_eq!(
            shared_location(&previous(&[Some("Stormhill")])),
            "Stormhill"
        );
        assert_eq!(
            shared_location(&previous(&[Some("Stormhill"), Some(" Stormhill ")])),
            "Stormhill"
        );
        assert_eq!(shared_location(&previous(&[Some("Stormhill"), None])), "");
        assert_eq!(shared_location(&previous(&[None])), "");
    }

    #[test]
    fn suggestions_match_the_draft_ignoring_case() {
        let locations = [
            located("Stormhill", 3),
            located("Stormveil Castle", 2),
            located("Liurnia", 1),
        ];
        assert_eq!(
            location_suggestions("", &locations),
            ["Stormhill", "Stormveil Castle", "Liurnia"]
        );
        assert_eq!(
            location_suggestions(" STORM", &locations),
            ["Stormhill", "Stormveil Castle"]
        );
        assert_eq!(
            location_suggestions("veil", &locations),
            ["Stormveil Castle"]
        );
        // The exact name already typed isn't offered again.
        assert_eq!(
            location_suggestions("Liurnia", &locations),
            Vec::<&str>::new()
        );
        let many: Vec<_> = (0..20).map(|n| located(&format!("Place {n}"), 1)).collect();
        assert_eq!(location_suggestions("place", &many).len(), MAX_SUGGESTIONS);
    }

    #[test]
    fn only_quick_auto_and_safety_snapshots_need_the_retention_note() {
        let with = |kind| SnapshotSummary {
            id: "er/20000101T000000.000Z".into(),
            dir: String::new(),
            game_slug: "er".into(),
            created_at: None,
            kind,
            label: None,
            folder: None,
            location: None,
            attempts: 0,
            steam_id64: None,
            file_count: None,
            archive_size: None,
            integrity: savecore::types::SnapshotIntegrity::Unchecked,
            warnings: Vec::new(),
        };
        let manual = with(Some(SnapshotKind::Manual));
        let incomplete = with(None);
        assert!(!any_rotates_out(&[&manual, &incomplete]));
        for kind in [
            SnapshotKind::Quick,
            SnapshotKind::Auto,
            SnapshotKind::Safety,
        ] {
            let rotating = with(Some(kind));
            assert!(any_rotates_out(&[&manual, &rotating]), "{kind:?}");
        }
    }

    #[test]
    fn renaming_a_location_tells_a_rename_from_a_merge() {
        let locations = [located("Stormhill", 3), located("Limgrave", 2)];
        let rename = validate_rename_location("  Liurnia ", "Stormhill", &locations);
        assert_eq!(rename.button, "Rename");
        assert_eq!(rename.message, None);
        assert!(matches!(
            rename.action,
            Some(DialogAction::Submit(Organize::RenameLocation { from, to, undo: false }))
                if from == "Stormhill" && to == "Liurnia"
        ));

        let merge = validate_rename_location("limgrave", "Stormhill", &locations);
        assert_eq!(merge.button, "Merge");
        assert_eq!(
            merge.message,
            Some(Message::Hint(
                "Merges into \"Limgrave\" (2 snapshots)".into()
            ))
        );
        assert!(merge.action.is_some());

        // A new spelling of the same location is a rename, not a merge.
        let recase = validate_rename_location("STORMHILL", "Stormhill", &locations);
        assert_eq!(recase.button, "Rename");
        assert!(recase.action.is_some());

        for unchanged in ["Stormhill", " Stormhill ", "", "   "] {
            assert!(
                validate_rename_location(unchanged, "Stormhill", &locations)
                    .action
                    .is_none(),
                "{unchanged:?}"
            );
        }
    }

    #[test]
    fn location_dialogs_wait_only_for_their_own_write() {
        let before = previous(&[Some("Stormhill"), None]);
        let mut dialog = Dialog::set_location(before.clone(), false, Vec::new());
        let mine = Organize::SetLocation {
            changes: before
                .iter()
                .map(|(id, _)| (id.clone(), Some("Liurnia".into())))
                .collect(),
            previous: before.clone(),
        };
        let undo = Organize::SetLocation {
            changes: before.clone(),
            previous: Vec::new(),
        };
        let other = Organize::SetLocation {
            changes: vec![("er/9".into(), None)],
            previous: vec![("er/9".into(), None)],
        };
        assert!(!dialog.waits_for(&mine));
        dialog.pending = true;
        assert!(dialog.waits_for(&mine));
        assert!(!dialog.waits_for(&undo));
        assert!(!dialog.waits_for(&other));

        let mut dialog = Dialog::rename_location("Stormhill".into(), Vec::new());
        dialog.pending = true;
        let rename = |from: &str, undo| Organize::RenameLocation {
            from: from.into(),
            to: "Liurnia".into(),
            undo,
        };
        assert!(dialog.waits_for(&rename("Stormhill", false)));
        assert!(!dialog.waits_for(&rename("Stormhill", true)));
        assert!(!dialog.waits_for(&rename("Limgrave", false)));
    }

    /// Every piece of text a frame drew.
    fn drawn_text(output: &egui::FullOutput) -> String {
        fn collect(shape: &egui::Shape, text: &mut String) {
            match shape {
                egui::Shape::Text(shape) => {
                    text.push_str(shape.galley.text());
                    text.push('\n');
                }
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, text);
                    }
                }
                _ => {}
            }
        }
        let mut text = String::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut text);
        }
        text
    }

    fn frame_text(ctx: &egui::Context, dialog: &mut Dialog) -> String {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            dialog.show(ui.ctx(), &[]);
        });
        output.textures_delta.clear();
        drawn_text(&output)
    }

    #[test]
    fn set_location_starts_focused_with_the_current_value_and_enter_confirms() {
        let ctx = egui::Context::default();
        let before = previous(&[Some("Stormhill")]);
        let mut dialog = Dialog::set_location(
            before.clone(),
            false,
            vec![located("Stormhill", 1), located("Liurnia", 2)],
        );
        frame(&ctx, &mut dialog, vec![]);
        frame(&ctx, &mut dialog, vec![]);
        assert!(ctx.text_edit_focused());
        // The current value is selected, so typing replaces it.
        let response = frame(
            &ctx,
            &mut dialog,
            vec![egui::Event::Text("Limgrave".into()), key(egui::Key::Enter)],
        );
        assert!(matches!(
            response,
            Some(DialogResponse::Confirm(DialogAction::Submit(Organize::SetLocation { changes, previous })))
                if changes == [("er/0".to_owned(), Some("Limgrave".to_owned()))] && previous == before
        ));
    }

    #[test]
    fn set_location_names_the_count_suggests_locations_and_escape_cancels() {
        let ctx = egui::Context::default();
        let mut dialog = Dialog::set_location(
            previous(&[None, None]),
            false,
            vec![located("Stormhill", 1), located("Liurnia", 2)],
        );
        frame(&ctx, &mut dialog, vec![]);
        let text = frame_text(&ctx, &mut dialog);
        assert!(text.contains("Set location for 2 snapshots"), "{text}");
        assert!(
            text.contains("Stormhill") && text.contains("Liurnia"),
            "{text}"
        );
        assert!(!text.contains("retention"), "{text}");
        // Nothing typed and nothing set: Enter has nothing to do.
        assert!(frame(&ctx, &mut dialog, vec![key(egui::Key::Enter)]).is_none());
        assert!(matches!(
            frame(&ctx, &mut dialog, vec![key(egui::Key::Escape)]),
            Some(DialogResponse::Cancel)
        ));
    }

    #[test]
    fn set_location_says_locations_do_not_protect_rotating_snapshots() {
        let ctx = egui::Context::default();
        let mut dialog = Dialog::set_location(previous(&[None]), true, Vec::new());
        frame(&ctx, &mut dialog, vec![]);
        let text = frame_text(&ctx, &mut dialog).replace('\n', " ");
        assert!(
            text.contains("don't protect") && text.contains("Labels and folders keep them"),
            "{text}"
        );
    }

    #[test]
    fn clearing_the_field_and_pressing_enter_clears_the_location() {
        let ctx = egui::Context::default();
        let mut dialog = Dialog::set_location(previous(&[Some("Stormhill")]), false, Vec::new());
        frame(&ctx, &mut dialog, vec![]);
        frame(&ctx, &mut dialog, vec![]);
        let response = frame(
            &ctx,
            &mut dialog,
            vec![key(egui::Key::Delete), key(egui::Key::Enter)],
        );
        assert!(matches!(
            response,
            Some(DialogResponse::Confirm(DialogAction::Submit(Organize::SetLocation { changes, .. })))
                if changes == [("er/0".to_owned(), None)]
        ));
    }

    #[test]
    fn rename_location_selects_the_name_and_enter_confirms() {
        let ctx = egui::Context::default();
        let mut dialog = Dialog::rename_location("Stormhill".into(), vec![located("Stormhill", 3)]);
        frame(&ctx, &mut dialog, vec![]);
        frame(&ctx, &mut dialog, vec![]);
        assert!(ctx.text_edit_focused());
        let response = frame(
            &ctx,
            &mut dialog,
            vec![egui::Event::Text("Limgrave".into()), key(egui::Key::Enter)],
        );
        assert!(matches!(
            response,
            Some(DialogResponse::Confirm(DialogAction::Submit(Organize::RenameLocation { from, to, undo: false })))
                if from == "Stormhill" && to == "Limgrave"
        ));
    }
}
