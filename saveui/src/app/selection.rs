//! Which snapshots are selected in the table, and the keys that act on them.
//!
//! - [`Selection`]: the multi-selection (Ctrl-click, Shift-click, Ctrl+A).
//!   The **primary** snapshot, the one the details panel, the checkpoint
//!   card's reveal and single-snapshot actions use, stays in
//!   `SaveUiApp::selected_snapshot`; it is always one of the selected.
//! - [`navigate`]: where ↑ ↓ Home End PgUp PgDn move to.
//! - [`KeyCommand`] and [`take_commands`]: the window's keyboard shortcuts,
//!   read from egui's input with exact modifiers, never taking the
//!   configured quicksave/quickload keys.
//! - [`InlineRename`]: the label being edited in its table cell.

use super::snapshot_menu::Item;
use eframe::egui;
use std::collections::HashSet;

/// The selected snapshots, by ID, in the order they were selected.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Selection {
    /// In the order they were selected, which actions on them keep.
    ids: Vec<String>,
    /// The same IDs, to look them up: the table asks about every row every
    /// frame. Set only by [`Self::set_ids`], [`Self::push`] and
    /// [`Self::remove`].
    lookup: HashSet<String>,
    /// Where Shift-click and Shift+arrows extend from.
    anchor: Option<String>,
}

impl Selection {
    #[cfg(test)]
    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    pub fn contains(&self, id: &str) -> bool {
        self.lookup.contains(id)
    }

    /// More than one snapshot is selected.
    pub fn is_multi(&self) -> bool {
        self.ids.len() > 1
    }

    fn set_ids(&mut self, ids: Vec<String>) {
        self.lookup = ids.iter().cloned().collect();
        self.ids = ids;
    }

    fn push(&mut self, id: &str) {
        if !self.lookup.contains(id) {
            self.lookup.insert(id.to_owned());
            self.ids.push(id.to_owned());
        }
    }

    fn remove(&mut self, id: &str) {
        if self.lookup.remove(id) {
            self.ids.retain(|selected| selected != id);
        }
    }

    /// Selects just `id`, or nothing.
    pub fn reset(&mut self, id: Option<&str>) {
        self.set_ids(id.map(str::to_owned).into_iter().collect());
        self.anchor = id.map(str::to_owned);
    }

    /// Ctrl-click: adds or removes `id`. Returns the new primary: `id` when
    /// added, otherwise `primary` unless that was `id`, then the most
    /// recently selected one left.
    pub fn toggle(&mut self, id: &str, primary: Option<&str>) -> Option<String> {
        self.anchor = Some(id.to_owned());
        if self.contains(id) {
            self.remove(id);
            match primary {
                Some(primary) if primary != id && self.contains(primary) => {
                    Some(primary.to_owned())
                }
                _ => self.ids.last().cloned(),
            }
        } else {
            self.push(id);
            Some(id.to_owned())
        }
    }

    /// Shift-click or Shift+arrow: selects every row from the anchor to `id`
    /// in table `order`. `id` becomes the primary; the anchor stays.
    pub fn extend(&mut self, id: &str, order: &[&str]) {
        let anchor = self
            .anchor
            .as_deref()
            .and_then(|anchor| order.iter().position(|row| *row == anchor));
        let (Some(anchor), Some(to)) = (anchor, order.iter().position(|row| *row == id)) else {
            self.reset(Some(id));
            return;
        };
        let (from, to) = (anchor.min(to), anchor.max(to));
        self.set_ids(
            order[from..=to]
                .iter()
                .map(|row| (*row).to_owned())
                .collect(),
        );
    }

    /// Ctrl+A: every row in `order`. Returns the new primary: `primary` if it
    /// is in view, otherwise the first row.
    pub fn select_all(&mut self, order: &[&str], primary: Option<&str>) -> Option<String> {
        self.set_ids(order.iter().map(|row| (*row).to_owned()).collect());
        let primary = primary
            .filter(|primary| order.contains(primary))
            .or_else(|| order.first().copied())
            .map(str::to_owned);
        if self
            .anchor
            .as_deref()
            .is_none_or(|anchor| !order.contains(&anchor))
        {
            self.anchor.clone_from(&primary);
        }
        primary
    }

    /// After a sort, filter or reload: drops the selected snapshots that are
    /// no longer in `order`, except the primary, which the details panel
    /// still shows. It runs every frame, so it changes nothing when every
    /// selected snapshot is still shown.
    pub fn retain(&mut self, order: &[&str], primary: Option<&str>) {
        if !self.ids.is_empty() {
            let shown = self.shown(order);
            if shown.len() < self.ids.len() {
                let kept = self
                    .ids
                    .iter()
                    .filter(|id| Some(id.as_str()) == primary || shown.contains(id.as_str()))
                    .cloned()
                    .collect();
                self.set_ids(kept);
            }
        }
        if let Some(primary) = primary {
            self.push(primary);
        }
        if self
            .anchor
            .as_deref()
            .is_some_and(|anchor| !self.contains(anchor))
        {
            self.anchor = primary.map(str::to_owned);
        }
    }

    /// The selected IDs that are in `order`.
    fn shown<'a>(&self, order: &[&'a str]) -> HashSet<&'a str> {
        order
            .iter()
            .copied()
            .filter(|row| self.contains(row))
            .collect()
    }

    /// The selected IDs in table `order`, then any the table doesn't show,
    /// in the order they were selected.
    pub fn in_order(&self, order: &[&str]) -> Vec<String> {
        let mut ids: Vec<String> = order
            .iter()
            .filter(|row| self.contains(row))
            .map(|row| (*row).to_owned())
            .collect();
        if ids.len() < self.ids.len() {
            let shown: HashSet<&str> = ids.iter().map(String::as_str).collect();
            let hidden: Vec<String> = self
                .ids
                .iter()
                .filter(|id| !shown.contains(id.as_str()))
                .cloned()
                .collect();
            ids.extend(hidden);
        }
        ids
    }
}

/// A selection move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Nav {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// The row `nav` moves to from `from` in table `order`, `page` rows per
/// page. With nothing selected (or the selection out of view), moving down
/// starts at the first row and moving up at the last.
pub(super) fn navigate<'a>(
    order: &[&'a str],
    from: Option<&str>,
    nav: Nav,
    page: usize,
) -> Option<&'a str> {
    let last = order.len().checked_sub(1)?;
    let page = page.max(1);
    let index = match (
        from.and_then(|from| order.iter().position(|row| *row == from)),
        nav,
    ) {
        (_, Nav::Home) => 0,
        (_, Nav::End) => last,
        (None, Nav::Down | Nav::PageDown) => 0,
        (None, Nav::Up | Nav::PageUp) => last,
        (Some(at), Nav::Up) => at.saturating_sub(1),
        (Some(at), Nav::Down) => (at + 1).min(last),
        (Some(at), Nav::PageUp) => at.saturating_sub(page),
        (Some(at), Nav::PageDown) => (at + page).min(last),
    };
    order.get(index).copied()
}

/// The row to select once `removed` rows are gone: the first row after the
/// primary that stays, otherwise the nearest one before it.
pub(super) fn next_after_removal(
    order: &[&str],
    primary: Option<&str>,
    removed: &[String],
) -> Option<String> {
    let kept = |row: &&&str| !removed.iter().any(|id| id == **row);
    let at = primary
        .and_then(|primary| order.iter().position(|row| *row == primary))
        .unwrap_or(0);
    order[at..]
        .iter()
        .find(kept)
        .or_else(|| order[..at].iter().rev().find(kept))
        .map(|row| (*row).to_owned())
}

/// A keyboard shortcut of the game view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyCommand {
    /// ↑ ↓ Home End PgUp PgDn; Shift extends the selection.
    Move { nav: Nav, extend: bool },
    /// Ctrl+A.
    SelectAll,
    /// Enter, Ctrl+R, F2, M, L and Del: an item of the snapshot menu.
    Menu(Item),
    /// Space: show or hide the details panel.
    ToggleDetails,
    /// Esc: close details, then clear the selection (then the filter clears).
    Escape,
    /// Alt+←.
    OlderQuickSlot,
    /// Alt+→.
    NewerQuickSlot,
    /// Ctrl+1…9: the game at this index in the navigator.
    SwitchGame(usize),
}

/// Where a shortcut works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    /// Anywhere in the game view.
    Game,
    /// The snapshot table.
    Table,
}

impl KeyCommand {
    pub fn scope(self) -> Scope {
        match self {
            Self::OlderQuickSlot | Self::NewerQuickSlot | Self::SwitchGame(_) => Scope::Game,
            _ => Scope::Table,
        }
    }

    /// Held down, it repeats: moving does, acting doesn't.
    fn repeats(self) -> bool {
        matches!(self, Self::Move { .. })
    }
}

/// The shortcut `key` with exactly `modifiers` is, if any.
pub(super) fn key_command(key: egui::Key, modifiers: egui::Modifiers) -> Option<KeyCommand> {
    use egui::{Key, Modifiers};
    let none = modifiers.matches_exact(Modifiers::NONE);
    let shift = modifiers.matches_exact(Modifiers::SHIFT);
    let command = modifiers.matches_exact(Modifiers::COMMAND);
    let alt = modifiers.matches_exact(Modifiers::ALT);
    let nav = match key {
        Key::ArrowUp => Some(Nav::Up),
        Key::ArrowDown => Some(Nav::Down),
        Key::PageUp => Some(Nav::PageUp),
        Key::PageDown => Some(Nav::PageDown),
        Key::Home => Some(Nav::Home),
        Key::End => Some(Nav::End),
        _ => None,
    };
    if let Some(nav) = nav {
        return (none || shift).then_some(KeyCommand::Move { nav, extend: shift });
    }
    let number = [
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
        Key::Num7,
        Key::Num8,
        Key::Num9,
    ]
    .iter()
    .position(|number| *number == key);
    match key {
        Key::Enter if none => Some(KeyCommand::Menu(Item::MakeQuickSlot)),
        Key::R if command => Some(KeyCommand::Menu(Item::Restore)),
        Key::F2 if none => Some(KeyCommand::Menu(Item::Rename)),
        Key::M if none => Some(KeyCommand::Menu(Item::MoveTo)),
        Key::L if none => Some(KeyCommand::Menu(Item::SetLocation)),
        Key::Delete if none => Some(KeyCommand::Menu(Item::Delete)),
        Key::Space if none => Some(KeyCommand::ToggleDetails),
        Key::Escape if none => Some(KeyCommand::Escape),
        Key::A if command => Some(KeyCommand::SelectAll),
        Key::ArrowLeft if alt => Some(KeyCommand::OlderQuickSlot),
        Key::ArrowRight if alt => Some(KeyCommand::NewerQuickSlot),
        _ if command => number.map(KeyCommand::SwitchGame),
        _ => None,
    }
}

/// Takes this frame's presses of `scope`'s shortcuts out of `input`, in
/// order. Keys in `reserved` (the configured quicksave/quickload hotkeys)
/// are left alone: the global hotkeys own them. Held-down action keys are
/// taken but not repeated.
pub(super) fn take_commands(
    input: &mut egui::InputState,
    scope: Scope,
    reserved: &[String],
) -> Vec<KeyCommand> {
    let mut commands = Vec::new();
    input.events.retain(|event| {
        let egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat,
            modifiers,
        } = event
        else {
            return true;
        };
        let Some(command) = key_command(*key, *modifiers).filter(|c| c.scope() == scope) else {
            return true;
        };
        if is_reserved(*key, *physical_key, *modifiers, reserved) {
            return true;
        }
        if !*repeat || command.repeats() {
            commands.push(command);
        }
        false
    });
    commands
}

/// Whether the key press is one of the `reserved` hotkeys.
fn is_reserved(
    key: egui::Key,
    physical_key: Option<egui::Key>,
    modifiers: egui::Modifiers,
    reserved: &[String],
) -> bool {
    super::settings::format_hotkey(modifiers, key, physical_key).is_some_and(|pressed| {
        reserved
            .iter()
            .any(|hotkey| super::settings::hotkeys_equal(hotkey, &pressed))
    })
}

/// Whether the quick slot can step `older` (or newer) among the quicksaves,
/// as the checkpoint card's stepper decides.
pub(super) fn can_step_quick_slot(
    current: Option<&str>,
    quicksave_ids: &[&str],
    older: bool,
) -> bool {
    current.is_some_and(|current| {
        quicksave_ids
            .iter()
            .any(|id| if older { *id < current } else { *id > current })
    })
}

/// A label being edited in its table cell. Enter or clicking elsewhere saves
/// it, Esc cancels, and an empty label clears it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InlineRename {
    pub game: String,
    pub id: String,
    /// The label when editing started.
    pub saved: String,
    pub draft: String,
    /// The editor has asked for keyboard focus.
    pub started: bool,
    /// The egui pass the editor was last drawn in.
    pub drawn: u64,
}

impl InlineRename {
    pub fn new(game: &str, id: &str, saved: Option<&str>, pass: u64) -> Self {
        let saved = saved.unwrap_or_default().to_owned();
        Self {
            game: game.to_owned(),
            id: id.to_owned(),
            draft: saved.clone(),
            saved,
            started: false,
            drawn: pass,
        }
    }

    /// The label to save when editing ends, or `None` when nothing changed
    /// or it was cancelled. An empty label clears it.
    pub fn commit(&self, cancelled: bool) -> Option<String> {
        let label = self.draft.trim();
        (!cancelled && label != self.saved.trim()).then(|| label.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Key, Modifiers};

    const ORDER: [&str; 5] = ["a", "b", "c", "d", "e"];

    fn selected(selection: &Selection) -> Vec<String> {
        selection.in_order(&ORDER)
    }

    #[test]
    fn ctrl_click_adds_and_removes_and_keeps_a_primary() {
        let mut selection = Selection::default();
        selection.reset(Some("b"));
        assert_eq!(selection.toggle("d", Some("b")).as_deref(), Some("d"));
        assert_eq!(selected(&selection), ["b", "d"]);
        assert!(selection.is_multi());
        // Removing another row keeps the primary.
        selection.toggle("e", Some("d"));
        assert_eq!(selection.toggle("e", Some("d")).as_deref(), Some("d"));
        // Removing the primary hands it to the last one selected.
        assert_eq!(selection.toggle("d", Some("d")).as_deref(), Some("b"));
        assert_eq!(selected(&selection), ["b"]);
        assert_eq!(selection.toggle("b", Some("b")), None);
        assert!(selection.ids().is_empty());
    }

    #[test]
    fn shift_click_selects_a_range_from_the_anchor_either_way() {
        let mut selection = Selection::default();
        selection.reset(Some("b"));
        selection.extend("d", &ORDER);
        assert_eq!(selected(&selection), ["b", "c", "d"]);
        // The anchor stays where the range started.
        selection.extend("a", &ORDER);
        assert_eq!(selected(&selection), ["a", "b"]);
        // Ctrl-click moves the anchor.
        selection.toggle("e", Some("a"));
        selection.extend("c", &ORDER);
        assert_eq!(selected(&selection), ["c", "d", "e"]);
        // Without an anchor in view, it starts afresh.
        let mut selection = Selection::default();
        selection.extend("c", &ORDER);
        assert_eq!(selected(&selection), ["c"]);
    }

    #[test]
    fn select_all_keeps_a_visible_primary_or_takes_the_first() {
        let mut selection = Selection::default();
        selection.reset(Some("c"));
        assert_eq!(
            selection.select_all(&ORDER, Some("c")).as_deref(),
            Some("c")
        );
        assert_eq!(selected(&selection), ORDER);
        let mut selection = Selection::default();
        assert_eq!(
            selection.select_all(&ORDER, Some("hidden")).as_deref(),
            Some("a")
        );
        assert_eq!(selection.select_all(&[], None), None);
    }

    #[test]
    fn filtering_drops_hidden_rows_but_keeps_the_primary() {
        let mut selection = Selection::default();
        selection.select_all(&ORDER, Some("b"));
        selection.retain(&["a", "c"], Some("b"));
        assert_eq!(selection.in_order(&["a", "c"]), ["a", "c", "b"]);
        // A re-sort keeps everything.
        let mut selection = Selection::default();
        selection.select_all(&ORDER, Some("b"));
        selection.retain(&["e", "d", "c", "b", "a"], Some("b"));
        assert_eq!(
            selection.in_order(&["e", "d", "c", "b", "a"]),
            ["e", "d", "c", "b", "a"]
        );
        // A primary missing from the set is put back.
        let mut selection = Selection::default();
        selection.retain(&ORDER, Some("c"));
        assert_eq!(selection.ids(), ["c"]);
    }

    /// `contains` answers from a set kept beside the ordered IDs; it must
    /// agree with them after every change, and the order must stay the one
    /// the snapshots were selected in.
    #[test]
    fn lookups_agree_with_the_selection_order_after_every_change() {
        fn agrees(selection: &Selection, step: &str) {
            for id in ORDER.iter().chain(&["hidden"]) {
                assert_eq!(
                    selection.contains(id),
                    selection.ids().iter().any(|selected| selected == id),
                    "{step}: {id}"
                );
            }
        }
        let mut selection = Selection::default();
        agrees(&selection, "empty");
        selection.reset(Some("d"));
        agrees(&selection, "reset");
        selection.toggle("b", Some("d"));
        selection.toggle("e", Some("b"));
        assert_eq!(selection.ids(), ["d", "b", "e"], "in the order selected");
        agrees(&selection, "toggle on");
        selection.toggle("b", Some("e"));
        assert_eq!(selection.ids(), ["d", "e"]);
        agrees(&selection, "toggle off");
        selection.extend("a", &ORDER);
        agrees(&selection, "extend");
        selection.select_all(&ORDER, Some("a"));
        agrees(&selection, "select all");
        // A filter hides b and d; the primary d stays, after the rest.
        selection.retain(&["a", "c", "e"], Some("d"));
        assert_eq!(selection.ids(), ["a", "c", "d", "e"]);
        agrees(&selection, "retain");
        assert_eq!(selection.in_order(&["e", "c", "a"]), ["e", "c", "a", "d"]);
        // Every row still shown changes nothing.
        let before = selection.clone();
        selection.retain(&ORDER, Some("d"));
        assert_eq!(selection, before);
        selection.reset(None);
        agrees(&selection, "cleared");
    }

    #[test]
    fn navigation_moves_within_bounds() {
        assert_eq!(navigate(&ORDER, Some("c"), Nav::Up, 2), Some("b"));
        assert_eq!(navigate(&ORDER, Some("a"), Nav::Up, 2), Some("a"));
        assert_eq!(navigate(&ORDER, Some("c"), Nav::Down, 2), Some("d"));
        assert_eq!(navigate(&ORDER, Some("e"), Nav::Down, 2), Some("e"));
        assert_eq!(navigate(&ORDER, Some("d"), Nav::PageUp, 2), Some("b"));
        assert_eq!(navigate(&ORDER, Some("b"), Nav::PageUp, 9), Some("a"));
        assert_eq!(navigate(&ORDER, Some("b"), Nav::PageDown, 2), Some("d"));
        assert_eq!(navigate(&ORDER, Some("b"), Nav::PageDown, 9), Some("e"));
        assert_eq!(navigate(&ORDER, Some("c"), Nav::Home, 2), Some("a"));
        assert_eq!(navigate(&ORDER, Some("c"), Nav::End, 2), Some("e"));
        // A page is at least one row.
        assert_eq!(navigate(&ORDER, Some("c"), Nav::PageDown, 0), Some("d"));
    }

    #[test]
    fn navigation_without_a_selection_starts_at_an_end() {
        assert_eq!(navigate(&ORDER, None, Nav::Down, 2), Some("a"));
        assert_eq!(
            navigate(&ORDER, Some("hidden"), Nav::PageDown, 2),
            Some("a")
        );
        assert_eq!(navigate(&ORDER, None, Nav::Up, 2), Some("e"));
        assert_eq!(navigate(&[], None, Nav::Down, 2), None);
    }

    #[test]
    fn after_deleting_the_next_row_is_selected() {
        let removed = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            next_after_removal(&ORDER, Some("b"), &removed(&["b"])).as_deref(),
            Some("c")
        );
        assert_eq!(
            next_after_removal(&ORDER, Some("c"), &removed(&["c", "d", "e"])).as_deref(),
            Some("b")
        );
        assert_eq!(
            next_after_removal(&ORDER, Some("a"), &removed(&ORDER)),
            None
        );
    }

    #[test]
    fn keys_map_to_commands_with_exact_modifiers() {
        let none = Modifiers::NONE;
        assert_eq!(
            key_command(Key::ArrowDown, none),
            Some(KeyCommand::Move {
                nav: Nav::Down,
                extend: false
            })
        );
        assert_eq!(
            key_command(Key::End, Modifiers::SHIFT),
            Some(KeyCommand::Move {
                nav: Nav::End,
                extend: true
            })
        );
        assert_eq!(key_command(Key::ArrowDown, Modifiers::CTRL), None);
        assert_eq!(
            key_command(Key::Enter, none),
            Some(KeyCommand::Menu(Item::MakeQuickSlot))
        );
        assert_eq!(key_command(Key::Enter, Modifiers::SHIFT), None);
        assert_eq!(
            key_command(Key::R, Modifiers::COMMAND),
            Some(KeyCommand::Menu(Item::Restore))
        );
        assert_eq!(key_command(Key::R, none), None);
        assert_eq!(
            key_command(Key::F2, none),
            Some(KeyCommand::Menu(Item::Rename))
        );
        assert_eq!(
            key_command(Key::M, none),
            Some(KeyCommand::Menu(Item::MoveTo))
        );
        assert_eq!(key_command(Key::M, Modifiers::COMMAND), None);
        assert_eq!(
            key_command(Key::L, none),
            Some(KeyCommand::Menu(Item::SetLocation))
        );
        assert_eq!(key_command(Key::L, Modifiers::COMMAND), None);
        assert_eq!(
            key_command(Key::Delete, none),
            Some(KeyCommand::Menu(Item::Delete))
        );
        assert_eq!(
            key_command(Key::Space, none),
            Some(KeyCommand::ToggleDetails)
        );
        assert_eq!(key_command(Key::Escape, none), Some(KeyCommand::Escape));
        assert_eq!(
            key_command(Key::A, Modifiers::COMMAND),
            Some(KeyCommand::SelectAll)
        );
        assert_eq!(
            key_command(Key::ArrowLeft, Modifiers::ALT),
            Some(KeyCommand::OlderQuickSlot)
        );
        assert_eq!(
            key_command(Key::ArrowRight, Modifiers::ALT),
            Some(KeyCommand::NewerQuickSlot)
        );
        assert_eq!(key_command(Key::ArrowLeft, none), None);
        assert_eq!(
            key_command(Key::Num1, Modifiers::COMMAND),
            Some(KeyCommand::SwitchGame(0))
        );
        assert_eq!(
            key_command(Key::Num9, Modifiers::COMMAND),
            Some(KeyCommand::SwitchGame(8))
        );
        assert_eq!(key_command(Key::Num0, Modifiers::COMMAND), None);
        assert_eq!(key_command(Key::Num1, none), None);
        // Ctrl+B is the Back up popover's; Ctrl+F and Ctrl+Z are taken elsewhere.
        assert_eq!(key_command(Key::B, Modifiers::COMMAND), None);
        assert_eq!(key_command(Key::F, Modifiers::COMMAND), None);
        assert_eq!(key_command(Key::Z, Modifiers::COMMAND), None);
    }

    fn press(key: Key, modifiers: Modifiers, repeat: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers,
        }
    }

    /// Runs `frames` of key events and returns what the last one took, and
    /// how many of its events were left.
    fn take_frames(
        frames: Vec<Vec<egui::Event>>,
        scope: Scope,
        reserved: &[&str],
    ) -> (Vec<KeyCommand>, usize) {
        let ctx = egui::Context::default();
        let reserved: Vec<String> = reserved.iter().map(|key| (*key).to_owned()).collect();
        let mut taken = Vec::new();
        let mut left = 0;
        for events in frames {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.input_mut(|input| {
                        taken = take_commands(input, scope, &reserved);
                        left = input.events.len();
                    });
                },
            );
            output.textures_delta.clear();
        }
        (taken, left)
    }

    fn take(events: Vec<egui::Event>, scope: Scope, reserved: &[&str]) -> (Vec<KeyCommand>, usize) {
        take_frames(vec![events], scope, reserved)
    }

    #[test]
    fn configured_hotkeys_are_never_taken() {
        let (taken, left) = take(
            vec![
                press(Key::F2, Modifiers::NONE, false),
                press(Key::Delete, Modifiers::NONE, false),
            ],
            Scope::Table,
            &["F2", "F9"],
        );
        assert_eq!(taken, [KeyCommand::Menu(Item::Delete)]);
        assert_eq!(left, 1, "F2 stays for the global hotkey");
    }

    #[test]
    fn commands_are_taken_by_scope() {
        let events = vec![
            press(Key::ArrowDown, Modifiers::NONE, false),
            press(Key::Delete, Modifiers::NONE, false),
            press(Key::Num2, Modifiers::COMMAND, false),
        ];
        let down = KeyCommand::Move {
            nav: Nav::Down,
            extend: false,
        };
        let (taken, left) = take(events.clone(), Scope::Table, &[]);
        assert_eq!(taken, [down, KeyCommand::Menu(Item::Delete)]);
        assert_eq!(left, 1, "only the game-wide Ctrl+2 is left");
        let (taken, left) = take(events, Scope::Game, &[]);
        assert_eq!(taken, [KeyCommand::SwitchGame(1)]);
        assert_eq!(left, 2);
    }

    #[test]
    fn held_keys_repeat_moves_but_not_actions() {
        let held = |key| vec![press(key, Modifiers::NONE, false)];
        let (taken, left) = take_frames(
            vec![held(Key::ArrowDown), held(Key::ArrowDown)],
            Scope::Table,
            &[],
        );
        assert_eq!(
            taken,
            [KeyCommand::Move {
                nav: Nav::Down,
                extend: false
            }]
        );
        assert_eq!(left, 0);
        let (taken, left) = take_frames(
            vec![held(Key::Delete), held(Key::Delete)],
            Scope::Table,
            &[],
        );
        assert!(taken.is_empty(), "a held Del deletes once");
        assert_eq!(left, 0, "but the repeat is still taken");
    }

    #[test]
    fn quick_slot_steps_only_where_quicksaves_exist() {
        let ids = ["ds3/20260101T000000.000Z", "ds3/20260102T000000.000Z"];
        assert!(can_step_quick_slot(Some(ids[1]), &ids, true));
        assert!(!can_step_quick_slot(Some(ids[1]), &ids, false));
        assert!(can_step_quick_slot(Some(ids[0]), &ids, false));
        assert!(!can_step_quick_slot(None, &ids, true));
    }

    #[test]
    fn a_rename_saves_only_a_changed_label_and_empty_clears() {
        let mut rename = InlineRename::new("ds3", "ds3/a", Some("Boss"), 0);
        assert_eq!(rename.draft, "Boss");
        assert_eq!(rename.commit(false), None, "unchanged");
        rename.draft = "  Boss 2 ".into();
        assert_eq!(rename.commit(false).as_deref(), Some("Boss 2"));
        assert_eq!(rename.commit(true), None, "Esc cancels");
        rename.draft = "   ".into();
        assert_eq!(rename.commit(false).as_deref(), Some(""), "empty clears");
        let unlabelled = InlineRename::new("ds3", "ds3/a", None, 0);
        assert_eq!(unlabelled.commit(false), None);
    }
}
