//! Reusable UI primitives: avatars, filter chips, badges, and status indicators.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontFamily, FontId, Rect, Stroke, Vec2};

use crate::icons::{paint_icon, Icon};
use crate::theme::{bold_text, mix, Palette, FONT_BOLD};

/// `1 member` / `2 members`. Zero uses the plural, the way English does.
pub fn count_label(count: usize, singular: &str, plural: &str) -> String {
    format!("{count} {}", if count == 1 { singular } else { plural })
}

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

/// Pill-shaped filter chip (e.g. `All`, `Unread 2`, `Groups`).
pub fn filter_chip(
    ui: &mut egui::Ui,
    label: &str,
    count: Option<usize>,
    selected: bool,
    palette: &Palette,
) -> egui::Response {
    let text = match count {
        Some(n) if n > 0 => format!("{label} {n}"),
        _ => label.to_string(),
    };
    let fill = if selected {
        mix(
            palette.panel,
            palette.accent,
            if palette.dark { 0.24 } else { 0.15 },
        )
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if selected {
        Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.75))
    } else {
        Stroke::new(1.0_f32, palette.outline)
    };
    let fg = if selected {
        if palette.dark {
            mix(palette.accent, Color32::WHITE, 0.35)
        } else {
            palette.accent
        }
    } else {
        palette.secondary
    };

    let button = egui::Button::new(bold_text(text, 12.0, fg))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(14))
        .min_size(Vec2::new(0.0, 26.0));

    ui.add(button)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Compact unread count badge pill drawn in the chat list row.
pub fn unread_badge(ui: &mut egui::Ui, count: usize, palette: &Palette) {
    if count == 0 {
        return;
    }
    let label = if count > 99 {
        "99+".to_string()
    } else {
        count.to_string()
    };
    let font = FontId::new(11.0, FontFamily::Name(FONT_BOLD.into()));
    let galley = ui.painter().layout_no_wrap(label, font, palette.on_accent);
    let height = 20.0;
    let width = (galley.size().x + 12.0).max(height);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(10), palette.accent);
        let text_pos = egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(text_pos, galley, palette.on_accent);
    }
}

/// Small colored dot + subtle text pill for connection status.
pub fn status_pill(ui: &mut egui::Ui, dot: Color32, text: &str, tooltip: &str, palette: &Palette) {
    let font = FontId::new(11.5, FontFamily::Proportional);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, palette.secondary);
    let dot_d = 7.0;
    let gap = 6.0;
    let pad_x = 9.0;
    let height = 22.0;
    let width = pad_x * 2.0 + dot_d + gap + galley.size().x;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(11),
            palette.surface,
            Stroke::new(1.0_f32, palette.outline),
            egui::StrokeKind::Inside,
        );
        let dot_center = egui::pos2(rect.left() + pad_x + dot_d * 0.5, rect.center().y);
        painter.circle_filled(dot_center, dot_d * 0.5, dot);
        let text_pos = egui::pos2(
            rect.left() + pad_x + dot_d + gap,
            rect.center().y - galley.size().y * 0.5,
        );
        painter.galley(text_pos, galley, palette.secondary);
    }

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
        assert_eq!(initials("  Ada   Lovelace  "), "AL");
        assert_eq!(initials("(Ada)"), "A");
    }

    #[test]
    fn count_label_uses_singular_only_for_one() {
        assert_eq!(count_label(0, "member", "members"), "0 members");
        assert_eq!(count_label(1, "member", "members"), "1 member");
        assert_eq!(
            count_label(2, "pending invite", "pending invites"),
            "2 pending invites"
        );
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
