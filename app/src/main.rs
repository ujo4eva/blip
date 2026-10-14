use blip_core::{demo, Command, Event, Message, Thread};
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
        commands: std::sync::mpsc::Sender<Command>,
    },
    /// Not linked; waiting to start provisioning.
    Unlinked,
}

struct ChatEntry {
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
}

impl BlipApp {
    fn new(cc: &eframe::CreationContext, demo_mode: bool) -> Self {
        // Warm up the egui fonts once.
        let _ = cc.egui_ctx.pixels_per_point();

        if demo_mode {
            let chats = demo::sample_chats()
                .into_iter()
                .map(|chat| ChatEntry {
                    title: chat.title,
                    is_group: chat.is_group,
                    messages: demo::sample_messages(&chat.thread),
                })
                .collect();
            return Self {
                backend: Backend::Demo,
                chats,
                selected: Some(0),
                draft: String::new(),
                status: "demo mode".into(),
            };
        }

        let mut app = Self {
            backend: Backend::Unlinked,
            chats: Vec::new(),
            selected: None,
            draft: String::new(),
            status: "not linked".into(),
        };
        app.connect();
        app
    }

    fn connect(&mut self) {
        match blip_core::SignalCore::spawn() {
            Ok(core) => {
                self.backend = Backend::Live {
                    commands: core.commands,
                };
                self.status = "connecting…".into();
                let events = core.events;
                std::thread::spawn(move || {
                    for event in events {
                        forward_event(event);
                    }
                });
            }
            Err(e) => {
                self.status = format!("core failed to start: {e}");
            }
        }
    }

    fn push_message(&mut self, message: Message) {
        let title = match (&message.thread, &message.sender_name) {
            (Thread::Contact(_), Some(name)) => name.clone(),
            (Thread::NoteToSelf, _) => "Note to Self".to_string(),
            (Thread::Group(_), _) => "Group".to_string(),
            (thread, None) => thread.to_string(),
        };
        let existing = self
            .chats
            .iter_mut()
            .find(|c| message_matches_title(c, &message, &title));
        let entry = match existing {
            Some(entry) => entry,
            None => {
                self.chats.push(ChatEntry {
                    title: title.clone(),
                    is_group: matches!(message.thread, Thread::Group(_)),
                    messages: Vec::new(),
                });
                self.chats.last_mut().expect("just pushed")
            }
        };
        if entry
            .messages
            .last()
            .is_none_or(|last| last.id != message.id)
        {
            entry.messages.push(message);
        }
    }

    fn send_draft(&mut self) {
        let Some(idx) = self.selected else { return };
        let body = self.draft.trim().to_string();
        if body.is_empty() {
            return;
        }
        let Some(entry) = self.chats.get(idx) else { return };

        match &self.backend {
            Backend::Demo => {
                let message = Message {
                    thread: demo_thread_for(entry),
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
                let _ = commands.send(Command::SendText {
                    thread: demo_thread_for(entry),
                    body,
                });
            }
            Backend::Unlinked => {}
        }
        self.draft.clear();
    }
}

fn demo_thread_for(entry: &ChatEntry) -> Thread {
    if entry.title == "Note to Self" {
        Thread::NoteToSelf
    } else if entry.is_group {
        Thread::Group([2u8; 32])
    } else if entry.title == "Ada Lovelace" {
        Thread::Contact("ada-lovelace".into())
    } else {
        Thread::Contact(entry.title.clone())
    }
}

fn message_matches_title(entry: &ChatEntry, message: &Message, title: &str) -> bool {
    match (&message.thread, &message.sender_name) {
        (Thread::Contact(_), Some(name)) => entry.title == *name,
        (Thread::NoteToSelf, _) => entry.title == "Note to Self",
        (Thread::Group(_), _) => entry.title == *title,
        _ => false,
    }
}

fn forward_event(event: Event) {
    // Events are consumed by the UI thread through a channel; for now, log.
    match event {
        Event::Linked { aci, .. } => eprintln!("blip: linked ({aci})"),
        Event::Message(m) => eprintln!("blip: message: {} {}", m.sender_aci.unwrap_or_default(), m.body),
        Event::Synced => eprintln!("blip: synced"),
        Event::Error(e) => eprintln!("blip: error: {e}"),
        Event::LinkFailed(e) => eprintln!("blip: link failed: {e}"),
        _ => {}
    }
}

impl eframe::App for BlipApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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
                Backend::Unlinked => link_screen::show(ui, &mut || self.connect()),
            }
        });
    }
}

impl BlipApp {
    fn show_chats(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // Chat list on the left.
            ui.allocate_ui_with_layout(
                egui::Vec2::new(200.0, ui.available_height()),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    for (idx, chat) in self.chats.iter().enumerate() {
                        let is_selected = self.selected == Some(idx);
                        if ui.selectable_label(is_selected, &chat.title).clicked() {
                            self.selected = Some(idx);
                        }
                    }
                },
            );
            ui.separator();
            // Messages + composer on the right.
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
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::TOP),
                                |ui| {
                                    if outgoing {
                                        ui.label(
                                            egui::RichText::new(text)
                                                .background_color(ui.visuals().faint_bg_color),
                                        );
                                    } else {
                                        ui.label(text);
                                    }
                                },
                            );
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
