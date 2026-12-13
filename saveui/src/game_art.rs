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
pub const MAX_HERO_WIDTH: u32 = 960;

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
    let Some(found) = steam::find_hero_art(&key.roots, key.appid, key.steam_id64.as_deref()) else {
        let _ = sender.send(ArtUpdate {
            key,
            image: None,
            is_final: true,
        });
        shared.wake();
        return;
    };

    if let Some(blur_path) = &found.blur
        && let Some(blur_image) = decode_hero_art(blur_path, MAX_HERO_WIDTH)
    {
        let _ = sender.send(ArtUpdate {
            key: key.clone(),
            image: Some(blur_image),
            is_final: false,
        });
        shared.wake();
    }

    let full_image = decode_hero_art(&found.hero, MAX_HERO_WIDTH);
    let _ = sender.send(ArtUpdate {
        key,
        image: full_image,
        is_final: true,
    });
    shared.wake();
}

/// Decodes a locally cached PNG or JPEG hero image, checks that its decoded
/// aspect ratio is roughly 3:1 ([`steam::is_hero_aspect_ratio`]), and
/// downscales it to at most `max_width` pixels wide.
pub fn decode_hero_art(path: &Utf8Path, max_width: u32) -> Option<egui::ColorImage> {
    let img = ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let (width, height) = (img.width(), img.height());
    if !steam::is_hero_aspect_ratio(width, height) {
        return None;
    }
    let img = if max_width > 0 && width > max_width {
        let new_height =
            ((u64::from(height) * u64::from(max_width)) / u64::from(width)).max(1) as u32;
        img.resize_exact(max_width, new_height, FilterType::Triangle)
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
    fn decodes_and_downscales_hero_png_and_jpeg() {
        let dir = tempfile::tempdir().unwrap();
        let base = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).unwrap();

        let big_jpg = base.join("hero.jpg");
        write_solid_image(&big_jpg, 1920, 620, ImageFormat::Jpeg);
        let decoded = decode_hero_art(&big_jpg, MAX_HERO_WIDTH).unwrap();
        assert_eq!(decoded.size, [960, 310]);

        let small_png = base.join("small.png");
        write_solid_image(&small_png, 310, 100, ImageFormat::Png);
        let decoded = decode_hero_art(&small_png, MAX_HERO_WIDTH).unwrap();
        assert_eq!(decoded.size, [310, 100]);
    }

    #[test]
    fn rejects_decoded_images_with_wrong_aspect_ratio_or_corrupt_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let base = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).unwrap();

        let header = base.join("header.jpg");
        write_solid_image(&header, 460, 215, ImageFormat::Jpeg);
        assert!(decode_hero_art(&header, MAX_HERO_WIDTH).is_none());

        let square = base.join("square.png");
        write_solid_image(&square, 128, 128, ImageFormat::Png);
        assert!(decode_hero_art(&square, MAX_HERO_WIDTH).is_none());

        let corrupt = base.join("corrupt.jpg");
        fs::write(&corrupt, b"not an image").unwrap();
        assert!(decode_hero_art(&corrupt, MAX_HERO_WIDTH).is_none());
    }

    #[test]
    fn caches_texture_once_per_game_and_caches_missing_art() {
        let dir = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).unwrap();
        let hero = root.join("appcache/librarycache/1245620/library_hero.jpg");
        write_solid_image(&hero, 620, 200, ImageFormat::Jpeg);

        let ctx = egui::Context::default();
        let mut cache = GameArtCache::new(Shared::default());
        let roots = vec![root.clone()];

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
