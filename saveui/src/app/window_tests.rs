//! Drives the whole window without opening one: key presses in, state out.

use super::*;
use crate::jobs::Organize;
use egui::{Event, Key, Modifiers};
use savecore::{api, test_support::Fixture, types::QuickRequest};

pub(super) struct Window {
    fixture: Fixture,
    ctx: egui::Context,
    pub(super) app: SaveUiApp,
    /// The accessible name of the widget that has the keyboard.
    focused: String,
}

impl Window {
    /// The window on Dark Souls III with three quicksaves, whose IDs are
    /// returned oldest first.
    pub(super) fn open() -> (Self, [String; 3]) {
        let fixture = Fixture::ds3();
        let core = fixture.ctx();
        let ids = [1, 2, 3].map(|n| {
            std::fs::write(fixture.save_file(), format!("save {n}")).unwrap();
            fixture.clock.advance(chrono::Duration::hours(1));
            let saved = api::quicksave(&core, &QuickRequest::new("ds3")).unwrap();
            saved.backup.snapshot_id.unwrap()
        });
        let settings = AppSettings {
            active_game: Some("ds3".into()),
            show_game_art: false,
            ..Default::default()
        };
        let (hub, _) = Hub::new(settings, Box::new(move || Ok(core.clone())));
        let (window_sender, window_commands) = std::sync::mpsc::channel();
        let deps = AppDeps {
            hotkeys: Rc::new(RefCell::new(Hotkeys::inert(hub.sender()))),
            hub,
            shared: Shared::default(),
            window_commands: Rc::new(RefCell::new(window_commands)),
            window_sender,
            startup_error: None,
            fresh_context: true,
        };
        let ctx = egui::Context::default();
        let app = SaveUiApp::without_tray(&ctx, deps);
        ctx.enable_accesskit();
        let mut window = Self {
            fixture,
            ctx,
            app,
            focused: String::new(),
        };
        window.settle();
        (window, ids)
    }

    /// The window's egui context, with the fonts compiled into the app and
    /// none of the system's.
    pub(super) fn ctx(&self) -> &egui::Context {
        &self.ctx
    }

    /// Draws one frame, as eframe does.
    pub(super) fn frame(&mut self, events: Vec<Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1120.0, 760.0),
            )),
            events,
            focused: true,
            ..Default::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        let app = &mut self.app;
        let mut output = self.ctx.run_ui(input, |ui| {
            eframe::App::logic(app, ui.ctx(), &mut frame);
            eframe::App::ui(app, ui, &mut frame);
        });
        output.textures_delta.clear();
        let update = output.platform_output.accesskit_update.unwrap();
        let focused = update.nodes.iter().find(|(id, _)| *id == update.focus);
        self.focused = focused
            .and_then(|(_, node)| node.label().or(node.value()))
            .unwrap_or_default()
            .to_owned();
    }

    /// Draws frames until the background jobs are done and shown.
    pub(super) fn settle(&mut self) {
        for _ in 0..500 {
            self.frame(vec![]);
            if !self.app.jobs.busy() {
                self.frame(vec![]);
                self.frame(vec![]);
                if !self.app.jobs.busy() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the jobs never finished");
    }

    /// Presses and lets go of `key`, then lets its effects finish.
    fn press(&mut self, key: Key) {
        self.press_with(Modifiers::NONE, key);
    }

    fn press_with(&mut self, modifiers: Modifiers, key: Key) {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(vec![event(true), event(false)]);
        self.settle();
    }

    fn click(&mut self, pos: egui::Pos2) {
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.settle();
    }

    /// Presses Tab until the widget called `name` has the keyboard.
    fn tab_to(&mut self, name: &str) {
        for _ in 0..200 {
            self.press(Key::Tab);
            if self.focused == name {
                return;
            }
        }
        panic!("Tab never reached {name}");
    }

    fn quick_slot(&self) -> Option<String> {
        let snapshots = api::game_snapshots(&self.fixture.ctx(), "ds3").unwrap();
        snapshots.quick.current
    }

    /// The label saved for snapshot `id`.
    fn saved_label(&self, id: &str) -> Option<String> {
        let shown = api::show_snapshot(&self.fixture.ctx(), id).unwrap();
        shown.snapshot.label
    }

    fn set_label(&mut self, id: &str, label: &str) {
        api::label_snapshot(&self.fixture.ctx(), id, Some(label)).unwrap();
        self.app.reload_snapshots();
        self.settle();
    }
}

#[test]
fn a_delete_stopped_partway_updates_the_table_and_offers_undo() {
    let (mut window, [oldest, middle, newest]) = Window::open();
    api::delete_snapshot(&window.fixture.ctx(), &middle).unwrap();
    let delete = |ids: &[&String]| Job::Organize {
        game: "ds3".into(),
        action: Organize::Delete {
            ids: ids.iter().map(|id| (*id).clone()).collect(),
        },
    };

    window.app.jobs.spawn(delete(&[&newest, &middle, &oldest]));
    window.settle();
    assert_eq!(window.app.table_order, [oldest.as_str()]);
    assert_eq!(
        window.app.quick.as_ref().unwrap().current.as_ref(),
        Some(&oldest)
    );

    window.frame(vec![Event::Key {
        key: Key::Z,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    }]);
    window.settle();
    assert_eq!(window.app.table_order, [newest, oldest]);
}

#[test]
fn a_failed_delete_reloads_the_table() {
    let (mut window, [oldest, middle, newest]) = Window::open();
    api::delete_snapshot(&window.fixture.ctx(), &middle).unwrap();

    window.app.jobs.spawn(Job::Organize {
        game: "ds3".into(),
        action: Organize::Delete { ids: vec![middle] },
    });
    window.settle();
    assert_eq!(window.app.table_order, [newest, oldest]);
}

#[test]
fn renaming_a_filtered_out_snapshot_starts_from_its_label() {
    let (mut window, [_, middle, newest]) = Window::open();
    window.set_label(&middle, "Margit");
    window.app.select_snapshot(Some(newest));
    window.app.details_open = false;
    window.settle();
    window.press(Key::ArrowDown);
    assert_eq!(window.app.selected_snapshot.as_ref(), Some(&middle));
    window.app.text_filter = "no such snapshot".into();
    window.settle();

    window.press(Key::F2);
    assert_eq!(window.app.label_edit, "Margit");
    window.click(egui::pos2(560.0, 700.0));

    assert_eq!(window.saved_label(&middle).as_deref(), Some("Margit"));
}

#[test]
fn enter_and_space_on_a_focused_button_only_press_it() {
    let (mut window, [oldest, _, newest]) = Window::open();
    window.app.select_snapshot(Some(oldest));
    window.settle();
    window.tab_to("Hotkey target");

    window.press(Key::Enter);
    assert_eq!(window.quick_slot().as_ref(), Some(&newest));
    window.press(Key::Space);
    assert!(window.app.details_open);
}

#[test]
fn enter_and_space_reach_the_table_when_nothing_is_focused() {
    let (mut window, [oldest, ..]) = Window::open();
    window.app.select_snapshot(Some(oldest.clone()));
    window.settle();

    window.press(Key::Space);
    assert!(!window.app.details_open);
    window.press(Key::Enter);
    assert_eq!(window.quick_slot(), Some(oldest));
}

#[test]
fn enter_in_a_text_field_leaves_the_quick_slot() {
    let (mut window, [oldest, _, newest]) = Window::open();
    window.app.select_snapshot(Some(oldest));
    window.settle();

    window.press_with(Modifiers::COMMAND, Key::F);
    window.frame(vec![Event::Text("quick".into())]);
    window.press(Key::Enter);
    assert_eq!(window.app.text_filter, "quick");
    assert_eq!(window.quick_slot().as_ref(), Some(&newest));

    window.app.focus_label = true;
    window.settle();
    window.press(Key::Enter);
    assert_eq!(window.quick_slot().as_ref(), Some(&newest));
}

#[test]
fn esc_in_a_text_field_leaves_the_details_open() {
    let (mut window, [oldest, ..]) = Window::open();
    window.app.select_snapshot(Some(oldest.clone()));
    window.settle();

    window.press_with(Modifiers::COMMAND, Key::F);
    window.frame(vec![Event::Text("quick".into())]);
    window.press(Key::Escape);
    assert_eq!(window.app.text_filter, "");
    assert!(window.app.details_open);

    window.app.focus_label = true;
    window.settle();
    window.frame(vec![Event::Text("typed".into())]);
    window.press(Key::Escape);
    assert_eq!(window.saved_label(&oldest), None);
    assert!(window.app.details_open);

    window.press(Key::Escape);
    assert!(!window.app.details_open);
}
