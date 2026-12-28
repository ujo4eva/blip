//! Left sidebar: header, search bar, filter chips, and rich multi-line chat rows.

use blip_core::{MessageStatus, Thread};
use chrono::Local;
use eframe::egui::{self, Color32, CornerRadius, Id, Stroke, Vec2};

use crate::bookkeeping::{
    chat_preview, filter_counts, last_activity_ts, visible_chat_indices, ChatEntry, ChatFilter,
};
use crate::icons::{icon_button, paint_icon, Icon};
use crate::shortcuts::keyboard_nav_index;
use crate::theme::{bold_text, Palette, ThemeMode};
use crate::time_fmt::format_chat_timestamp;
use crate::widgets;

pub fn search_id() -> egui::Id {
    Id::new("sidebar_search_input")
}

/// User action produced by interacting with the sidebar.
pub enum SidebarAction {
    SelectChat(usize),
    CycleTheme,
}

/// Draw the ZapFast-inspired chat list sidebar.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ctx: &egui::Context,
    chats: &[ChatEntry],
    selected: Option<usize>,
    search: &mut String,
    filter: &mut ChatFilter,
    status: &str,
    theme_mode: ThemeMode,
    omarchy_active: bool,
    block_shortcuts: bool,
    palette: &Palette,
) -> Option<SidebarAction> {
    let mut action: Option<SidebarAction> = None;
    let search_id = search_id();

    // Keyboard shortcuts: Ctrl/Cmd+K focuses search, Alt+Up/Down steps through
    // visible chats. Disabled while a modal lightbox is open so keypresses
    // cannot leak into the sidebar or trigger hidden chat switches behind it.
    let visible = visible_chat_indices(chats, search, *filter);
    let (focus_search, nav_delta) = if block_shortcuts {
        (false, 0_isize)
    } else {
        ctx.input_mut(|i| {
            let ctrl_k = (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(egui::Key::K);
            if ctrl_k {
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::K);
                i.consume_key(egui::Modifiers::CTRL, egui::Key::K);
            }
            // Consume Alt+Up/Down. A focused search field or composer would
            // otherwise move its cursor on the same press.
            let alt_up = i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp);
            let alt_down = i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown);
            let delta = if alt_up {
                -1_isize
            } else if alt_down {
                1_isize
            } else {
                0_isize
            };
            (ctrl_k, delta)
        })
    };
    if let Some(next_pos) = keyboard_nav_index(
        selected.and_then(|sel| visible.iter().position(|&idx| idx == sel)),
        visible.len(),
        nav_delta,
    ) {
        let idx = visible[next_pos];
        if selected != Some(idx) {
            action = Some(SidebarAction::SelectChat(idx));
        }
    }

    let max_sidebar_w = (ctx.viewport_rect().width() - 320.0).clamp(248.0, 420.0);
    egui::SidePanel::left("sidebar")
        .resizable(true)
        .default_width(310.0_f32.min(max_sidebar_w))
        .width_range(248.0..=max_sidebar_w)
        .frame(
            egui::Frame::new()
                .fill(palette.panel)
                .inner_margin(egui::Margin {
                    left: 12,
                    right: 12,
                    top: 12,
                    bottom: 8,
                }),
        )
        .show(ctx, |ui| {
            // Paint a crisp 1px right divider.
            let right_x = ui.max_rect().right() + 12.0;
            ui.painter().line_segment(
                [
                    egui::pos2(right_x, ui.clip_rect().top()),
                    egui::pos2(right_x, ui.clip_rect().bottom()),
                ],
                Stroke::new(1.0_f32, palette.outline),
            );

            // Header: "Chats", compact status pill, theme toggle.
            ui.horizontal(|ui| {
                ui.label(bold_text("Chats", 21.0, palette.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let theme_icon = match theme_mode {
                        ThemeMode::Auto => Icon::Palette,
                        ThemeMode::Dark => Icon::Moon,
                        ThemeMode::Light => Icon::Sun,
                    };
                    if icon_button(
                        ui,
                        theme_icon,
                        28.0,
                        palette,
                        false,
                        true,
                        theme_mode.label(omarchy_active),
                    )
                    .clicked()
                    {
                        action = Some(SidebarAction::CycleTheme);
                    }
                    let (dot, short_status) = compact_status(status, palette);
                    widgets::status_pill(ui, dot, short_status, status, palette);
                });
            });

            ui.add_space(10.0);

            // Pill search bar.
            egui::Frame::new()
                .fill(palette.surface)
                .stroke(Stroke::new(1.0_f32, palette.outline))
                .corner_radius(CornerRadius::same(18))
                .inner_margin(egui::Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (icon_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(15.0), egui::Sense::hover());
                        paint_icon(ui.painter(), icon_rect, Icon::Search, palette.dim);

                        let clear_w = if search.is_empty() { 0.0 } else { 22.0 };
                        let edit = ui.add(
                            egui::TextEdit::singleline(search)
                                .id(search_id)
                                .frame(false)
                                .hint_text(egui::RichText::new("Search").color(palette.dim))
                                .desired_width((ui.available_width() - clear_w).max(40.0)),
                        );
                        if focus_search {
                            edit.request_focus();
                        }
                        // Keep Escape for ourselves. egui would otherwise drop
                        // focus in the next pass before the window can decide
                        // whether the lightbox, this field, or the drawer owns it.
                        if edit.has_focus() {
                            ui.memory_mut(|mem| {
                                mem.set_focus_lock_filter(
                                    search_id,
                                    egui::EventFilter {
                                        horizontal_arrows: true,
                                        vertical_arrows: true,
                                        tab: false,
                                        escape: true,
                                    },
                                );
                            });
                        }
                        if !search.is_empty()
                            && icon_button(
                                ui,
                                Icon::Close,
                                20.0,
                                palette,
                                false,
                                true,
                                "Clear search",
                            )
                            .clicked()
                        {
                            search.clear();
                        }
                    });
                });

            ui.add_space(8.0);

            // Filter chips row.
            let counts = filter_counts(chats, search);
            let unread_chats = counts.unread;
            let group_chats = counts.groups;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if widgets::filter_chip(ui, "All", None, *filter == ChatFilter::All, palette)
                    .clicked()
                {
                    *filter = ChatFilter::All;
                }
                if widgets::filter_chip(
                    ui,
                    "Unread",
                    Some(unread_chats),
                    *filter == ChatFilter::Unread,
                    palette,
                )
                .clicked()
                {
                    *filter = ChatFilter::Unread;
                }
                if widgets::filter_chip(
                    ui,
                    "Groups",
                    Some(group_chats),
                    *filter == ChatFilter::Groups,
                    palette,
                )
                .clicked()
                {
                    *filter = ChatFilter::Groups;
                }
            });

            ui.add_space(8.0);

            // Scrollable chat rows.
            let now = Local::now();
            egui::ScrollArea::vertical()
                .id_salt("sidebar_chat_list")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if visible.is_empty() {
                        ui.add_space(32.0);
                        ui.vertical_centered(|ui| {
                            let empty = if !search.trim().is_empty() {
                                "No matching chats"
                            } else if *filter == ChatFilter::Unread {
                                "All caught up"
                            } else if *filter == ChatFilter::Groups {
                                "No group chats yet"
                            } else {
                                "No conversations yet"
                            };
                            ui.label(egui::RichText::new(empty).size(13.5).color(palette.dim));
                        });
                        return;
                    }

                    ui.spacing_mut().item_spacing.y = 3.0;
                    for &idx in &visible {
                        let chat = &chats[idx];
                        let is_selected = selected == Some(idx);
                        if show_chat_row(ui, chat, is_selected, now, palette).clicked() {
                            action = Some(SidebarAction::SelectChat(idx));
                        }
                    }
                });
        });

    action
}

fn show_chat_row(
    ui: &mut egui::Ui,
    chat: &ChatEntry,
    is_selected: bool,
    now: chrono::DateTime<Local>,
    palette: &Palette,
) -> egui::Response {
    let row_height = 64.0;
    let width = ui.available_width();
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, row_height), egui::Sense::click());

    if !ui.is_rect_visible(rect) {
        return response;
    }

    let bg = if is_selected {
        palette.surface_active
    } else if response.hovered() {
        palette.surface_hover
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(10), bg);
    }

    let inner = rect.shrink2(Vec2::new(10.0, 8.0));
    let mut row_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row_ui.spacing_mut().item_spacing.x = 10.0;

    let key = chat.thread.to_string();
    widgets::avatar(
        &mut row_ui,
        &key,
        &chat.title,
        chat.is_group,
        matches!(chat.thread, Thread::NoteToSelf),
        44.0,
        palette,
    );

    let (status, preview) = chat_preview(chat);
    let ts_str = format_chat_timestamp(last_activity_ts(chat), now);

    row_ui.allocate_ui_with_layout(
        Vec2::new(row_ui.available_width(), inner.height()),
        egui::Layout::top_down(egui::Align::LEFT),
        |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.add_space(2.0);

            // Top line: bold title (left) + relative timestamp (right).
            ui.horizontal(|ui| {
                let ts_width = if ts_str.is_empty() { 0.0 } else { 62.0 };
                let title_width = (ui.available_width() - ts_width).max(40.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(title_width, 20.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(bold_text(&chat.title, 14.5, palette.text))
                                .truncate()
                                .selectable(false),
                        );
                    },
                );
                if !ts_str.is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let ts_color = if chat.unread_count > 0 {
                            palette.accent
                        } else {
                            palette.dim
                        };
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&ts_str).size(11.5).color(ts_color),
                            )
                            .selectable(false),
                        );
                    });
                }
            });

            // Bottom line: optional receipt ticks + preview (left) + unread badge (right).
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let badge_w = if chat.unread_count > 0 { 30.0 } else { 0.0 };
                let preview_max = (ui.available_width() - badge_w).max(30.0);

                ui.allocate_ui_with_layout(
                    Vec2::new(preview_max, 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        if let Some(st) = status {
                            let (icon, color) = match st {
                                MessageStatus::Sent => (Icon::Check, palette.secondary),
                                MessageStatus::Delivered => (Icon::CheckDouble, palette.secondary),
                                MessageStatus::Read => (Icon::CheckDouble, palette.read),
                            };
                            let (tick_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(13.0), egui::Sense::hover());
                            paint_icon(ui.painter(), tick_rect, icon, color);
                        }
                        let (text, color) = if preview.is_empty() {
                            ("No messages yet", palette.dim)
                        } else if chat.unread_count > 0 {
                            (preview.as_str(), palette.text)
                        } else {
                            (preview.as_str(), palette.secondary)
                        };
                        ui.add(
                            egui::Label::new(egui::RichText::new(text).size(13.0).color(color))
                                .truncate()
                                .selectable(false),
                        );
                    },
                );

                if chat.unread_count > 0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        widgets::unread_badge(ui, chat.unread_count, palette);
                    });
                }
            });
        },
    );

    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Compact dot color and short label for the sidebar header pill.
fn compact_status<'a>(status: &'a str, palette: &Palette) -> (Color32, &'a str) {
    if status.starts_with("error")
        || status.starts_with("link failed")
        || status.starts_with("core failed")
        || status.starts_with("session:")
    {
        (palette.danger, "Error")
    } else if status == "synced" || status.starts_with("linked") {
        (palette.success, "Synced")
    } else if status == "demo mode" {
        (palette.accent, "Demo")
    } else if status.starts_with("sending") {
        (palette.warning, "Sending")
    } else if status.starts_with("reconnecting") {
        (palette.warning, "Reconnecting")
    } else if status.starts_with("connecting") {
        (palette.warning, "Syncing")
    } else {
        (palette.warning, status)
    }
}
