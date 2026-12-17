use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
};

use blip_core::attachments::{content_type_for, MAX_ATTACHMENT_BYTES};
use blip_core::model::{Attachment, GroupInfo};
use blip_core::{demo, Command, Event, Message, MessageStatus, Reaction, Thread};
use eframe::egui;

mod attachment_view;
mod bookkeeping;
mod icons;
mod link_screen;
mod reaction_view;
mod theme;
mod widgets;

use attachment_view::{
    fit_within, is_image, tile_label, ThumbnailState, Thumbnails, BUBBLE_IMAGE_EDGE,
};
use bookkeeping::{
    apply_reaction, push_message, set_attachment_path, set_status, unread_message_id, upsert_chat,
    ChatEntry,
};
use icons::{icon_button, mime_icon, paint_icon, Icon};
use reaction_view::{display_emoji, group_reactions, pill_label, QUICK_REACTIONS};
use theme::{bold_text, Palette, ThemeMode, ThemeState};

fn main() -> eframe::Result<()> {
    let demo_mode = std::env::args().any(|arg| arg == "--demo");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([900.0, 640.0])
            .with_title("blip"),
        ..Default::default()
    };
    eframe::run_native(
        "blip",
        options,
        Box::new(move |cc| Ok(Box::new(BlipApp::new(cc, demo_mode)))),
    )
}

enum Backend {
    /// Offline sample data.
    Demo,
    /// The real Signal core thread.
    Live {
        commands: tokio::sync::mpsc::UnboundedSender<Command>,
    },
    /// Not linked; waiting to start provisioning.
    Unlinked,
}

struct BlipApp {
    backend: Backend,
    chats: Vec<ChatEntry>,
    selected: Option<usize>,
    draft: String,
    status: String,
    /// Events received from the core thread since the last frame.
    inbox: Arc<Mutex<mpsc::Receiver<Event>>>,
    /// Newest inbound message per thread we have already acknowledged, so we
    /// send one read receipt per new message and not one per frame.
    last_read: HashMap<Thread, u64>,
    /// A file picked with 📎, waiting for Send. The draft becomes its caption.
    staged: Option<PathBuf>,
    /// The open file dialog's answer, if one is open (it runs off-thread).
    picker: Option<mpsc::Receiver<Option<PathBuf>>>,
    /// Downloads requested and not yet answered, so the button shows progress
    /// and cannot be clicked twice.
    downloading: HashSet<(Thread, u64, String)>,
    /// Decoded images, keyed by file path.
    thumbnails: Thumbnails,
    /// Message whose compact quick-react bar is currently open.
    reacting_to: Option<(Thread, u64)>,
    /// Whether the collapsible group info panel is open for the selected group.
    show_group_info: bool,
    /// Active color palette, user theme mode, and live Omarchy watcher.
    theme: ThemeState,
}

/// Something a click inside the transcript asked for, applied after drawing
/// (the transcript is drawn while `self.chats` is borrowed).
enum TranscriptAction {
    Download {
        thread: Thread,
        message_id: u64,
        digest: String,
    },
    /// Send a reaction (`emoji` empty = remove our current reaction).
    React {
        thread: Thread,
        target_message_id: u64,
        emoji: String,
    },
    /// Open or close the quick-react picker for one message.
    ToggleQuickReact { thread: Thread, message_id: u64 },
}

impl BlipApp {
    fn new(cc: &eframe::CreationContext, demo_mode: bool) -> Self {
        let theme = ThemeState::init(&cc.egui_ctx);
        if demo_mode {
            let chats = demo::sample_chats()
                .into_iter()
                .map(|chat| {
                    let messages = demo::sample_messages(&chat.thread);
                    ChatEntry {
                        thread: chat.thread,
                        title: chat.title,
                        is_group: chat.is_group,
                        group: chat.group,
                        messages,
                    }
                })
                .collect();
            let (_tx, rx) = mpsc::channel();
            return Self {
                backend: Backend::Demo,
                chats,
                selected: Some(0),
                draft: String::new(),
                status: "demo mode".into(),
                inbox: Arc::new(Mutex::new(rx)),
                last_read: HashMap::new(),
                staged: None,
                picker: None,
                downloading: HashSet::new(),
                thumbnails: Thumbnails::default(),
                reacting_to: None,
                show_group_info: false,
                theme,
            };
        }

        let (tx, rx) = mpsc::channel::<Event>();
        let inbox = Arc::new(Mutex::new(rx));
        let mut app = Self {
            backend: Backend::Unlinked,
            chats: Vec::new(),
            selected: None,
            draft: String::new(),
            status: "not linked".into(),
            inbox: inbox.clone(),
            last_read: HashMap::new(),
            staged: None,
            picker: None,
            downloading: HashSet::new(),
            thumbnails: Thumbnails::default(),
            reacting_to: None,
            show_group_info: false,
            theme,
        };
        app.connect(cc.egui_ctx.clone(), tx);
        app
    }

    fn connect(&mut self, ctx: egui::Context, tx: mpsc::Sender<Event>) {
        match blip_core::SignalCore::spawn() {
            Ok(core) => {
                self.backend = Backend::Live {
                    commands: core.commands,
                };
                self.status = "connecting…".into();
                let events = core.events;
                std::thread::Builder::new()
                    .name("blip-events".into())
                    .spawn(move || {
                        while let Ok(event) = events.recv() {
                            if tx.send(event).is_err() {
                                break;
                            }
                            ctx.request_repaint();
                        }
                    })
                    .expect("failed to spawn event thread");
            }
            Err(e) => {
                self.status = format!("core failed to start: {e}");
            }
        }
    }

    /// Drain all pending core events into local state.
    fn pump_events(&mut self) {
        // std::sync::Mutex lock scope; take everything out at once.
        let events: Vec<Event> = {
            let rx = self.inbox.lock().expect("inbox poisoned");
            rx.try_iter().collect()
        };
        for event in events {
            self.handle_event(event);
        }
    }

    fn handle_event(&mut self, event: Event) {
        match event {
            Event::Linked { aci, phone } => {
                self.status = format!("linked as {phone}");
                let _ = aci;
            }
            Event::Chats(chats) => {
                for chat in chats {
                    upsert_chat(&mut self.chats, chat);
                }
            }
            Event::Message(message) => {
                let thread = message.thread.clone();
                if message.outgoing && self.status.starts_with("sending ") {
                    self.status = "synced".into();
                }
                push_message(&mut self.chats, message);
                // A new message in the open chat is read by definition.
                if self.selected_thread() == Some(&thread) {
                    self.mark_read(&thread);
                }
            }
            Event::Status {
                thread,
                message_id,
                status,
            } => {
                set_status(&mut self.chats, &thread, message_id, status);
            }
            Event::Reaction {
                thread,
                target_message_id,
                reactor_aci,
                reactor_name,
                emoji,
                remove,
                outgoing,
            } => {
                apply_reaction(
                    &mut self.chats,
                    &thread,
                    target_message_id,
                    blip_core::Reaction {
                        emoji,
                        reactor_aci,
                        reactor_name,
                        outgoing,
                    },
                    remove,
                );
            }
            Event::Synced => {
                self.status = "synced".into();
            }
            Event::AttachmentReady {
                thread,
                message_id,
                digest,
                path,
            } => {
                set_attachment_path(&mut self.chats, &thread, message_id, digest.as_str(), &path);
                self.downloading.remove(&(thread, message_id, digest));
            }
            Event::AttachmentFailed {
                thread,
                message_id,
                digest,
                error,
            } => {
                // Only the button that was clicked is re-enabled; other
                // in-flight downloads keep their spinner.
                self.downloading.remove(&(thread, message_id, digest));
                self.status = format!("error: {error}");
            }
            Event::Error(e) => {
                self.status = format!("error: {e}");
            }
            Event::LinkFailed(e) => {
                self.status = format!("link failed: {e}");
            }
            Event::QrCode { .. } => {}
        }
    }

    fn send_draft(&mut self) {
        let body = self.draft.trim().to_string();
        let staged = self.staged.take();
        if body.is_empty() && staged.is_none() {
            return;
        }
        let Some(idx) = self.selected else { return };
        let Some(thread) = self.chats.get(idx).map(|e| e.thread.clone()) else {
            return;
        };

        match &self.backend {
            Backend::Demo => {
                // Demo mode has no network: the picked file is "sent" by
                // pointing the bubble straight at it, which exercises the
                // whole rendering path offline.
                let attachments = staged
                    .iter()
                    .map(|path| Attachment {
                        content_type: content_type_for(path).to_string(),
                        file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()),
                        size: std::fs::metadata(path)
                            .ok()
                            .and_then(|m| u32::try_from(m.len()).ok()),
                        width: None,
                        height: None,
                        caption: None,
                        digest: None,
                        local_path: Some(path.clone()),
                        flags: 0,
                    })
                    .collect();
                let message = Message {
                    thread: thread.clone(),
                    id: blip_core::now_millis(),
                    sender_aci: None,
                    sender_name: None,
                    body,
                    outgoing: true,
                    status: Some(MessageStatus::Sent),
                    sent_at: 0,
                    attachments,
                    reactions: Vec::new(),
                };
                if let Some(entry) = self.chats.get_mut(idx) {
                    entry.messages.push(message);
                }
            }
            Backend::Live { commands } => match staged {
                Some(path) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    // Uploads take a while; the echo replaces this status.
                    self.status = format!("sending {name}…");
                    let caption = (!body.is_empty()).then_some(body);
                    let _ = commands.send(Command::SendAttachment {
                        thread,
                        path,
                        caption,
                    });
                }
                None => {
                    let _ = commands.send(Command::SendText { thread, body });
                }
            },
            Backend::Unlinked => {}
        }
        self.draft.clear();
    }

    /// Open the native file dialog on a worker thread: `rfd`'s portal
    /// dialog blocks, and the window must keep repainting meanwhile.
    fn open_picker(&mut self, ctx: &egui::Context) {
        if self.picker.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("blip-picker".into())
            .spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Attach a file")
                    .pick_file();
                let _ = tx.send(picked);
                ctx.request_repaint();
            });
        match spawned {
            Ok(_) => self.picker = Some(rx),
            Err(e) => self.status = format!("error: file dialog: {e}"),
        }
    }

    /// Collect the file dialog's answer, if it has one, and stage it.
    fn pump_picker(&mut self) {
        let Some(rx) = &self.picker else { return };
        let picked = match rx.try_recv() {
            Ok(picked) => picked,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        self.picker = None;
        let Some(path) = picked else { return };
        // The core enforces the cap too; checking here says so at once
        // instead of after a send attempt.
        match std::fs::metadata(&path) {
            Ok(meta) if meta.len() > MAX_ATTACHMENT_BYTES => {
                self.status = format!(
                    "error: {} is over the 100 MiB attachment limit",
                    path.display()
                );
            }
            Ok(_) => self.staged = Some(path),
            Err(e) => self.status = format!("error: {}: {e}", path.display()),
        }
    }

    fn apply(&mut self, action: TranscriptAction) {
        match action {
            TranscriptAction::Download {
                thread,
                message_id,
                digest,
            } => {
                let Backend::Live { commands } = &self.backend else {
                    return;
                };
                let key = (thread.clone(), message_id, digest.clone());
                if self.downloading.insert(key) {
                    let _ = commands.send(Command::DownloadAttachment {
                        thread,
                        message_id,
                        digest,
                    });
                }
            }
            TranscriptAction::React {
                thread,
                target_message_id,
                emoji,
            } => {
                self.reacting_to = None;
                match &self.backend {
                    Backend::Live { commands } => {
                        let _ = commands.send(Command::SendReaction {
                            thread,
                            target_message_id,
                            emoji,
                        });
                    }
                    Backend::Demo => {
                        let remove = emoji.is_empty();
                        apply_reaction(
                            &mut self.chats,
                            &thread,
                            target_message_id,
                            Reaction {
                                emoji,
                                reactor_aci: "demo-self".into(),
                                reactor_name: None,
                                outgoing: true,
                            },
                            remove,
                        );
                    }
                    Backend::Unlinked => {}
                }
            }
            TranscriptAction::ToggleQuickReact { thread, message_id } => {
                let key = (thread, message_id);
                if self.reacting_to.as_ref() == Some(&key) {
                    self.reacting_to = None;
                } else {
                    self.reacting_to = Some(key);
                }
            }
        }
    }

    /// The thread currently on screen, if any.
    fn selected_thread(&self) -> Option<&Thread> {
        let idx = self.selected?;
        self.chats.get(idx).map(|entry| &entry.thread)
    }

    /// Acknowledge everything new in a thread, once.
    ///
    /// The core decides which message the receipt refers to (the newest one
    /// they sent us); we only track what has already been acknowledged so we
    /// do not re-send a receipt on every frame.
    fn mark_read(&mut self, thread: &Thread) {
        // Signal has no read receipts for groups; asking anyway would surface
        // an error every time a group message arrives.
        if matches!(thread, Thread::Group(_)) {
            return;
        }
        let last = self.last_read.get(thread).copied();
        let Some(message_id) = unread_message_id(&self.chats, thread, last) else {
            return;
        };
        self.last_read.insert(thread.clone(), message_id);
        if let Backend::Live { commands } = &self.backend {
            let _ = commands.send(Command::MarkRead {
                thread: thread.clone(),
            });
        }
    }
}

impl eframe::App for BlipApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.theme.poll(ctx);
        self.pump_events();
        self.pump_picker();
        self.thumbnails.pump(ctx);

        let palette = self.theme.palette;
        egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::new()
                    .fill(palette.panel)
                    .stroke(egui::Stroke::new(1.0_f32, palette.outline))
                    .inner_margin(egui::Margin::symmetric(12, 6)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(bold_text("blip", 16.0, palette.text));
                    ui.add_space(6.0);
                    let dot = status_dot_color(&self.status, &palette);
                    widgets::status_pill(ui, dot, &self.status, &self.status, &palette);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let icon = match self.theme.mode {
                            ThemeMode::Auto => Icon::Palette,
                            ThemeMode::Dark => Icon::Moon,
                            ThemeMode::Light => Icon::Sun,
                        };
                        let tooltip = self.theme.mode.label(self.theme.omarchy_active);
                        if icon_button(ui, icon, 28.0, &palette, false, true, tooltip).clicked() {
                            self.theme.cycle(ctx);
                        }
                    });
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(palette.window))
            .show(ctx, |ui| match self.backend {
                Backend::Demo | Backend::Live { .. } => self.show_chats(ui),
                Backend::Unlinked => link_screen::show(ui, &self.status),
            });
    }
}

impl BlipApp {
    fn show_chats(&mut self, ui: &mut egui::Ui) {
        // The click is collected here and applied afterwards: the loop below
        // borrows `self.chats` while `mark_read` needs all of `self`.
        let mut clicked: Option<usize> = None;
        // A horizontal layout only offers its children one row of height,
        // so the thread column is given the panel's full height explicitly.
        let height = ui.available_height();
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                egui::Vec2::new(220.0, ui.available_height()),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    for (idx, chat) in self.chats.iter().enumerate() {
                        let is_selected = self.selected == Some(idx);
                        let label = if chat.is_group {
                            format!("{} · group", chat.title)
                        } else {
                            chat.title.clone()
                        };
                        if ui.selectable_label(is_selected, label).clicked() {
                            clicked = Some(idx);
                        }
                    }
                },
            );
            ui.separator();
            ui.allocate_ui_with_layout(
                egui::Vec2::new(ui.available_width(), height),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| self.show_thread(ui),
            );
        });
        if let Some(idx) = clicked {
            if self.selected != Some(idx) {
                self.reacting_to = None;
                self.show_group_info = false;
            }
            self.selected = Some(idx);
            let thread = self.chats[idx].thread.clone();
            self.mark_read(&thread);
        }
    }

    fn show_thread(&mut self, ui: &mut egui::Ui) {
        let Some(idx) = self.selected else {
            ui.label("Select a chat");
            return;
        };
        let palette = self.theme.palette;
        let mut actions = Vec::new();
        ui.vertical(|ui| {
            if let Some(chat) = self.chats.get(idx) {
                ui.horizontal(|ui| {
                    let key = chat.thread.to_string();
                    widgets::avatar(
                        ui,
                        &key,
                        &chat.title,
                        chat.is_group,
                        matches!(chat.thread, Thread::NoteToSelf),
                        32.0,
                        &palette,
                    );
                    ui.add_space(4.0);
                    ui.label(bold_text(&chat.title, 16.0, palette.text));
                    if let Some(group) = &chat.group {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let count = group.members.len();
                            let noun = if count == 1 { "member" } else { "members" };
                            let tip = format!("Group info ({count} {noun})");
                            if icon_button(
                                ui,
                                Icon::Info,
                                28.0,
                                &palette,
                                self.show_group_info,
                                true,
                                &tip,
                            )
                            .clicked()
                            {
                                self.show_group_info = !self.show_group_info;
                            }
                            ui.label(
                                egui::RichText::new(format!("{count} {noun}"))
                                    .size(12.0)
                                    .color(palette.secondary),
                            );
                        });
                    }
                });
                if self.show_group_info {
                    if let Some(group) = &chat.group {
                        show_group_info_panel(ui, group);
                    }
                }
            }
            ui.separator();
            // Disjoint borrows: the transcript reads `chats` while the
            // thumbnail cache fills in.
            let Self {
                chats,
                thumbnails,
                downloading,
                backend,
                reacting_to,
                ..
            } = self;
            let can_download = matches!(backend, Backend::Live { .. });
            // Leave room for the composer (one row, two with a staged file).
            let composer = if self.staged.is_some() { 64.0 } else { 36.0 };
            let transcript_height = (ui.available_height() - composer).max(80.0);
            if let Some(chat) = chats.get(idx) {
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .max_height(transcript_height)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for message in &chat.messages {
                            // Top-down, aligned to our side: a right-to-left
                            // row would stretch the bubble across the width.
                            let layout = egui::Layout::top_down(if message.outgoing {
                                egui::Align::Max
                            } else {
                                egui::Align::Min
                            });
                            let picker_open = reacting_to
                                .as_ref()
                                .is_some_and(|(t, id)| t == &message.thread && *id == message.id);
                            ui.with_layout(layout, |ui| {
                                show_bubble(
                                    ui,
                                    message,
                                    thumbnails,
                                    downloading,
                                    can_download,
                                    picker_open,
                                    &palette,
                                    &mut actions,
                                );
                            });
                        }
                    });
            }
            ui.separator();
            self.show_composer(ui);
        });
        for action in actions {
            self.apply(action);
        }
    }

    fn show_composer(&mut self, ui: &mut egui::Ui) {
        let palette = self.theme.palette;
        if let Some(path) = &self.staged {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            let mut unstage = false;
            ui.horizontal(|ui| {
                let (icon_rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
                paint_icon(
                    ui.painter(),
                    icon_rect,
                    mime_icon(content_type_for(path)),
                    palette.accent,
                );
                ui.label(bold_text(&name, 13.0, palette.text));
                ui.label(
                    egui::RichText::new("the message becomes its caption")
                        .size(12.0)
                        .color(palette.secondary),
                );
                unstage =
                    icon_button(ui, Icon::Close, 22.0, &palette, false, true, "Remove").clicked();
            });
            if unstage {
                self.staged = None;
            }
        }
        ui.horizontal(|ui| {
            let attach = icon_button(
                ui,
                Icon::Paperclip,
                30.0,
                &palette,
                false,
                self.picker.is_none(),
                "Attach a file",
            );
            if attach.clicked() {
                self.open_picker(ui.ctx());
            }
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.draft)
                    .hint_text(if self.staged.is_some() {
                        "Add a caption"
                    } else {
                        "Type a message"
                    })
                    .desired_width((ui.available_width() - 42.0).max(80.0)),
            );
            let ready = !self.draft.trim().is_empty() || self.staged.is_some();
            let send = icon_button(ui, Icon::Send, 30.0, &palette, ready, ready, "Send");
            let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if send.clicked() || (enter && ready) {
                self.send_draft();
                response.request_focus();
            }
        });
    }
}

/// Collapsible group details: description, resolved member roster, and
/// pending invite count.
fn show_group_info_panel(ui: &mut egui::Ui, group: &GroupInfo) {
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .corner_radius(4.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(desc) = &group.description {
                ui.label(egui::RichText::new(desc).italics());
                ui.add_space(4.0);
            }
            ui.label(egui::RichText::new(format!("Members ({})", group.members.len())).strong());
            egui::ScrollArea::vertical()
                .id_salt("group_members_scroll")
                .max_height(120.0)
                .show(ui, |ui| {
                    for member in &group.members {
                        ui.horizontal(|ui| {
                            ui.label(&member.name);
                            if member.is_admin {
                                ui.label(egui::RichText::new("admin").small().weak());
                            }
                        });
                    }
                });
            if group.pending_count > 0 {
                let noun = if group.pending_count == 1 {
                    "pending invite"
                } else {
                    "pending invites"
                };
                ui.label(
                    egui::RichText::new(format!("{} {noun}", group.pending_count))
                        .small()
                        .weak(),
                );
            }
        });
}

/// Map the human status string to a semantic dot color.
fn status_dot_color(status: &str, palette: &Palette) -> egui::Color32 {
    if status.starts_with("error")
        || status.starts_with("link failed")
        || status.starts_with("core failed")
    {
        palette.danger
    } else if status == "synced" || status.starts_with("linked") {
        palette.success
    } else if status == "demo mode" {
        palette.accent
    } else {
        palette.warning
    }
}

/// One message: sender, attachments, body, receipt glyph, and reactions.
#[allow(clippy::too_many_arguments)]
fn show_bubble(
    ui: &mut egui::Ui,
    message: &Message,
    thumbnails: &mut Thumbnails,
    downloading: &HashSet<(Thread, u64, String)>,
    can_download: bool,
    picker_open: bool,
    palette: &Palette,
    actions: &mut Vec<TranscriptAction>,
) {
    // Receipts only apply to our own sends.
    let status = message.status.filter(|_| message.outgoing);
    let fill = if message.outgoing {
        palette.bubble_out
    } else {
        palette.bubble_in
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, palette.outline))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .corner_radius(10.0)
        // The frame inherits the side-aligned layout, so it hugs its content.
        .show(ui, |ui| {
            if let Some(name) = &message.sender_name {
                let key = message.sender_aci.as_deref().unwrap_or(name);
                ui.label(bold_text(name, 12.5, widgets::color_for_key(key, palette)));
            }
            for attachment in &message.attachments {
                show_attachment(
                    ui,
                    message,
                    attachment,
                    thumbnails,
                    downloading,
                    can_download,
                    palette,
                    actions,
                );
            }
            let mut text = message.body.clone();
            if let Some(status) = status {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(status.glyph());
            }
            if !text.is_empty() {
                let color = if status == Some(MessageStatus::Read) {
                    palette.read
                } else if message.outgoing {
                    palette.bubble_out_text
                } else {
                    palette.text
                };
                ui.label(egui::RichText::new(text).color(color));
            }
        });

    show_reactions(ui, message, picker_open, palette, actions);
}

/// Grouped reaction pills and the compact quick-react trigger below a bubble.
fn show_reactions(
    ui: &mut egui::Ui,
    message: &Message,
    picker_open: bool,
    palette: &Palette,
    actions: &mut Vec<TranscriptAction>,
) {
    let pills = group_reactions(&message.reactions);
    let row_layout = if message.outgoing {
        egui::Layout::right_to_left(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    };
    let our_emoji = message
        .reactions
        .iter()
        .find(|r| r.outgoing)
        .map(|r| display_emoji(&r.emoji));

    ui.with_layout(row_layout, |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let trigger = icon_button(
            ui,
            if picker_open {
                Icon::Close
            } else {
                Icon::SmilePlus
            },
            22.0,
            palette,
            picker_open,
            true,
            "React",
        );
        if trigger.clicked() {
            actions.push(TranscriptAction::ToggleQuickReact {
                thread: message.thread.clone(),
                message_id: message.id,
            });
        }
        for pill in &pills {
            let mut button = egui::Button::new(pill_label(pill)).small();
            if pill.reacted_by_us {
                button = button
                    .fill(ui.visuals().selection.bg_fill)
                    .stroke(ui.visuals().selection.stroke);
            }
            if ui.add(button).on_hover_text(&pill.tooltip).clicked() {
                let emoji = if pill.reacted_by_us {
                    String::new()
                } else {
                    pill.emoji.clone()
                };
                actions.push(TranscriptAction::React {
                    thread: message.thread.clone(),
                    target_message_id: message.id,
                    emoji,
                });
            }
        }
    });

    if picker_open {
        egui::Frame::new()
            .fill(palette.overlay)
            .stroke(egui::Stroke::new(1.0_f32, palette.outline))
            .inner_margin(egui::Margin::symmetric(4, 2))
            .corner_radius(8.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for &emoji in QUICK_REACTIONS {
                        let normalized = display_emoji(emoji);
                        let is_ours = our_emoji.as_deref() == Some(normalized.as_str());
                        let mut button = egui::Button::new(&normalized).small();
                        if is_ours {
                            button = button.stroke(ui.visuals().selection.stroke);
                        }
                        if ui.add(button).clicked() {
                            actions.push(TranscriptAction::React {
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
    }
}

/// An image inline once its bytes are local and decodable; otherwise a file
/// tile with a download button while there is something to download.
#[allow(clippy::too_many_arguments)]
fn show_attachment(
    ui: &mut egui::Ui,
    message: &Message,
    attachment: &Attachment,
    thumbnails: &mut Thumbnails,
    downloading: &HashSet<(Thread, u64, String)>,
    can_download: bool,
    palette: &Palette,
    actions: &mut Vec<TranscriptAction>,
) {
    if let Some(path) = &attachment.local_path {
        if is_image(&attachment.content_type) {
            match thumbnails.get(ui.ctx(), path) {
                ThumbnailState::Ready(texture) => {
                    let size = fit_within(texture.size_vec2(), BUBBLE_IMAGE_EDGE);
                    ui.add(egui::Image::new((texture.id(), size)))
                        .on_hover_text(tile_label(attachment));
                    return;
                }
                ThumbnailState::Decoding => {
                    ui.spinner();
                    return;
                }
                // Not decodable after all: fall through to a tile.
                ThumbnailState::Failed => {}
            }
        }
    }

    ui.horizontal(|ui| {
        let (icon_rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
        paint_icon(
            ui.painter(),
            icon_rect,
            mime_icon(&attachment.content_type),
            palette.accent,
        );
        ui.label(tile_label(attachment));
        if attachment.local_path.is_some() {
            ui.label(egui::RichText::new("saved").color(palette.secondary))
                .on_hover_text(
                    attachment
                        .local_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                );
            return;
        }
        let Some(digest) = attachment.digest.clone() else {
            return;
        };
        let key = (message.thread.clone(), message.id, digest);
        if downloading.contains(&key) {
            ui.spinner();
        } else if can_download
            && icon_button(ui, Icon::Download, 24.0, palette, false, true, "Download").clicked()
        {
            let (thread, message_id, digest) = key;
            actions.push(TranscriptAction::Download {
                thread,
                message_id,
                digest,
            });
        }
    });
}
