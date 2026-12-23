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
use std::sync::mpsc;

use blip_core::model::Attachment;
use eframe::egui;

use crate::icons::mime_essence;

/// Longest edge, in pixels, of a decoded thumbnail. Bounds texture memory
/// regardless of the photo's real size; the bubble draws smaller still.
pub const THUMBNAIL_EDGE: u32 = 512;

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

enum Thumbnail {
    Decoding,
    Ready(egui::TextureHandle),
    /// Not an image we can decode; drawn as a file tile instead.
    Failed,
}

/// What [`Thumbnails::get`] has for a file right now.
pub enum ThumbnailState<'a> {
    Decoding,
    Ready(&'a egui::TextureHandle),
    Failed,
}

/// Decoded images, one texture per file path, decoded on worker threads.
pub struct Thumbnails {
    entries: HashMap<PathBuf, Thumbnail>,
    done_tx: mpsc::Sender<(PathBuf, Option<egui::ColorImage>)>,
    done_rx: mpsc::Receiver<(PathBuf, Option<egui::ColorImage>)>,
}

impl Default for Thumbnails {
    fn default() -> Self {
        let (done_tx, done_rx) = mpsc::channel();
        Self {
            entries: HashMap::new(),
            done_tx,
            done_rx,
        }
    }
}

impl Thumbnails {
    /// Upload finished decodes as textures. Call once per frame.
    pub fn pump(&mut self, ctx: &egui::Context) {
        while let Ok((path, image)) = self.done_rx.try_recv() {
            let entry = match image {
                Some(image) => Thumbnail::Ready(ctx.load_texture(
                    path.to_string_lossy(),
                    image,
                    egui::TextureOptions::LINEAR,
                )),
                None => Thumbnail::Failed,
            };
            self.entries.insert(path, entry);
        }
    }

    /// The texture for `path`, starting a decode the first time it is asked.
    pub fn get(&mut self, ctx: &egui::Context, path: &Path) -> ThumbnailState<'_> {
        if !self.entries.contains_key(path) {
            self.entries.insert(path.to_path_buf(), Thumbnail::Decoding);
            let tx = self.done_tx.clone();
            let ctx = ctx.clone();
            let owned = path.to_path_buf();
            let spawned = std::thread::Builder::new()
                .name("blip-thumbnail".into())
                .spawn(move || {
                    let image = decode_thumbnail(&owned);
                    let _ = tx.send((owned, image));
                    ctx.request_repaint();
                });
            if spawned.is_err() {
                self.entries.insert(path.to_path_buf(), Thumbnail::Failed);
            }
        }
        match &self.entries[path] {
            Thumbnail::Decoding => ThumbnailState::Decoding,
            Thumbnail::Ready(texture) => ThumbnailState::Ready(texture),
            Thumbnail::Failed => ThumbnailState::Failed,
        }
    }
}

/// Decode a file into a bounded-size RGBA image. The format is sniffed from
/// the bytes, not the name: cached attachments are named by digest.
pub fn decode_thumbnail(path: &Path) -> Option<egui::ColorImage> {
    let image = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let image = if image.width().max(image.height()) > THUMBNAIL_EDGE {
        image.thumbnail(THUMBNAIL_EDGE, THUMBNAIL_EDGE)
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

    /// Cache files are named by digest, with no extension: the decoder must
    /// sniff the format from the bytes, and shrink big images.
    #[test]
    fn thumbnails_decode_by_content_and_are_bounded() {
        let dir = std::env::temp_dir().join(format!("blip-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("0123abcd");
        image::RgbImage::from_pixel(1024, 256, image::Rgb([200, 40, 90]))
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();

        let decoded = decode_thumbnail(&path).expect("decodes despite no extension");
        assert_eq!(decoded.size, [THUMBNAIL_EDGE as usize, 128]);

        std::fs::write(&path, b"%PDF-1.4 not an image").unwrap();
        assert!(decode_thumbnail(&path).is_none(), "falls back to a tile");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
