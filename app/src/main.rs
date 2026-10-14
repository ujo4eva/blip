use std::sync::{mpsc, Arc, Mutex};

use blip_core::{demo, Chat, Command, Event, Message, Thread};
use eframe::egui;

mod link_screen;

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

struct ChatEntry {
    thread: Thread,
    title: String,
    is_group: bool,
    messages: Vec<Message>,
}

struct BlipApp {
    backend: Backend,
    chats: Vec<ChatEntry>,
    selected: Option<usize>,
    draft: String,
    status: String,
    /// Events received from the core thread since the last frame.
    inbox: Arc<Mutex<mpsc::Receiver<Event>>>,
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
                    self.upsert_chat(chat);
                }
            }
            Event::Message(message) => {
                self.push_message(message);
            }
            Event::Synced => {
                self.status = "synced".into();
            }
            Event::Error(e) => {
                self.status = format!("error: {e}");
            }
            Event::LinkFailed(e) => {
                self.status = format!("link failed: {e}");
            }
            Event::QrCode { .. } | Event::Status { .. } => {}
        }
    }

    fn upsert_chat(&mut self, chat: Chat) {
        if self.chats.iter().any(|entry| entry.thread == chat.thread) {
            return;
        }
        self.chats.push(ChatEntry {
            thread: chat.thread,
            title: chat.title,
            is_group: chat.is_group,
            messages: Vec::new(),
        });
    }

    fn push_message(&mut self, message: Message) {
        let idx = match self
            .chats
            .iter()
            .position(|entry| entry.thread == message.thread)
        {
            Some(idx) => idx,
            None => {
                let title = match (&message.thread, &message.sender_name) {
                    (Thread::NoteToSelf, _) => "Note to Self".to_string(),
                    (_, Some(name)) => name.clone(),
                    (thread, None) => thread.to_string(),
                };
                self.chats.push(ChatEntry {
                    thread: message.thread.clone(),
                    title,
                    is_group: matches!(message.thread, Thread::Group(_)),
                    messages: Vec::new(),
                });
                self.chats.len() - 1
            }
        };
        let entry = &mut self.chats[idx];
        if entry.messages.iter().all(|last| last.id != message.id) {
            entry.messages.push(message);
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
                    sent_at: 0,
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
        egui::CentralPanel::default().show(ctx, |ui| {
            match self.backend {
                Backend::Demo | Backend::Live { .. } => self.show_chats(ui),
                Backend::Unlinked => link_screen::show(ui, &self.status),
            }
        });
    }
}

impl BlipApp {
    fn show_chats(&mut self, ui: &mut egui::Ui) {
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
                            self.selected = Some(idx);
                        }
                    }
                },
            );
            ui.separator();
            self.show_thread(ui);
        });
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
                let rows: Vec<(bool, String)> = chat
                    .messages
                    .iter()
                    .map(|m| {
                        (
                            m.outgoing,
                            match &m.sender_name {
                                Some(name) => format!("{name}: {}", m.body),
                                None => m.body.clone(),
                            },
                        )
                    })
                    .collect();
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for (outgoing, text) in rows {
                            if outgoing {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::TOP),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(text)
                                                .background_color(
                                                    ui.visuals().faint_bg_color,
                                                ),
                                        );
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