//! The checkpoint card for the practice loop.
//!
//! Answers "where will Quickload put me back?" using only the confirmed quick
//! slot from the core. The view model is built by [`build_model`] as a pure
//! function of app state; [`show`] renders it and returns any [`CardAction`]
//! triggered this frame.

use super::format::{kind_name, short_id};
use crate::{
    icons::{self, Icon, Tone},
    theme::{self, Tokens},
};
use chrono::{DateTime, Local, NaiveDate};
use eframe::egui::{
    self, Align, Atom, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Mesh,
    Pos2, Rect, Response, RichText, Role, Sense, Shape, Stroke, StrokeKind, TextStyle, Ui, Vec2,
    WidgetInfo, pos2, vec2,
};
use savecore::{
    snapshot::SnapshotKind,
    types::{QuickSelection, QuickSlotsResult, SnapshotSummary},
};
use std::time::Duration;

/// How long the border and subtle fill flash last after a quicksave or
/// quickload lands.
pub const FLASH_DURATION: Duration = Duration::from_millis(650);

/// Card inner width below which the Quicksave / Quickload buttons wrap under
/// the headline instead of sitting in a right-hand column.
pub const WRAP_WIDTH: f32 = 540.0;

const HINT_TEXT: &str = "Quit to the title screen before Quickload, then Continue";
const MIN_BUTTON_WIDTH: f32 = 152.0;
const BUTTON_HEIGHT: f32 = 32.0;
const COLUMN_GAP: f32 = 16.0;
const MIN_INFO_WIDTH: f32 = 320.0;

/// Inputs needed to compute what the checkpoint card displays.
pub struct CardInput<'a> {
    pub game_slug: &'a str,
    /// Only the confirmed quick slot from the core (never an optimistic value).
    pub quick: Option<&'a QuickSlotsResult>,
    pub snapshots: &'a [SnapshotSummary],
    /// A quick slot change is in flight; the card keeps showing the
    /// confirmed slot and only disables stepping.
    pub quick_change_busy: bool,
    pub running: bool,
    pub hub_busy: bool,
    pub quicksave_key: &'a str,
    pub quickload_key: &'a str,
    pub hotkeys_enabled: bool,
    pub hotkeys_route_to_game: bool,
    pub hint_dismissed: bool,
    pub today: NaiveDate,
}

/// Configured hotkey labels shown as keycaps on the Quicksave and Quickload
/// buttons when global hotkeys currently route to this game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keycaps {
    pub quicksave: String,
    pub quickload: String,
}

/// State of the `‹ Older · n of N · Newer › · ⤒ Newest` stepper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stepper {
    /// 1-based `(n, N)` in chronological (oldest → newest) time order of
    /// quicksaves when the confirmed quick slot is a quicksave.
    pub position: Option<(usize, usize)>,
    pub can_older: bool,
    pub can_newer: bool,
    pub can_newest: bool,
    pub busy: bool,
}

/// Confirmed quick slot details shown in the card body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadySlot {
    pub snapshot_id: String,
    pub headline: String,
    pub headline_is_fallback: bool,
    pub meta: String,
    /// True when the snapshot is present in the loaded snapshot list so
    /// clicking the headline can select and scroll to it.
    pub clickable: bool,
}

/// What the main body of the checkpoint card represents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardState {
    Ready(ReadySlot),
    Problem {
        summary: String,
        guidance: String,
        detail: String,
    },
    Empty {
        headline: String,
        detail: String,
    },
}

/// Everything the checkpoint card renders, computed purely from app state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointCardModel {
    pub marker: Icon,
    pub eyebrow: &'static str,
    pub state: CardState,
    pub stepper: Stepper,
    pub can_quicksave: bool,
    pub can_quickload: bool,
    pub keycaps: Option<Keycaps>,
    pub quicksave_key: String,
    pub quickload_key: String,
    pub running: bool,
    pub show_hint: bool,
    /// Reserved slot for #51 (attempt count on the checkpoint card).
    /// Always `None` until #51 populates it; `None` and `Some(0)` stay hidden.
    pub attempts: Option<u32>,
}

/// Optional background art drawn on the right side of the card under a
/// panel-color scrim (reserved for #52: cached Steam hero art).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardBackdrop {
    pub texture_id: egui::TextureId,
    pub uv: Rect,
}

/// User actions emitted by the checkpoint card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardAction {
    Quicksave,
    Quickload,
    Step(QuickSelection),
    RevealSnapshot(String),
    DismissHint,
}

/// Which marker glyph represents the quick slot for `game_slug`.
///
/// Defaults to [`Icon::Flame`] until #53 adds per-game rest-point glyphs.
pub fn marker_for_game(_game_slug: &str) -> Icon {
    Icon::Flame
}

/// Computes the flash intensity in `0.0..=1.0` for a quick event that landed
/// `elapsed` ago, easing smoothly down to `0.0` at [`FLASH_DURATION`].
pub fn flash_intensity(elapsed: Duration) -> f32 {
    if elapsed >= FLASH_DURATION {
        return 0.0;
    }
    let progress = elapsed.as_secs_f32() / FLASH_DURATION.as_secs_f32();
    let remaining = (1.0 - progress).clamp(0.0, 1.0);
    remaining * remaining
}

/// Pure view-model builder for the checkpoint card.
pub fn build_model(input: &CardInput<'_>) -> CheckpointCardModel {
    let quick = input.quick;
    let quicksaves = quick.map(|q| q.quicksaves.as_slice()).unwrap_or(&[]);
    let pending = input.quick_change_busy;

    let (state, stepper) = if let Some(problem) = quick.and_then(|q| q.problem.as_deref()) {
        let has_quicksaves = !quicksaves.is_empty();
        let guidance = if has_quicksaves {
            "Click a snapshot's marker to make it the quick slot, or choose Newest to repair it."
                .to_string()
        } else {
            "Quicksave, or click a snapshot's marker to make it the quick slot, to repair it."
                .to_string()
        };
        (
            CardState::Problem {
                summary: "Quick slot unreadable".to_string(),
                guidance,
                detail: problem.to_string(),
            },
            Stepper {
                position: None,
                can_older: false,
                can_newer: false,
                can_newest: has_quicksaves,
                busy: pending,
            },
        )
    } else if let Some(current_id) = quick.and_then(|q| q.current.as_deref()) {
        let in_list = input.snapshots.iter().find(|s| s.id == current_id);
        let summary = in_list.or_else(|| quicksaves.iter().find(|s| s.id == current_id));
        let slot = match summary {
            Some(snapshot) => {
                let label = snapshot
                    .label
                    .as_deref()
                    .map(str::trim)
                    .filter(|label| !label.is_empty());
                let (headline, headline_is_fallback) = match label {
                    Some(label) => (label.to_string(), false),
                    None => (fallback_headline(snapshot, input.today), true),
                };
                ReadySlot {
                    snapshot_id: current_id.to_string(),
                    headline,
                    headline_is_fallback,
                    meta: format_meta(snapshot, input.today),
                    clickable: in_list.is_some(),
                }
            }
            None => ReadySlot {
                snapshot_id: current_id.to_string(),
                headline: short_id(current_id).to_string(),
                headline_is_fallback: true,
                meta: current_id.to_string(),
                clickable: false,
            },
        };

        let stepper = build_stepper(current_id, quicksaves, pending);
        (CardState::Ready(slot), stepper)
    } else {
        let detail = if input.hotkeys_enabled && !input.quicksave_key.trim().is_empty() {
            format!("Press {} in game to make one.", input.quicksave_key.trim())
        } else {
            "Click Quicksave to make one.".to_string()
        };
        (
            CardState::Empty {
                headline: "No quicksave yet".to_string(),
                detail,
            },
            Stepper {
                position: None,
                can_older: false,
                can_newer: false,
                can_newest: !quicksaves.is_empty(),
                busy: pending,
            },
        )
    };

    let keycaps = input.hotkeys_route_to_game.then(|| Keycaps {
        quicksave: input.quicksave_key.trim().to_string(),
        quickload: input.quickload_key.trim().to_string(),
    });

    let can_quickload = !input.hub_busy && matches!(state, CardState::Ready(_));

    CheckpointCardModel {
        marker: marker_for_game(input.game_slug),
        eyebrow: "QUICKLOAD RESTORES",
        state,
        stepper,
        can_quicksave: !input.hub_busy,
        can_quickload,
        keycaps,
        quicksave_key: input.quicksave_key.trim().to_string(),
        quickload_key: input.quickload_key.trim().to_string(),
        running: input.running,
        show_hint: input.running && !input.hint_dismissed,
        attempts: None,
    }
}

fn build_stepper(current_id: &str, quicksaves: &[SnapshotSummary], busy: bool) -> Stepper {
    let older_count = quicksaves
        .iter()
        .filter(|q| q.id.as_str() < current_id)
        .count();
    let newer_count = quicksaves
        .iter()
        .filter(|q| q.id.as_str() > current_id)
        .count();
    let is_quicksave = quicksaves.iter().any(|q| q.id == current_id);
    let newest_id = quicksaves.iter().map(|q| q.id.as_str()).max();

    Stepper {
        position: is_quicksave.then_some((older_count + 1, quicksaves.len())),
        can_older: older_count > 0,
        can_newer: newer_count > 0,
        can_newest: newest_id.is_some_and(|newest| newest != current_id),
        busy,
    }
}

fn fallback_headline(snapshot: &SnapshotSummary, today: NaiveDate) -> String {
    let kind = super::format::kind_title(snapshot);
    let time = format_short_time(snapshot, today);
    format!("{kind} · {time}")
}

fn format_meta(snapshot: &SnapshotSummary, today: NaiveDate) -> String {
    let mut parts = vec![
        kind_name(snapshot).to_string(),
        format_meta_time(snapshot, today),
    ];
    if let Some(folder) = snapshot
        .folder
        .as_deref()
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
    {
        parts.push(folder.to_string());
    }
    parts.join(" · ")
}

fn parsed_local_time(snapshot: &SnapshotSummary) -> Option<DateTime<Local>> {
    snapshot
        .created_at
        .as_deref()
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.with_timezone(&Local))
}

fn format_short_time(snapshot: &SnapshotSummary, today: NaiveDate) -> String {
    let Some(at) = parsed_local_time(snapshot) else {
        return short_id(&snapshot.id).to_string();
    };
    let date = at.date_naive();
    if date == today {
        at.format("%H:%M").to_string()
    } else if Some(date) == today.pred_opt() {
        format!("yesterday {}", at.format("%H:%M"))
    } else {
        at.format("%Y-%m-%d %H:%M").to_string()
    }
}

fn format_meta_time(snapshot: &SnapshotSummary, today: NaiveDate) -> String {
    let Some(at) = parsed_local_time(snapshot) else {
        return short_id(&snapshot.id).to_string();
    };
    let date = at.date_naive();
    if date == today {
        format!("today {}", at.format("%H:%M"))
    } else if Some(date) == today.pred_opt() {
        format!("yesterday {}", at.format("%H:%M"))
    } else {
        at.format("%Y-%m-%d %H:%M").to_string()
    }
}

/// Draws the checkpoint card and returns any action the user triggered.
pub fn show(
    ui: &mut Ui,
    model: &CheckpointCardModel,
    flash: f32,
    backdrop: Option<CardBackdrop>,
) -> Option<CardAction> {
    let flash = flash.clamp(0.0, 1.0);
    if flash > 0.0 {
        ui.ctx().request_repaint();
    }

    let tokens = theme::tokens(ui.ctx());
    let is_problem = matches!(model.state, CardState::Problem { .. });
    let corner_radius = CornerRadius::same(8);
    let card_fill = if !is_problem && flash > 0.0 {
        mix(tokens.surfaces.panel, tokens.accent, 0.12 * flash)
    } else {
        tokens.surfaces.panel
    };
    let border_stroke = if is_problem {
        Stroke::new(1.5, tokens.warn)
    } else if flash > 0.0 {
        Stroke::new(1.5 + 0.75 * flash, tokens.accent)
    } else if model.running {
        Stroke::new(1.5, tokens.accent)
    } else {
        Stroke::new(1.0, tokens.line)
    };

    let mut action = None;
    let glow_idx = ui.painter().add(Shape::Noop);

    let mut prepared = Frame::new()
        .fill(card_fill)
        .stroke(border_stroke)
        .corner_radius(corner_radius)
        .inner_margin(Margin::symmetric(14, 12))
        .outer_margin(Margin::same(4))
        .begin(ui);

    // Reserve the bottom-most shape inside the card so optional backdrop art
    // and its gradient scrim paint over the frame fill and behind all content.
    let backdrop_idx = prepared.content_ui.painter().add(Shape::Noop);

    {
        let ui = &mut prepared.content_ui;
        ui.set_width(ui.available_width());

        let buttons_width = measure_buttons_width(ui, model.keycaps.as_ref());
        let narrow = ui.available_width() < WRAP_WIDTH.max(buttons_width + MIN_INFO_WIDTH);

        if narrow {
            draw_eyebrow(ui, model, &tokens);
            ui.add_space(4.0);
            if let Some(a) = draw_headline(ui, model, &tokens) {
                action = Some(a);
            }
            ui.add_space(2.0);
            draw_meta(ui, model, &tokens);
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                if let Some(a) = draw_quicksave_button(ui, model, buttons_width, &tokens) {
                    action = Some(a);
                }
                if let Some(a) = draw_quickload_button(ui, model, buttons_width, &tokens) {
                    action = Some(a);
                }
            });
            ui.add_space(8.0);
            if let Some(a) = draw_stepper(ui, &model.stepper, &tokens) {
                action = Some(a);
            }
        } else {
            let info_width = (ui.available_width() - buttons_width - COLUMN_GAP).max(160.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = COLUMN_GAP;
                ui.allocate_ui_with_layout(
                    vec2(info_width, 0.0),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.set_width(info_width);
                        draw_eyebrow(ui, model, &tokens);
                        ui.add_space(4.0);
                        if let Some(a) = draw_headline(ui, model, &tokens) {
                            action = Some(a);
                        }
                        ui.add_space(2.0);
                        draw_meta(ui, model, &tokens);
                        ui.add_space(10.0);
                        if let Some(a) = draw_stepper(ui, &model.stepper, &tokens) {
                            action = Some(a);
                        }
                    },
                );
                ui.allocate_ui_with_layout(
                    vec2(buttons_width, 0.0),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.add_space(6.0);
                        if let Some(a) = draw_quicksave_button(ui, model, buttons_width, &tokens) {
                            action = Some(a);
                        }
                        ui.add_space(6.0);
                        if let Some(a) = draw_quickload_button(ui, model, buttons_width, &tokens) {
                            action = Some(a);
                        }
                    },
                );
            });
        }

        if model.show_hint {
            ui.add_space(8.0);
            let (sep_rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter().line_segment(
                [sep_rect.left_center(), sep_rect.right_center()],
                Stroke::new(1.0, tokens.line.gamma_multiply(0.6)),
            );
            ui.add_space(6.0);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 0.0),
                Layout::right_to_left(Align::TOP),
                |ui| {
                    if ui
                        .small_button("Dismiss")
                        .on_hover_text("Hide this hint")
                        .clicked()
                    {
                        action = Some(CardAction::DismissHint);
                    }
                    ui.with_layout(Layout::left_to_right(Align::TOP), |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(HINT_TEXT).small().color(tokens.dim))
                                .wrap(),
                        );
                    });
                },
            );
        }
    }

    let content_rect = prepared.content_ui.min_rect();
    let card_rect = content_rect.expand2(vec2(14.0, 12.0));

    if let Some(backdrop) = backdrop {
        let shape = build_backdrop_shape(card_rect, card_fill, backdrop);
        prepared.content_ui.painter().set(backdrop_idx, shape);
    }

    let response = prepared.end(ui);
    let final_rect = response.rect;

    if !is_problem && (model.running || flash > 0.0) {
        let strength = ((if model.running { 0.45 } else { 0.0 }) + 0.55 * flash).min(1.0);
        let glow = Shape::Vec(vec![
            Shape::rect_stroke(
                final_rect.expand(1.5),
                CornerRadius::same(9),
                Stroke::new(2.0, tokens.accent.gamma_multiply(0.32 * strength)),
                StrokeKind::Outside,
            ),
            Shape::rect_stroke(
                final_rect.expand(3.5),
                CornerRadius::same(11),
                Stroke::new(3.0, tokens.accent.gamma_multiply(0.14 * strength)),
                StrokeKind::Outside,
            ),
        ]);
        ui.painter().set(glow_idx, glow);
    }

    action
}

/// Paints optional background art on the right side of the card beneath a
/// horizontal scrim from `card_fill` so text and buttons remain readable.
fn build_backdrop_shape(card_rect: Rect, card_fill: Color32, backdrop: CardBackdrop) -> Shape {
    let art_rect = Rect::from_min_max(
        pos2(card_rect.left() + card_rect.width() * 0.35, card_rect.top()),
        card_rect.right_bottom(),
    );
    let mut image_mesh = Mesh::with_texture(backdrop.texture_id);
    image_mesh.add_rect_with_uv(art_rect, backdrop.uv, Color32::WHITE);

    let mut scrim = Mesh::default();
    let fade_start = art_rect.left();
    let fade_end = art_rect.right();
    let opaque = card_fill;
    let soft = Color32::from_rgba_unmultiplied(card_fill.r(), card_fill.g(), card_fill.b(), 110);
    let top_l = scrim.vertices.len() as u32;
    scrim.colored_vertex(pos2(fade_start, art_rect.top()), opaque);
    scrim.colored_vertex(pos2(fade_end, art_rect.top()), soft);
    scrim.colored_vertex(pos2(fade_end, art_rect.bottom()), soft);
    scrim.colored_vertex(pos2(fade_start, art_rect.bottom()), opaque);
    scrim.add_triangle(top_l, top_l + 1, top_l + 2);
    scrim.add_triangle(top_l, top_l + 2, top_l + 3);

    Shape::Vec(vec![Shape::mesh(image_mesh), Shape::mesh(scrim)])
}

fn draw_eyebrow(ui: &mut Ui, model: &CheckpointCardModel, tokens: &Tokens) {
    let is_problem = matches!(model.state, CardState::Problem { .. });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
        let (icon, tone) = if is_problem {
            (Icon::Warning, Tone::Warn)
        } else {
            (model.marker, Tone::Accent)
        };
        icons::paint_toned(ui, rect, icon, tone);
        let text_color = if is_problem { tokens.warn } else { tokens.dim };
        ui.label(
            RichText::new(model.eyebrow)
                .small()
                .strong()
                .color(text_color),
        );
    });
}

fn draw_headline(ui: &mut Ui, model: &CheckpointCardModel, tokens: &Tokens) -> Option<CardAction> {
    match &model.state {
        CardState::Ready(slot) => {
            if slot.clickable {
                let mut text = RichText::new(&slot.headline)
                    .size(17.0)
                    .strong()
                    .color(tokens.ink);
                let id = ui.make_persistent_id(("checkpoint_headline", &slot.snapshot_id));
                let hovered = ui
                    .ctx()
                    .memory(|mem| mem.data.get_temp::<bool>(id))
                    .unwrap_or(false);
                if hovered {
                    text = text.underline();
                }
                let response = ui
                    .add(egui::Label::new(text).truncate().sense(Sense::click()))
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(format!(
                        "{}\nClick to jump to this snapshot in the list.",
                        slot.headline
                    ));
                ui.ctx()
                    .memory_mut(|mem| mem.data.insert_temp(id, response.hovered()));
                response.widget_info(|| {
                    WidgetInfo::labeled(Role::Button, true, format!("Jump to {}", slot.headline))
                });
                if response.clicked() {
                    return Some(CardAction::RevealSnapshot(slot.snapshot_id.clone()));
                }
            } else {
                ui.add(
                    egui::Label::new(
                        RichText::new(&slot.headline)
                            .size(17.0)
                            .strong()
                            .color(tokens.ink),
                    )
                    .truncate(),
                );
            }
            None
        }
        CardState::Problem {
            summary, detail, ..
        } => {
            ui.add(
                egui::Label::new(
                    RichText::new(summary)
                        .size(16.0)
                        .strong()
                        .color(tokens.warn),
                )
                .wrap(),
            )
            .on_hover_text(detail);
            None
        }
        CardState::Empty { headline, .. } => {
            ui.add(
                egui::Label::new(
                    RichText::new(headline)
                        .size(16.0)
                        .strong()
                        .color(tokens.body),
                )
                .wrap(),
            );
            None
        }
    }
}

fn draw_meta(ui: &mut Ui, model: &CheckpointCardModel, tokens: &Tokens) {
    match &model.state {
        CardState::Ready(slot) => {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add(egui::Label::new(RichText::new(&slot.meta).color(tokens.dim)).wrap());
                // Slot for #51 (attempt count on the checkpoint card).
                if let Some(attempts) = model.attempts.filter(|&count| count > 0) {
                    ui.label(RichText::new(format!("· attempt {attempts}")).color(tokens.dim));
                }
            });
        }
        CardState::Problem {
            guidance, detail, ..
        } => {
            ui.add(egui::Label::new(RichText::new(guidance).color(tokens.dim)).wrap())
                .on_hover_text(detail);
        }
        CardState::Empty { detail, .. } => {
            ui.add(egui::Label::new(RichText::new(detail).color(tokens.dim)).wrap());
        }
    }
}

fn draw_stepper(ui: &mut Ui, stepper: &Stepper, tokens: &Tokens) -> Option<CardAction> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);

        let older_enabled = stepper.can_older && !stepper.busy;
        let older = ui
            .add_enabled(
                older_enabled,
                egui::Button::new((icons::atom(Icon::ChevronLeft), "Older")).small(),
            )
            .on_hover_text("Step to the older quicksave")
            .on_disabled_hover_text(if stepper.busy {
                "Updating quick slot…"
            } else {
                "No older quicksave"
            });
        if older.clicked() {
            action = Some(CardAction::Step(QuickSelection::Older));
        }

        if let Some((n, total)) = stepper.position {
            ui.label(
                RichText::new(format!("{n} of {total}"))
                    .small()
                    .color(tokens.dim),
            );
        }

        let newer_enabled = stepper.can_newer && !stepper.busy;
        let newer = ui
            .add_enabled(
                newer_enabled,
                egui::Button::new(("Newer", icons::atom(Icon::ChevronRight))).small(),
            )
            .on_hover_text("Step to the newer quicksave")
            .on_disabled_hover_text(if stepper.busy {
                "Updating quick slot…"
            } else {
                "No newer quicksave"
            });
        if newer.clicked() {
            action = Some(CardAction::Step(QuickSelection::Newer));
        }

        let newest_enabled = stepper.can_newest && !stepper.busy;
        let newest = ui
            .add_enabled(
                newest_enabled,
                egui::Button::new((newest_atom(), "Newest")).small(),
            )
            .on_hover_text("Jump to the newest quicksave")
            .on_disabled_hover_text(if stepper.busy {
                "Updating quick slot…"
            } else {
                "Already at the newest quicksave"
            });
        if newest.clicked() {
            action = Some(CardAction::Step(QuickSelection::Newest));
        }

        if stepper.busy {
            ui.add(egui::Spinner::new().size(12.0))
                .on_hover_text("Updating quick slot…");
        }
    });
    action
}

fn draw_quicksave_button(
    ui: &mut Ui,
    model: &CheckpointCardModel,
    width: f32,
    tokens: &Tokens,
) -> Option<CardAction> {
    let keycap = model.keycaps.as_ref().map(|k| k.quicksave.as_str());
    let hover = if model.quicksave_key.is_empty() {
        "Take a quicksave now".to_string()
    } else {
        format!("Take a quicksave now (hotkey: {})", model.quicksave_key)
    };
    let response = action_button(
        ui,
        "Quicksave",
        keycap,
        false,
        model.can_quicksave,
        width,
        tokens,
    )
    .on_hover_text(hover)
    .on_disabled_hover_text("Wait for the current operation to finish.");
    response.clicked().then_some(CardAction::Quicksave)
}

fn draw_quickload_button(
    ui: &mut Ui,
    model: &CheckpointCardModel,
    width: f32,
    tokens: &Tokens,
) -> Option<CardAction> {
    let keycap = model.keycaps.as_ref().map(|k| k.quickload.as_str());
    let hover = if model.quickload_key.is_empty() {
        "Restore the quick slot. Quit to the title screen first, then Continue.".to_string()
    } else {
        format!(
            "Restore the quick slot (hotkey: {}). Quit to the title screen first, then Continue.",
            model.quickload_key
        )
    };
    let disabled_hover = if !matches!(model.state, CardState::Ready(_)) {
        "No quick slot to restore yet."
    } else {
        "Wait for the current operation to finish."
    };
    let response = action_button(
        ui,
        "Quickload",
        keycap,
        true,
        model.can_quickload,
        width,
        tokens,
    )
    .on_hover_text(hover)
    .on_disabled_hover_text(disabled_hover);
    response.clicked().then_some(CardAction::Quickload)
}

fn measure_buttons_width(ui: &Ui, keycaps: Option<&Keycaps>) -> f32 {
    let label_font = TextStyle::Button.resolve(ui.style());
    let keycap_font = TextStyle::Small.resolve(ui.style());
    let measure = |label: &str, keycap: Option<&str>| -> f32 {
        let label_w = ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(label.to_string(), label_font.clone(), Color32::WHITE)
                .size()
                .x
        });
        let keycap_w = keycap.map_or(0.0, |key| {
            let text_w = ui.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(key.to_string(), keycap_font.clone(), Color32::WHITE)
                    .size()
                    .x
            });
            // Gap + keycap horizontal padding + border.
            10.0 + text_w + 12.0
        });
        24.0 + label_w + keycap_w
    };
    let qs = measure("Quicksave", keycaps.map(|k| k.quicksave.as_str()));
    let ql = measure("Quickload", keycaps.map(|k| k.quickload.as_str()));
    MIN_BUTTON_WIDTH.max(qs).max(ql).ceil()
}

/// Colors for an enabled primary (Quickload) button and its keycap, derived
/// purely from theme tokens so text stays ≥ 4.5:1 across every theme.
fn primary_button_palette(tokens: &Tokens) -> (Color32, Color32, Color32, Color32, Color32) {
    let fill = tokens.accent;
    let text = best_contrast_on(fill);
    let away_from_text = if text == Color32::WHITE {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    let hover_fill = mix(fill, away_from_text, 0.12);
    let active_fill = mix(fill, away_from_text, 0.22);
    let keycap_fill = mix(fill, away_from_text, 0.16);
    (fill, hover_fill, active_fill, text, keycap_fill)
}

#[allow(clippy::too_many_arguments)]
fn action_button(
    ui: &mut Ui,
    label: &str,
    keycap: Option<&str>,
    primary: bool,
    enabled: bool,
    width: f32,
    tokens: &Tokens,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, BUTTON_HEIGHT), sense);
    let accessible_label = match keycap {
        Some(key) if !key.is_empty() => format!("{label} ({key})"),
        _ => label.to_string(),
    };
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &accessible_label));

    let response = if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    };

    if ui.is_rect_visible(rect) {
        let hovered = enabled && (response.hovered() || response.has_focus());
        let pressed = enabled && response.is_pointer_button_down_on();

        let (fill, stroke, text_color, keycap_fill, keycap_stroke, keycap_text) =
            if primary && enabled {
                let (base, hover, active, on_accent, cap_fill) = primary_button_palette(tokens);
                let bg = if pressed {
                    active
                } else if hovered {
                    hover
                } else {
                    base
                };
                let border = if hovered {
                    Stroke::new(1.5, on_accent.gamma_multiply(0.5))
                } else {
                    Stroke::new(1.0, base)
                };
                (
                    bg,
                    border,
                    on_accent,
                    cap_fill,
                    Stroke::new(1.0, on_accent.gamma_multiply(0.35)),
                    on_accent,
                )
            } else if enabled {
                let bg = if pressed {
                    tokens.surfaces.pressed
                } else {
                    tokens.surfaces.raised
                };
                let border = if hovered || pressed {
                    Stroke::new(1.0, tokens.accent)
                } else {
                    Stroke::new(1.0, tokens.line)
                };
                (
                    bg,
                    border,
                    tokens.ink,
                    tokens.surfaces.base,
                    Stroke::new(1.0, tokens.line),
                    tokens.dim,
                )
            } else {
                (
                    tokens.surfaces.panel,
                    Stroke::new(1.0, tokens.line.gamma_multiply(0.55)),
                    tokens.dim,
                    tokens.surfaces.panel,
                    Stroke::new(1.0, tokens.line.gamma_multiply(0.45)),
                    tokens.dim,
                )
            };

        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(6),
            fill,
            stroke,
            StrokeKind::Inside,
        );

        let label_font = FontId::proportional(TextStyle::Button.resolve(ui.style()).size);
        let label_galley = painter.layout_no_wrap(label.to_string(), label_font, text_color);

        if let Some(key) = keycap.filter(|key| !key.is_empty()) {
            let cap_font = TextStyle::Small.resolve(ui.style());
            let cap_galley = painter.layout_no_wrap(key.to_string(), cap_font, keycap_text);
            let cap_pad = vec2(6.0, 2.0);
            let cap_size = cap_galley.size() + cap_pad * 2.0;
            let cap_rect = Rect::from_min_size(
                pos2(
                    rect.right() - 10.0 - cap_size.x,
                    rect.center().y - cap_size.y * 0.5,
                ),
                cap_size,
            );
            painter.rect(
                cap_rect,
                CornerRadius::same(4),
                keycap_fill,
                keycap_stroke,
                StrokeKind::Inside,
            );
            painter.galley(
                pos2(
                    cap_rect.center().x - cap_galley.size().x * 0.5,
                    cap_rect.center().y - cap_galley.size().y * 0.5,
                ),
                cap_galley,
                keycap_text,
            );
            painter.galley(
                pos2(
                    rect.left() + 12.0,
                    rect.center().y - label_galley.size().y * 0.5,
                ),
                label_galley,
                text_color,
            );
        } else {
            painter.galley(
                pos2(
                    rect.center().x - label_galley.size().x * 0.5,
                    rect.center().y - label_galley.size().y * 0.5,
                ),
                label_galley,
                text_color,
            );
        }
    }

    response
}

/// Painted upward-arrow-to-bar glyph (`⤒`) for the Newest button, snapped to
/// the physical pixel grid like [`crate::icons`].
fn newest_atom<'a>() -> Atom<'a> {
    Atom::paint(Vec2::splat(icons::SIZE), |ui, args| {
        let painter = ui.painter();
        let ppp = painter.pixels_per_point();
        let side = args.rect.width().min(args.rect.height());
        let unit = side / 16.0;
        let to_pixel = |v: f32| (v * ppp).round() / ppp;
        let corner = args.rect.center() - Vec2::splat(side * 0.5);
        let origin = pos2(to_pixel(corner.x), to_pixel(corner.y));
        let pixels = (1.5 * unit * ppp + 1e-3).round().max(1.0);
        let stroke = Stroke::new(pixels / ppp, args.fallback_text_color);
        let snap_offset = if pixels as u32 % 2 == 1 { 0.5 } else { 0.0 };
        let snap = |(x, y): (f32, f32)| -> Pos2 {
            let p = origin + vec2(x, y) * unit;
            let s = |v: f32| ((v * ppp - snap_offset).round() + snap_offset) / ppp;
            pos2(s(p.x), s(p.y))
        };
        // Top bar.
        painter.line_segment([snap((3.0, 2.75)), snap((13.0, 2.75))], stroke);
        // Upward shaft + arrowhead.
        painter.line_segment([snap((8.0, 13.5)), snap((8.0, 5.25))], stroke);
        painter.add(Shape::line(
            vec![snap((4.5, 8.5)), snap((8.0, 5.0)), snap((11.5, 8.5))],
            stroke,
        ));
    })
}

fn best_contrast_on(background: Color32) -> Color32 {
    if theme::contrast(Color32::BLACK, background) >= theme::contrast(Color32::WHITE, background) {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgb(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
    )
}

/// Visual preview of the checkpoint card across themes and widths, used by
/// `cargo run -p saveui --example checkpoint_card`.
pub fn preview_models(today: NaiveDate) -> Vec<(&'static str, CheckpointCardModel, f32)> {
    let ts = format!("{today}T14:21:00+00:00");
    let make =
        |id: &str, kind: SnapshotKind, label: Option<&str>, folder: Option<&str>| SnapshotSummary {
            id: id.into(),
            dir: String::new(),
            game_slug: "elden-ring".into(),
            created_at: Some(ts.clone()),
            kind: Some(kind),
            label: label.map(str::to_string),
            folder: folder.map(str::to_string),
            steam_id64: None,
            file_count: Some(1),
            archive_size: Some(4096),
            integrity: savecore::types::SnapshotIntegrity::Unchecked,
            warnings: Vec::new(),
        };
    let qs = vec![
        make(
            "elden-ring/20261212T142500.000Z",
            SnapshotKind::Quick,
            None,
            None,
        ),
        make(
            "elden-ring/20261212T142300.000Z",
            SnapshotKind::Quick,
            None,
            None,
        ),
        make(
            "elden-ring/20261212T142100.000Z",
            SnapshotKind::Quick,
            Some("Margit, fog gate"),
            Some("Bosses"),
        ),
        make(
            "elden-ring/20261212T141500.000Z",
            SnapshotKind::Quick,
            None,
            None,
        ),
        make(
            "elden-ring/20261212T141000.000Z",
            SnapshotKind::Quick,
            None,
            None,
        ),
    ];
    let quick_labelled = QuickSlotsResult {
        game_slug: "elden-ring".into(),
        current: Some("elden-ring/20261212T142100.000Z".into()),
        problem: None,
        quicksaves: qs.clone(),
    };
    let quick_unlabelled = QuickSlotsResult {
        game_slug: "elden-ring".into(),
        current: Some("elden-ring/20261212T142500.000Z".into()),
        problem: None,
        quicksaves: qs.clone(),
    };
    let quick_empty = QuickSlotsResult {
        game_slug: "elden-ring".into(),
        current: None,
        problem: None,
        quicksaves: Vec::new(),
    };
    let quick_problem = QuickSlotsResult {
        game_slug: "elden-ring".into(),
        current: None,
        problem: Some("quick.json: expected value at line 1 column 2".into()),
        quicksaves: qs.clone(),
    };

    let base = |quick| CardInput {
        game_slug: "elden-ring",
        quick: Some(quick),
        snapshots: &qs,
        quick_change_busy: false,
        running: true,
        hub_busy: false,
        quicksave_key: "F5",
        quickload_key: "F9",
        hotkeys_enabled: true,
        hotkeys_route_to_game: true,
        hint_dismissed: false,
        today,
    };

    vec![
        (
            "Running · labelled · hotkeys routed",
            build_model(&base(&quick_labelled)),
            0.0,
        ),
        (
            "Running · flash landed",
            build_model(&CardInput {
                hint_dismissed: true,
                ..base(&quick_unlabelled)
            }),
            0.85,
        ),
        (
            "Idle · hotkeys routed elsewhere (no keycaps)",
            build_model(&CardInput {
                running: false,
                hotkeys_route_to_game: false,
                ..base(&quick_labelled)
            }),
            0.0,
        ),
        (
            "Empty state",
            build_model(&CardInput {
                snapshots: &[],
                running: false,
                ..base(&quick_empty)
            }),
            0.0,
        ),
        (
            "Quick slot problem",
            build_model(&CardInput {
                running: false,
                ..base(&quick_problem)
            }),
            0.0,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use savecore::types::SnapshotIntegrity;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 12).unwrap()
    }

    fn local_rfc3339(date: NaiveDate, hour: u32, minute: u32) -> String {
        let naive = date.and_hms_opt(hour, minute, 0).unwrap();
        Local
            .from_local_datetime(&naive)
            .single()
            .unwrap()
            .to_rfc3339()
    }

    fn snap(
        id: &str,
        kind: Option<SnapshotKind>,
        label: Option<&str>,
        folder: Option<&str>,
        created_at: Option<String>,
    ) -> SnapshotSummary {
        SnapshotSummary {
            id: id.into(),
            dir: String::new(),
            game_slug: "elden-ring".into(),
            created_at,
            kind,
            label: label.map(str::to_string),
            folder: folder.map(str::to_string),
            steam_id64: None,
            file_count: Some(1),
            archive_size: Some(2048),
            integrity: SnapshotIntegrity::Unchecked,
            warnings: Vec::new(),
        }
    }

    fn base_input<'a>(
        quick: Option<&'a QuickSlotsResult>,
        snapshots: &'a [SnapshotSummary],
    ) -> CardInput<'a> {
        CardInput {
            game_slug: "elden-ring",
            quick,
            snapshots,
            quick_change_busy: false,
            running: false,
            hub_busy: false,
            quicksave_key: "F5",
            quickload_key: "F9",
            hotkeys_enabled: true,
            hotkeys_route_to_game: true,
            hint_dismissed: false,
            today: today(),
        }
    }

    #[test]
    fn headline_uses_label_when_present_and_falls_back_to_kind_and_time() {
        let now_str = local_rfc3339(today(), 14, 21);
        let yesterday = today().pred_opt().unwrap();
        let yesterday_str = local_rfc3339(yesterday, 23, 5);
        let older = NaiveDate::from_ymd_opt(2026, 11, 3).unwrap();
        let older_str = local_rfc3339(older, 9, 45);

        let labelled = snap(
            "elden-ring/20261212T142100.000Z",
            Some(SnapshotKind::Quick),
            Some("Margit, fog gate"),
            Some("Bosses"),
            Some(now_str.clone()),
        );
        let unlabelled_today = snap(
            "elden-ring/20261212T142100.000Z",
            Some(SnapshotKind::Quick),
            None,
            None,
            Some(now_str),
        );
        let unlabelled_manual_yesterday = snap(
            "elden-ring/20261211T230500.000Z",
            Some(SnapshotKind::Manual),
            Some("   "),
            Some("Any%"),
            Some(yesterday_str),
        );
        let unlabelled_auto_older = snap(
            "elden-ring/20261103T094500.000Z",
            Some(SnapshotKind::Auto),
            None,
            None,
            Some(older_str),
        );

        let snapshots = vec![
            labelled.clone(),
            unlabelled_manual_yesterday.clone(),
            unlabelled_auto_older.clone(),
        ];
        let quick = QuickSlotsResult {
            game_slug: "elden-ring".into(),
            current: Some(labelled.id.clone()),
            problem: None,
            quicksaves: vec![labelled.clone()],
        };
        let model = build_model(&base_input(Some(&quick), &snapshots));
        let CardState::Ready(slot) = model.state else {
            panic!("expected ready state");
        };
        assert_eq!(slot.headline, "Margit, fog gate");
        assert!(!slot.headline_is_fallback);
        assert_eq!(slot.meta, "quick · today 14:21 · Bosses");
        assert!(slot.clickable);
        assert_eq!(model.attempts, None);

        let quick_unlabelled = QuickSlotsResult {
            game_slug: "elden-ring".into(),
            current: Some(unlabelled_today.id.clone()),
            problem: None,
            quicksaves: vec![unlabelled_today.clone()],
        };
        let model = build_model(&base_input(Some(&quick_unlabelled), &[unlabelled_today]));
        let CardState::Ready(slot) = model.state else {
            panic!("expected ready state");
        };
        assert_eq!(slot.headline, "Quicksave · 14:21");
        assert!(slot.headline_is_fallback);
        assert_eq!(slot.meta, "quick · today 14:21");

        let quick_yesterday = QuickSlotsResult {
            game_slug: "elden-ring".into(),
            current: Some(unlabelled_manual_yesterday.id.clone()),
            problem: None,
            quicksaves: Vec::new(),
        };
        let model = build_model(&base_input(Some(&quick_yesterday), &snapshots));
        let CardState::Ready(slot) = model.state else {
            panic!("expected ready state");
        };
        assert_eq!(slot.headline, "Manual snapshot · yesterday 23:05");
        assert!(slot.headline_is_fallback);
        assert_eq!(slot.meta, "manual · yesterday 23:05 · Any%");

        let quick_older = QuickSlotsResult {
            game_slug: "elden-ring".into(),
            current: Some(unlabelled_auto_older.id.clone()),
            problem: None,
            quicksaves: Vec::new(),
        };
        let model = build_model(&base_input(Some(&quick_older), &snapshots));
        let CardState::Ready(slot) = model.state else {
            panic!("expected ready state");
        };
        assert_eq!(slot.headline, "Auto-backup · 2026-11-03 09:45");
        assert_eq!(slot.meta, "auto · 2026-11-03 09:45");
    }

    #[test]
    fn stepper_position_and_directions_follow_time_order_of_quicksaves() {
        let q1 = snap(
            "elden-ring/20261212T100000.000Z",
            Some(SnapshotKind::Quick),
            None,
            None,
            None,
        );
        let q2 = snap(
            "elden-ring/20261212T110000.000Z",
            Some(SnapshotKind::Quick),
            None,
            None,
            None,
        );
        let q3 = snap(
            "elden-ring/20261212T120000.000Z",
            Some(SnapshotKind::Quick),
            None,
            None,
            None,
        );
        let manual_mid = snap(
            "elden-ring/20261212T113000.000Z",
            Some(SnapshotKind::Manual),
            Some("Before boss"),
            None,
            None,
        );
        // Core returns quicksaves newest-first.
        let quicksaves = vec![q3.clone(), q2.clone(), q1.clone()];
        let all = vec![q3.clone(), manual_mid.clone(), q2.clone(), q1.clone()];

        // Oldest: 1 of 3 -> cannot go older, can go newer and newest.
        let quick = QuickSlotsResult {
            game_slug: "elden-ring".into(),
            current: Some(q1.id.clone()),
            problem: None,
            quicksaves: quicksaves.clone(),
        };
        let s = build_model(&base_input(Some(&quick), &all)).stepper;
        assert_eq!(s.position, Some((1, 3)));
        assert!(!s.can_older);
        assert!(s.can_newer);
        assert!(s.can_newest);

        // Middle: 2 of 3 -> all directions enabled.
        let quick = QuickSlotsResult {
            current: Some(q2.id.clone()),
            ..quick.clone()
        };
        let s = build_model(&base_input(Some(&quick), &all)).stepper;
        assert_eq!(s.position, Some((2, 3)));
        assert!(s.can_older);
        assert!(s.can_newer);
        assert!(s.can_newest);

        // Newest: 3 of 3 -> can go older, cannot go newer or newest.
        let quick = QuickSlotsResult {
            current: Some(q3.id.clone()),
            ..quick.clone()
        };
        let s = build_model(&base_input(Some(&quick), &all)).stepper;
        assert_eq!(s.position, Some((3, 3)));
        assert!(s.can_older);
        assert!(!s.can_newer);
        assert!(!s.can_newest);

        // Manual snapshot between q2 and q3: not one of the quicksaves,
        // so no "n of N", yet Older/Newer/Newest all resolve in time order.
        let quick = QuickSlotsResult {
            current: Some(manual_mid.id.clone()),
            ..quick
        };
        let s = build_model(&base_input(Some(&quick), &all)).stepper;
        assert_eq!(s.position, None);
        assert!(s.can_older);
        assert!(s.can_newer);
        assert!(s.can_newest);
    }

    #[test]
    fn keycaps_show_only_when_hotkeys_route_to_this_game() {
        let q1 = snap(
            "elden-ring/20261212T100000.000Z",
            Some(SnapshotKind::Quick),
            None,
            None,
            None,
        );
        let quick = QuickSlotsResult {
            game_slug: "elden-ring".into(),
            current: Some(q1.id.clone()),
            problem: None,
            quicksaves: vec![q1.clone()],
        };
        let snapshots = [q1];

        let mut input = base_input(Some(&quick), &snapshots);
        input.quicksave_key = "F6";
        input.quickload_key = "Ctrl+F9";
        input.hotkeys_route_to_game = true;
        let routed = build_model(&input);
        assert_eq!(
            routed.keycaps,
            Some(Keycaps {
                quicksave: "F6".into(),
                quickload: "Ctrl+F9".into(),
            })
        );

        input.hotkeys_route_to_game = false;
        let not_routed = build_model(&input);
        assert_eq!(not_routed.keycaps, None);
        // Configured keys are still preserved for tooltips.
        assert_eq!(not_routed.quicksave_key, "F6");
        assert_eq!(not_routed.quickload_key, "Ctrl+F9");
    }

    #[test]
    fn empty_state_disables_quickload_and_shows_configured_hotkey() {
        let empty = QuickSlotsResult {
            game_slug: "elden-ring".into(),
            current: None,
            problem: None,
            quicksaves: Vec::new(),
        };
        let mut input = base_input(Some(&empty), &[]);
        let model = build_model(&input);
        assert_eq!(
            model.state,
            CardState::Empty {
                headline: "No quicksave yet".into(),
                detail: "Press F5 in game to make one.".into(),
            }
        );
        assert!(model.can_quicksave);
        assert!(!model.can_quickload);
        assert_eq!(model.stepper.position, None);
        assert!(!model.stepper.can_older);
        assert!(!model.stepper.can_newer);
        assert!(!model.stepper.can_newest);

        input.hotkeys_enabled = false;
        let model_no_keys = build_model(&input);
        assert_eq!(
            model_no_keys.state,
            CardState::Empty {
                headline: "No quicksave yet".into(),
                detail: "Click Quicksave to make one.".into(),
            }
        );
    }

    #[test]
    fn problem_state_disables_quickload_and_allows_newest_repair() {
        let q1 = snap(
            "elden-ring/20261212T100000.000Z",
            Some(SnapshotKind::Quick),
            None,
            None,
            None,
        );
        let quick = QuickSlotsResult {
            game_slug: "elden-ring".into(),
            current: None,
            problem: Some("quick.json is corrupt".into()),
            quicksaves: vec![q1.clone()],
        };
        let model = build_model(&base_input(Some(&quick), &[q1]));
        assert!(matches!(
            model.state,
            CardState::Problem { ref summary, ref detail, .. }
                if summary == "Quick slot unreadable" && detail == "quick.json is corrupt"
        ));
        assert!(model.can_quicksave);
        assert!(!model.can_quickload);
        assert!(!model.stepper.can_older);
        assert!(!model.stepper.can_newer);
        assert!(model.stepper.can_newest);
    }

    #[test]
    fn card_follows_only_the_confirmed_quick_slot_not_a_pending_one() {
        let confirmed = snap(
            "elden-ring/20261212T100000.000Z",
            Some(SnapshotKind::Quick),
            Some("Confirmed slot"),
            None,
            None,
        );
        let pending_target = snap(
            "elden-ring/20261212T120000.000Z",
            Some(SnapshotKind::Quick),
            Some("Pending slot"),
            None,
            None,
        );
        let quick = QuickSlotsResult {
            game_slug: "elden-ring".into(),
            current: Some(confirmed.id.clone()),
            problem: None,
            quicksaves: vec![pending_target.clone(), confirmed.clone()],
        };
        let snapshots = vec![pending_target.clone(), confirmed.clone()];
        let mut input = base_input(Some(&quick), &snapshots);
        input.quick_change_busy = true;

        let model = build_model(&input);
        let CardState::Ready(slot) = model.state else {
            panic!("expected ready state");
        };
        assert_eq!(slot.snapshot_id, confirmed.id);
        assert_eq!(slot.headline, "Confirmed slot");
        assert_eq!(model.stepper.position, Some((1, 2)));
        assert!(model.stepper.busy);
    }

    #[test]
    fn running_hint_respects_running_state_and_dismissal() {
        let empty = QuickSlotsResult {
            game_slug: "elden-ring".into(),
            current: None,
            problem: None,
            quicksaves: Vec::new(),
        };
        let mut input = base_input(Some(&empty), &[]);
        assert!(!build_model(&input).show_hint);

        input.running = true;
        assert!(build_model(&input).show_hint);

        input.hint_dismissed = true;
        assert!(!build_model(&input).show_hint);
    }

    #[test]
    fn flash_intensity_eases_from_one_to_zero() {
        assert_eq!(flash_intensity(Duration::ZERO), 1.0);
        let mid = flash_intensity(FLASH_DURATION / 2);
        assert!(mid > 0.0 && mid < 1.0, "{mid}");
        assert_eq!(flash_intensity(FLASH_DURATION), 0.0);
        assert_eq!(
            flash_intensity(FLASH_DURATION + Duration::from_secs(1)),
            0.0
        );
    }

    #[test]
    fn quickload_button_is_readable_in_every_built_in_theme() {
        for built_in in theme::BUILT_IN {
            let tokens = Tokens::derive(&built_in.colors);
            let (fill, hover, active, text, keycap_fill) = primary_button_palette(&tokens);
            for (surface_name, bg) in [
                ("fill", fill),
                ("hover", hover),
                ("active", active),
                ("keycap", keycap_fill),
            ] {
                let ratio = theme::contrast(text, bg);
                assert!(
                    ratio >= theme::MIN_TEXT_CONTRAST,
                    "{} Quickload {surface_name} contrast is {ratio}:1",
                    built_in.id
                );
            }
        }
    }

    #[test]
    fn card_renders_cleanly_at_wide_and_narrow_widths_in_light_and_dark_themes() {
        let models = preview_models(today());
        for theme_id in ["ember", "paper"] {
            let colors = theme::built_in(theme_id).unwrap().colors;
            for scale in [1.0_f32, 1.5] {
                for width in [440.0_f32, 760.0] {
                    let ctx = egui::Context::default();
                    theme::apply(&ctx, Some(&colors));
                    ctx.set_pixels_per_point(scale);
                    let input = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 900.0))),
                        ..Default::default()
                    };
                    let mut heights = Vec::new();
                    for _ in 0..2 {
                        heights.clear();
                        let mut frame = ctx.run_ui(input.clone(), |ui| {
                            egui::CentralPanel::default().show(ui, |ui| {
                                for (_, model, flash) in &models {
                                    let before = ui.cursor().top();
                                    let _ = show(ui, model, *flash, None);
                                    heights.push(ui.cursor().top() - before);
                                }
                            });
                        });
                        frame.textures_delta.clear();
                    }
                    assert!(
                        heights.iter().all(|h| *h > 40.0 && *h < 260.0),
                        "{theme_id} @ {scale}x width {width}: unexpected card heights {heights:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn buttons_sit_beside_headline_when_wide_and_wrap_under_it_when_narrow() {
        let model = preview_models(today()).into_iter().next().unwrap().1;
        let run_at = |width: f32| {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                ..Default::default()
            };
            let mut output = None;
            for _ in 0..2 {
                let mut frame = ctx.run_ui(input.clone(), |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let _ = show(ui, &model, 0.0, None);
                    });
                });
                frame.textures_delta.clear();
                output = Some(frame);
            }
            let update = output.unwrap().platform_output.accesskit_update.unwrap();
            let find_bounds = |needle: &str| {
                update
                    .nodes
                    .iter()
                    .find(|(_, node)| node.label().is_some_and(|l| l.contains(needle)))
                    .and_then(|(_, node)| node.bounds())
                    .unwrap_or_else(|| panic!("missing accessible node containing {needle:?}"))
            };
            (
                find_bounds("Jump to Margit"),
                find_bounds("Quicksave"),
                find_bounds("Quickload"),
            )
        };

        let (wide_headline, wide_qs, wide_ql) = run_at(760.0);
        assert!(
            wide_qs.x0 > wide_headline.x0 + 100.0,
            "wide Quicksave should sit to the right of the headline: headline={wide_headline:?} qs={wide_qs:?}"
        );
        assert!(
            wide_ql.y0 > wide_qs.y0,
            "wide Quickload should stack below Quicksave in the right column: qs={wide_qs:?} ql={wide_ql:?}"
        );

        let (narrow_headline, narrow_qs, narrow_ql) = run_at(440.0);
        assert!(
            narrow_qs.y0 > narrow_headline.y1,
            "narrow Quicksave should wrap under the headline: headline={narrow_headline:?} qs={narrow_qs:?}"
        );
        assert!(
            narrow_ql.y0 > narrow_headline.y1,
            "narrow Quickload should wrap under the headline: headline={narrow_headline:?} ql={narrow_ql:?}"
        );
    }
}
