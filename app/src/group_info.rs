//! Collapsible right-side Group Info inspector drawer.

use blip_core::model::GroupInfo;
use eframe::egui::{self, CornerRadius, Id, Stroke, Vec2};

use crate::bookkeeping::participant_label;
use crate::icons::{icon_button, Icon};
use crate::theme::{bold_text, mix, Palette};
use crate::widgets::{self, count_label};

/// Below this viewport width, render the group drawer as a right-anchored
/// overlay rather than a docked side panel so compact windows (down to 640px)
/// never squeeze the central transcript pane.
pub const COMPACT_DRAWER_BREAKPOINT: f32 = 860.0;

pub fn use_compact_drawer(viewport_width: f32) -> bool {
    viewport_width < COMPACT_DRAWER_BREAKPOINT
}

/// Draw the right-side group inspector drawer. Returns `true` when the user
/// presses the close button. Escape is handled by the window so it cannot
/// also dismiss a lightbox or clear search on the same keypress.
pub fn show(
    ctx: &egui::Context,
    thread_key: &str,
    title: &str,
    group: &GroupInfo,
    compact_overlay: bool,
    palette: &Palette,
) -> bool {
    let mut close = false;

    if compact_overlay {
        let screen = ctx.viewport_rect();
        let drawer_w = 284.0_f32.min((screen.width() - 48.0).max(220.0));
        let drawer_rect = egui::Rect::from_min_max(
            egui::pos2(screen.right() - drawer_w, screen.top()),
            screen.max,
        );
        egui::Area::new(Id::new("group_info_drawer_overlay"))
            .order(egui::Order::Foreground)
            .fixed_pos(drawer_rect.min)
            .show(ctx, |ui| {
                ui.set_min_size(drawer_rect.size());
                ui.set_max_size(drawer_rect.size());
                egui::Frame::new()
                    .fill(palette.panel)
                    .stroke(Stroke::new(1.0_f32, palette.outline))
                    .shadow(egui::epaint::Shadow {
                        offset: [-4, 0],
                        blur: 16,
                        spread: 0,
                        color: palette.shadow,
                    })
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_min_size(drawer_rect.size() - Vec2::splat(32.0));
                        close = show_contents(ui, thread_key, title, group, palette);
                    });
            });
    } else {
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
                close = show_contents(ui, thread_key, title, group, palette);
            });
    }

    close
}

fn show_contents(
    ui: &mut egui::Ui,
    thread_key: &str,
    title: &str,
    group: &GroupInfo,
    palette: &Palette,
) -> bool {
    let mut close = false;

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
        ui.add(egui::Label::new(bold_text(title, 17.0, palette.text)).wrap());
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(format!(
                "Group · {}",
                count_label(group.members.len(), "member", "members")
            ))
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
                let label = participant_label(&member.name, &member.aci);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    widgets::avatar(ui, &member.aci, &label, false, false, 32.0, palette);
                    let name_color = palette.text;
                    let name_widget = if member.is_self {
                        bold_text(&label, 13.5, name_color)
                    } else {
                        egui::RichText::new(&label).size(13.5).color(name_color)
                    };
                    // Reserve space for the Admin badge so long names truncate
                    // instead of pushing the pill off the right edge.
                    let badge_w = if member.is_admin { 58.0 } else { 0.0 };
                    let name_w = (ui.available_width() - badge_w).max(40.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(name_w, 22.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(egui::Label::new(name_widget).truncate());
                        },
                    );

                    if member.is_admin {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                        });
                    }
                });
            }

            if group.pending_count > 0 {
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(count_label(
                        group.pending_count,
                        "pending invite",
                        "pending invites",
                    ))
                    .size(12.0)
                    .color(palette.dim),
                );
            }
            ui.add_space(Vec2::splat(8.0).y);
        });

    close
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_viewports_overlay_the_group_drawer() {
        assert!(use_compact_drawer(640.0));
        assert!(use_compact_drawer(859.0));
        assert!(!use_compact_drawer(860.0));
        assert!(!use_compact_drawer(1080.0));
    }
}
