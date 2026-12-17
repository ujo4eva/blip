//! Reusable UI primitives: avatars, filter chips, badges, and status indicators.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontFamily, FontId, Rect, Stroke, Vec2};

use crate::icons::{paint_icon, Icon};
use crate::theme::{mix, Palette, FONT_BOLD};

/// Extract 1–2 uppercase initials from a contact or group display name.
pub fn initials(name: &str) -> String {
    let mut parts = name
        .split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()));
    match (parts.next(), parts.next()) {
        (Some(a), Some(b)) => format!("{}{}", a.to_uppercase(), b.to_uppercase()),
        (Some(a), None) => a.to_uppercase().to_string(),
        _ => "?".to_string(),
    }
}

/// Pick a deterministic harmonious color from `palette.sender_palette` for a key.
pub fn color_for_key(key: &str, palette: &Palette) -> Color32 {
    // 64-bit FNV-1a: tiny, zero-dependency, stable across platforms/runs.
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in key.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    palette.sender_palette[(hash as usize) % palette.sender_palette.len()]
}

/// Circular initials (or bookmark/group) avatar disc.
pub fn avatar(
    ui: &mut egui::Ui,
    key: &str,
    title: &str,
    is_group: bool,
    is_note_to_self: bool,
    diameter: f32,
    palette: &Palette,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(diameter), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    let radius = diameter * 0.5;
    let accent = if is_note_to_self {
        palette.accent
    } else {
        color_for_key(key, palette)
    };
    let fill = if palette.dark {
        mix(palette.surface, accent, 0.28)
    } else {
        mix(Color32::WHITE, accent, 0.18)
    };
    let stroke_color = mix(fill, accent, 0.38);

    painter.circle(
        rect.center(),
        radius,
        fill,
        Stroke::new(1.0_f32, stroke_color),
    );

    if is_note_to_self {
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(diameter * 0.48));
        paint_icon(painter, icon_rect, Icon::Bookmark, accent);
    } else if is_group && title.trim().is_empty() {
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(diameter * 0.50));
        paint_icon(painter, icon_rect, Icon::Users, accent);
    } else {
        let text = initials(title);
        let font = FontId::new(diameter * 0.37, FontFamily::Name(FONT_BOLD.into()));
        painter.text(rect.center(), Align2::CENTER_CENTER, text, font, accent);
    }

    response
}

/// Small colored dot + subtle text pill for connection status.
pub fn status_pill(ui: &mut egui::Ui, dot: Color32, text: &str, tooltip: &str, palette: &Palette) {
    let response = egui::Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0_f32, palette.outline))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), egui::Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.5, dot);
                ui.label(
                    egui::RichText::new(text)
                        .size(11.5)
                        .color(palette.secondary),
                );
            });
        })
        .response;
    if !tooltip.is_empty() {
        response.on_hover_text(tooltip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_handles_full_names_single_words_and_edge_cases() {
        assert_eq!(initials("Ada Lovelace"), "AL");
        assert_eq!(initials("Analytical Engine Club"), "AE");
        assert_eq!(initials("Ada"), "A");
        assert_eq!(initials("  "), "?");
        assert_eq!(initials(""), "?");
        assert_eq!(initials("étoile"), "É");
    }

    #[test]
    fn color_for_key_is_deterministic_and_varied() {
        let palette = Palette::dark();
        assert_eq!(
            color_for_key("ada-lovelace", &palette),
            color_for_key("ada-lovelace", &palette)
        );
        let distinct: std::collections::HashSet<Color32> = [
            "ada",
            "charles",
            "grace",
            "katherine",
            "margaret",
            "alan",
            "dorothy",
            "linus",
        ]
        .iter()
        .map(|k| color_for_key(k, &palette))
        .collect();
        assert!(
            distinct.len() >= 4,
            "keys should spread across sender palette"
        );
    }
}
