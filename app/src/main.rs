mod link_screen;

use blip_core::{demo, Chat, Message};
use eframe::egui;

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
        Box::new(move |_cc| Ok(Box::new(BlipApp::new(demo_mode)))),
    )
}

#[derive(Debug)]
enum Screen {
    Link,
    Chats,
}

struct BlipApp {
    demo_mode: bool,
    screen: Screen,
    chats: Vec<Chat>,
    selected_chat: Option<u64>,
    draft: String,
}

impl BlipApp {
    fn new(demo_mode: bool) -> Self {
        Self {
            demo_mode,
            screen: if demo_mode { Screen::Chats } else { Screen::Link },
            chats: if demo_mode { demo::sample_chats() } else { Vec::new() },
            selected_chat: if demo_mode { Some(1) } else { None },
            draft: String::new(),
        }
    }

    fn messages(&self, chat_id: u64) -> Vec<Message> {
        if self.demo_mode {
            demo::sample_messages(chat_id)
        } else {
            Vec::new()
        }
    }
}

impl eframe::App for BlipApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("blip");
                if self.demo_mode {
                    ui.separator();
                    ui.label(egui::RichText::new("(demo)").weak());
                }
            });
        });
        match self.screen {
            Screen::Link => link_screen::show(ctx),
            Screen::Chats => self.show_chats(ctx),
        }
    }
}

impl BlipApp {
    fn show_chats(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("chat_list")
            .resizable(false)
            .default_width(240.0)
            .show(ctx, |ui| {
                ui.heading("Chats");
                ui.separator();
                let mut select = None;
                for chat in &self.chats {
                    let is_selected = self.selected_chat == Some(chat.id);
                    if ui.selectable_label(is_selected, &chat.name).clicked() {
                        select = Some(chat.id);
                    }
                }
                if let Some(id) = select {
                    self.selected_chat = Some(id);
                }
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            let Some(chat_id) = self.selected_chat else {
                ui.centered_and_justified(|ui| ui.label("Select a chat"));
                return;
            };
            let chat_name = self
                .chats
                .iter()
                .find(|c| c.id == chat_id)
                .map(|c| c.name.clone())
                .unwrap_or_default();
            ui.heading(&chat_name);
            ui.separator();

            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for msg in self.messages(chat_id) {
                        let layout = if msg.outgoing {
                            egui::Layout::right_to_left(egui::Align::TOP)
                        } else {
                            egui::Layout::left_to_right(egui::Align::TOP)
                        };
                        ui.with_layout(layout, |ui| {
                            let sender = msg.sender.as_deref().unwrap_or("");
                            let text = if sender.is_empty() {
                                msg.body.clone()
                            } else {
                                format!("{sender}: {}", msg.body)
                            };
                            ui.label(
                                egui::RichText::new(text)
                                    .background_color(ui.visuals().faint_bg_color),
                            );
                        });
                    }
                });

            ui.separator();
            ui.horizontal(|ui| {
                let hint = if self.demo_mode {
                    "Demo — sending disabled"
                } else {
                    "Type a message"
                };
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.draft)
                        .hint_text(hint)
                        .desired_width(ui.available_width() - 80.0),
                );
                let send = ui.add_enabled(!self.draft.is_empty(), egui::Button::new("Send"));
                let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (send.clicked() || enter) && !self.draft.is_empty() {
                    // M1: dispatch Command::SendText to the core thread.
                    self.draft.clear();
                    response.request_focus();
                }
            });
        });
    }
}
