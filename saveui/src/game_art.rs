//! Background loading and per-game texture caching for locally cached Steam
//! library hero art shown on the checkpoint card.
//!
//! Only local files already cached by Steam are ever read (via
//! [`savecore::steam::find_hero_art`]). Decoding and downscaling run on a
//! worker thread; each game's texture is uploaded to egui once and cached.
//! Steam IDs, account IDs and file paths are never logged or printed.

use crate::{Shared, app::checkpoint_card::CardBackdrop};
use camino::{Utf8Path, Utf8PathBuf};
use eframe::egui;
use image::{ImageReader, imageops::FilterType};
use savecore::steam;
use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

/// Maximum decoded hero width in pixels. Steam heroes are 1920×620; scaling
/// down to 960 px wide (960×310) keeps HiDPI rendering sharp while cutting GPU
/// texture memory to a quarter.
const MAX_HERO_WIDTH: u32 = 960;

/// Steam library heroes are 1920×620 (≈ 3.10:1), while library headers are
/// 460×215 (≈ 2.14:1) and capsules are 300×450 (0.67:1). Accept only images
/// roughly 3:1 so non-hero images are ignored.
const HERO_ASPECT_MIN: f32 = 2.5;
const HERO_ASPECT_MAX: f32 = 3.7;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ArtKey {
    slug: String,
    appid: u32,
    steam_id64: Option<String>,
    roots: Vec<Utf8PathBuf>,
}

struct ArtUpdate {
    key: ArtKey,
    image: Option<egui::ColorImage>,
    is_final: bool,
}

enum ArtState {
    Loading {
        placeholder: Option<egui::TextureHandle>,
    },
    Ready(Option<egui::TextureHandle>),
}

struct CacheEntry {
    key: ArtKey,
    state: ArtState,
}

impl CacheEntry {
    fn backdrop(&self) -> Option<CardBackdrop> {
        let handle = match &self.state {
            ArtState::Ready(handle) => handle.as_ref()?,
            ArtState::Loading { placeholder } => placeholder.as_ref()?,
        };
        Some(CardBackdrop {
            texture_id: handle.id(),
            size: handle.size_vec2(),
        })
    }
}

/// Caches one decoded Steam hero texture per game.
pub struct GameArtCache {
    shared: Shared,
    sender: Sender<ArtUpdate>,
    receiver: Receiver<ArtUpdate>,
    entries: HashMap<String, CacheEntry>,
    #[cfg(test)]
    loads_started: usize,
}

impl GameArtCache {
    pub fn new(shared: Shared) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            shared,
            sender,
            receiver,
            entries: HashMap::new(),
            #[cfg(test)]
            loads_started: 0,
        }
    }

    /// Returns the cached hero backdrop for `slug`, starting a background
    /// lookup and decode once if not yet cached for `(appid, steam_id64, roots)`.
    pub fn backdrop(
        &mut self,
        ctx: &egui::Context,
        slug: &str,
        appid: u32,
        steam_id64: Option<&str>,
        roots: &[Utf8PathBuf],
    ) -> Option<CardBackdrop> {
        self.drain_updates(ctx);

        let key = ArtKey {
            slug: slug.to_string(),
            appid,
            steam_id64: steam_id64.map(str::to_string),
            roots: roots.to_vec(),
        };

        let needs_load = match self.entries.get(slug) {
            Some(entry) => entry.key != key,
            None => true,
        };

        if needs_load {
            self.entries.insert(
                slug.to_string(),
                CacheEntry {
                    key: key.clone(),
                    state: ArtState::Loading { placeholder: None },
                },
            );
            #[cfg(test)]
            {
                self.loads_started += 1;
            }
            let sender = self.sender.clone();
            let shared = self.shared.clone();
            thread::spawn(move || load_art_worker(key, &sender, &shared));
        }

        self.entries.get(slug).and_then(CacheEntry::backdrop)
    }

    fn drain_updates(&mut self, ctx: &egui::Context) {
        while let Ok(update) = self.receiver.try_recv() {
            let Some(entry) = self.entries.get_mut(&update.key.slug) else {
                continue;
            };
            if entry.key != update.key {
                continue;
            }
            // Never include Steam IDs, account IDs, or disk paths in texture names.
            let texture = update.image.map(|image| {
                ctx.load_texture(
                    format!("game-art:{}", update.key.slug),
                    image,
                    egui::TextureOptions::LINEAR,
                )
            });
            if update.is_final {
                entry.state = ArtState::Ready(texture);
            } else if let ArtState::Loading { placeholder } = &mut entry.state {
                *placeholder = texture;
            }
        }
    }
}

fn load_art_worker(key: ArtKey, sender: &Sender<ArtUpdate>, shared: &Shared) {
    let send = |image, is_final| {
        let _ = sender.send(ArtUpdate {
            key: key.clone(),
            image,
            is_final,
        });
        shared.wake();
    };
    for art in steam::find_hero_art(&key.roots, key.appid, key.steam_id64.as_deref()) {
        if let Some(blur) = art.blur.and_then(|path| decode_hero_art(&path)) {
            send(Some(blur), false);
        }
        if let Some(hero) = decode_hero_art(&art.hero) {
            return send(Some(hero), true);
        }
    }
    send(None, true);
}

/// True when `(width, height)` has an aspect ratio roughly 3:1 (like Steam's
/// 1920×620 library heroes).
fn is_hero_aspect_ratio(width: u32, height: u32) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    let ratio = width as f32 / height as f32;
    (HERO_ASPECT_MIN..=HERO_ASPECT_MAX).contains(&ratio)
}

/// Decodes a locally cached PNG or JPEG hero image, checks that its decoded
/// aspect ratio is roughly 3:1 ([`is_hero_aspect_ratio`]), and
/// downscales it to at most [`MAX_HERO_WIDTH`] pixels wide.
fn decode_hero_art(path: &Utf8Path) -> Option<egui::ColorImage> {
    let img = ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let (width, height) = (img.width(), img.height());
    if !is_hero_aspect_ratio(width, height) {
        return None;
    }
    let img = if width > MAX_HERO_WIDTH {
        img.resize(MAX_HERO_WIDTH, height, FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgb, RgbImage};
    use savecore::test_support::temp_dir;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    fn write_solid_image(path: &Utf8Path, width: u32, height: u32, format: ImageFormat) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let img = RgbImage::from_pixel(width, height, Rgb([40, 80, 120]));
        img.save_with_format(path.as_std_path(), format).unwrap();
    }

    #[test]
    fn aspect_ratio_accepts_heroes_and_rejects_headers_and_capsules() {
        assert!(is_hero_aspect_ratio(1920, 620));
        assert!(is_hero_aspect_ratio(3840, 1240));
        assert!(is_hero_aspect_ratio(192, 62));
        assert!(is_hero_aspect_ratio(300, 100));

        assert!(!is_hero_aspect_ratio(0, 620));
        assert!(!is_hero_aspect_ratio(1920, 0));
        assert!(!is_hero_aspect_ratio(460, 215)); // header.jpg (~2.14:1)
        assert!(!is_hero_aspect_ratio(300, 450)); // library_600x900.jpg
        assert!(!is_hero_aspect_ratio(1920, 1080)); // 16:9
        assert!(!is_hero_aspect_ratio(32, 32)); // icon
        assert!(!is_hero_aspect_ratio(1000, 100)); // 10:1 banner
    }

    #[test]
    fn decodes_and_downscales_hero_png_and_jpeg() {
        let base = temp_dir();

        let big_jpg = base.join("hero.jpg");
        write_solid_image(&big_jpg, 1920, 620, ImageFormat::Jpeg);
        let decoded = decode_hero_art(&big_jpg).unwrap();
        assert_eq!(decoded.size, [960, 310]);

        let small_png = base.join("small.png");
        write_solid_image(&small_png, 310, 100, ImageFormat::Png);
        let decoded = decode_hero_art(&small_png).unwrap();
        assert_eq!(decoded.size, [310, 100]);
    }

    #[test]
    fn rejects_decoded_images_with_wrong_aspect_ratio_or_corrupt_bytes() {
        let base = temp_dir();

        let header = base.join("header.jpg");
        write_solid_image(&header, 460, 215, ImageFormat::Jpeg);
        assert!(decode_hero_art(&header).is_none());

        let square = base.join("square.png");
        write_solid_image(&square, 128, 128, ImageFormat::Png);
        assert!(decode_hero_art(&square).is_none());

        let corrupt = base.join("corrupt.jpg");
        fs::write(&corrupt, b"not an image").unwrap();
        assert!(decode_hero_art(&corrupt).is_none());
    }

    #[test]
    fn caches_texture_once_per_game_and_caches_missing_art() {
        let root = temp_dir();
        // The wrong shape, so the next candidate is used.
        let square = root.join("appcache/librarycache/1245620/library_hero.jpg");
        write_solid_image(&square, 200, 200, ImageFormat::Jpeg);
        let hero = root.join("appcache/librarycache/1245620/d3fec208/library_hero.jpg");
        write_solid_image(&hero, 620, 200, ImageFormat::Jpeg);

        let ctx = egui::Context::default();
        let mut cache = GameArtCache::new(Shared::default());
        let roots = [root.to_path_buf()];

        // First call spawns a single background load.
        let _ = cache.backdrop(&ctx, "elden-ring", 1245620, None, &roots);
        assert_eq!(cache.loads_started, 1);

        // Wait for the worker thread to finish.
        let deadline = Instant::now() + Duration::from_secs(5);
        let backdrop = loop {
            if let Some(found) = cache.backdrop(&ctx, "elden-ring", 1245620, None, &roots) {
                break found;
            }
            assert!(Instant::now() < deadline, "timed out waiting for hero art");
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(backdrop.size, egui::vec2(620.0, 200.0));

        // Repeated calls reuse the exact same texture handle with no extra loads.
        for _ in 0..5 {
            let again = cache
                .backdrop(&ctx, "elden-ring", 1245620, None, &roots)
                .unwrap();
            assert_eq!(again, backdrop);
        }
        assert_eq!(cache.loads_started, 1);

        // Missing art is also cached after a single background lookup.
        let _ = cache.backdrop(&ctx, "ac6", 1888160, None, &roots);
        assert_eq!(cache.loads_started, 2);
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(
            cache.entries.get("ac6").map(|e| &e.state),
            Some(ArtState::Loading { .. })
        ) {
            let _ = cache.backdrop(&ctx, "ac6", 1888160, None, &roots);
            assert!(
                Instant::now() < deadline,
                "timed out waiting for negative cache"
            );
            thread::sleep(Duration::from_millis(10));
        }
        for _ in 0..5 {
            assert!(cache.backdrop(&ctx, "ac6", 1888160, None, &roots).is_none());
        }
        assert_eq!(cache.loads_started, 2);
    }
}
