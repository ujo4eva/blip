//! Conversation pane: header bar, grouped message bubbles, date dividers,
//! hover reactions, structured attachment cards, image lightbox, and pill composer.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use blip_core::attachments::content_type_for;
use blip_core::model::Attachment;
use blip_core::{Message, MessageStatus, Thread};
use chrono::{DateTime, Local};
use eframe::egui::{self, Color32, CornerRadius, Id, Stroke, TextWrapMode, Vec2};

use crate::attachment_view::{
    attachment_name, attachment_subtitle, fit_within, format_size, is_image, tile_label,
    ThumbnailState, Thumbnails, BUBBLE_IMAGE_EDGE,
};
use crate::bookkeeping::{participant_label, transcript_indices, ChatEntry};
use crate::composer::{composer_enter_action, ComposerEnter};
use crate::icons::{icon_button, mime_icon, paint_icon, Icon};
use crate::reaction_view::{display_emoji, group_reactions, pill_label, QUICK_REACTIONS};
use crate::theme::{bold_text, mix, Palette};
use crate::time_fmt::{
    date_divider_label, format_message_time, same_calendar_day, within_grouping_window,
};
use crate::widgets::{self, count_label};

/// Image open in the full-window lightbox overlay.
#[derive(Debug, Clone)]
pub struct LightboxImage {
    pub path: PathBuf,
    pub title: String,
    pub subtitle: String,
}

/// Actions emitted by the conversation view and applied by [`crate::BlipApp`].
pub enum ConversationAction {
    ToggleGroupInfo,
    OpenPicker,
    UnstageAttachment,
    SendDraft,
    Download {
        thread: Thread,
        message_id: u64,
        digest: String,
    },
    React {
        thread: Thread,
        target_message_id: u64,
        emoji: String,
    },
    ToggleQuickReact {
        thread: Thread,
        message_id: u64,
    },
    OpenLightbox(LightboxImage),
}

/// Empty state when no conversation is selected.
pub fn show_empty_state(ui: &mut egui::Ui, palette: &Palette) {
    let available = ui.available_size();
    ui.vertical_centered(|ui| {
        ui.add_space((available.y * 0.42).max(40.0));
        ui.label(bold_text("blip", 22.0, palette.secondary));
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new("Select a conversation to start messaging")
                .size(13.5)
                .color(palette.dim),
        );
    });
}

/// Draw the conversation header bar, scrollable message transcript, and pill composer.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    chat: &ChatEntry,
    draft: &mut String,
    staged: Option<&Path>,
    staged_size: Option<u64>,
    picker_open_dialog: bool,
    thumbnails: &mut Thumbnails,
    downloading: &HashSet<(Thread, u64, String)>,
    can_download: bool,
    reacting_to: Option<&(Thread, u64)>,
    show_group_info: bool,
    block_submit: bool,
    palette: &Palette,
) -> Vec<ConversationAction> {
    let mut actions = Vec::new();

    // 1. Conversation header bar pinned at top.
    egui::TopBottomPanel::top("conversation_header")
        .frame(egui::Frame::new().fill(palette.panel))
        .show_separator_line(false)
        .show_inside(ui, |ui| {
            show_header(ui, chat, show_group_info, palette, &mut actions);
        });

    // 2. Pill composer pinned at bottom (bounded height with internal scroll).
    egui::TopBottomPanel::bottom("conversation_composer")
        .frame(egui::Frame::new().fill(palette.chat))
        .show_separator_line(false)
        .show_inside(ui, |ui| {
            show_composer(
                ui,
                &chat.thread,
                draft,
                staged,
                staged_size,
                picker_open_dialog,
                block_submit,
                thumbnails,
                palette,
                &mut actions,
            );
        });

    // 3. Transcript canvas fills the exact remaining middle area.
    let now = Local::now();
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(palette.chat)
                .inner_margin(egui::Margin {
                    left: 20,
                    right: 10,
                    top: 6,
                    bottom: 4,
                }),
        )
        .show_inside(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("transcript", &chat.thread))
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // Keep outgoing bubbles clear of the floating scrollbar.
                    let content_w = (ui.available_width() - 14.0).max(200.0);
                    ui.set_width(content_w);
                    if chat.messages.is_empty() {
                        ui.add_space(36.0);
                        ui.vertical_centered(|ui| {
                            egui::Frame::new()
                                .fill(palette.surface)
                                .stroke(Stroke::new(1.0_f32, palette.outline))
                                .corner_radius(CornerRadius::same(14))
                                .inner_margin(egui::Margin::symmetric(14, 6))
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new("No messages yet")
                                            .size(12.5)
                                            .color(palette.secondary),
                                    );
                                });
                        });
                        return;
                    }

                    let max_bubble_w = (content_w * 0.68).clamp(220.0, 540.0);
                    ui.add_space(4.0);

                    let order = transcript_indices(&chat.messages);
                    for (pos, &i) in order.iter().enumerate() {
                        let message = &chat.messages[i];
                        let prev = pos
                            .checked_sub(1)
                            .and_then(|p| order.get(p))
                            .map(|&p| &chat.messages[p]);
                        let next = order.get(pos + 1).map(|&n| &chat.messages[n]);

                        // Date divider when day changes or on first message.
                        let show_date = match prev {
                            None => true,
                            Some(p) => !same_calendar_day(p.sent_at, message.sent_at, now),
                        };
                        if show_date {
                            if let Some(label) = date_divider_label(message.sent_at, now) {
                                if pos > 0 {
                                    ui.add_space(10.0);
                                }
                                show_date_divider(ui, &label, palette);
                                ui.add_space(10.0);
                            }
                        }

                        let grouped_prev = prev.is_some_and(|p| messages_grouped(p, message, now));
                        let grouped_next = next.is_some_and(|n| messages_grouped(message, n, now));

                        if pos > 0 && !show_date {
                            ui.add_space(if grouped_prev { 3.0 } else { 10.0 });
                        }

                        let picker_open = reacting_to
                            .is_some_and(|(t, id)| t == &message.thread && *id == message.id);

                        show_message_row(
                            ui,
                            chat.is_group,
                            message,
                            grouped_prev,
                            grouped_next,
                            max_bubble_w,
                            now,
                            thumbnails,
                            downloading,
                            can_download,
                            picker_open,
                            palette,
                            &mut actions,
                        );
                    }
                    ui.add_space(8.0);
                });
        });

    actions
}

fn show_header(
    ui: &mut egui::Ui,
    chat: &ChatEntry,
    show_group_info: bool,
    palette: &Palette,
    actions: &mut Vec<ConversationAction>,
) {
    let header_resp = egui::Frame::new()
        .fill(palette.panel)
        .inner_margin(egui::Margin::symmetric(18, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let key = chat.thread.to_string();
                widgets::avatar(
                    ui,
                    &key,
                    &chat.title,
                    chat.is_group,
                    matches!(chat.thread, Thread::NoteToSelf),
                    38.0,
                    palette,
                );

                // Reserve width for the Info button so long group names truncate
                // cleanly instead of pushing the button off the right edge.
                let info_w = if chat.group.is_some() { 40.0 } else { 0.0 };
                let title_w = (ui.available_width() - info_w).max(60.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(title_w, 38.0),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(
                            egui::Label::new(bold_text(&chat.title, 15.5, palette.text)).truncate(),
                        );
                        let subtitle = if let Some(group) = &chat.group {
                            count_label(group.members.len(), "member", "members")
                        } else if matches!(chat.thread, Thread::NoteToSelf) {
                            "Notes to yourself".to_string()
                        } else if chat.is_group {
                            "Group chat".to_string()
                        } else {
                            "Signal".to_string()
                        };
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(subtitle)
                                    .size(12.0)
                                    .color(palette.secondary),
                            )
                            .truncate(),
                        );
                    },
                );

                if chat.group.is_some() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(
                            ui,
                            Icon::Info,
                            32.0,
                            palette,
                            show_group_info,
                            true,
                            "Group info",
                        )
                        .clicked()
                        {
                            actions.push(ConversationAction::ToggleGroupInfo);
                        }
                    });
                }
            });
        })
        .response;

    // Crisp 1px bottom hairline under the header.
    let y = header_resp.rect.bottom();
    ui.painter().line_segment(
        [
            egui::pos2(header_resp.rect.left(), y),
            egui::pos2(header_resp.rect.right(), y),
        ],
        Stroke::new(1.0_f32, palette.outline),
    );
}

fn show_date_divider(ui: &mut egui::Ui, label: &str, palette: &Palette) {
    ui.vertical_centered(|ui| {
        egui::Frame::new()
            .fill(palette.surface)
            .stroke(Stroke::new(1.0_f32, palette.outline))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(12, 3))
            .show(ui, |ui| {
                ui.label(bold_text(label, 11.5, palette.secondary));
            });
    });
}

/// Whether two adjacent messages belong to the same visual bubble run.
pub fn messages_grouped(prev: &Message, curr: &Message, now: DateTime<Local>) -> bool {
    if prev.outgoing != curr.outgoing {
        return false;
    }
    if !prev.outgoing && prev.sender_aci != curr.sender_aci {
        return false;
    }
    same_calendar_day(prev.sent_at, curr.sent_at, now)
        && within_grouping_window(prev.sent_at, curr.sent_at, now)
}

#[allow(clippy::too_many_arguments)]
fn show_message_row(
    ui: &mut egui::Ui,
    is_group: bool,
    message: &Message,
    grouped_prev: bool,
    grouped_next: bool,
    max_bubble_w: f32,
    now: DateTime<Local>,
    thumbnails: &mut Thumbnails,
    downloading: &HashSet<(Thread, u64, String)>,
    can_download: bool,
    picker_open: bool,
    palette: &Palette,
    actions: &mut Vec<ConversationAction>,
) {
    // Remember last frame's full-row rect to drive hover-only quick-react trigger
    // without causing layout jitter.
    let row_id = Id::new(("msg_row_rect", &message.thread, message.id));
    let prev_rect: Option<egui::Rect> = ui.ctx().data(|d| d.get_temp(row_id));
    let row_hovered = prev_rect.is_some_and(|r| ui.rect_contains_pointer(r));

    let row_response = ui
        .scope(|ui| {
            let side_layout = if message.outgoing {
                egui::Layout::right_to_left(egui::Align::Min)
            } else {
                egui::Layout::left_to_right(egui::Align::Min)
            };

            ui.with_layout(side_layout, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // Bubble hugs its content tightly while wrapping at `max_bubble_w`.
                ui.scope(|ui| {
                    ui.set_max_width(max_bubble_w);
                    show_bubble_frame(
                        ui,
                        is_group,
                        message,
                        grouped_prev,
                        grouped_next,
                        now,
                        thumbnails,
                        downloading,
                        can_download,
                        palette,
                        actions,
                    );
                });

                // Hover-only (or active) quick-react trigger beside the bubble.
                if row_hovered || picker_open {
                    let trigger = icon_button(
                        ui,
                        if picker_open {
                            Icon::Close
                        } else {
                            Icon::SmilePlus
                        },
                        26.0,
                        palette,
                        picker_open,
                        true,
                        if picker_open {
                            "Close reactions"
                        } else {
                            "React"
                        },
                    );
                    if trigger.clicked() {
                        actions.push(ConversationAction::ToggleQuickReact {
                            thread: message.thread.clone(),
                            message_id: message.id,
                        });
                    }
                }
            });

            // Reaction pills + floating quick-react bar tucked neatly under the bubble.
            show_reactions_below(ui, message, picker_open, palette, actions);
        })
        .response;

    ui.ctx()
        .data_mut(|d| d.insert_temp(row_id, row_response.rect.expand2(Vec2::new(16.0, 2.0))));
}

#[allow(clippy::too_many_arguments)]
fn show_bubble_frame(
    ui: &mut egui::Ui,
    is_group: bool,
    message: &Message,
    grouped_prev: bool,
    grouped_next: bool,
    now: DateTime<Local>,
    thumbnails: &mut Thumbnails,
    downloading: &HashSet<(Thread, u64, String)>,
    can_download: bool,
    palette: &Palette,
    actions: &mut Vec<ConversationAction>,
) {
    let fill = if message.outgoing {
        palette.bubble_out
    } else {
        palette.bubble_in
    };
    let border = if message.outgoing {
        mix(palette.bubble_out, palette.accent, 0.25)
    } else {
        palette.outline
    };

    // Subtle corner-radius grouping (tighter corners on stacked inner edges).
    let outer: u8 = 14;
    let tight: u8 = 5;
    let radius = if message.outgoing {
        CornerRadius {
            nw: outer,
            ne: if grouped_prev { tight } else { outer },
            sw: outer,
            se: if grouped_next { tight } else { 4 },
        }
    } else {
        CornerRadius {
            nw: if grouped_prev { tight } else { outer },
            ne: outer,
            sw: if grouped_next { tight } else { 4 },
            se: outer,
        }
    };

    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(radius)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            // Left-aligned content inside the bubble regardless of side alignment.
            ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                ui.spacing_mut().item_spacing.y = 5.0;

                // Show colored sender name only for first inbound message in a group run.
                if is_group && !message.outgoing && !grouped_prev {
                    let aci = message.sender_aci.as_deref().unwrap_or("");
                    let label =
                        participant_label(message.sender_name.as_deref().unwrap_or(""), aci);
                    let key = if aci.is_empty() { label.as_str() } else { aci };
                    ui.label(bold_text(
                        &label,
                        12.5,
                        widgets::color_for_key(key, palette),
                    ));
                }

                // Attachments (inline photos + structured file cards).
                for attachment in &message.attachments {
                    show_attachment(
                        ui,
                        message,
                        attachment,
                        fill,
                        thumbnails,
                        downloading,
                        can_download,
                        palette,
                        actions,
                    );
                }

                // Message text body (always readable; read receipts tint only the ticks).
                if !message.body.is_empty() {
                    let body_color = if message.outgoing {
                        palette.bubble_out_text
                    } else {
                        palette.text
                    };
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&message.body)
                                .size(14.0)
                                .color(body_color),
                        )
                        .wrap_mode(TextWrapMode::Wrap),
                    );
                }

                // Corner-tucked timestamp + outgoing receipt checkmarks, aligned
                // to the bubble's natural content width (never expanding to max_bubble_w).
                let ts = format_message_time(message.sent_at, now);
                let status = message.status.filter(|_| message.outgoing);
                if !ts.is_empty() || status.is_some() {
                    let meta_color = if message.outgoing {
                        mix(palette.bubble_out_text, palette.bubble_out, 0.35)
                    } else {
                        palette.dim
                    };
                    let ts_font = egui::FontId::new(10.5, egui::FontFamily::Proportional);
                    let ts_galley = (!ts.is_empty())
                        .then(|| ui.painter().layout_no_wrap(ts, ts_font, meta_color));
                    let tick_w = if status.is_some() { 13.0 } else { 0.0 };
                    let gap = if ts_galley.is_some() && status.is_some() {
                        4.0
                    } else {
                        0.0
                    };
                    let meta_w = ts_galley.as_ref().map_or(0.0, |g| g.size().x) + gap + tick_w;
                    let row_w = ui.min_rect().width().max(meta_w);
                    let (meta_rect, _) =
                        ui.allocate_exact_size(Vec2::new(row_w, 14.0), egui::Sense::hover());

                    if ui.is_rect_visible(meta_rect) {
                        let mut right = meta_rect.right();
                        let cy = meta_rect.center().y;
                        if let Some(st) = status {
                            let (icon, color) = match st {
                                MessageStatus::Sent => (Icon::Check, meta_color),
                                MessageStatus::Delivered => (Icon::CheckDouble, meta_color),
                                MessageStatus::Read => (Icon::CheckDouble, palette.read),
                            };
                            let tick_rect = egui::Rect::from_center_size(
                                egui::pos2(right - tick_w * 0.5, cy),
                                Vec2::splat(13.0),
                            );
                            paint_icon(ui.painter(), tick_rect, icon, color);
                            right -= tick_w + gap;
                        }
                        if let Some(galley) = ts_galley {
                            let pos =
                                egui::pos2(right - galley.size().x, cy - galley.size().y * 0.5);
                            ui.painter().galley(pos, galley, meta_color);
                        }
                    }
                }
            });
        });
}

#[allow(clippy::too_many_arguments)]
fn show_attachment(
    ui: &mut egui::Ui,
    message: &Message,
    attachment: &Attachment,
    bubble_fill: Color32,
    thumbnails: &mut Thumbnails,
    downloading: &HashSet<(Thread, u64, String)>,
    can_download: bool,
    palette: &Palette,
    actions: &mut Vec<ConversationAction>,
) {
    if let Some(path) = &attachment.local_path {
        if is_image(&attachment.content_type) {
            match thumbnails.get(ui.ctx(), path) {
                ThumbnailState::Ready(texture) => {
                    let size = fit_within(texture.size_vec2(), BUBBLE_IMAGE_EDGE);
                    let img = egui::Image::new((texture.id(), size))
                        .corner_radius(CornerRadius::same(10));
                    let resp = ui
                        .add(img.sense(egui::Sense::click()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(format!("{} (click to view)", tile_label(attachment)));
                    if resp.clicked() {
                        actions.push(ConversationAction::OpenLightbox(LightboxImage {
                            path: path.clone(),
                            title: attachment_name(attachment).to_string(),
                            subtitle: attachment_subtitle(attachment),
                        }));
                    }
                    return;
                }
                ThumbnailState::Decoding => {
                    egui::Frame::new()
                        .fill(palette.surface)
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(egui::Margin::same(24))
                        .show(ui, |ui| {
                            ui.spinner();
                        });
                    return;
                }
                ThumbnailState::Failed => {}
            }
        }
    }

    // Structured file card (ZapFast-inspired inner attachment card).
    let card_bg = mix(
        bubble_fill,
        if palette.dark {
            Color32::BLACK
        } else {
            palette.panel
        },
        if palette.dark { 0.22 } else { 0.45 },
    );
    let card_border = mix(card_bg, palette.outline, 0.7);
    egui::Frame::new()
        .fill(card_bg)
        .stroke(Stroke::new(1.0_f32, card_border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_width(220.0_f32.min(ui.available_width()));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;

                // Tinted icon badge.
                let (badge_rect, _) =
                    ui.allocate_exact_size(Vec2::splat(36.0), egui::Sense::hover());
                let badge_bg = mix(
                    card_bg,
                    palette.accent,
                    if palette.dark { 0.28 } else { 0.16 },
                );
                ui.painter()
                    .circle_filled(badge_rect.center(), 18.0, badge_bg);
                let icon_rect =
                    egui::Rect::from_center_size(badge_rect.center(), Vec2::splat(18.0));
                paint_icon(
                    ui.painter(),
                    icon_rect,
                    mime_icon(&attachment.content_type),
                    palette.accent,
                );

                // Filename + subtitle.
                let text_w = (ui.available_width() - 38.0).max(90.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(text_w, 36.0),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let name_color = if message.outgoing {
                            palette.bubble_out_text
                        } else {
                            palette.text
                        };
                        ui.add(
                            egui::Label::new(bold_text(
                                attachment_name(attachment),
                                13.0,
                                name_color,
                            ))
                            .truncate(),
                        );
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(attachment_subtitle(attachment))
                                    .size(11.5)
                                    .color(palette.secondary),
                            )
                            .truncate(),
                        );
                    },
                );

                // Right action: saved check, spinner, or download button.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(path) = &attachment.local_path {
                        let (chk_rect, resp) =
                            ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::hover());
                        let icon_rect =
                            egui::Rect::from_center_size(chk_rect.center(), Vec2::splat(15.0));
                        paint_icon(ui.painter(), icon_rect, Icon::Check, palette.success);
                        resp.on_hover_text(format!("Saved: {}", path.display()));
                    } else if let Some(digest) = attachment.digest.clone() {
                        let key = (message.thread.clone(), message.id, digest);
                        if downloading.contains(&key) {
                            ui.spinner();
                        } else if can_download
                            && icon_button(
                                ui,
                                Icon::Download,
                                28.0,
                                palette,
                                false,
                                true,
                                "Download attachment",
                            )
                            .clicked()
                        {
                            let (thread, message_id, digest) = key;
                            actions.push(ConversationAction::Download {
                                thread,
                                message_id,
                                digest,
                            });
                        }
                    }
                });
            });
        });
}

fn show_reactions_below(
    ui: &mut egui::Ui,
    message: &Message,
    picker_open: bool,
    palette: &Palette,
    actions: &mut Vec<ConversationAction>,
) {
    let pills = group_reactions(&message.reactions);
    if pills.is_empty() && !picker_open {
        return;
    }

    let row_layout = if message.outgoing {
        egui::Layout::right_to_left(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    };

    if !pills.is_empty() {
        ui.add_space(2.0);
        ui.with_layout(row_layout, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for pill in &pills {
                let fill = if pill.reacted_by_us {
                    mix(
                        palette.overlay,
                        palette.accent,
                        if palette.dark { 0.28 } else { 0.16 },
                    )
                } else {
                    palette.overlay
                };
                let stroke = if pill.reacted_by_us {
                    Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.8))
                } else {
                    Stroke::new(1.0_f32, palette.outline)
                };
                let button = egui::Button::new(
                    egui::RichText::new(pill_label(pill))
                        .size(12.5)
                        .color(palette.text),
                )
                .fill(fill)
                .stroke(stroke)
                .corner_radius(CornerRadius::same(12))
                .min_size(Vec2::new(0.0, 22.0));

                if ui
                    .add(button)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(&pill.tooltip)
                    .clicked()
                {
                    let emoji = if pill.reacted_by_us {
                        String::new()
                    } else {
                        pill.emoji.clone()
                    };
                    actions.push(ConversationAction::React {
                        thread: message.thread.clone(),
                        target_message_id: message.id,
                        emoji,
                    });
                }
            }
        });
    }

    if picker_open {
        let our_emoji = message
            .reactions
            .iter()
            .find(|r| r.outgoing)
            .map(|r| display_emoji(&r.emoji));
        ui.add_space(4.0);
        ui.with_layout(row_layout, |ui| {
            egui::Frame::new()
                .fill(palette.overlay)
                .stroke(Stroke::new(1.0_f32, palette.outline))
                .corner_radius(CornerRadius::same(18))
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for &emoji in QUICK_REACTIONS {
                            let normalized = display_emoji(emoji);
                            let is_ours = our_emoji.as_deref() == Some(normalized.as_str());
                            let fill = if is_ours {
                                mix(palette.overlay, palette.accent, 0.25)
                            } else {
                                Color32::TRANSPARENT
                            };
                            let stroke = if is_ours {
                                Stroke::new(1.0_f32, palette.accent)
                            } else {
                                Stroke::NONE
                            };
                            let button =
                                egui::Button::new(egui::RichText::new(&normalized).size(15.0))
                                    .fill(fill)
                                    .stroke(stroke)
                                    .corner_radius(CornerRadius::same(14))
                                    .min_size(Vec2::splat(28.0));

                            if ui
                                .add(button)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                actions.push(ConversationAction::React {
                                    thread: message.thread.clone(),
                                    target_message_id: message.id,
                                    emoji: if is_ours {
                                        String::new()
                                    } else {
                                        emoji.to_string()
                                    },
                                });
                            }
                        }
                    });
                });
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn show_composer(
    ui: &mut egui::Ui,
    thread: &Thread,
    draft: &mut String,
    staged: Option<&Path>,
    staged_size: Option<u64>,
    picker_open_dialog: bool,
    block_submit: bool,
    thumbnails: &mut Thumbnails,
    palette: &Palette,
    actions: &mut Vec<ConversationAction>,
) {
    // Salt the editor id with the thread. One global id kept the previous
    // chat's cursor and, with a shared buffer, its text.
    let composer_id = Id::new(("blip_composer_input", thread));
    let has_body = !draft.trim().is_empty();
    let ready = has_body || staged.is_some();

    // Intercept bare Enter before TextEdit inserts a newline. Any modifier
    // (Shift/Ctrl/Alt/Cmd) must not send: egui's `Modifiers::NONE` ignores
    // extra modifiers. Bare Enter on an empty composer is swallowed so it
    // doesn't inflate the input pill with blank lines. A lightbox swallows
    // Enter so the composer underneath cannot send.
    let focused = ui.ctx().memory(|m| m.focused() == Some(composer_id));
    let send_on_enter = focused
        && ui.ctx().input_mut(|i| {
            if block_submit {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                return false;
            }
            let any_mod =
                i.modifiers.shift || i.modifiers.ctrl || i.modifiers.alt || i.modifiers.command;
            match composer_enter_action(any_mod, has_body, staged.is_some()) {
                ComposerEnter::Send => i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                ComposerEnter::Swallow => {
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                    false
                }
                ComposerEnter::PassThrough => false,
            }
        });

    egui::Frame::new()
        .fill(palette.chat)
        .inner_margin(egui::Margin {
            left: 18,
            right: 18,
            top: 4,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            // Optional staged attachment card above the pill.
            if let Some(path) = staged {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let size_str = staged_size.map(format_size).unwrap_or_default();
                let ct = content_type_for(path);

                egui::Frame::new()
                    .fill(palette.surface)
                    .stroke(Stroke::new(1.0_f32, palette.outline))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let mut drew_thumb = false;
                            if is_image(ct) {
                                if let ThumbnailState::Ready(tex) = thumbnails.get(ui.ctx(), path) {
                                    let sz = fit_within(tex.size_vec2(), 36.0);
                                    ui.add(
                                        egui::Image::new((tex.id(), sz))
                                            .corner_radius(CornerRadius::same(6)),
                                    );
                                    drew_thumb = true;
                                }
                            }
                            if !drew_thumb {
                                let (r, _) =
                                    ui.allocate_exact_size(Vec2::splat(32.0), egui::Sense::hover());
                                ui.painter().circle_filled(
                                    r.center(),
                                    16.0,
                                    mix(palette.surface, palette.accent, 0.22),
                                );
                                paint_icon(
                                    ui.painter(),
                                    egui::Rect::from_center_size(r.center(), Vec2::splat(16.0)),
                                    mime_icon(ct),
                                    palette.accent,
                                );
                            }

                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(bold_text(&name, 13.0, palette.text));
                                let sub = if size_str.is_empty() {
                                    "Caption optional".to_string()
                                } else {
                                    format!("{size_str} · caption optional")
                                };
                                ui.label(
                                    egui::RichText::new(sub).size(11.5).color(palette.secondary),
                                );
                            });

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if icon_button(
                                        ui,
                                        Icon::Close,
                                        26.0,
                                        palette,
                                        false,
                                        true,
                                        "Remove attachment",
                                    )
                                    .clicked()
                                    {
                                        actions.push(ConversationAction::UnstageAttachment);
                                    }
                                },
                            );
                        });
                    });
                ui.add_space(6.0);
            }

            // Rounded pill input bar.
            let pill_stroke = if focused {
                Stroke::new(1.2_f32, palette.accent.gamma_multiply(0.85))
            } else {
                Stroke::new(1.0_f32, palette.outline)
            };
            egui::Frame::new()
                .fill(palette.surface)
                .stroke(pill_stroke)
                .corner_radius(CornerRadius::same(22))
                .inner_margin(egui::Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        // Attach button (`+`).
                        if icon_button(
                            ui,
                            Icon::Plus,
                            32.0,
                            palette,
                            false,
                            !picker_open_dialog,
                            "Attach a file",
                        )
                        .clicked()
                        {
                            actions.push(ConversationAction::OpenPicker);
                        }

                        // Multiline frameless input with bounded height so long
                        // drafts scroll inside the pill instead of swallowing
                        // the transcript.
                        let hint = if staged.is_some() {
                            "Add a caption…"
                        } else {
                            "Type a message"
                        };
                        let edit_w = (ui.available_width() - 40.0).max(80.0);
                        let response = egui::ScrollArea::vertical()
                            .id_salt(("composer_scroll", thread))
                            .max_height(140.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(draft)
                                        .id(composer_id)
                                        .frame(false)
                                        .desired_rows(1)
                                        .desired_width(edit_w)
                                        .hint_text(egui::RichText::new(hint).color(palette.dim)),
                                )
                            })
                            .inner;

                        // Accent circular Send button.
                        let (send_rect, send_resp) = ui.allocate_exact_size(
                            Vec2::splat(32.0),
                            if ready {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            },
                        );
                        let send_bg = if !ready {
                            palette.surface_hover
                        } else if send_resp.hovered() {
                            palette.accent_hover
                        } else {
                            palette.accent
                        };
                        let send_fg = if ready {
                            palette.on_accent
                        } else {
                            palette.dim
                        };
                        ui.painter()
                            .circle_filled(send_rect.center(), 16.0, send_bg);
                        paint_icon(
                            ui.painter(),
                            egui::Rect::from_center_size(send_rect.center(), Vec2::splat(16.0)),
                            Icon::Send,
                            send_fg,
                        );
                        let send_resp = if ready {
                            send_resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Send (Enter)")
                        } else {
                            send_resp.on_hover_text("Type a message to send")
                        };

                        if (send_resp.clicked() || send_on_enter) && ready {
                            actions.push(ConversationAction::SendDraft);
                            response.request_focus();
                        }
                    });
                });

            // Subtle keyboard shortcut hint strip.
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(
                        "Enter sends · Shift+Enter for a new line · Ctrl+K searches",
                    )
                    .size(11.0)
                    .color(palette.dim),
                );
            });
        });
}

/// Fit `tex_size` inside `body_size` preserving aspect ratio without square-
/// cropping wide landscape photos and without upscaling beyond `max_scale`.
pub fn lightbox_display_size(tex_size: Vec2, body_size: Vec2, max_scale: f32) -> Option<Vec2> {
    if tex_size.x <= 0.0 || tex_size.y <= 0.0 || body_size.x <= 0.0 || body_size.y <= 0.0 {
        return None;
    }
    let scale = (body_size.x / tex_size.x)
        .min(body_size.y / tex_size.y)
        .min(max_scale);
    Some(tex_size * scale)
}

/// Full-window dark scrim overlay for viewing an inline photo at full size.
/// Returns `true` when dismissed (close button or clicking the backdrop).
/// Escape is handled by the window so it dismisses only this layer.
pub fn show_lightbox(
    ctx: &egui::Context,
    item: &LightboxImage,
    thumbnails: &mut Thumbnails,
    palette: &Palette,
) -> bool {
    let mut close = false;

    egui::Area::new(Id::new("image_lightbox_overlay"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::Pos2::ZERO)
        .show(ctx, |ui| {
            let screen = ctx.viewport_rect();
            ui.set_min_size(screen.size());
            let backdrop = ui.allocate_rect(screen, egui::Sense::click());
            ui.painter()
                .rect_filled(screen, 0.0, Color32::from_black_alpha(215));
            if backdrop.clicked() {
                close = true;
            }

            // Top header strip with filename + close button.
            let header_rect =
                egui::Rect::from_min_size(screen.min, Vec2::new(screen.width(), 56.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(header_rect), |ui| {
                egui::Frame::new()
                    .fill(Color32::from_black_alpha(110))
                    .inner_margin(egui::Margin::symmetric(20, 12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(bold_text(&item.title, 14.5, Color32::WHITE));
                                ui.label(
                                    egui::RichText::new(&item.subtitle)
                                        .size(11.5)
                                        .color(Color32::from_gray(195)),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if icon_button(
                                        ui,
                                        Icon::Close,
                                        32.0,
                                        palette,
                                        false,
                                        true,
                                        "Close (Esc)",
                                    )
                                    .clicked()
                                    {
                                        close = true;
                                    }
                                },
                            );
                        });
                    });
            });

            // Centered image preview: prefer crisp high-res decode (up to
            // LIGHTBOX_EDGE), falling back briefly to the thumbnail while it
            // loads so opening feels instant.
            let body_rect = egui::Rect::from_min_max(
                egui::pos2(screen.left() + 40.0, screen.top() + 72.0),
                egui::pos2(screen.right() - 40.0, screen.bottom() - 32.0),
            );
            let preview = match thumbnails.get_lightbox(ctx, &item.path) {
                ThumbnailState::Ready(tex) => Some((tex.id(), tex.size_vec2(), 1.0_f32)),
                ThumbnailState::Decoding => match thumbnails.get(ctx, &item.path) {
                    ThumbnailState::Ready(tex) => Some((tex.id(), tex.size_vec2(), 2.0_f32)),
                    _ => None,
                },
                ThumbnailState::Failed => None,
            };
            let lightbox_failed = matches!(
                thumbnails.get_lightbox(ctx, &item.path),
                ThumbnailState::Failed
            );

            ui.scope_builder(egui::UiBuilder::new().max_rect(body_rect), |ui| {
                ui.centered_and_justified(|ui| {
                    if let Some((tex_id, tex_size, max_scale)) = preview {
                        let Some(display_size) =
                            lightbox_display_size(tex_size, body_rect.size(), max_scale)
                        else {
                            ui.label(
                                egui::RichText::new("Unable to preview image")
                                    .color(Color32::WHITE),
                            );
                            return;
                        };
                        ui.add(
                            egui::Image::new((tex_id, display_size))
                                .corner_radius(CornerRadius::same(10)),
                        );
                    } else if lightbox_failed {
                        ui.label(
                            egui::RichText::new("Unable to preview image").color(Color32::WHITE),
                        );
                    } else {
                        ui.spinner();
                    }
                });
            });
        });

    close
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn sample_msg(outgoing: bool, sender: Option<&str>, sent_at: u64) -> Message {
        Message {
            thread: Thread::Group([1u8; 32]),
            id: sent_at,
            sender_aci: sender.map(Into::into),
            sender_name: sender.map(Into::into),
            body: "hi".into(),
            outgoing,
            status: None,
            sent_at,
            attachments: Vec::new(),
            reactions: Vec::new(),
        }
    }

    #[test]
    fn groups_consecutive_messages_from_same_sender_within_five_minutes() {
        let now = Local
            .with_ymd_and_hms(2026, 12, 17, 19, 30, 0)
            .single()
            .unwrap();
        let t0 = (now - chrono::Duration::minutes(10)).timestamp_millis() as u64;
        let t1 = (now - chrono::Duration::minutes(8)).timestamp_millis() as u64;
        let t2 = (now - chrono::Duration::minutes(1)).timestamp_millis() as u64;

        let a = sample_msg(false, Some("ada"), t0);
        let b = sample_msg(false, Some("ada"), t1);
        let c = sample_msg(false, Some("ada"), t2);
        let d = sample_msg(false, Some("charles"), t1);
        let e = sample_msg(true, None, t1);

        assert!(messages_grouped(&a, &b, now));
        assert!(!messages_grouped(&b, &c, now), "over 5 min apart");
        assert!(!messages_grouped(&a, &d, now), "different sender");
        assert!(!messages_grouped(&a, &e, now), "different direction");
    }

    #[test]
    fn demo_note_to_self_steps_group_and_zero_timestamps_do_not() {
        let now = Local
            .with_ymd_and_hms(2026, 12, 17, 19, 30, 0)
            .single()
            .unwrap();
        let a = sample_msg(true, None, 1_000);
        let b = sample_msg(true, None, 1_060);
        let c = sample_msg(true, None, 1_120);
        assert!(messages_grouped(&a, &b, now));
        assert!(messages_grouped(&b, &c, now));
        assert!(!messages_grouped(&a, &c, now));

        let blank = sample_msg(true, None, 0);
        assert!(!messages_grouped(&blank, &blank, now));
    }

    #[test]
    fn transcript_order_is_chronological_even_when_stored_out_of_order() {
        use crate::bookkeeping::transcript_indices;
        let late = sample_msg(false, Some("ada"), 1_000);
        let early = sample_msg(false, Some("ada"), 500);
        let messages = vec![late, early];
        assert_eq!(transcript_indices(&messages), vec![1, 0]);
    }

    #[test]
    fn lightbox_display_size_uses_full_landscape_width_and_avoids_upscaling() {
        let body = Vec2::new(1000.0, 616.0);
        // 16:9 landscape photo uses the full 1000px width instead of being
        // clamped to the 616px height.
        let landscape = lightbox_display_size(Vec2::new(1920.0, 1080.0), body, 1.0).unwrap();
        assert!((landscape.x - 1000.0).abs() < 0.5);
        assert!((landscape.y - 562.5).abs() < 0.5);

        // Portrait photo fits height.
        let portrait = lightbox_display_size(Vec2::new(1080.0, 1920.0), body, 1.0).unwrap();
        assert!((portrait.y - 616.0).abs() < 0.5);
        assert!((portrait.x - 346.5).abs() < 0.5);

        // Small image does not upscale past 1.0x when crisp texture is ready.
        let small = lightbox_display_size(Vec2::new(200.0, 100.0), body, 1.0).unwrap();
        assert_eq!(small, Vec2::new(200.0, 100.0));

        assert_eq!(lightbox_display_size(Vec2::ZERO, body, 1.0), None);
    }
}
