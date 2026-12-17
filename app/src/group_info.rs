//! Collapsible right-side Group Info inspector drawer.

use blip_core::model::GroupInfo;
use eframe::egui::{self, CornerRadius, Stroke, Vec2};

use crate::icons::{icon_button, Icon};
use crate::theme::{bold_text, mix, Palette};
use crate::widgets;

/// Draw the right-side group inspector drawer. Returns `true` when the user
/// requests closing it (close button or `Esc`).
pub fn show(
    ctx: &egui::Context,
    thread_key: &str,
    title: &str,
    group: &GroupInfo,
    palette: &Palette,
) -> bool {
    let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));

    egui::SidePanel::right("group_info_drawer")
        .resizable(false)
        .exact_width(284.0)
        .frame(
            egui::Frame::new()
                .fill(palette.panel)
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ctx, |ui| {
            // Crisp 1px left divider.
            let left_x = ui.max_rect().left() - 16.0;
            ui.painter().line_segment(
                [
                    egui::pos2(left_x, ui.clip_rect().top()),
                    egui::pos2(left_x, ui.clip_rect().bottom()),
                ],
                Stroke::new(1.0_f32, palette.outline),
            );

            // Header row.
            ui.horizontal(|ui| {
                ui.label(bold_text("Group info", 15.5, palette.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(ui, Icon::Close, 28.0, palette, false, true, "Close").clicked() {
                        close = true;
                    }
                });
            });

            ui.add_space(16.0);

            // Centered hero avatar + title + member count.
            ui.vertical_centered(|ui| {
                widgets::avatar(ui, thread_key, title, true, false, 68.0, palette);
                ui.add_space(10.0);
                ui.label(bold_text(title, 17.0, palette.text));
                ui.add_space(2.0);
                let count = group.members.len();
                let noun = if count == 1 { "member" } else { "members" };
                ui.label(
                    egui::RichText::new(format!("Group · {count} {noun}"))
                        .size(12.5)
                        .color(palette.secondary),
                );
            });

            if let Some(desc) = &group.description {
                if !desc.trim().is_empty() {
                    ui.add_space(14.0);
                    egui::Frame::new()
                        .fill(palette.surface)
                        .stroke(Stroke::new(1.0_f32, palette.outline))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                egui::RichText::new(desc)
                                    .size(13.0)
                                    .color(palette.secondary),
                            );
                        });
                }
            }

            ui.add_space(16.0);
            ui.label(bold_text(
                format!("Members ({})", group.members.len()),
                12.5,
                palette.secondary,
            ));
            ui.add_space(8.0);

            egui::ScrollArea::vertical()
                .id_salt("group_inspector_members")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for member in &group.members {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            widgets::avatar(
                                ui,
                                &member.aci,
                                &member.name,
                                false,
                                false,
                                32.0,
                                palette,
                            );
                            let name_color = palette.text;
                            let name_widget = if member.is_self {
                                bold_text(&member.name, 13.5, name_color)
                            } else {
                                egui::RichText::new(&member.name)
                                    .size(13.5)
                                    .color(name_color)
                            };
                            ui.add(egui::Label::new(name_widget).truncate());

                            if member.is_admin {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let badge_bg = mix(
                                            palette.panel,
                                            palette.accent,
                                            if palette.dark { 0.22 } else { 0.14 },
                                        );
                                        egui::Frame::new()
                                            .fill(badge_bg)
                                            .corner_radius(CornerRadius::same(8))
                                            .inner_margin(egui::Margin::symmetric(7, 2))
                                            .show(ui, |ui| {
                                                ui.label(bold_text("Admin", 10.5, palette.accent));
                                            });
                                    },
                                );
                            }
                        });
                    }

                    if group.pending_count > 0 {
                        ui.add_space(10.0);
                        let noun = if group.pending_count == 1 {
                            "pending invite"
                        } else {
                            "pending invites"
                        };
                        ui.label(
                            egui::RichText::new(format!("{} {noun}", group.pending_count))
                                .size(12.0)
                                .color(palette.dim),
                        );
                    }
                    ui.add_space(Vec2::splat(8.0).y);
                });
        });

    close
}
