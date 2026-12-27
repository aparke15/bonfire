//! The game view's keyboard shortcuts, the multi-selection and the label
//! edited in its table cell. The pure parts are in [`super::selection`].

use super::{
    FolderView, GameTab, SaveUiApp, View,
    checkpoint_card::build_stepper,
    selection::{InlineRename, KeyCommand, Scope, navigate, next_after_removal, take_commands},
    snapshot_menu::{self, Item, MenuContext, MenuTarget, State},
    snapshot_table::{ROW_HEIGHT, TableEvent},
    snapshots::SnapshotAction,
};
use crate::jobs::Job;
use eframe::egui;
use savecore::types::{DetectGame, QuickSelection, SnapshotSummary};
use std::collections::HashMap;

/// The widget that had the keyboard when the last frame ended.
///
/// egui takes the focus away from it before the next frame is drawn when Esc
/// is pressed, and a text field gives it up while it draws itself when Enter
/// is. So by the time a shortcut is checked, the focus no longer says who
/// the key was for.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct LastFocus {
    pub widget: Option<egui::Id>,
    /// It is a text field.
    pub text: bool,
}

impl LastFocus {
    /// What has the keyboard now. Call it once the frame is drawn.
    pub fn now(ctx: &egui::Context) -> Self {
        Self {
            widget: ctx.memory(|memory| memory.focused()),
            text: ctx.text_edit_focused(),
        }
    }
}

impl SaveUiApp {
    /// The configured quicksave, quickload and quitout keys. The window
    /// never takes them: the global hotkeys own them.
    fn reserved_keys(&self) -> Vec<String> {
        let settings = self.deps.hub.settings.lock().unwrap();
        vec![
            settings.quicksave_key.clone(),
            settings.quickload_key.clone(),
            settings.quitout_key.clone(),
        ]
    }

    /// No dialog, popup, text field or label editor has the keyboard.
    pub(super) fn keys_free(&self, ctx: &egui::Context) -> bool {
        !self.modal_open()
            && self.rename.is_none()
            && !ctx.text_edit_focused()
            && !self.last_focus.text
            && !egui::Popup::is_any_open(ctx)
    }

    /// Alt+←/→ (older/newer quick slot) and Ctrl+1…9 (switch game), anywhere
    /// in the game view.
    pub(super) fn game_keys(&mut self, ctx: &egui::Context, recording_hotkey: bool) {
        if self.view != View::Game || recording_hotkey || !self.keys_free(ctx) {
            return;
        }
        let reserved = self.reserved_keys();
        for command in ctx.input_mut(|input| take_commands(input, Scope::Game, &reserved, false)) {
            match command {
                KeyCommand::SwitchGame(index) => {
                    if let Some(slug) = self.games.get(index).map(|game| game.slug.clone()) {
                        self.select_game(slug);
                    }
                }
                KeyCommand::OlderQuickSlot => self.step_quick_slot(true),
                KeyCommand::NewerQuickSlot => self.step_quick_slot(false),
                _ => {}
            }
        }
    }

    /// The checkpoint card's Older / Newer, from the keyboard.
    fn step_quick_slot(&mut self, older: bool) {
        let (Some(game), Some(quick)) = (self.selected_game.clone(), self.quick.as_ref()) else {
            return;
        };
        let Some(current) = quick.current.as_deref() else {
            return;
        };
        let stepper = build_stepper(current, &quick.quicksaves, false);
        let (can_step, selection) = if older {
            (stepper.can_older, QuickSelection::Older)
        } else {
            (stepper.can_newer, QuickSelection::Newer)
        };
        if !can_step {
            return;
        }
        self.select_quick(&game, selection);
    }

    /// Starts changing `game`'s quick slot. Returns false, doing nothing,
    /// while another change is running.
    pub(super) fn select_quick(&mut self, game: &str, selection: QuickSelection) -> bool {
        let started = self.quick_change.start(game, selection.clone());
        if started {
            self.jobs.spawn(Job::SelectQuick {
                game: game.to_owned(),
                selection,
            });
        }
        started
    }

    /// The selected snapshots, in table order, when more than one is; empty
    /// otherwise. Menus act on all of them.
    pub(super) fn multi_selection(&self) -> Vec<SnapshotSummary> {
        if !self.selection.is_multi() {
            return Vec::new();
        }
        let order: Vec<&str> = self.table_order.iter().map(String::as_str).collect();
        let mut by_id: HashMap<&str, &SnapshotSummary> = HashMap::new();
        for snapshot in self.snapshots.iter() {
            by_id.entry(snapshot.id.as_str()).or_insert(snapshot);
        }
        self.selection
            .in_order(&order)
            .iter()
            .filter_map(|id| by_id.get(id.as_str()).copied())
            .cloned()
            .collect()
    }

    /// Keeps the selection to rows the table shows (and the primary), after
    /// a sort, filter or reload. Ends a rename whose row is gone.
    pub(super) fn sync_selection(&mut self, order: &[&str]) {
        if self.table_order != order {
            self.table_order = order.iter().map(|id| (*id).to_owned()).collect();
        }
        self.selection
            .retain(order, self.selected_snapshot.as_deref());
        if self
            .rename
            .as_ref()
            .is_some_and(|rename| !order.contains(&rename.id.as_str()))
        {
            self.rename = None;
        }
    }

    /// The snapshot table's keys: moving and extending the selection, and
    /// the shortcuts of the snapshot menu's items, which are enabled as the
    /// menu's are. Call it after the toolbar, before the table. Returns
    /// whether it took any key; when it didn't, it changed nothing.
    pub(super) fn table_keys(
        &mut self,
        ui: &egui::Ui,
        game: &DetectGame,
        order: &[&str],
        context: MenuContext,
    ) -> bool {
        if !self.keys_free(ui.ctx()) {
            return false;
        }
        let reserved = self.reserved_keys();
        let focused = self.last_focus.widget.is_some();
        let commands = ui.input_mut(|input| take_commands(input, Scope::Table, &reserved, focused));
        if commands.is_empty() {
            return false;
        }
        let page = ((ui.available_height() / ROW_HEIGHT).floor() as usize).saturating_sub(1);
        for command in commands {
            match command {
                KeyCommand::Move { nav, extend } => {
                    let primary = self.selected_snapshot.as_deref();
                    let Some(to) = navigate(order, primary, nav, page).map(str::to_owned) else {
                        continue;
                    };
                    let had_selection = primary.is_some();
                    let details_open = self.details_open;
                    if extend && had_selection {
                        self.selection.extend(&to, order);
                        self.focus_snapshot(Some(to.clone()));
                    } else {
                        self.select_snapshot(Some(to.clone()));
                    }
                    // Moving keeps the details panel as it was.
                    if had_selection {
                        self.details_open = details_open;
                    }
                    self.follow = Some(to);
                }
                KeyCommand::SelectAll => {
                    let details_open = self.details_open;
                    let had_selection = self.selected_snapshot.is_some();
                    let primary = self
                        .selection
                        .select_all(order, self.selected_snapshot.as_deref());
                    self.focus_snapshot(primary);
                    if had_selection {
                        self.details_open = details_open;
                    }
                }
                KeyCommand::ToggleDetails => {
                    if self.selected_snapshot.is_some() {
                        self.details_open = !self.details_open;
                    }
                }
                KeyCommand::Escape => {
                    // The details panel closes first, then the selection
                    // clears; with nothing selected the toolbar clears the
                    // filter.
                    if self.details_open && self.selected_snapshot.is_some() {
                        self.details_open = false;
                    } else if self.selected_snapshot.is_some() {
                        self.select_snapshot(None);
                    }
                }
                KeyCommand::Menu(item) => self.menu_key(ui.ctx(), game, order, context, item),
                KeyCommand::OlderQuickSlot
                | KeyCommand::NewerQuickSlot
                | KeyCommand::SwitchGame(_) => {}
            }
        }
        true
    }

    /// A shortcut of a snapshot menu item, on the primary selected snapshot
    /// (or every selected one, for the items that act on all).
    fn menu_key(
        &mut self,
        ctx: &egui::Context,
        game: &DetectGame,
        order: &[&str],
        context: MenuContext,
        item: Item,
    ) {
        let Some(snapshot) = self
            .selected_snapshot
            .as_deref()
            .and_then(|id| self.snapshots.by_id(id))
            .cloned()
        else {
            return;
        };
        let quick_slot = self.is_quick_slot(&snapshot.id);
        let target = MenuTarget {
            snapshot: &snapshot,
            quick_slot,
            context,
        };
        if snapshot_menu::state(&target, item) != State::Enabled {
            return;
        }
        match item {
            Item::MoveTo => {
                // The table opens it at the row, which must be in view.
                if order.contains(&snapshot.id.as_str()) {
                    self.open_move_menu = true;
                }
            }
            Item::Delete => {
                let ids = target.ids();
                let next = next_after_removal(order, Some(&snapshot.id), &ids);
                self.dispatch(ctx, &game.slug, SnapshotAction::Delete { ids });
                // The next row takes over, so Del can be pressed again.
                let details_open = self.details_open;
                self.select_snapshot(next.clone());
                self.details_open = details_open && next.is_some();
                self.follow = next;
            }
            _ => {
                if let Some(action) = snapshot_menu::item_action(&target, item) {
                    self.dispatch(ctx, &game.slug, action);
                }
            }
        }
    }

    /// Rename: in the snapshot's table row when the table shows it,
    /// otherwise in the details panel.
    pub(super) fn start_rename(&mut self, ctx: &egui::Context, game: &str, id: String) {
        let in_table = self.view == View::Game
            && self.tab == GameTab::Snapshots
            && self.folder_view != FolderView::Trash
            && self.table_order.contains(&id);
        if self.selected_snapshot.as_deref() != Some(&id) {
            self.select_snapshot(Some(id.clone()));
        }
        if !in_table {
            self.details_open = true;
            self.focus_label = true;
            return;
        }
        let saved = self
            .snapshots
            .by_id(&id)
            .and_then(|snapshot| snapshot.label.as_deref());
        self.rename = Some(InlineRename::new(
            game,
            &id,
            saved,
            ctx.cumulative_pass_nr(),
        ));
        self.follow = Some(id);
    }

    /// The label editor closed: saves the label unless it was cancelled or
    /// didn't change.
    pub(super) fn end_rename(&mut self, ctx: &egui::Context, cancelled: bool) {
        let Some(rename) = self.rename.take() else {
            return;
        };
        let Some(label) = rename.commit(cancelled) else {
            return;
        };
        self.save_label(ctx, &rename.game, &rename.id, label);
    }

    /// Saves a label and shows it at once; the list reload after the job
    /// confirms it.
    pub(super) fn save_label(&mut self, ctx: &egui::Context, game: &str, id: &str, label: String) {
        self.dispatch(
            ctx,
            game,
            SnapshotAction::Rename {
                id: id.to_owned(),
                label: label.clone(),
            },
        );
        if let Some(snapshot) = self.snapshots.iter_mut().find(|s| s.id == id) {
            snapshot.label = (!label.is_empty()).then_some(label);
        }
    }

    /// The table stopped drawing the label editor (another view or tab was
    /// opened): that is clicking elsewhere, so the label is saved.
    pub(super) fn end_stale_rename(&mut self, ctx: &egui::Context) {
        if self
            .rename
            .as_ref()
            .is_some_and(|rename| rename.drawn + 1 < ctx.cumulative_pass_nr())
        {
            self.end_rename(ctx, false);
        }
    }

    /// Applies what the table reported about the selection and the label
    /// editor. Row actions are dispatched by the caller.
    pub(super) fn table_selection_event(
        &mut self,
        ctx: &egui::Context,
        order: &[&str],
        event: TableEvent,
    ) {
        match event {
            TableEvent::Select(id) => {
                self.select_snapshot(Some(id));
                // Clicking the selected row reopens a closed panel.
                self.details_open = true;
                ctx.request_repaint();
            }
            TableEvent::Toggle(id) => {
                let primary = self
                    .selection
                    .toggle(&id, self.selected_snapshot.as_deref());
                self.focus_snapshot(primary);
                ctx.request_repaint();
            }
            TableEvent::Extend(id) => {
                if self.selected_snapshot.is_some() {
                    self.selection.extend(&id, order);
                    self.focus_snapshot(Some(id));
                } else {
                    self.select_snapshot(Some(id));
                }
                ctx.request_repaint();
            }
            TableEvent::EndRename { cancelled } => {
                self.end_rename(ctx, cancelled);
                ctx.request_repaint();
            }
            TableEvent::Sort(_) | TableEvent::Action(_) | TableEvent::TrashAction(_) => {}
        }
    }
}
