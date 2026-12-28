//! Attachment presentation: labels, sizes, and the decoded-thumbnail cache.
//!
//! The formatting helpers are pure and tested below. [`Thumbnails`] decodes
//! images off the UI thread (a phone photo takes long enough to decode that
//! doing it inside a frame visibly stalls the window) and keeps one texture
//! per file. Decoding uses `image` plus `ColorImage`, not
//! `egui_extras` loaders, which eframe 0.33 does not re-export (M4 spec,
//! decision 7).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};

use blip_core::model::Attachment;
use eframe::egui;

use crate::icons::mime_essence;

/// Longest edge, in pixels, of a decoded inline thumbnail. Bounds texture
/// memory regardless of the photo's real size; the bubble draws smaller still.
pub const THUMBNAIL_EDGE: u32 = 512;

/// Longest edge, in pixels, of the single active full-screen lightbox image.
/// Crisp on retina/desktop displays while staying within common GPU limits.
pub const LIGHTBOX_EDGE: u32 = 2048;

/// Maximum number of inline thumbnail textures retained in GPU memory at once.
pub const MAX_CACHED_TEXTURES: usize = 96;

/// Fixed background decode thread count so scrolling media-heavy chats never
/// spawns unbounded OS threads.
const THUMBNAIL_WORKERS: usize = 2;

/// Longest edge, in points, of an image drawn in a bubble.
pub const BUBBLE_IMAGE_EDGE: f32 = 300.0;

/// Human-readable size, in the binary units file managers use.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// Whether we try to draw this attachment inline. Anything else (and any
/// image that fails to decode) is drawn as a file tile.
pub fn is_image(content_type: &str) -> bool {
    matches!(
        mime_essence(content_type).to_ascii_lowercase().as_str(),
        "image/jpeg" | "image/jpg" | "image/png" | "image/gif" | "image/webp" | "image/bmp"
    )
}

/// Primary display name for an attachment (file name, MIME type, or fallback).
pub fn attachment_name(attachment: &Attachment) -> &str {
    attachment
        .file_name
        .as_deref()
        .filter(|name| !name.is_empty())
        .unwrap_or(match attachment.content_type.as_str() {
            "" => "attachment",
            other => other,
        })
}

/// Short human-readable type + size subtitle for a file card (e.g. `PDF · 2.3 MB`).
pub fn attachment_subtitle(attachment: &Attachment) -> String {
    let kind = attachment
        .file_name
        .as_deref()
        .and_then(|n| n.rsplit_once('.').map(|(_, ext)| ext.to_ascii_uppercase()))
        .filter(|ext| !ext.is_empty() && ext.len() <= 6)
        .unwrap_or_else(|| {
            mime_essence(&attachment.content_type)
                .split('/')
                .nth(1)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_else(|| "FILE".to_string())
        });
    match attachment.size {
        Some(size) => format!("{kind} · {}", format_size(size.into())),
        None => kind,
    }
}

/// The one-line description on a file tile: name, then size when known.
/// A pointer without a file name falls back to its MIME type, so a tile is
/// never blank.
pub fn tile_label(attachment: &Attachment) -> String {
    let name = attachment_name(attachment);
    match attachment.size {
        Some(size) => format!("{name} · {}", format_size(size.into())),
        None => name.to_string(),
    }
}

/// Fit `size` inside a square of `edge`, keeping the aspect ratio and never
/// scaling up.
pub fn fit_within(size: egui::Vec2, edge: f32) -> egui::Vec2 {
    let longest = size.x.max(size.y);
    if longest <= edge || longest <= 0.0 {
        size
    } else {
        size * (edge / longest)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DecodeKind {
    Thumbnail,
    Lightbox,
}

struct DecodeJob {
    path: PathBuf,
    kind: DecodeKind,
    ctx: egui::Context,
}

struct DecodeResult {
    path: PathBuf,
    kind: DecodeKind,
    image: Option<egui::ColorImage>,
}

enum Thumbnail {
    Decoding,
    Ready(egui::TextureHandle),
    /// Not an image we can decode; drawn as a file tile instead.
    Failed,
}

struct CacheEntry {
    state: Thumbnail,
    last_used: u64,
}

/// What [`Thumbnails::get`] has for a file right now.
pub enum ThumbnailState<'a> {
    Decoding,
    Ready(&'a egui::TextureHandle),
    Failed,
}

/// Select the least-recently-used evictable keys once a cache exceeds `cap`.
fn lru_eviction_keys<'a, K: Eq + std::hash::Hash>(
    items: impl Iterator<Item = (&'a K, u64, bool)>,
    total_len: usize,
    cap: usize,
) -> Vec<&'a K> {
    if total_len <= cap {
        return Vec::new();
    }
    let overflow = total_len - cap;
    let mut evictable: Vec<(&'a K, u64)> = items
        .filter(|(_, _, can_evict)| *can_evict)
        .map(|(k, tick, _)| (k, tick))
        .collect();
    evictable.sort_by_key(|(_, tick)| *tick);
    evictable
        .into_iter()
        .take(overflow)
        .map(|(k, _)| k)
        .collect()
}

/// Decoded images: a bounded LRU cache of inline thumbnails plus one active
/// high-resolution slot for the lightbox, backed by a fixed worker pool.
pub struct Thumbnails {
    entries: HashMap<PathBuf, CacheEntry>,
    lightbox: Option<(PathBuf, Thumbnail)>,
    tick: u64,
    job_tx: Option<mpsc::Sender<DecodeJob>>,
    done_tx: mpsc::Sender<DecodeResult>,
    done_rx: mpsc::Receiver<DecodeResult>,
}

impl Default for Thumbnails {
    fn default() -> Self {
        let (done_tx, done_rx) = mpsc::channel();
        Self {
            entries: HashMap::new(),
            lightbox: None,
            tick: 0,
            job_tx: None,
            done_tx,
            done_rx,
        }
    }
}

impl Thumbnails {
    fn ensure_workers(&mut self) -> &mpsc::Sender<DecodeJob> {
        self.job_tx.get_or_insert_with(|| {
            let (job_tx, job_rx) = mpsc::channel::<DecodeJob>();
            let shared_rx = Arc::new(Mutex::new(job_rx));
            for idx in 0..THUMBNAIL_WORKERS {
                let rx = Arc::clone(&shared_rx);
                let done_tx = self.done_tx.clone();
                let _ = std::thread::Builder::new()
                    .name(format!("blip-img-{idx}"))
                    .spawn(move || loop {
                        let job = {
                            let Ok(guard) = rx.lock() else { break };
                            guard.recv()
                        };
                        let Ok(job) = job else { break };
                        let edge = match job.kind {
                            DecodeKind::Thumbnail => THUMBNAIL_EDGE,
                            DecodeKind::Lightbox => LIGHTBOX_EDGE,
                        };
                        let image = decode_bounded(&job.path, edge);
                        let _ = done_tx.send(DecodeResult {
                            path: job.path,
                            kind: job.kind,
                            image,
                        });
                        job.ctx.request_repaint();
                    });
            }
            job_tx
        })
    }

    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn evict_if_needed(&mut self) {
        let keys: Vec<PathBuf> = lru_eviction_keys(
            self.entries
                .iter()
                .map(|(k, v)| (k, v.last_used, !matches!(v.state, Thumbnail::Decoding))),
            self.entries.len(),
            MAX_CACHED_TEXTURES,
        )
        .into_iter()
        .cloned()
        .collect();
        for key in keys {
            self.entries.remove(&key);
        }
    }

    /// Upload finished decodes as textures. Call once per frame.
    pub fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(done) = self.done_rx.try_recv() {
            match done.kind {
                DecodeKind::Thumbnail => {
                    let tick = self.next_tick();
                    let state = match done.image {
                        Some(image) => Thumbnail::Ready(ctx.load_texture(
                            done.path.to_string_lossy(),
                            image,
                            egui::TextureOptions::LINEAR,
                        )),
                        None => Thumbnail::Failed,
                    };
                    self.entries.insert(
                        done.path,
                        CacheEntry {
                            state,
                            last_used: tick,
                        },
                    );
                    self.evict_if_needed();
                }
                DecodeKind::Lightbox => {
                    if self
                        .lightbox
                        .as_ref()
                        .is_some_and(|(active, _)| active == &done.path)
                    {
                        let state = match done.image {
                            Some(image) => Thumbnail::Ready(ctx.load_texture(
                                format!("lightbox:{}", done.path.display()),
                                image,
                                egui::TextureOptions::LINEAR,
                            )),
                            None => Thumbnail::Failed,
                        };
                        self.lightbox = Some((done.path, state));
                    }
                }
            }
        }
    }

    /// The thumbnail texture for `path`, queueing a decode on the worker pool
    /// the first time it is asked.
    pub fn get(&mut self, ctx: &egui::Context, path: &Path) -> ThumbnailState<'_> {
        let tick = self.next_tick();
        if let Some(entry) = self.entries.get_mut(path) {
            entry.last_used = tick;
        } else {
            self.entries.insert(
                path.to_path_buf(),
                CacheEntry {
                    state: Thumbnail::Decoding,
                    last_used: tick,
                },
            );
            let job = DecodeJob {
                path: path.to_path_buf(),
                kind: DecodeKind::Thumbnail,
                ctx: ctx.clone(),
            };
            if self.ensure_workers().send(job).is_err() {
                if let Some(entry) = self.entries.get_mut(path) {
                    entry.state = Thumbnail::Failed;
                }
            }
            self.evict_if_needed();
        }
        match &self.entries[path].state {
            Thumbnail::Decoding => ThumbnailState::Decoding,
            Thumbnail::Ready(texture) => ThumbnailState::Ready(texture),
            Thumbnail::Failed => ThumbnailState::Failed,
        }
    }

    /// High-resolution texture for the currently open lightbox image (up to
    /// [`LIGHTBOX_EDGE`]). Kept in a single slot and freed via
    /// [`Self::clear_lightbox`] when closed.
    pub fn get_lightbox(&mut self, ctx: &egui::Context, path: &Path) -> ThumbnailState<'_> {
        let needs_load = !self
            .lightbox
            .as_ref()
            .is_some_and(|(active, _)| active == path);
        if needs_load {
            self.lightbox = Some((path.to_path_buf(), Thumbnail::Decoding));
            let job = DecodeJob {
                path: path.to_path_buf(),
                kind: DecodeKind::Lightbox,
                ctx: ctx.clone(),
            };
            if self.ensure_workers().send(job).is_err() {
                self.lightbox = Some((path.to_path_buf(), Thumbnail::Failed));
            }
        }
        match &self.lightbox.as_ref().expect("lightbox slot initialized").1 {
            Thumbnail::Decoding => ThumbnailState::Decoding,
            Thumbnail::Ready(texture) => ThumbnailState::Ready(texture),
            Thumbnail::Failed => ThumbnailState::Failed,
        }
    }

    /// Release the active high-resolution lightbox texture from GPU memory.
    pub fn clear_lightbox(&mut self) {
        self.lightbox = None;
    }
}

/// Decode a file into a bounded-size RGBA image with longest edge `max_edge`.
/// The format is sniffed from the bytes, not the name: cached attachments are
/// named by digest.
pub fn decode_bounded(path: &Path, max_edge: u32) -> Option<egui::ColorImage> {
    let image = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let image = if image.width().max(image.height()) > max_edge {
        image.thumbnail(max_edge, max_edge)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_flat_samples().as_slice(),
    ))
}

/// Decode a file into a thumbnail-sized RGBA image ([`THUMBNAIL_EDGE`]).
#[cfg(test)]
pub fn decode_thumbnail(path: &Path) -> Option<egui::ColorImage> {
    decode_bounded(path, THUMBNAIL_EDGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attachment(file_name: Option<&str>, content_type: &str, size: Option<u32>) -> Attachment {
        Attachment {
            content_type: content_type.into(),
            file_name: file_name.map(Into::into),
            size,
            width: None,
            height: None,
            caption: None,
            digest: None,
            local_path: None,
            flags: 0,
        }
    }

    #[test]
    fn sizes_read_like_a_file_manager() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1024), "1.0 KB");
        assert_eq!(format_size(139_342), "136 KB");
        assert_eq!(format_size(5 * 1024 * 1024 + 300 * 1024), "5.3 MB");
        assert_eq!(format_size(100 * 1024 * 1024), "100 MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    #[test]
    fn only_decodable_image_types_draw_inline() {
        assert!(is_image("image/jpeg"));
        assert!(is_image("IMAGE/PNG"));
        assert!(!is_image("image/heic"), "no decoder: shown as a tile");
        assert!(!is_image("application/pdf"));
        assert!(!is_image(""));
        assert!(is_image("image/png; charset=binary"));
        assert_eq!(
            attachment_subtitle(&attachment(None, "image/png; charset=binary", Some(2048))),
            "PNG · 2.0 KB"
        );
    }

    #[test]
    fn tiles_are_never_blank() {
        assert_eq!(
            tile_label(&attachment(
                Some("report.pdf"),
                "application/pdf",
                Some(596)
            )),
            "report.pdf · 596 B"
        );
        assert_eq!(
            tile_label(&attachment(None, "application/pdf", None)),
            "application/pdf"
        );
        assert_eq!(tile_label(&attachment(Some(""), "", None)), "attachment");
    }

    #[test]
    fn images_shrink_to_fit_but_never_grow() {
        let fitted = fit_within(egui::vec2(1000.0, 500.0), 240.0);
        assert_eq!(fitted, egui::vec2(240.0, 120.0));
        assert_eq!(
            fit_within(egui::vec2(100.0, 50.0), 240.0),
            egui::vec2(100.0, 50.0)
        );
    }

    struct TempDirGuard(PathBuf);

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Cache files are named by digest, with no extension: the decoder must
    /// sniff the format from the bytes, and shrink big images.
    #[test]
    fn thumbnails_decode_by_content_and_are_bounded() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("blip-thumb-{}-{nonce:x}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _guard = TempDirGuard(dir.clone());
        let path = dir.join("0123abcd");
        image::RgbImage::from_pixel(1024, 256, image::Rgb([200, 40, 90]))
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();

        let decoded = decode_thumbnail(&path).expect("decodes despite no extension");
        assert_eq!(decoded.size, [THUMBNAIL_EDGE as usize, 128]);

        let lightbox = decode_bounded(&path, LIGHTBOX_EDGE).expect("lightbox keeps full 1024px");
        assert_eq!(lightbox.size, [1024, 256]);

        std::fs::write(&path, b"%PDF-1.4 not an image").unwrap();
        assert!(decode_thumbnail(&path).is_none(), "falls back to a tile");
    }

    #[test]
    fn lru_eviction_drops_oldest_evictable_entries_and_spares_in_flight() {
        let items = [
            ("in-flight-oldest", 1u64, false),
            ("old-ready", 2, true),
            ("mid-ready", 3, true),
            ("recent-ready", 4, true),
        ];
        let evicted = lru_eviction_keys(
            items.iter().map(|(k, tick, evict)| (k, *tick, *evict)),
            items.len(),
            2,
        );
        assert_eq!(evicted, vec![&"old-ready", &"mid-ready"]);

        let none = lru_eviction_keys(
            items.iter().map(|(k, tick, evict)| (k, *tick, *evict)),
            2,
            2,
        );
        assert!(none.is_empty());
    }
}
