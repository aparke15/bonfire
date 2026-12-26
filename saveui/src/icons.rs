//! Small glyphs painted with [`egui::Painter`]: no emoji, which look different
//! on Linux and Windows, no icon font and no image files.
//!
//! Every glyph is drawn on a 16 × 16 grid scaled into the rect it's given.
//! Straight lines snap to the physical pixel grid and strokes are a whole
//! number of physical pixels wide, so glyphs stay crisp at 100% and 150%.
//! Colors come from [`theme::tokens`] through a [`Tone`], or from the widget a
//! glyph sits in (see [`atom`]).
//!
//! Every icon-only button is an [`IconButton`], which always has a tooltip and
//! an accessibility label.

use crate::theme::{self, Tokens};
use eframe::egui::{
    self, Atom, Button, Color32, Painter, Pos2, Rect, Response, Role, Shape, Stroke, Ui, Vec2,
    Widget, WidgetInfo, pos2, vec2,
};
use std::f32::consts::{PI, TAU};

/// The size glyphs are drawn at next to text and in buttons, in points.
pub const SIZE: f32 = 16.0;

/// The design grid every glyph is drawn on.
const GRID: f32 = 16.0;
/// Stroke width in grid units, before rounding to whole pixels.
const WEIGHT: f32 = 1.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    /// The default quick slot marker.
    Flame,
    /// A flame on a coiled stem: the marker for the Dark Souls games.
    Bonfire,
    /// A radiant point of light: the marker for Elden Ring and Nightreign.
    Grace,
    /// A seated carved figure: the marker for Sekiro.
    Idol,
    /// A lantern: the marker for Lies of P.
    Lantern,
    /// A diamond: the marker for Armored Core VI.
    Checkpoint,
    Folder,
    FolderPlus,
    Gear,
    Refresh,
    Warning,
    /// Three dots in a row (⋯), for menus.
    More,
    Search,
    Trash,
    ChevronLeft,
    ChevronRight,
    ChevronUp,
    ChevronDown,
    /// An arrow up to a bar (⤒), for the newest quicksave.
    Newest,
    Check,
    /// A cross (✕), for closing a panel.
    Close,
}

impl Icon {
    /// The glyphs that mark the quick slot, one per game or series.
    pub const MARKERS: [Icon; 6] = [
        Icon::Flame,
        Icon::Bonfire,
        Icon::Grace,
        Icon::Idol,
        Icon::Lantern,
        Icon::Checkpoint,
    ];

    pub const ALL: [Icon; 21] = [
        Icon::Flame,
        Icon::Bonfire,
        Icon::Grace,
        Icon::Idol,
        Icon::Lantern,
        Icon::Checkpoint,
        Icon::Folder,
        Icon::FolderPlus,
        Icon::Gear,
        Icon::Refresh,
        Icon::Warning,
        Icon::More,
        Icon::Search,
        Icon::Trash,
        Icon::ChevronLeft,
        Icon::ChevronRight,
        Icon::ChevronUp,
        Icon::ChevronDown,
        Icon::Newest,
        Icon::Check,
        Icon::Close,
    ];

    /// What the glyph shows, for debugging and the gallery. Not a label:
    /// buttons say what they do.
    pub fn name(self) -> &'static str {
        match self {
            Icon::Flame => "flame",
            Icon::Bonfire => "bonfire",
            Icon::Grace => "grace",
            Icon::Idol => "idol",
            Icon::Lantern => "lantern",
            Icon::Checkpoint => "checkpoint",
            Icon::Folder => "folder",
            Icon::FolderPlus => "folder-plus",
            Icon::Gear => "gear",
            Icon::Refresh => "refresh",
            Icon::Warning => "warning",
            Icon::More => "more",
            Icon::Search => "search",
            Icon::Trash => "trash",
            Icon::ChevronLeft => "chevron-left",
            Icon::ChevronRight => "chevron-right",
            Icon::ChevronUp => "chevron-up",
            Icon::ChevronDown => "chevron-down",
            Icon::Newest => "newest",
            Icon::Check => "check",
            Icon::Close => "close",
        }
    }
}

/// Which theme token a glyph is painted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    /// Glyphs on controls.
    #[default]
    Ink,
    Body,
    /// Secondary glyphs.
    Dim,
    /// The quick slot marker.
    Accent,
    Good,
    Warn,
    Bad,
}

impl Tone {
    pub fn color(self, tokens: &Tokens) -> Color32 {
        match self {
            Tone::Ink => tokens.ink,
            Tone::Body => tokens.body,
            Tone::Dim => tokens.dim,
            Tone::Accent => tokens.accent,
            Tone::Good => tokens.good,
            Tone::Warn => tokens.warn,
            Tone::Bad => tokens.bad,
        }
    }
}

/// Paints `icon` in `tone`, centered in `rect` and as large as fits.
pub fn paint_toned(ui: &Ui, rect: Rect, icon: Icon, tone: Tone) {
    paint(
        ui.painter(),
        rect,
        icon,
        tone.color(&theme::tokens(ui.ctx())),
    );
}

/// Paints `icon` in `color`, centered in `rect` and as large as fits.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let pen = Pen::new(painter, rect, color);
    match icon {
        Icon::Flame => pen.flame(),
        Icon::Bonfire => pen.bonfire(),
        Icon::Grace => pen.grace(),
        Icon::Idol => pen.idol(),
        Icon::Lantern => pen.lantern(),
        Icon::Checkpoint => pen.checkpoint(),
        Icon::Folder => pen.folder(),
        Icon::FolderPlus => {
            pen.folder();
            pen.segment((5.75, 9.0), (10.25, 9.0));
            pen.segment((8.0, 6.75), (8.0, 11.25));
        }
        Icon::Gear => pen.gear(),
        Icon::Refresh => pen.refresh(),
        Icon::Warning => pen.warning(),
        Icon::More => {
            for x in [3.0, 8.0, 13.0] {
                pen.dot((x, 8.0), 1.4);
            }
        }
        Icon::Search => {
            pen.ring((6.75, 6.75), 4.5);
            pen.segment((10.0, 10.0), (14.0, 14.0));
        }
        Icon::Trash => pen.trash(),
        Icon::ChevronLeft => pen.chevron(PI),
        Icon::ChevronRight => pen.chevron(0.0),
        Icon::ChevronUp => pen.chevron(-PI / 2.0),
        Icon::ChevronDown => pen.chevron(PI / 2.0),
        Icon::Newest => {
            pen.segment((3.0, 2.75), (13.0, 2.75));
            pen.segment((8.0, 13.5), (8.0, 5.25));
            pen.polyline(&[(4.5, 8.5), (8.0, 5.0), (11.5, 8.5)]);
        }
        Icon::Check => pen.polyline(&[(2.75, 8.5), (6.25, 12.0), (13.25, 4.25)]),
        Icon::Close => {
            pen.segment((4.0, 4.0), (12.0, 12.0));
            pen.segment((12.0, 4.0), (4.0, 12.0));
        }
    }
}

/// A glyph to put in a [`Button`] next to its text, in the button's text
/// color: `Button::new((icons::atom(Icon::FolderPlus), "New folder"))`.
pub fn atom<'a>(icon: Icon) -> Atom<'a> {
    Atom::paint(Vec2::splat(SIZE), move |ui, args| {
        paint(ui.painter(), args.rect, icon, args.fallback_text_color);
    })
}

/// [`atom`], in a theme token instead of the button's text color.
pub fn atom_toned<'a>(icon: Icon, tone: Tone) -> Atom<'a> {
    Atom::paint(Vec2::splat(SIZE), move |ui, args| {
        paint_toned(ui, args.rect, icon, tone);
    })
}

/// A button showing only a glyph. It always has a tooltip and an
/// accessibility label, which is the tooltip unless [`Self::tooltip`] gives a
/// longer one.
#[must_use = "add it with `ui.add(...)`"]
pub struct IconButton {
    icon: Icon,
    label: String,
    tooltip: Option<String>,
    frame: bool,
}

impl IconButton {
    /// `label` says what the button does, such as "New folder".
    pub fn new(icon: Icon, label: impl Into<String>) -> Self {
        Self {
            icon,
            label: label.into(),
            tooltip: None,
            frame: false,
        }
    }

    /// A tooltip that says more than the label.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// Draws the button's frame when it isn't hovered, too.
    pub fn frame(mut self, frame: bool) -> Self {
        self.frame = frame;
        self
    }
}

impl Widget for IconButton {
    fn ui(self, ui: &mut Ui) -> Response {
        let IconButton {
            icon,
            label,
            tooltip,
            frame,
        } = self;
        let response = ui.add(Button::new(atom(icon)).frame_when_inactive(frame));
        let enabled = response.enabled();
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &label));
        let tooltip = tooltip.unwrap_or(label);
        response
            .on_hover_text(tooltip.clone())
            .on_disabled_hover_text(tooltip)
    }
}

/// Short for `ui.add(IconButton::new(icon, label))`.
pub fn icon_button(ui: &mut Ui, icon: Icon, label: impl Into<String>) -> Response {
    ui.add(IconButton::new(icon, label))
}

/// Every glyph in every built-in theme, for checking them by eye. Not part of
/// the app's navigation: `cargo run -p saveui --example icons` shows it.
pub fn gallery(ui: &mut Ui) {
    for size in [SIZE, 20.0] {
        for theme in theme::BUILT_IN {
            let tokens = Tokens::derive(&theme.colors);
            egui::Frame::new()
                .fill(tokens.surfaces.base)
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [96.0, size],
                            egui::Label::new(
                                egui::RichText::new(format!("{} {size}", theme.label))
                                    .color(tokens.dim),
                            ),
                        );
                        for icon in Icon::ALL {
                            let tone = match icon {
                                icon if Icon::MARKERS.contains(&icon) => Tone::Accent,
                                Icon::Warning => Tone::Warn,
                                _ => Tone::Ink,
                            };
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
                            paint(ui.painter(), rect, icon, tone.color(&tokens));
                        }
                    });
                });
        }
    }
}

/// Maps the design grid into a rect and draws on it.
struct Pen<'a> {
    painter: &'a Painter,
    origin: Pos2,
    /// Points per grid unit.
    unit: f32,
    stroke: Stroke,
    pixels_per_point: f32,
    /// 0.5 when strokes are an odd number of pixels wide, so straight lines
    /// sit on pixel centers; 0 when even, so they sit on pixel edges.
    snap_offset: f32,
}

impl<'a> Pen<'a> {
    fn new(painter: &'a Painter, rect: Rect, color: Color32) -> Self {
        let pixels_per_point = painter.pixels_per_point();
        let side = rect.width().min(rect.height());
        let unit = side / GRID;
        let to_pixel = |v: f32| (v * pixels_per_point).round() / pixels_per_point;
        let corner = rect.center() - Vec2::splat(side / 2.0);
        let origin = pos2(to_pixel(corner.x), to_pixel(corner.y));
        // The slack keeps 1.5 px, which comes out a hair under after the
        // rect's float math, rounding up.
        let pixels = (WEIGHT * unit * pixels_per_point + 1e-3).round().max(1.0);
        Self {
            painter,
            origin,
            unit,
            stroke: Stroke::new(pixels / pixels_per_point, color),
            pixels_per_point,
            snap_offset: if pixels as u32 % 2 == 1 { 0.5 } else { 0.0 },
        }
    }

    fn color(&self) -> Color32 {
        self.stroke.color
    }

    /// A grid point, unsnapped: for curves.
    fn at(&self, (x, y): (f32, f32)) -> Pos2 {
        self.origin + vec2(x, y) * self.unit
    }

    /// A grid point snapped to the pixel grid: for straight lines.
    fn snapped(&self, point: (f32, f32)) -> Pos2 {
        let ppp = self.pixels_per_point;
        let off = self.snap_offset;
        let snap = |v: f32| ((v * ppp - off).round() + off) / ppp;
        let p = self.at(point);
        pos2(snap(p.x), snap(p.y))
    }

    fn segment(&self, a: (f32, f32), b: (f32, f32)) {
        self.painter
            .line_segment([self.snapped(a), self.snapped(b)], self.stroke);
    }

    fn polyline(&self, points: &[(f32, f32)]) {
        let points = points.iter().map(|&p| self.snapped(p)).collect();
        self.painter.add(Shape::line(points, self.stroke));
    }

    fn closed(&self, points: &[(f32, f32)]) {
        let points = points.iter().map(|&p| self.snapped(p)).collect();
        self.painter.add(Shape::closed_line(points, self.stroke));
    }

    fn ring(&self, center: (f32, f32), radius: f32) {
        self.painter
            .circle_stroke(self.at(center), radius * self.unit, self.stroke);
    }

    fn dot(&self, center: (f32, f32), radius: f32) {
        // Never thinner than a stroke, so dots don't fade out at small sizes.
        let radius = (radius * self.unit).max(self.stroke.width * 0.75);
        self.painter
            .circle_filled(self.at(center), radius, self.color());
    }

    fn fill(&self, points: Vec<Pos2>) {
        self.painter
            .add(Shape::convex_polygon(points, self.color(), Stroke::NONE));
    }

    /// Points along a cubic Bézier curve in grid units, without the first.
    fn cubic(&self, from: (f32, f32), c1: (f32, f32), c2: (f32, f32), to: (f32, f32)) -> Vec<Pos2> {
        const STEPS: usize = 10;
        (1..=STEPS)
            .map(|step| {
                let t = step as f32 / STEPS as f32;
                let u = 1.0 - t;
                let x = u * u * u * from.0
                    + 3.0 * u * u * t * c1.0
                    + 3.0 * u * t * t * c2.0
                    + t * t * t * to.0;
                let y = u * u * u * from.1
                    + 3.0 * u * u * t * c1.1
                    + 3.0 * u * t * t * c2.1
                    + t * t * t * to.1;
                self.at((x, y))
            })
            .collect()
    }

    /// A ">" turned by `angle` (clockwise, in radians) about the center.
    fn chevron(&self, angle: f32) {
        let (sin, cos) = angle.sin_cos();
        let turn = |(x, y): (f32, f32)| {
            let (dx, dy) = (x - 8.0, y - 8.0);
            (8.0 + dx * cos - dy * sin, 8.0 + dx * sin + dy * cos)
        };
        self.polyline(&[turn((6.0, 3.5)), turn((10.5, 8.0)), turn((6.0, 12.5))]);
    }

    fn folder(&self) {
        self.closed(&[
            (1.5, 2.5),
            (6.0, 2.5),
            (7.5, 4.5),
            (14.5, 4.5),
            (14.5, 13.5),
            (1.5, 13.5),
        ]);
    }

    /// A rim with six teeth around a hole.
    fn gear(&self) {
        const TEETH: usize = 6;
        let center = self.at((8.0, 8.0));
        let rim = Stroke::new(2.5 * self.unit, self.color());
        self.painter.circle_stroke(center, 3.75 * self.unit, rim);
        for tooth in 0..TEETH {
            let angle = tooth as f32 * TAU / TEETH as f32;
            let out = Vec2::angled(angle);
            let side = out.rot90() * (1.45 * self.unit);
            let inner = center + out * (4.0 * self.unit);
            let outer = center + out * (7.5 * self.unit);
            self.fill(vec![inner - side, outer - side, outer + side, inner + side]);
        }
    }

    /// A circular arrow, turning clockwise.
    fn refresh(&self) {
        let center = self.at((8.0, 8.0));
        let radius = 5.25 * self.unit;
        // Screen angles: y points down, so they grow clockwise.
        let start = -PI / 3.0;
        let end = start + TAU * 0.78;
        const STEPS: usize = 32;
        let arc = (0..=STEPS)
            .map(|step| {
                let angle = start + (end - start) * step as f32 / STEPS as f32;
                center + Vec2::angled(angle) * radius
            })
            .collect();
        self.painter.add(Shape::line(arc, self.stroke));
        // The arrowhead at the end, pointing along the arc.
        let radial = Vec2::angled(end);
        let ahead = radial.rot90();
        let tip = center + radial * radius + ahead * (3.25 * self.unit);
        let base = center + radial * radius - ahead * (0.25 * self.unit);
        let half = radial * (3.0 * self.unit);
        self.fill(vec![tip, base + half, base - half]);
    }

    fn warning(&self) {
        // Kept clear of the edges: the corners' joins stick out.
        self.closed(&[(8.0, 1.5), (14.75, 13.75), (1.25, 13.75)]);
        self.segment((8.0, 6.0), (8.0, 9.5));
        self.dot((8.0, 11.5), 0.9);
    }

    fn trash(&self) {
        self.segment((1.75, 4.0), (14.25, 4.0));
        self.polyline(&[(6.0, 4.0), (6.0, 1.75), (10.0, 1.75), (10.0, 4.0)]);
        self.polyline(&[(3.5, 4.0), (4.5, 14.25), (11.5, 14.25), (12.5, 4.0)]);
    }

    /// An outlined flame with a solid inner flame. Original, simple drawing.
    fn flame(&self) {
        let mut outer = vec![self.at((8.0, 14.5))];
        outer.extend(self.cubic((8.0, 14.5), (11.5, 14.5), (13.25, 12.0), (12.75, 9.0)));
        outer.extend(self.cubic((12.75, 9.0), (12.6, 7.0), (11.25, 5.75), (11.0, 3.75)));
        outer.extend(self.cubic((11.0, 3.75), (10.0, 5.0), (9.5, 6.0), (9.25, 6.25)));
        outer.extend(self.cubic((9.25, 6.25), (9.25, 4.25), (8.25, 2.5), (7.25, 1.25)));
        outer.extend(self.cubic((7.25, 1.25), (5.5, 4.0), (2.75, 6.5), (3.25, 10.0)));
        outer.extend(self.cubic((3.25, 10.0), (3.5, 12.75), (5.5, 14.5), (8.0, 14.5)));
        outer.pop();
        self.painter.add(Shape::closed_line(outer, self.stroke));

        let mut inner = vec![self.at((8.0, 12.75))];
        inner.extend(self.cubic((8.0, 12.75), (9.6, 12.75), (10.25, 11.5), (9.75, 10.25)));
        inner.extend(self.cubic((9.75, 10.25), (9.4, 9.3), (8.6, 8.6), (8.0, 7.5)));
        inner.extend(self.cubic((8.0, 7.5), (7.4, 8.6), (6.6, 9.3), (6.25, 10.25)));
        inner.extend(self.cubic((6.25, 10.25), (5.75, 11.5), (6.4, 12.75), (8.0, 12.75)));
        inner.pop();
        self.fill(inner);
    }

    /// A solid flame on a stem that coils down to the ground.
    fn bonfire(&self) {
        let mut flame = vec![self.at((8.0, 8.25))];
        flame.extend(self.cubic((8.0, 8.25), (11.5, 8.25), (13.0, 5.25), (11.75, 2.0)));
        flame.extend(self.cubic((11.75, 2.0), (11.25, 3.25), (10.5, 3.75), (9.75, 3.75)));
        flame.extend(self.cubic((9.75, 3.75), (9.75, 2.25), (8.75, 1.0), (7.0, 0.25)));
        flame.extend(self.cubic((7.0, 0.25), (7.5, 2.5), (4.0, 3.25), (4.0, 5.25)));
        flame.extend(self.cubic((4.0, 5.25), (4.0, 7.25), (5.5, 8.25), (8.0, 8.25)));
        flame.pop();
        self.fill(flame);

        let coil = [(8.0, 8.0), (10.75, 9.75), (5.25, 12.0), (8.0, 14.0)];
        let coil = coil.map(|p| self.at(p)).to_vec();
        let heavy = Stroke::new(1.75 * self.unit, self.color());
        self.painter.add(Shape::line(coil, heavy));
        self.segment((3.5, 14.5), (12.5, 14.5));
    }

    /// A bright point with rays, the upright ones longest.
    fn grace(&self) {
        let center = self.at((8.0, 8.0));
        for ray in 0..4 {
            let out = Vec2::angled(ray as f32 * TAU / 4.0);
            let side = out.rot90() * (1.75 * self.unit);
            let length = if ray % 2 == 0 { 7.0 } else { 8.0 };
            let tip = center + out * (length * self.unit);
            self.fill(vec![center - side, tip, center + side]);

            let diagonal = Vec2::angled((ray as f32 + 0.5) * TAU / 4.0);
            self.painter.line_segment(
                [
                    center + diagonal * (3.5 * self.unit),
                    center + diagonal * (5.75 * self.unit),
                ],
                self.stroke,
            );
        }
        self.dot((8.0, 8.0), 2.5);
    }

    /// A seated figure carved in front of a pointed backplate.
    fn idol(&self) {
        let mut arch = vec![self.at((3.0, 11.5))];
        arch.push(self.at((3.0, 6.5)));
        arch.extend(self.cubic((3.0, 6.5), (3.0, 3.5), (5.5, 2.0), (8.0, 0.75)));
        arch.extend(self.cubic((8.0, 0.75), (10.5, 2.0), (13.0, 3.5), (13.0, 6.5)));
        arch.push(self.at((13.0, 11.5)));
        self.painter.add(Shape::line(arch, self.stroke));

        self.dot((8.0, 5.75), 2.0);
        let polygon = |points: &[(f32, f32)]| {
            self.fill(points.iter().map(|&p| self.at(p)).collect());
        };
        polygon(&[(6.75, 8.0), (9.25, 8.0), (11.0, 11.75), (5.0, 11.75)]);
        polygon(&[
            (3.0, 11.25),
            (13.0, 11.25),
            (15.0, 13.5),
            (13.5, 15.25),
            (2.5, 15.25),
            (1.0, 13.5),
        ]);
    }

    /// A lantern with a flame behind its tapered glass.
    fn lantern(&self) {
        let polygon = |points: &[(f32, f32)]| {
            self.fill(points.iter().map(|&p| self.at(p)).collect());
        };
        self.segment((8.0, 1.0), (8.0, 3.0));
        polygon(&[(6.5, 2.25), (9.5, 2.25), (14.0, 5.75), (2.0, 5.75)]);
        self.polyline(&[(3.75, 5.5), (5.25, 13.0), (10.75, 13.0), (12.25, 5.5)]);
        polygon(&[(8.0, 6.75), (9.75, 9.75), (8.0, 11.25), (6.25, 9.75)]);
        polygon(&[(5.0, 12.75), (11.0, 12.75), (12.25, 15.0), (3.75, 15.0)]);
    }

    /// An outlined diamond around a solid one.
    fn checkpoint(&self) {
        let outer = [(8.0, 1.25), (14.75, 8.0), (8.0, 14.75), (1.25, 8.0)];
        let outline = outer.map(|p| self.at(p)).to_vec();
        self.painter.add(Shape::closed_line(outline, self.stroke));
        let inner = [(8.0, 4.75), (11.25, 8.0), (8.0, 11.25), (4.75, 8.0)];
        self.fill(inner.map(|p| self.at(p)).to_vec());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(pixels_per_point: f32, add: impl FnMut(&mut Ui)) -> egui::FullOutput {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut add = add;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
            ..Default::default()
        };
        ctx.set_pixels_per_point(pixels_per_point);
        // The first pass only lays out; the second paints what it settled on.
        let mut output = None;
        for _ in 0..2 {
            let mut frame = ctx.run_ui(input.clone(), |ui| add(ui));
            frame.textures_delta.clear();
            output = Some(frame);
        }
        output.unwrap()
    }

    #[test]
    fn every_glyph_paints_inside_its_rect() {
        for pixels_per_point in [1.0, 1.5] {
            for icon in Icon::ALL {
                for side in [SIZE, 20.0] {
                    let rect = Rect::from_min_size(pos2(10.0, 10.0), Vec2::splat(side));
                    let output = run(pixels_per_point, |ui| {
                        paint(ui.painter(), rect, icon, Color32::WHITE);
                    });
                    let painted = output
                        .shapes
                        .iter()
                        .map(|clipped| clipped.shape.visual_bounding_rect())
                        .filter(|bounds| bounds.is_positive())
                        .reduce(|a, b| a.union(b));
                    let painted =
                        painted.unwrap_or_else(|| panic!("{} paints nothing", icon.name()));
                    // Room for antialiasing and stroke joins.
                    assert!(
                        rect.expand(1.0).contains_rect(painted),
                        "{} at {side} × {pixels_per_point}: {painted:?} is outside {rect:?}",
                        icon.name()
                    );
                    assert!(
                        painted.width().max(painted.height()) >= side * 0.5
                            && painted.width().min(painted.height()) >= side * 0.15,
                        "{} at {side} × {pixels_per_point} is too small: {painted:?}",
                        icon.name()
                    );
                }
            }
        }
    }

    #[test]
    fn strokes_are_whole_pixels() {
        for (pixels_per_point, side, pixels) in [
            (1.0, 16.0, 2.0),
            (1.5, 16.0, 2.0),
            (1.0, 12.0, 1.0),
            (1.5, 12.0, 2.0),
        ] {
            run(pixels_per_point, |ui| {
                let painter = ui.painter();
                assert_eq!(painter.pixels_per_point(), pixels_per_point);
                let rect = Rect::from_min_size(pos2(0.3, 0.3), Vec2::splat(side));
                let pen = Pen::new(painter, rect, Color32::WHITE);
                assert_eq!(
                    pen.stroke.width * pixels_per_point,
                    pixels,
                    "{side} × {pixels_per_point}"
                );
                let origin = pen.origin.to_vec2() * pixels_per_point;
                assert_eq!(origin, origin.round());
            });
        }
    }

    #[test]
    fn icon_buttons_have_a_label_and_a_tooltip() {
        let output = run(1.0, |ui| {
            ui.add(IconButton::new(Icon::FolderPlus, "New folder"));
            icon_button(ui, Icon::Refresh, "Rescan");
            ui.add_enabled(
                false,
                IconButton::new(Icon::Trash, "Delete").tooltip("Moves it to the trash."),
            );
        });
        let update = output
            .platform_output
            .accesskit_update
            .expect("accesskit is on");
        // The tooltip is the button's accessible description.
        let buttons: Vec<_> = update
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button)
            .map(|(_, node)| (node.label(), node.description()))
            .collect();
        for (label, tooltip) in [
            ("New folder", "New folder"),
            ("Rescan", "Rescan"),
            ("Delete", "Moves it to the trash."),
        ] {
            assert!(
                buttons.contains(&(Some(label), Some(tooltip))),
                "{label} not in {buttons:?}"
            );
        }
    }

    #[test]
    fn tones_are_theme_tokens() {
        let tokens = Tokens::derive(&theme::built_in("ember").unwrap().colors);
        assert_eq!(Tone::Accent.color(&tokens), tokens.accent);
        assert_eq!(Tone::Warn.color(&tokens), tokens.warn);
        assert_eq!(Tone::default().color(&tokens), tokens.ink);
    }
}
