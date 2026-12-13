//! The menu for one snapshot, opened from its row by right-click, the hover
//! `⋯` or Shift+F10 / the Menu key. Every entry point calls [`snapshot_menu`]
//! and gets back the same [`SnapshotAction`]s.
//!
//! The menu is a list of [`Item`]s in sections. Which items show and whether
//! each is enabled is decided by [`sections`] and [`state`], away from the
//! drawing, so it can be tested. A new item is a new [`Item`] variant placed
//! in [`sections`].

use super::snapshots::SnapshotAction;
use crate::{
    icons::{self, Icon},
    theme,
};
use eframe::egui::{self, RichText, Ui};
use savecore::{
    folders::same_name,
    types::{FolderInfo, SnapshotSummary},
};

/// Tooltip of items that write while another write is running.
pub(super) const WAIT: &str = "Wait for the current operation to finish";
/// Tooltip of items an incomplete snapshot can't do.
pub(super) const INCOMPLETE: &str = "Not available: this snapshot is incomplete or unreadable";
/// Tooltip of Reset attempts when the snapshot has no recorded attempts.
pub(super) const NO_ATTEMPTS: &str = "This snapshot has no attempts to reset";

/// What every row's menu shares.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct MenuContext<'a> {
    /// The game's folders, for Move to.
    pub folders: &'a [FolderInfo],
    /// The game has Characters, so a character can be copied from a snapshot.
    pub characters: bool,
    /// A job that writes is running, here or from a hotkey.
    pub writing: bool,
}

/// The snapshot a menu is for.
#[derive(Debug, Clone, Copy)]
pub(super) struct MenuTarget<'a> {
    pub snapshot: &'a SnapshotSummary,
    /// It is the quick slot, as the core last confirmed.
    pub quick_slot: bool,
    pub context: MenuContext<'a>,
}

impl MenuTarget<'_> {
    fn complete(&self) -> bool {
        self.snapshot.kind.is_some() && self.snapshot.warnings.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Item {
    MakeQuickSlot,
    Restore,
    Rename,
    MoveTo,
    ResetAttempts,
    CopyCharacter,
    CopyId,
    ShowInFileManager,
    Delete,
}

impl Item {
    /// Changes the backup root or the live save, or leads straight to it.
    fn writes(self) -> bool {
        !matches!(
            self,
            Self::CopyCharacter | Self::CopyId | Self::ShowInFileManager
        )
    }

    /// Needs a complete, readable snapshot.
    fn needs_complete(self) -> bool {
        !matches!(self, Self::CopyId | Self::ShowInFileManager | Self::Delete)
    }

    fn label(self, state: &State) -> &'static str {
        match self {
            Self::MakeQuickSlot if *state == State::Current => "Quick slot",
            Self::MakeQuickSlot => "Make quick slot",
            Self::Restore => "Restore…",
            Self::Rename => "Rename",
            Self::MoveTo => "Move to",
            Self::ResetAttempts => "Reset attempts",
            Self::CopyCharacter => "Copy a character from this…",
            Self::CopyId => "Copy snapshot ID",
            Self::ShowInFileManager => "Show in file manager",
            Self::Delete => "Delete",
        }
    }

    /// The action of an item that is a plain button (not Move to).
    fn action(self, snapshot: &SnapshotSummary) -> Option<SnapshotAction> {
        let id = snapshot.id.clone();
        Some(match self {
            Self::MakeQuickSlot => SnapshotAction::MakeQuickSlot { id },
            Self::Restore => SnapshotAction::OpenRestore { id },
            Self::Rename => SnapshotAction::StartRename { id },
            Self::MoveTo => return None,
            Self::ResetAttempts => SnapshotAction::ResetAttempts { id },
            Self::CopyCharacter => SnapshotAction::CopyCharacterFrom { id },
            Self::CopyId => SnapshotAction::CopyId { id },
            Self::ShowInFileManager => SnapshotAction::ShowInFileManager {
                dir: snapshot.dir.clone(),
            },
            Self::Delete => SnapshotAction::Delete { id },
        })
    }
}

/// Whether an item can be chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum State {
    Enabled,
    /// Already so: Make quick slot on the quick slot, shown checked.
    Current,
    /// Shown, greyed out, with the reason as its tooltip.
    Disabled(&'static str),
}

/// The items, in sections drawn with separators between them.
pub(super) fn sections(target: &MenuTarget) -> Vec<Vec<Item>> {
    let mut organize = vec![Item::Rename, Item::MoveTo, Item::ResetAttempts];
    if target.context.characters {
        organize.push(Item::CopyCharacter);
    }
    vec![
        vec![Item::MakeQuickSlot, Item::Restore],
        organize,
        vec![Item::CopyId, Item::ShowInFileManager],
        vec![Item::Delete],
    ]
}

pub(super) fn state(target: &MenuTarget, item: Item) -> State {
    if item.needs_complete() && !target.complete() {
        State::Disabled(INCOMPLETE)
    } else if item == Item::MakeQuickSlot && target.quick_slot {
        State::Current
    } else if item == Item::ResetAttempts && target.snapshot.attempts == 0 {
        State::Disabled(NO_ATTEMPTS)
    } else if item.writes() && target.context.writing {
        State::Disabled(WAIT)
    } else {
        State::Enabled
    }
}

/// Move to's choices: Unfiled (`None`), then each folder, with whether the
/// snapshot is already there.
pub(super) fn move_targets(target: &MenuTarget) -> Vec<(Option<String>, bool)> {
    let current = target.snapshot.folder.as_deref();
    std::iter::once((None, current.is_none()))
        .chain(target.context.folders.iter().map(|folder| {
            let here = current.is_some_and(|current| same_name(current, &folder.name));
            (Some(folder.name.clone()), here)
        }))
        .collect()
}

/// Draws the menu's items into a menu `ui` and returns what was chosen.
pub(super) fn snapshot_menu(ui: &mut Ui, target: &MenuTarget) -> Option<SnapshotAction> {
    let tokens = theme::tokens(ui.ctx());
    let mut chosen = None;
    for (index, section) in sections(target).into_iter().enumerate() {
        if index > 0 {
            ui.separator();
        }
        for item in section {
            let state = state(target, item);
            let enabled = state == State::Enabled;
            let label = item.label(&state);
            let response = if item == Item::MoveTo {
                let inner = ui.add_enabled_ui(enabled, |ui| {
                    ui.menu_button(label, |ui| move_menu(ui, target)).inner
                });
                if let Some(Some(action)) = inner.inner {
                    chosen = Some(action);
                }
                inner.response
            } else {
                let text = if item == Item::Delete {
                    RichText::new(label).color(tokens.bad)
                } else {
                    RichText::new(label)
                };
                let mut button = egui::Button::new(text);
                if state == State::Current {
                    button = button.right_text(icons::atom(Icon::Check));
                }
                let response = ui.add_enabled(enabled, button);
                if response.clicked() {
                    chosen = item.action(target.snapshot);
                }
                response
            };
            match state {
                State::Disabled(reason) => {
                    response.on_disabled_hover_text(reason);
                }
                State::Current => {
                    response.on_disabled_hover_text(super::snapshot_table::QUICK_SLOT_TOOLTIP);
                }
                State::Enabled if item == Item::Delete => {
                    response.on_hover_text("Move to Trash");
                }
                State::Enabled => {}
            }
        }
    }
    chosen
}

fn move_menu(ui: &mut Ui, target: &MenuTarget) -> Option<SnapshotAction> {
    let id = &target.snapshot.id;
    let mut chosen = None;
    for (folder, here) in move_targets(target) {
        let name = folder.as_deref().unwrap_or("Unfiled").to_owned();
        let mut button = egui::Button::new(name);
        if here {
            button = button.right_text(icons::atom(Icon::Check));
        }
        // Choosing where it already is does nothing, so it just closes.
        if ui.add(button).clicked() && !here {
            chosen = Some(SnapshotAction::Move {
                id: id.clone(),
                folder,
            });
        }
    }
    ui.separator();
    if ui.button("New folder…").clicked() {
        chosen = Some(SnapshotAction::MoveToNewFolder { id: id.clone() });
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::{
        snapshot::SnapshotKind,
        types::{SnapshotIntegrity, SnapshotWarning},
    };

    fn snapshot() -> SnapshotSummary {
        SnapshotSummary {
            id: "er/20000101T000000.000Z".into(),
            dir: "/backups/er/20000101T000000.000Z".into(),
            game_slug: "er".into(),
            created_at: None,
            kind: Some(SnapshotKind::Manual),
            label: None,
            folder: None,
            location: None,
            attempts: 0,
            steam_id64: None,
            file_count: None,
            archive_size: None,
            integrity: SnapshotIntegrity::Unchecked,
            warnings: Vec::new(),
        }
    }

    fn target(snapshot: &SnapshotSummary) -> MenuTarget<'_> {
        MenuTarget {
            snapshot,
            quick_slot: false,
            context: MenuContext::default(),
        }
    }

    fn all_items(target: &MenuTarget) -> Vec<Item> {
        sections(target).concat()
    }

    #[test]
    fn a_complete_snapshot_has_every_item_enabled() {
        let snapshot = SnapshotSummary {
            attempts: 3,
            ..snapshot()
        };
        let target = target(&snapshot);
        for item in all_items(&target) {
            assert_eq!(state(&target, item), State::Enabled, "{item:?}");
        }
    }

    #[test]
    fn reset_attempts_is_enabled_only_when_attempts_are_positive_and_not_writing() {
        let zero = snapshot();
        let mut t0 = target(&zero);
        assert_eq!(
            state(&t0, Item::ResetAttempts),
            State::Disabled(NO_ATTEMPTS)
        );
        // Still reports no attempts rather than wait while another write runs.
        t0.context.writing = true;
        assert_eq!(
            state(&t0, Item::ResetAttempts),
            State::Disabled(NO_ATTEMPTS)
        );

        let tried = SnapshotSummary {
            attempts: 5,
            ..snapshot()
        };
        let mut t5 = target(&tried);
        assert_eq!(state(&t5, Item::ResetAttempts), State::Enabled);
        t5.context.writing = true;
        assert_eq!(state(&t5, Item::ResetAttempts), State::Disabled(WAIT));
    }

    #[test]
    fn copy_a_character_only_shows_for_games_with_characters() {
        let snapshot = snapshot();
        let mut target = target(&snapshot);
        assert!(!all_items(&target).contains(&Item::CopyCharacter));
        target.context.characters = true;
        let items = all_items(&target);
        assert!(items.contains(&Item::CopyCharacter));
        assert_eq!(state(&target, Item::CopyCharacter), State::Enabled);
    }

    #[test]
    fn sections_follow_the_spec_order() {
        let snapshot = snapshot();
        let mut target = target(&snapshot);
        target.context.characters = true;
        assert_eq!(
            sections(&target),
            vec![
                vec![Item::MakeQuickSlot, Item::Restore],
                vec![
                    Item::Rename,
                    Item::MoveTo,
                    Item::ResetAttempts,
                    Item::CopyCharacter,
                ],
                vec![Item::CopyId, Item::ShowInFileManager],
                vec![Item::Delete],
            ]
        );
    }

    #[test]
    fn incomplete_snapshots_only_copy_id_show_and_delete() {
        let unreadable = SnapshotSummary {
            kind: None,
            ..snapshot()
        };
        let missing_archive = SnapshotSummary {
            warnings: vec![SnapshotWarning::MissingArchive],
            ..snapshot()
        };
        for snapshot in [unreadable, missing_archive] {
            let mut target = target(&snapshot);
            target.context.characters = true;
            for item in all_items(&target) {
                let expected = match item {
                    Item::CopyId | Item::ShowInFileManager | Item::Delete => State::Enabled,
                    _ => State::Disabled(INCOMPLETE),
                };
                assert_eq!(state(&target, item), expected, "{item:?}");
            }
        }
    }

    #[test]
    fn a_running_write_disables_writing_items() {
        let snapshot = SnapshotSummary {
            attempts: 2,
            ..snapshot()
        };
        let mut target = target(&snapshot);
        target.context.characters = true;
        target.context.writing = true;
        for item in all_items(&target) {
            let expected = match item {
                Item::CopyCharacter | Item::CopyId | Item::ShowInFileManager => State::Enabled,
                _ => State::Disabled(WAIT),
            };
            assert_eq!(state(&target, item), expected, "{item:?}");
        }
    }

    #[test]
    fn the_quick_slot_is_checked_and_relabelled() {
        let snapshot = snapshot();
        let mut target = target(&snapshot);
        target.quick_slot = true;
        let state = state(&target, Item::MakeQuickSlot);
        assert_eq!(state, State::Current);
        assert_eq!(Item::MakeQuickSlot.label(&state), "Quick slot");
        // Still checked, not "wait", while something else writes.
        target.context.writing = true;
        assert_eq!(super::state(&target, Item::MakeQuickSlot), State::Current);
    }

    #[test]
    fn move_to_checks_the_current_folder_by_name() {
        let folders = [
            FolderInfo {
                name: "Bosses".into(),
                snapshot_count: 3,
            },
            FolderInfo {
                name: "Co-op".into(),
                snapshot_count: 1,
            },
        ];
        let unfiled = snapshot();
        let mut target = target(&unfiled);
        target.context.folders = &folders;
        assert_eq!(
            move_targets(&target),
            vec![
                (None, true),
                (Some("Bosses".into()), false),
                (Some("Co-op".into()), false),
            ]
        );
        let filed = SnapshotSummary {
            folder: Some("bosses".into()),
            ..snapshot()
        };
        target.snapshot = &filed;
        assert_eq!(
            move_targets(&target),
            vec![
                (None, false),
                (Some("Bosses".into()), true),
                (Some("Co-op".into()), false),
            ]
        );
    }

    #[test]
    fn items_act_on_their_own_snapshot() {
        let snapshot = snapshot();
        assert!(matches!(
            Item::ShowInFileManager.action(&snapshot),
            Some(SnapshotAction::ShowInFileManager { dir }) if dir == snapshot.dir
        ));
        assert!(matches!(
            Item::CopyId.action(&snapshot),
            Some(SnapshotAction::CopyId { id }) if id == snapshot.id
        ));
        assert!(matches!(
            Item::ResetAttempts.action(&snapshot),
            Some(SnapshotAction::ResetAttempts { id }) if id == snapshot.id
        ));
        assert!(Item::MoveTo.action(&snapshot).is_none());
    }
}
