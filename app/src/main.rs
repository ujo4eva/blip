use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
};

use blip_core::attachments::{content_type_for, MAX_ATTACHMENT_BYTES};
use blip_core::model::Attachment;
use blip_core::{demo, Command, Event, Message, MessageStatus, Reaction, Thread};
use eframe::egui;

mod attachment_view;
mod bookkeeping;
mod composer;
mod conversation;
mod group_info;
mod icons;
mod link_screen;
mod reaction_view;
mod shortcuts;
mod sidebar;
mod theme;
mod time_fmt;
mod widgets;

use attachment_view::Thumbnails;
use bookkeeping::{
    apply_reaction, incoming_since_last_outgoing, next_message_id, push_message,
    set_attachment_path, set_status, should_bump_unread, unread_message_id, upsert_chat, ChatEntry,
    ChatFilter,
};
use composer::Composer;
use conversation::{ConversationAction, LightboxImage};
use shortcuts::{escape_target, search_owns_escape, EscapeTarget};
use sidebar::{search_id, SidebarAction};
use theme::ThemeState;

fn main() -> eframe::Result<()> {
    let demo_mode = std::env::args().any(|arg| arg == "--demo");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 720.0])
            .with_min_inner_size([640.0, 440.0])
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

/// File dialog started from a specific thread. The answer is staged on that
/// thread even if the user switches chats while the portal dialog is open.
struct PendingPicker {
    thread: Thread,
    rx: mpsc::Receiver<Option<PathBuf>>,
}

struct BlipApp {
    backend: Backend,
    chats: Vec<ChatEntry>,
    selected: Option<usize>,
    composer: Composer,
    status: String,
    /// Events received from the core thread since the last frame.
    inbox: Arc<Mutex<mpsc::Receiver<Event>>>,
    /// Newest inbound message per thread we have already acknowledged, so we
    /// send one read receipt per new message and not one per frame.
    last_read: HashMap<Thread, u64>,
    /// The open file dialog's answer, if one is open (it runs off-thread).
    picker: Option<PendingPicker>,
    /// Downloads requested and not yet answered, so the button shows progress
    /// and cannot be clicked twice.
    downloading: HashSet<(Thread, u64, String)>,
    /// Decoded images, keyed by file path.
    thumbnails: Thumbnails,
    /// Message whose compact quick-react bar is currently open.
    reacting_to: Option<(Thread, u64)>,
    /// Whether the right-side group info drawer is open for the selected group.
    show_group_info: bool,
    /// Active color palette, user theme mode, and live Omarchy watcher.
    theme: ThemeState,
    /// Sidebar search query.
    search: String,
    /// Sidebar filter chip selection.
    filter: ChatFilter,
    /// True after initial bootstrap sync finishes; only messages arriving
    /// afterwards bump unread badges.
    synced: bool,
    /// Full-size image currently shown in the lightbox overlay.
    lightbox: Option<LightboxImage>,
}

impl BlipApp {
    fn new(cc: &eframe::CreationContext, demo_mode: bool) -> Self {
        let theme = ThemeState::init(&cc.egui_ctx);
        if demo_mode {
            let mut chats: Vec<ChatEntry> = demo::sample_chats()
                .into_iter()
                .map(|chat| {
                    let messages = demo::sample_messages(&chat.thread);
                    let unread_count = incoming_since_last_outgoing(&messages);
                    ChatEntry {
                        thread: chat.thread,
                        title: chat.title,
                        is_group: chat.is_group,
                        group: chat.group,
                        messages,
                        unread_count,
                    }
                })
                .collect();
            let default_selected = chats
                .iter()
                .position(|c| matches!(c.thread, Thread::Contact(_)))
                .or(Some(0));
            // The chat we open is on screen, so its badge is already read.
            if let Some(idx) = default_selected {
                if let Some(chat) = chats.get_mut(idx) {
                    chat.unread_count = 0;
                }
            }
            let (_tx, rx) = mpsc::channel();
            return Self {
                backend: Backend::Demo,
                chats,
                selected: default_selected,
                composer: Composer::default(),
                status: "demo mode".into(),
                inbox: Arc::new(Mutex::new(rx)),
                last_read: HashMap::new(),
                picker: None,
                downloading: HashSet::new(),
                thumbnails: Thumbnails::default(),
                reacting_to: None,
                show_group_info: false,
                theme,
                search: String::new(),
                filter: ChatFilter::All,
                synced: true,
                lightbox: None,
            };
        }

        let (tx, rx) = mpsc::channel::<Event>();
        let inbox = Arc::new(Mutex::new(rx));
        let mut app = Self {
            backend: Backend::Unlinked,
            chats: Vec::new(),
            selected: None,
            composer: Composer::default(),
            status: "not linked".into(),
            inbox: inbox.clone(),
            last_read: HashMap::new(),
            picker: None,
            downloading: HashSet::new(),
            thumbnails: Thumbnails::default(),
            reacting_to: None,
            show_group_info: false,
            theme,
            search: String::new(),
            filter: ChatFilter::All,
            synced: false,
            lightbox: None,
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
                let outgoing = message.outgoing;
                if outgoing && self.status.starts_with("sending ") {
                    self.status = "synced".into();
                }
                let (idx, inserted) = push_message(&mut self.chats, message);
                // A new message in the open chat is read by definition; live
                // inbound messages for other chats increment their unread badge.
                if self.selected_thread() == Some(&thread) {
                    self.chats[idx].unread_count = 0;
                    self.mark_read(&thread);
                } else if should_bump_unread(
                    self.selected_thread(),
                    &thread,
                    inserted,
                    outgoing,
                    self.synced,
                ) {
                    self.chats[idx].unread_count += 1;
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
                    Reaction {
                        emoji,
                        reactor_aci,
                        reactor_name,
                        outgoing,
                    },
                    remove,
                );
            }
            Event::Synced => {
                self.synced = true;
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
        let Some(thread) = self.selected_thread().cloned() else {
            return;
        };
        let Some(outgoing) = self.composer.take(&thread) else {
            return;
        };

        let sent = match &self.backend {
            Backend::Demo => {
                let attachments = outgoing
                    .staged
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
                let now = blip_core::now_millis();
                let id = next_message_id(
                    self.chats
                        .iter()
                        .find(|entry| entry.thread == thread)
                        .map(|entry| entry.messages.as_slice())
                        .unwrap_or(&[]),
                    now,
                );
                push_message(
                    &mut self.chats,
                    Message {
                        thread: thread.clone(),
                        id,
                        sender_aci: None,
                        sender_name: None,
                        body: outgoing.body.clone(),
                        outgoing: true,
                        status: Some(MessageStatus::Sent),
                        sent_at: now,
                        attachments,
                        reactions: Vec::new(),
                    },
                );
                true
            }
            Backend::Live { commands } => match &outgoing.staged {
                Some(path) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.status = format!("sending {name}…");
                    let caption = (!outgoing.body.is_empty()).then(|| outgoing.body.clone());
                    commands
                        .send(Command::SendAttachment {
                            thread: thread.clone(),
                            path: path.clone(),
                            caption,
                        })
                        .is_ok()
                }
                None => commands
                    .send(Command::SendText {
                        thread: thread.clone(),
                        body: outgoing.body.clone(),
                    })
                    .is_ok(),
            },
            Backend::Unlinked => false,
        };
        if !sent {
            self.status = "error: not connected".into();
            self.composer.restore(&thread, outgoing);
        }
    }

    /// Open the native file dialog on a worker thread: `rfd`'s portal
    /// dialog blocks, and the window must keep repainting meanwhile.
    fn open_picker(&mut self, ctx: &egui::Context) {
        if self.picker.is_some() {
            return;
        }
        let Some(thread) = self.selected_thread().cloned() else {
            return;
        };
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
            Ok(_) => self.picker = Some(PendingPicker { thread, rx }),
            Err(e) => self.status = format!("error: file dialog: {e}"),
        }
    }

    /// Collect the file dialog's answer, if it has one, and stage it on the
    /// thread the dialog was opened from.
    fn pump_picker(&mut self) {
        let Some(pending) = self.picker.take() else {
            return;
        };
        let picked = match pending.rx.try_recv() {
            Ok(picked) => picked,
            Err(mpsc::TryRecvError::Empty) => {
                self.picker = Some(pending);
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        let Some(path) = picked else { return };
        match std::fs::metadata(&path) {
            Ok(meta) if meta.len() > MAX_ATTACHMENT_BYTES => {
                self.status = format!(
                    "error: {} is over the 100 MiB attachment limit",
                    path.display()
                );
            }
            Ok(_) => self.composer.stage(&pending.thread, path),
            Err(e) => self.status = format!("error: {}: {e}", path.display()),
        }
    }

    /// Escape closes only the topmost layer: lightbox, then a focused search
    /// field, then the group drawer.
    fn handle_escape(&mut self, ctx: &egui::Context) {
        // egui drops focus on Escape before `update`, so also treat "had the
        // search field last frame and nothing has it now" as search still owning
        // the key. Otherwise Escape clears focus and falls through to the drawer.
        let (focused_is_search, focus_is_empty, search_had_focus) = ctx.memory(|m| {
            let focused = m.focused();
            (
                focused == Some(search_id()),
                focused.is_none(),
                m.had_focus_last_frame(search_id()),
            )
        });
        let search_focused =
            search_owns_escape(focused_is_search, focus_is_empty, search_had_focus);
        let Some(target) = escape_target(
            self.lightbox.is_some(),
            search_focused,
            self.show_group_info,
        ) else {
            return;
        };
        let pressed = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if !pressed {
            return;
        }
        match target {
            EscapeTarget::Lightbox => self.lightbox = None,
            EscapeTarget::Search => {
                self.search.clear();
                ctx.memory_mut(|m| m.surrender_focus(search_id()));
            }
            EscapeTarget::GroupDrawer => self.show_group_info = false,
        }
    }

    fn apply_conversation_action(&mut self, ctx: &egui::Context, action: ConversationAction) {
        match action {
            ConversationAction::ToggleGroupInfo => {
                self.show_group_info = !self.show_group_info;
            }
            ConversationAction::OpenPicker => self.open_picker(ctx),
            ConversationAction::UnstageAttachment => {
                if let Some(thread) = self.selected_thread().cloned() {
                    self.composer.unstage(&thread);
                }
            }
            ConversationAction::SendDraft => self.send_draft(),
            ConversationAction::Download {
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
            ConversationAction::React {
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
            ConversationAction::ToggleQuickReact { thread, message_id } => {
                let key = (thread, message_id);
                if self.reacting_to.as_ref() == Some(&key) {
                    self.reacting_to = None;
                } else {
                    self.reacting_to = Some(key);
                }
            }
            ConversationAction::OpenLightbox(item) => {
                self.lightbox = Some(item);
            }
        }
    }

    fn selected_thread(&self) -> Option<&Thread> {
        let idx = self.selected?;
        self.chats.get(idx).map(|entry| &entry.thread)
    }

    fn mark_read(&mut self, thread: &Thread) {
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

    fn select_chat(&mut self, idx: usize) {
        if idx >= self.chats.len() {
            return;
        }
        if self.selected != Some(idx) {
            self.reacting_to = None;
            self.show_group_info = false;
        }
        self.selected = Some(idx);
        self.chats[idx].unread_count = 0;
        let thread = self.chats[idx].thread.clone();
        self.mark_read(&thread);
    }
}

impl eframe::App for BlipApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.theme.poll(ctx);
        self.pump_events();
        self.pump_picker();
        self.thumbnails.pump(ctx);
        self.handle_escape(ctx);

        let palette = self.theme.palette;
        match self.backend {
            Backend::Demo | Backend::Live { .. } => {
                // Left sidebar.
                let sidebar_action = sidebar::show(
                    ctx,
                    &self.chats,
                    self.selected,
                    &mut self.search,
                    &mut self.filter,
                    &self.status,
                    self.theme.mode,
                    self.theme.omarchy_active,
                    &palette,
                );
                if let Some(action) = sidebar_action {
                    match action {
                        SidebarAction::SelectChat(idx) => self.select_chat(idx),
                        SidebarAction::CycleTheme => self.theme.cycle(ctx),
                    }
                }

                let palette = self.theme.palette;

                // Optional right-side Group Info inspector drawer.
                if self.show_group_info {
                    let close_drawer = self
                        .selected
                        .and_then(|idx| self.chats.get(idx))
                        .is_none_or(|chat| match &chat.group {
                            Some(group) => group_info::show(
                                ctx,
                                &chat.thread.to_string(),
                                &chat.title,
                                group,
                                &palette,
                            ),
                            None => true,
                        });
                    if close_drawer {
                        self.show_group_info = false;
                    }
                }

                // Central conversation pane.
                let mut conv_actions = Vec::new();
                let block_submit = self.lightbox.is_some();
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(palette.chat))
                    .show(ctx, |ui| {
                        let Self {
                            chats,
                            selected,
                            composer,
                            picker,
                            thumbnails,
                            downloading,
                            backend,
                            reacting_to,
                            show_group_info,
                            ..
                        } = self;
                        let can_download = matches!(backend, Backend::Live { .. });
                        if let Some(chat) = selected.and_then(|idx| chats.get(idx)) {
                            let thread = chat.thread.clone();
                            let staged = composer.staged(&thread).map(|path| path.to_path_buf());
                            let draft = composer.draft_mut(&thread);
                            conv_actions = conversation::show(
                                ui,
                                chat,
                                draft,
                                staged.as_deref(),
                                picker.is_some(),
                                thumbnails,
                                downloading,
                                can_download,
                                reacting_to.as_ref(),
                                *show_group_info,
                                block_submit,
                                &palette,
                            );
                        } else {
                            conversation::show_empty_state(ui, &palette);
                        }
                    });
                for action in conv_actions {
                    self.apply_conversation_action(ctx, action);
                }

                // Full-window image lightbox overlay.
                if let Some(item) = self.lightbox.clone() {
                    if conversation::show_lightbox(ctx, &item, &mut self.thumbnails, &palette) {
                        self.lightbox = None;
                    }
                }
            }
            Backend::Unlinked => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(palette.window))
                    .show(ctx, |ui| link_screen::show(ui, &self.status, &palette));
            }
        }
    }
}
