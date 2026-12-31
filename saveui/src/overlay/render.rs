//! Paints a [`Notice`] into pixels.
//!
//! The notice is laid out and painted with egui, like everything else in the
//! app, in a context of its own with no window. egui's triangles are then
//! filled in here, in software: the overlay's window has no graphics context,
//! and a notice is a few thousand pixels.

use super::{Banner, Notice};
use crate::{icons, theme::Tokens};
use eframe::egui::{
    self, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, TextureId, Vec2,
    epaint::{ClippedPrimitive, ImageData, ImageDelta, Mesh, Primitive, Vertex},
    pos2,
    text::LayoutJob,
    vec2,
};
use std::collections::HashMap;

/// All in points.
const PADDING: Vec2 = vec2(12.0, 9.0);
const ICON_SIZE: f32 = 18.0;
const ICON_GAP: f32 = 9.0;
const LINE_GAP: f32 = 2.0;
const CORNER_RADIUS: f32 = 8.0;
const HEADLINE_SIZE: f32 = 14.0;
const DETAIL_SIZE: f32 = 12.0;
/// Longer text is cut short with an ellipsis: the headline at one line, the
/// detail at [`DETAIL_ROWS`].
const MAX_TEXT_WIDTH: f32 = 300.0;
const DETAIL_ROWS: usize = 3;
/// Room for the largest notice.
const CANVAS: Vec2 = vec2(480.0, 200.0);

/// A picture with see-through corners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    /// Rows from the top, four bytes a pixel: blue, green, red, alpha, with
    /// the colors already multiplied by the alpha. This is what a layered
    /// window on Windows takes.
    pub bgra: Vec<u8>,
}

impl Image {
    /// The pixel at `x`, `y` as `[blue, green, red, alpha]`.
    pub fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        let at = (y * self.width + x) * 4;
        self.bgra[at..at + 4].try_into().expect("four bytes")
    }
}

/// Keeps egui's fonts between notices.
pub struct Renderer {
    ctx: egui::Context,
    textures: HashMap<TextureId, Texture>,
    /// The banners' pictures, read when first shown.
    banners: HashMap<Banner, image::RgbaImage>,
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

impl Renderer {
    /// Draws text with the fonts compiled in and no others.
    pub fn new() -> Self {
        Self {
            ctx: egui::Context::default(),
            textures: HashMap::new(),
            banners: HashMap::new(),
        }
    }

    /// `banner` as a band `width` pixels wide and up to `height` high: the
    /// picture scaled to that height (or less, to fit the width) in the
    /// middle, and its outermost columns repeated to both edges, so the
    /// band runs the whole way across.
    pub fn banner(&mut self, banner: Banner, width: usize, height: usize) -> Image {
        let picture = self.banners.entry(banner).or_insert_with(|| {
            let png: &[u8] = match banner {
                Banner::Saved => include_bytes!("../../assets/overlay/you-saved.png"),
                Banner::Loaded => include_bytes!("../../assets/overlay/you-loaded.png"),
            };
            image::load_from_memory_with_format(png, image::ImageFormat::Png)
                .expect("the banners are valid PNGs")
                .into_rgba8()
        });
        let (full_width, full_height) = (picture.width() as f32, picture.height() as f32);
        let scale = (height as f32 / full_height).min(width as f32 / full_width);
        let scaled_width = ((full_width * scale).round() as usize).clamp(1, width.max(1));
        let height = ((full_height * scale).round() as usize).max(1);
        let scaled = image::imageops::resize(
            picture,
            scaled_width as u32,
            height as u32,
            image::imageops::FilterType::Triangle,
        );
        let left = (width.max(scaled_width) - scaled_width) / 2;
        let width = width.max(scaled_width);
        let mut bgra = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let column = x.saturating_sub(left).min(scaled_width - 1);
                let [red, green, blue, alpha] = scaled.get_pixel(column as u32, y as u32).0;
                // The window takes colors already multiplied by the alpha.
                let multiplied =
                    |color: u8| ((u16::from(color) * u16::from(alpha) + 127) / 255) as u8;
                bgra.extend([multiplied(blue), multiplied(green), multiplied(red), alpha]);
            }
        }
        Image {
            width,
            height,
            bgra,
        }
    }

    /// Draws a character the app's fonts lack with one of the system's: a
    /// notice can quote a label or a path, in any script.
    pub fn with_system_fonts() -> Self {
        let renderer = Self::new();
        crate::fonts::add_system(&renderer.ctx);
        renderer
    }

    /// `notice` at `scale` pixels per point, cropped to its outline.
    pub fn render(&mut self, notice: &Notice, scale: f32) -> Image {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, CANVAS)),
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(scale);

        let mut size = Vec2::ZERO;
        let egui::FullOutput {
            shapes,
            mut textures_delta,
            pixels_per_point: scale,
            ..
        } = self.ctx.run_ui(input, |ui| size = paint(ui, notice));
        for (id, deltas) in &textures_delta.set {
            for delta in deltas {
                self.set_texture(*id, delta);
            }
        }
        let primitives = self.ctx.tessellate(shapes, scale);

        let width = (size.x * scale).round().max(1.0) as usize;
        let height = (size.y * scale).round().max(1.0) as usize;
        let mut canvas = Canvas::new(width, height);
        for ClippedPrimitive {
            clip_rect,
            primitive,
        } in &primitives
        {
            if let Primitive::Mesh(mesh) = primitive
                && let Some(texture) = self.textures.get(&mesh.texture_id)
            {
                canvas.fill_mesh(mesh, texture, *clip_rect, scale);
            }
        }
        for id in &textures_delta.free {
            self.textures.remove(id);
        }
        // Says they were dealt with; egui checks.
        textures_delta.clear();
        canvas.into_image()
    }

    fn set_texture(&mut self, id: TextureId, delta: &ImageDelta) {
        let ImageData::Color(image) = &delta.image;
        let [width, height] = image.size;
        let texels = image.pixels.iter().map(|color| color.to_array().map(unit));
        match delta.pos {
            None => {
                let texture = Texture {
                    width,
                    height,
                    texels: texels.collect(),
                };
                self.textures.insert(id, texture);
            }
            // A patch of a texture that is already there.
            Some([left, top]) => {
                let Some(texture) = self.textures.get_mut(&id) else {
                    return;
                };
                for (index, texel) in texels.enumerate() {
                    let (x, y) = (left + index % width, top + index / width);
                    if x < texture.width && y < texture.height {
                        texture.texels[y * texture.width + x] = texel;
                    }
                }
            }
        }
    }
}

/// Paints `notice` with its top left corner at the origin and returns its
/// size, a whole number of pixels.
fn paint(ui: &egui::Ui, notice: &Notice) -> Vec2 {
    let tokens = Tokens::derive(&notice.colors);
    let painter = ui.painter();
    let scale = ui.ctx().pixels_per_point();

    let text = |text: &str, size: f32, color: Color32, rows: usize| {
        // An error's causes can each be on their own line.
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut job = LayoutJob::simple(text, FontId::proportional(size), color, MAX_TEXT_WIDTH);
        job.wrap.max_rows = rows;
        painter.layout_job(job)
    };
    let headline = text(&notice.headline, HEADLINE_SIZE, tokens.ink, 1);
    let detail = notice
        .detail
        .as_deref()
        .map(|detail| text(detail, DETAIL_SIZE, tokens.dim, DETAIL_ROWS));

    let detail_size = detail
        .as_ref()
        .map_or(Vec2::ZERO, |detail| detail.size() + vec2(0.0, LINE_GAP));
    let text_size = vec2(
        headline.size().x.max(detail_size.x),
        headline.size().y + detail_size.y,
    );
    // The icon sits beside the headline, whether or not more follows.
    let first_row = headline.size().y.max(ICON_SIZE);
    let content = vec2(
        ICON_SIZE + ICON_GAP + text_size.x,
        text_size.y.max(first_row),
    );
    let whole_pixels = |points: f32| (points * scale).ceil() / scale;
    let size = vec2(
        whole_pixels(content.x + PADDING.x * 2.0),
        whole_pixels(content.y + PADDING.y * 2.0),
    );

    // A failure is outlined in the error color, so it reads as one before
    // the text is read.
    let (outline, icon_color) = if notice.failed {
        (Stroke::new(1.5, tokens.bad), tokens.bad)
    } else {
        (Stroke::new(1.0, tokens.line), tokens.accent)
    };
    painter.rect(
        Rect::from_min_size(Pos2::ZERO, size),
        CORNER_RADIUS,
        tokens.surfaces.panel,
        outline,
        StrokeKind::Inside,
    );

    let top_left = PADDING.to_pos2();
    let icon_rect = Rect::from_min_size(
        top_left + vec2(0.0, (first_row - ICON_SIZE) / 2.0),
        Vec2::splat(ICON_SIZE),
    );
    icons::paint(painter, icon_rect, notice.icon, icon_color);

    let text_left = top_left.x + ICON_SIZE + ICON_GAP;
    let headline_top = top_left.y + (first_row - headline.size().y) / 2.0;
    let detail_top = headline_top + headline.size().y + LINE_GAP;
    painter.galley(pos2(text_left, headline_top), headline, tokens.ink);
    if let Some(detail) = detail {
        painter.galley(pos2(text_left, detail_top), detail, tokens.dim);
    }
    size
}

/// A color channel as 0 to 1.
fn unit(channel: u8) -> f32 {
    f32::from(channel) / 255.0
}

/// Red, green, blue and alpha from 0 to 1, the colors multiplied by the
/// alpha: what egui's vertex colors and textures hold. Like egui's own
/// renderers, the math is done on the stored values, without linearizing.
type Rgba = [f32; 4];

struct Texture {
    width: usize,
    height: usize,
    texels: Vec<Rgba>,
}

impl Texture {
    /// The color at `uv` (0 to 1 across the texture), blended from the four
    /// texels around it.
    fn sample(&self, uv: Pos2) -> Rgba {
        let x = uv.x * self.width as f32 - 0.5;
        let y = uv.y * self.height as f32 - 0.5;
        let (left, top) = (x.floor(), y.floor());
        let (right_share, bottom_share) = (x - left, y - top);
        let texel = |dx: f32, dy: f32| {
            let x = (left + dx).clamp(0.0, self.width as f32 - 1.0) as usize;
            let y = (top + dy).clamp(0.0, self.height as f32 - 1.0) as usize;
            self.texels[y * self.width + x]
        };
        let across = |a: Rgba, b: Rgba, share: f32| {
            std::array::from_fn(|channel| a[channel] + (b[channel] - a[channel]) * share)
        };
        across(
            across(texel(0.0, 0.0), texel(1.0, 0.0), right_share),
            across(texel(0.0, 1.0), texel(1.0, 1.0), right_share),
            bottom_share,
        )
    }
}

struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<Rgba>,
}

impl Canvas {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            pixels: vec![[0.0; 4]; width * height],
        }
    }

    fn fill_mesh(&mut self, mesh: &Mesh, texture: &Texture, clip: Rect, scale: f32) {
        // In pixels, and no further than the canvas.
        let clip = Rect::from_min_max(
            (clip.min.to_vec2() * scale).round().to_pos2(),
            (clip.max.to_vec2() * scale).round().to_pos2(),
        )
        .intersect(Rect::from_min_size(
            Pos2::ZERO,
            vec2(self.width as f32, self.height as f32),
        ));
        if !clip.is_positive() {
            return;
        }
        for triangle in mesh.indices.chunks_exact(3) {
            let corner = |index: usize| {
                let vertex = mesh.vertices[triangle[index] as usize];
                Vertex {
                    pos: (vertex.pos.to_vec2() * scale).to_pos2(),
                    ..vertex
                }
            };
            self.fill_triangle([corner(0), corner(1), corner(2)], texture, clip);
        }
    }

    /// Fills the pixels whose centers are inside the triangle, each with the
    /// corners' colors and texture coordinates blended by how near it is to
    /// them.
    fn fill_triangle(&mut self, mut corners: [Vertex; 3], texture: &Texture, clip: Rect) {
        // Twice the area of a, b, p; its sign says which side of a → b p is on.
        let side =
            |a: Pos2, b: Pos2, p: Pos2| (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
        let mut area = side(corners[0].pos, corners[1].pos, corners[2].pos);
        if area < 0.0 {
            corners.swap(1, 2);
            area = -area;
        }
        if area <= f32::EPSILON {
            return;
        }
        let [a, b, c] = corners.map(|corner| corner.pos);
        // A pixel center exactly on an edge two triangles share belongs to
        // one of them, or see-through edges would be painted twice. The
        // edge runs the other way in the other triangle.
        let owns_edge = |from: Pos2, to: Pos2| to.y > from.y || (to.y == from.y && to.x > from.x);
        let inside = |weight: f32, from: Pos2, to: Pos2| {
            weight > 0.0 || (weight == 0.0 && owns_edge(from, to))
        };
        let colors = corners.map(|corner| corner.color.to_array().map(unit));
        let one_texel = corners[0].uv == corners[1].uv && corners[0].uv == corners[2].uv;
        let flat_texel = texture.sample(corners[0].uv);

        let bounds = Rect::from_points(&[a, b, c]).intersect(clip);
        if !bounds.is_positive() {
            return;
        }
        let (left, right) = (bounds.min.x.floor() as usize, bounds.max.x.ceil() as usize);
        let (top, bottom) = (bounds.min.y.floor() as usize, bounds.max.y.ceil() as usize);
        for y in top..bottom.min(self.height) {
            for x in left..right.min(self.width) {
                let center = pos2(x as f32 + 0.5, y as f32 + 0.5);
                if !clip.contains(center) {
                    continue;
                }
                let weights = [side(b, c, center), side(c, a, center), side(a, b, center)];
                if !(inside(weights[0], b, c)
                    && inside(weights[1], c, a)
                    && inside(weights[2], a, b))
                {
                    continue;
                }
                let weights = weights.map(|weight| weight / area);
                let blend = |values: [f32; 3]| {
                    values[0] * weights[0] + values[1] * weights[1] + values[2] * weights[2]
                };
                let texel = if one_texel {
                    flat_texel
                } else {
                    texture.sample(pos2(
                        blend(corners.map(|corner| corner.uv.x)),
                        blend(corners.map(|corner| corner.uv.y)),
                    ))
                };
                let source: Rgba = std::array::from_fn(|channel| {
                    blend(colors.map(|color| color[channel])) * texel[channel]
                });
                let pixel = &mut self.pixels[y * self.width + x];
                let keep = 1.0 - source[3];
                for channel in 0..4 {
                    pixel[channel] = source[channel] + pixel[channel] * keep;
                }
            }
        }
    }

    fn into_image(self) -> Image {
        let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        let bgra = self
            .pixels
            .iter()
            .flat_map(|&[red, green, blue, alpha]| {
                // No color is brighter than its alpha allows.
                let alpha = alpha.clamp(0.0, 1.0);
                [blue, green, red]
                    .map(|color| byte(color.min(alpha)))
                    .into_iter()
                    .chain([byte(alpha)])
            })
            .collect();
        Image {
            width: self.width,
            height: self.height,
            bgra,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{icons::Icon, theme};

    fn notice(headline: &str, detail: Option<&str>, failed: bool) -> Notice {
        Notice {
            banner: None,
            icon: if failed { Icon::Warning } else { Icon::Bonfire },
            failed,
            headline: headline.into(),
            detail: detail.map(str::to_string),
            colors: theme::built_in("graphite").unwrap().colors,
        }
    }

    fn bgra(color: Color32) -> [u8; 4] {
        [color.b(), color.g(), color.r(), 255]
    }

    fn count(image: &Image, wanted: [u8; 4]) -> usize {
        image
            .bgra
            .chunks_exact(4)
            .filter(|pixel| *pixel == wanted)
            .count()
    }

    #[test]
    fn a_notice_is_a_rounded_panel_in_the_theme() {
        let notice = notice("Quicksaved", None, false);
        let tokens = Tokens::derive(&notice.colors);
        let image = Renderer::new().render(&notice, 1.0);

        assert_eq!(image.bgra.len(), image.width * image.height * 4);
        assert!((100..200).contains(&image.width), "{}", image.width);
        assert_eq!(image.height, 36);
        // See-through outside the rounded corners, so the game shows there.
        for (x, y) in [(0, 0), (image.width - 1, 0), (0, image.height - 1)] {
            assert_eq!(image.pixel(x, y), [0; 4], "{x},{y}");
        }
        // Opaque inside, in the theme's panel color with its outline.
        let panel = bgra(tokens.surfaces.panel);
        assert_eq!(image.pixel(image.width - 6, image.height / 2), panel);
        assert!(count(&image, panel) > image.width * image.height / 2);
        assert_eq!(image.pixel(0, image.height / 2), bgra(tokens.line));
        // The marker in the accent, and text in the text color.
        assert!(count(&image, bgra(tokens.accent)) > 10);
        // Thin strokes: few of the text's pixels are fully the text color.
        let bright = |pixel: &[u8]| pixel.iter().all(|&channel| channel > 180);
        assert!(
            image
                .bgra
                .chunks_exact(4)
                .filter(|pixel| bright(pixel))
                .count()
                > 40
        );
        assert_eq!(count(&image, bgra(tokens.bad)), 0);
    }

    #[test]
    fn a_failure_is_outlined_in_the_error_color_with_its_reason_below() {
        let mut renderer = Renderer::new();
        let failure = notice("Quickload failed", Some("no quicksave to load"), true);
        let tokens = Tokens::derive(&failure.colors);
        let image = renderer.render(&failure, 1.0);
        let success = renderer.render(&notice("Quickload failed", None, false), 1.0);

        assert!(image.height > success.height);
        assert_eq!(image.pixel(0, image.height / 2), bgra(tokens.bad));
        assert!(count(&image, bgra(tokens.bad)) > 2 * image.height);
        assert_eq!(count(&image, bgra(tokens.accent)), 0);
        assert!(count(&image, bgra(tokens.dim)) > 10);
    }

    #[test]
    fn long_text_is_cut_short() {
        let mut renderer = Renderer::new();
        let reason = "the save folder is in use by another program ".repeat(30);
        let long = notice(&"Loaded a very long label ".repeat(20), Some(&reason), true);
        let image = renderer.render(&long, 1.0);
        let short = renderer.render(&notice("Loaded", Some("one line"), true), 1.0);

        let widest = MAX_TEXT_WIDTH + ICON_SIZE + ICON_GAP + PADDING.x * 2.0;
        assert!(image.width as f32 <= widest, "{}", image.width);
        assert!(image.width > short.width);
        // Three rows of detail at most, each some 15 points high.
        assert!(image.height > short.height + 20, "{}", image.height);
        assert!(image.height < short.height + 40, "{}", image.height);
    }

    #[test]
    fn a_larger_scale_gives_more_pixels_of_the_same_notice() {
        let mut renderer = Renderer::new();
        let notice = notice("Quit out", None, false);
        let small = renderer.render(&notice, 1.0);
        let large = renderer.render(&notice, 2.0);
        assert_eq!(large.height, small.height * 2);
        assert!(large.width.abs_diff(small.width * 2) <= 2);
        // Rendering again changes nothing: the fonts are kept, not redone.
        assert_eq!(renderer.render(&notice, 1.0), small);
    }

    #[test]
    fn a_banner_is_a_band_across_the_whole_width_with_the_picture_in_the_middle() {
        let mut renderer = Renderer::new();
        for banner in [Banner::Saved, Banner::Loaded] {
            let image = renderer.banner(banner, 1920, 173);
            assert_eq!((image.width, image.height), (1920, 173));
            assert_eq!(image.bgra.len(), 1920 * 173 * 4);
            // See-through at the top and bottom, where the band fades out.
            for y in [0, 172] {
                assert!(image.pixel(960, y)[3] < 8, "{banner:?} row {y}");
            }
            // A dark, part see-through band from edge to edge in between.
            for x in [0, 300, 1919] {
                let [blue, green, red, alpha] = image.pixel(x, 86);
                assert!((150..250).contains(&alpha), "{banner:?} {x}: {alpha}");
                assert!(blue < 8 && green < 8 && red < 8, "{banner:?} {x}");
            }
            // Red lettering in the middle and none at the sides.
            let red = |x: usize| {
                (0..173)
                    .filter(|&y| {
                        let [blue, _, red, alpha] = image.pixel(x, y);
                        alpha > 230 && red > 110 && blue < 60
                    })
                    .count()
            };
            assert!((700..1220).map(red).sum::<usize>() > 1000, "{banner:?}");
            assert_eq!((0..400).chain(1520..1920).map(red).sum::<usize>(), 0);
            // No color is brighter than its alpha allows.
            for pixel in image.bgra.chunks_exact(4) {
                assert!(pixel[..3].iter().all(|&color| color <= pixel[3]));
            }
        }
        // A screen narrower than the picture's shape: it shrinks to fit.
        let narrow = renderer.banner(Banner::Loaded, 400, 173);
        assert_eq!(narrow.width, 400);
        assert!(narrow.height < 110, "{}", narrow.height);
    }

    #[test]
    fn shared_edges_are_painted_once() {
        // Two half see-through triangles making a square whose diagonal
        // crosses pixel centers.
        let white = Texture {
            width: 1,
            height: 1,
            texels: vec![[1.0; 4]],
        };
        let half = Color32::from_rgba_premultiplied(100, 100, 100, 128);
        let vertex = |x: f32, y: f32| Vertex {
            pos: pos2(x, y),
            uv: Pos2::ZERO,
            color: half,
        };
        let mesh = Mesh {
            vertices: vec![
                vertex(0.0, 0.0),
                vertex(4.0, 0.0),
                vertex(4.0, 4.0),
                vertex(0.0, 4.0),
            ],
            indices: vec![0, 1, 2, 0, 2, 3],
            ..Default::default()
        };
        let mut canvas = Canvas::new(4, 4);
        canvas.fill_mesh(&mesh, &white, Rect::EVERYTHING, 1.0);
        let image = canvas.into_image();
        assert_eq!(count(&image, [100, 100, 100, 128]), 16);
    }
}
