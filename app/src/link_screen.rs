//! Polished companion-device linking screen shown when no Signal session is active.

use eframe::egui::{self, CornerRadius, Stroke, Vec2};

use crate::icons::{paint_icon, Icon};
use crate::theme::{bold_text, mix, Palette};

pub fn show(ui: &mut egui::Ui, status: &str, palette: &Palette) {
    let available = ui.available_size();
    let card_width = 440.0_f32.min((available.x - 48.0).max(280.0));

    ui.vertical_centered(|ui| {
        let top_pad = ((available.y - 310.0) * 0.42).max(32.0);
        ui.add_space(top_pad);

        egui::Frame::new()
            .fill(palette.panel)
            .stroke(Stroke::new(1.0_f32, palette.outline))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(egui::Margin::same(28))
            .show(ui, |ui| {
                ui.set_width(card_width - 56.0);
                ui.vertical_centered(|ui| {
                    // Emblem circle.
                    let (emblem_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(56.0), egui::Sense::hover());
                    let emblem_bg = mix(
                        palette.surface,
                        palette.accent,
                        if palette.dark { 0.25 } else { 0.16 },
                    );
                    ui.painter()
                        .circle_filled(emblem_rect.center(), 28.0, emblem_bg);
                    let icon_rect =
                        egui::Rect::from_center_size(emblem_rect.center(), Vec2::splat(26.0));
                    paint_icon(ui.painter(), icon_rect, Icon::Lock, palette.accent);

                    ui.add_space(16.0);
                    ui.label(bold_text("Link blip to Signal", 20.0, palette.text));
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(
                            "blip connects as a companion device, just like Signal Desktop. \
                             Link from your phone to start receiving messages.",
                        )
                        .size(13.5)
                        .color(palette.secondary),
                    );

                    ui.add_space(18.0);
                    egui::Frame::new()
                        .fill(palette.surface)
                        .stroke(Stroke::new(1.0_f32, palette.outline))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new("cargo run -p blip-core --example link")
                                    .monospace()
                                    .size(12.5)
                                    .color(palette.text),
                            );
                        });

                    ui.add_space(14.0);
                    ui.label(
                        egui::RichText::new(format!("Status: {status}"))
                            .size(12.0)
                            .color(palette.dim),
                    );
                });
            });
    });
}
