//! Crisp resolution-independent vector icons painted directly with egui.
//!
//! Avoids missing Unicode glyphs, emoji variation-selector bugs, and extra SVG
//! rasterizer dependencies while staying razor-sharp at any DPI scale.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

use crate::theme::Palette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Search,
    Plus,
    Send,
    Download,
    Check,
    CheckDouble,
    Users,
    Info,
    Close,
    SmilePlus,
    File,
    Image,
    Video,
    Audio,
    Sun,
    Moon,
    Palette,
    Bookmark,
    Lock,
}

/// Paint `icon` centered inside `rect` with clean rounded stroke caps.
pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let w = (s * 0.10).clamp(1.3, 2.2);
    let stroke = Stroke::new(w, color);
    // Helper: normalized [-0.5, 0.5] coords mapped into the icon box.
    let p = |x: f32, y: f32| Pos2::new(c.x + x * s, c.y + y * s);

    match icon {
        Icon::Search => {
            painter.circle_stroke(p(-0.08, -0.08), s * 0.28, stroke);
            painter.line_segment([p(0.13, 0.13), p(0.36, 0.36)], stroke);
        }
        Icon::Plus => {
            painter.line_segment([p(0.0, -0.32), p(0.0, 0.32)], stroke);
            painter.line_segment([p(-0.32, 0.0), p(0.32, 0.0)], stroke);
        }
        Icon::Send => {
            // Crisp paper plane pointing right-up.
            let pts = vec![p(-0.34, -0.30), p(0.38, 0.0), p(-0.34, 0.30), p(-0.18, 0.0)];
            painter.add(egui::Shape::closed_line(pts, stroke));
            painter.line_segment([p(-0.18, 0.0), p(0.36, 0.0)], stroke);
        }
        Icon::Download => {
            painter.line_segment([p(0.0, -0.32), p(0.0, 0.16)], stroke);
            painter.line_segment([p(-0.20, -0.02), p(0.0, 0.18)], stroke);
            painter.line_segment([p(0.20, -0.02), p(0.0, 0.18)], stroke);
            painter.line_segment([p(-0.32, 0.22), p(-0.32, 0.34)], stroke);
            painter.line_segment([p(-0.32, 0.34), p(0.32, 0.34)], stroke);
            painter.line_segment([p(0.32, 0.34), p(0.32, 0.22)], stroke);
        }
        Icon::Check => {
            painter.line_segment([p(-0.32, 0.02), p(-0.08, 0.26)], stroke);
            painter.line_segment([p(-0.08, 0.26), p(0.34, -0.24)], stroke);
        }
        Icon::CheckDouble => {
            let thin = Stroke::new((s * 0.095).clamp(1.2, 1.9), color);
            painter.line_segment([p(-0.44, 0.02), p(-0.22, 0.25)], thin);
            painter.line_segment([p(-0.22, 0.25), p(0.16, -0.23)], thin);
            painter.line_segment([p(-0.04, 0.17), p(0.05, 0.25)], thin);
            painter.line_segment([p(0.05, 0.25), p(0.44, -0.23)], thin);
        }
        Icon::Users => {
            // Front person
            painter.circle_stroke(p(-0.10, -0.18), s * 0.15, stroke);
            painter.line_segment([p(-0.36, 0.32), p(-0.30, 0.14)], stroke);
            painter.line_segment([p(-0.30, 0.14), p(0.10, 0.14)], stroke);
            painter.line_segment([p(0.10, 0.14), p(0.16, 0.32)], stroke);
            // Secondary person (right)
            painter.circle_stroke(p(0.20, -0.15), s * 0.11, stroke);
            painter.line_segment([p(0.20, 0.12), p(0.36, 0.18)], stroke);
            painter.line_segment([p(0.36, 0.18), p(0.40, 0.32)], stroke);
        }
        Icon::Info => {
            painter.circle_stroke(c, s * 0.38, stroke);
            painter.circle_filled(p(0.0, -0.17), (w * 0.65).max(1.1), color);
            painter.line_segment([p(0.0, -0.02), p(0.0, 0.22)], stroke);
        }
        Icon::Close => {
            painter.line_segment([p(-0.26, -0.26), p(0.26, 0.26)], stroke);
            painter.line_segment([p(0.26, -0.26), p(-0.26, 0.26)], stroke);
        }
        Icon::SmilePlus => {
            painter.circle_stroke(c, s * 0.36, stroke);
            painter.circle_filled(p(-0.13, -0.08), (w * 0.65).max(1.1), color);
            painter.circle_filled(p(0.13, -0.08), (w * 0.65).max(1.1), color);
            // Gentle smile arc via polyline
            let smile = [
                p(-0.16, 0.08),
                p(-0.08, 0.16),
                p(0.0, 0.18),
                p(0.08, 0.16),
                p(0.16, 0.08),
            ];
            for pair in smile.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
        }
        Icon::File => {
            let outline = vec![
                p(-0.26, -0.36),
                p(0.08, -0.36),
                p(0.28, -0.16),
                p(0.28, 0.36),
                p(-0.26, 0.36),
            ];
            painter.add(egui::Shape::closed_line(outline, stroke));
            painter.line_segment([p(0.08, -0.36), p(0.08, -0.16)], stroke);
            painter.line_segment([p(0.08, -0.16), p(0.28, -0.16)], stroke);
            painter.line_segment([p(-0.14, 0.04), p(0.14, 0.04)], stroke);
            painter.line_segment([p(-0.14, 0.18), p(0.10, 0.18)], stroke);
        }
        Icon::Image => {
            let box_rect = Rect::from_center_size(c, Vec2::splat(s * 0.72));
            painter.rect_stroke(box_rect, 3.0, stroke, egui::StrokeKind::Inside);
            painter.circle_filled(p(-0.14, -0.14), s * 0.07, color);
            painter.line_segment([p(-0.30, 0.24), p(-0.04, 0.0)], stroke);
            painter.line_segment([p(-0.04, 0.0), p(0.10, 0.14)], stroke);
            painter.line_segment([p(0.04, 0.08), p(0.18, -0.04)], stroke);
            painter.line_segment([p(0.18, -0.04), p(0.32, 0.24)], stroke);
        }
        Icon::Video => {
            let box_rect = Rect::from_center_size(c, Vec2::new(s * 0.74, s * 0.60));
            painter.rect_stroke(box_rect, 3.0, stroke, egui::StrokeKind::Inside);
            let tri = vec![p(-0.09, -0.14), p(0.17, 0.0), p(-0.09, 0.14)];
            painter.add(egui::Shape::convex_polygon(tri, color, Stroke::NONE));
        }
        Icon::Audio => {
            let bars = [
                (-0.30, 0.12),
                (-0.15, 0.28),
                (0.0, 0.18),
                (0.15, 0.34),
                (0.30, 0.14),
            ];
            for (x, half_h) in bars {
                painter.line_segment([p(x, -half_h), p(x, half_h)], stroke);
            }
        }
        Icon::Sun => {
            painter.circle_stroke(c, s * 0.18, stroke);
            for i in 0..8 {
                let angle = (i as f32) * std::f32::consts::FRAC_PI_4;
                let (sin, cos) = angle.sin_cos();
                painter.line_segment(
                    [p(cos * 0.29, sin * 0.29), p(cos * 0.40, sin * 0.40)],
                    stroke,
                );
            }
        }
        Icon::Moon => {
            // Crescent moon approximated cleanly with two arcs.
            let pts = [
                p(0.08, -0.34),
                p(-0.14, -0.26),
                p(-0.28, -0.06),
                p(-0.26, 0.18),
                p(-0.08, 0.33),
                p(0.18, 0.32),
                p(0.34, 0.16),
                p(0.14, 0.14),
                p(0.02, 0.0),
                p(0.02, -0.18),
            ];
            painter.add(egui::Shape::closed_line(pts.to_vec(), stroke));
        }
        Icon::Palette => {
            painter.circle_stroke(c, s * 0.36, stroke);
            painter.circle_filled(p(-0.14, -0.10), s * 0.065, color);
            painter.circle_filled(p(0.04, -0.17), s * 0.065, color);
            painter.circle_filled(p(0.17, -0.04), s * 0.065, color);
            painter.circle_filled(p(0.10, 0.15), s * 0.075, color);
        }
        Icon::Bookmark => {
            let pts = vec![
                p(-0.22, -0.34),
                p(0.22, -0.34),
                p(0.22, 0.34),
                p(0.0, 0.14),
                p(-0.22, 0.34),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        Icon::Lock => {
            let body = Rect::from_min_max(p(-0.28, -0.04), p(0.28, 0.36));
            painter.rect_stroke(body, 3.0, stroke, egui::StrokeKind::Inside);
            painter.line_segment([p(-0.16, -0.04), p(-0.16, -0.20)], stroke);
            painter.line_segment([p(-0.16, -0.20), p(-0.08, -0.32)], stroke);
            painter.line_segment([p(-0.08, -0.32), p(0.08, -0.32)], stroke);
            painter.line_segment([p(0.08, -0.32), p(0.16, -0.20)], stroke);
            painter.line_segment([p(0.16, -0.20), p(0.16, -0.04)], stroke);
        }
    }
}

/// Circular icon button with smooth hover/active backdrop and tooltip.
pub fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    button_size: f32,
    palette: &Palette,
    active: bool,
    enabled: bool,
    tooltip: &str,
) -> egui::Response {
    let icon_size = (button_size * 0.56).round();
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(button_size), sense);

    if ui.is_rect_visible(rect) {
        let bg = if !enabled {
            Color32::TRANSPARENT
        } else if active || response.is_pointer_button_down_on() {
            palette.surface_active
        } else if response.hovered() {
            palette.surface_hover
        } else {
            Color32::TRANSPARENT
        };
        if bg != Color32::TRANSPARENT {
            ui.painter()
                .circle_filled(rect.center(), button_size * 0.5, bg);
        }
        let fg = if !enabled {
            palette.dim
        } else if active {
            palette.accent
        } else if response.hovered() {
            palette.text
        } else {
            palette.secondary
        };
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(icon_size));
        paint_icon(ui.painter(), icon_rect, icon, fg);
    }

    if enabled {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tooltip)
    } else {
        response.on_hover_text(tooltip)
    }
}

/// MIME type without parameters (`image/png; charset=binary` → `image/png`).
pub fn mime_essence(content_type: &str) -> &str {
    content_type
        .split(';')
        .next()
        .unwrap_or(content_type)
        .trim()
}

/// Choose the crisp vector icon for a MIME type.
pub fn mime_icon(content_type: &str) -> Icon {
    let top = mime_essence(content_type)
        .split('/')
        .next()
        .unwrap_or_default()
        .trim();
    match top.to_ascii_lowercase().as_str() {
        "image" => Icon::Image,
        "video" => Icon::Video,
        "audio" => Icon::Audio,
        _ => Icon::File,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_icons_follow_the_category() {
        assert_eq!(mime_icon("image/png"), Icon::Image);
        assert_eq!(mime_icon("video/mp4"), Icon::Video);
        assert_eq!(mime_icon("audio/ogg"), Icon::Audio);
        assert_eq!(mime_icon("application/pdf"), Icon::File);
        assert_eq!(mime_icon(""), Icon::File);
        assert_eq!(mime_icon("Image/PNG; charset=binary"), Icon::Image);
        assert_eq!(mime_essence(" image/jpeg ; charset=binary "), "image/jpeg");
    }
}
