//! Folder and trash confirmation dialogs and their validation.

use super::{
    FolderView, SaveUiApp, View,
    format::short_snapshot_name,
    toasts::{build_delete_toast, build_move_back_message, build_move_toast},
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
    types::{FolderInfo, QuickSelection},
};

const SHOW_COUNT_AT: usize = 48;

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
            _ => false,
        }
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
                    let label = ui.label("Folder name");
                    let edit = ui
                        .add_enabled_ui(!self.pending, |ui| {
                            egui::TextEdit::singleline(draft)
                                .id_salt("folder_name")
                                .desired_width(f32::INFINITY)
                                .return_key(None)
                                .show(ui)
                        })
                        .inner;
                    let response = edit.response.response.labelled_by(label.id);
                    if *focus_name && !ui.is_sizing_pass() {
                        response.request_focus();
                        if from.is_some() {
                            let mut state = edit.state;
                            state
                                .cursor
                                .set_char_range(Some(CCursorRange::select_all_str(draft)));
                            state.store(ui.ctx(), response.id);
                        }
                        *focus_name = false;
                    }
                    if response.changed() {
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
}
