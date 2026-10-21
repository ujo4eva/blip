use std::{
    collections::HashMap,
    sync::{mpsc, Arc, Mutex},
};

use blip_core::{demo, Command, Event, Message, MessageStatus, Thread};
use eframe::egui;

mod bookkeeping;
mod link_screen;

use bookkeeping::{
    push_message, set_attachment_path, set_status, unread_message_id, upsert_chat, ChatEntry,
};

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
}

impl BlipApp {
    fn new(cc: &eframe::CreationContext, demo_mode: bool) -> Self {
        if demo_mode {
            let chats = demo::sample_chats()
                .into_iter()
                .map(|chat| {
                    let messages = demo::sample_messages(&chat.thread);
                    ChatEntry {
                        thread: chat.thread,
                        title: chat.title,
                        is_group: chat.is_group,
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
        if body.is_empty() {
            return;
        }
        let Some(idx) = self.selected else { return };
        let Some(thread) = self.chats.get(idx).map(|e| e.thread.clone()) else {
            return;
        };

        match &self.backend {
            Backend::Demo => {
                let message = Message {
                    thread: thread.clone(),
                    id: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_millis() as u64,
                    sender_aci: None,
                    sender_name: None,
                    body,
                    outgoing: true,
                    status: Some(MessageStatus::Sent),
                    sent_at: 0,
                    attachments: Vec::new(),
                };
                if let Some(entry) = self.chats.get_mut(idx) {
                    entry.messages.push(message);
                }
            }
            Backend::Live { commands } => {
                let _ = commands.send(Command::SendText { thread, body });
            }
            Backend::Unlinked => {}
        }
        self.draft.clear();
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
        self.pump_events();

        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("blip");
                ui.separator();
                ui.label(egui::RichText::new(&self.status).weak());
            });
        });
        egui::CentralPanel::default().show(ctx, |ui| match self.backend {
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
            self.show_thread(ui);
        });
        if let Some(idx) = clicked {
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
        ui.vertical(|ui| {
            if let Some(chat) = self.chats.get(idx) {
                ui.heading(&chat.title);
            }
            ui.separator();
            if let Some(chat) = self.chats.get(idx) {
                let rows: Vec<(bool, String, Option<MessageStatus>)> = chat
                    .messages
                    .iter()
                    .map(|m| {
                        let body = match &m.sender_name {
                            Some(name) => format!("{name}: {}", m.body),
                            None => m.body.clone(),
                        };
                        // Receipts only apply to our own sends.
                        let status = m.status.filter(|_| m.outgoing);
                        let text = match status {
                            Some(status) => format!("{body} {}", status.glyph()),
                            None => body,
                        };
                        (m.outgoing, text, status)
                    })
                    .collect();
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for (outgoing, text, status) in rows {
                            if outgoing {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::TOP),
                                    |ui| {
                                        let mut label = egui::RichText::new(text)
                                            .background_color(ui.visuals().faint_bg_color);
                                        if status == Some(MessageStatus::Read) {
                                            label = label.color(egui::Color32::LIGHT_BLUE);
                                        }
                                        ui.label(label);
                                    },
                                );
                            } else {
                                ui.with_layout(
                                    egui::Layout::left_to_right(egui::Align::TOP),
                                    |ui| {
                                        ui.label(text);
                                    },
                                );
                            }
                        }
                    });
            }
            ui.separator();
            ui.horizontal(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.draft)
                        .hint_text("Type a message")
                        .desired_width(ui.available_width() - 80.0),
                );
                let send = ui.add_enabled(!self.draft.is_empty(), egui::Button::new("Send"));
                let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if send.clicked() || (enter && !self.draft.is_empty()) {
                    self.send_draft();
                    response.request_focus();
                }
            });
        });
    }
}
