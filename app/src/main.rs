use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::mpsc,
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
    ChatFilter, PendingUpdates,
};
use composer::{Composer, OutgoingDraft};
use conversation::{ConversationAction, LightboxImage};
use icons::{icon_button, Icon};
use shortcuts::{escape_target, search_owns_escape, EscapeTarget};
use sidebar::{search_id, SidebarAction};
use theme::{mix, ThemeState};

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
    /// Connection lifecycle status displayed in the sidebar pill.
    status: String,
    /// Dismissible transient error banner (separate from connection status so
    /// recoverable errors never lock the connection indicator red).
    last_error: Option<String>,
    /// Count + display name of in-flight attachment uploads so mirrored text
    /// sends from another device do not clear upload progress prematurely.
    in_flight_attachments: usize,
    sending_attachment_label: Option<String>,
    /// Events received from the core thread since the last frame.
    inbox: mpsc::Receiver<Event>,
    /// Newest inbound message per thread we have already acknowledged, so we
    /// send one read receipt per new message and not one per frame.
    last_read: HashMap<Thread, u64>,
    /// Whether the OS window currently has focus; read receipts wait until
    /// focused so background messages are not falsely marked read.
    window_focused: bool,
    /// The open file dialog's answer, if one is open (it runs off-thread).
    picker: Option<PendingPicker>,
    /// Downloads requested and not yet answered, so the button shows progress
    /// and cannot be clicked twice.
    downloading: HashSet<(Thread, u64, String)>,
    /// Reactions currently in flight per `(thread, target_message_id)` so a
    /// rapid double-click cannot queue conflicting add/remove commands.
    reacting_in_flight: HashSet<(Thread, u64)>,
    /// Receipts and reactions that arrived ahead of their target message echo.
    pending_updates: PendingUpdates,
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
    /// afterwards bump unread badges and trigger read receipts.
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
                last_error: None,
                in_flight_attachments: 0,
                sending_attachment_label: None,
                inbox: rx,
                last_read: HashMap::new(),
                window_focused: true,
                picker: None,
                downloading: HashSet::new(),
                reacting_in_flight: HashSet::new(),
                pending_updates: PendingUpdates::default(),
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
        let mut app = Self {
            backend: Backend::Unlinked,
            chats: Vec::new(),
            selected: None,
            composer: Composer::default(),
            status: "not linked".into(),
            last_error: None,
            in_flight_attachments: 0,
            sending_attachment_label: None,
            inbox: rx,
            last_read: HashMap::new(),
            window_focused: true,
            picker: None,
            downloading: HashSet::new(),
            reacting_in_flight: HashSet::new(),
            pending_updates: PendingUpdates::default(),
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
        let events: Vec<Event> = self.inbox.try_iter().collect();
        for event in events {
            self.handle_event(event);
        }
    }

    /// Status string shown in the sidebar header pill (reflects active
    /// attachment uploads without overwriting the underlying connection state).
    fn sidebar_status(&self) -> String {
        if self.in_flight_attachments > 0 {
            if let Some(name) = &self.sending_attachment_label {
                return format!("sending {name}…");
            }
            return "sending attachment…".into();
        }
        self.status.clone()
    }

    fn finish_attachment_send(&mut self) {
        self.in_flight_attachments = self.in_flight_attachments.saturating_sub(1);
        if self.in_flight_attachments == 0 {
            self.sending_attachment_label = None;
        }
    }

    fn handle_event(&mut self, event: Event) {
        match event {
            Event::Linked { aci, phone } => {
                self.status = format!("linked as {phone}");
                let _ = aci;
            }
            Event::Unlinked(reason) => {
                if let Backend::Live { commands } = &self.backend {
                    let _ = commands.send(Command::ShutDown);
                }
                self.backend = Backend::Unlinked;
                self.synced = false;
                self.status = reason;
                self.last_error = None;
                self.in_flight_attachments = 0;
                self.sending_attachment_label = None;
            }
            Event::Chats(chats) => {
                for chat in chats {
                    upsert_chat(&mut self.chats, chat);
                }
            }
            Event::Message(message) => {
                let thread = message.thread.clone();
                let message_id = message.id;
                let outgoing = message.outgoing;
                let has_attachments = !message.attachments.is_empty();
                if outgoing && has_attachments {
                    self.finish_attachment_send();
                }
                let (idx, inserted) = push_message(&mut self.chats, message);
                if inserted {
                    self.pending_updates
                        .drain_for_message(&mut self.chats, &thread, message_id);
                }
                // A new message in the open chat is read by definition once
                // synced and focused; live inbound messages for other chats
                // increment their unread badge.
                if self.selected_thread() == Some(&thread) {
                    self.chats[idx].unread_count = 0;
                    if self.synced && self.window_focused {
                        self.mark_read(&thread);
                    }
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
                if !set_status(&mut self.chats, &thread, message_id, status) {
                    self.pending_updates
                        .record_status(thread, message_id, status);
                }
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
                if outgoing {
                    self.reacting_in_flight
                        .remove(&(thread.clone(), target_message_id));
                }
                let reaction = Reaction {
                    emoji,
                    reactor_aci,
                    reactor_name,
                    outgoing,
                };
                if !apply_reaction(
                    &mut self.chats,
                    &thread,
                    target_message_id,
                    reaction.clone(),
                    remove,
                ) {
                    self.pending_updates.record_reaction(
                        thread,
                        target_message_id,
                        reaction,
                        remove,
                    );
                }
            }
            Event::ReactionFailed {
                thread,
                target_message_id,
                error,
            } => {
                self.reacting_in_flight.remove(&(thread, target_message_id));
                self.last_error = Some(error);
            }
            Event::Synced => {
                self.synced = true;
                self.status = "synced".into();
                if self.window_focused {
                    if let Some(thread) = self.selected_thread().cloned() {
                        self.mark_read(&thread);
                    }
                }
            }
            Event::Reconnecting(reason) => {
                self.status = format!("reconnecting: {reason}");
            }
            Event::SendFailed {
                thread,
                body,
                path,
                error,
            } => {
                if path.is_some() {
                    self.finish_attachment_send();
                }
                self.composer
                    .restore_if_empty(&thread, OutgoingDraft { body, staged: path });
                self.last_error = Some(error);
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
                self.last_error = Some(error);
            }
            Event::Error(e) => {
                if e.starts_with("session:") {
                    self.status = format!("error: {e}");
                } else {
                    self.last_error = Some(e);
                }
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
                    let caption = (!outgoing.body.is_empty()).then(|| outgoing.body.clone());
                    let ok = commands
                        .send(Command::SendAttachment {
                            thread: thread.clone(),
                            path: path.clone(),
                            caption,
                        })
                        .is_ok();
                    if ok {
                        self.in_flight_attachments += 1;
                        self.sending_attachment_label = Some(name);
                    }
                    ok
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
            self.last_error = Some("not connected".into());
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
            Err(e) => self.last_error = Some(format!("file dialog: {e}")),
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
            Ok(meta) if !meta.is_file() => {
                self.last_error = Some(format!("{} is not a regular file", path.display()));
            }
            Ok(meta) if meta.len() > MAX_ATTACHMENT_BYTES => {
                self.last_error = Some(format!(
                    "{} is over the 100 MiB attachment limit",
                    path.display()
                ));
            }
            Ok(meta) => self
                .composer
                .stage_with_size(&pending.thread, path, Some(meta.len())),
            Err(e) => self.last_error = Some(format!("{}: {e}", path.display())),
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
            self.reacting_to.is_some(),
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
            EscapeTarget::Lightbox => {
                self.lightbox = None;
                self.thumbnails.clear_lightbox();
            }
            EscapeTarget::QuickReact => self.reacting_to = None,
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
                        let key = (thread.clone(), target_message_id);
                        if self.reacting_in_flight.insert(key.clone())
                            && commands
                                .send(Command::SendReaction {
                                    thread,
                                    target_message_id,
                                    emoji,
                                })
                                .is_err()
                        {
                            self.reacting_in_flight.remove(&key);
                            self.last_error = Some("not connected".into());
                        }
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
        if !self.synced || !self.window_focused || matches!(thread, Thread::Group(_)) {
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

    fn set_window_focused(&mut self, focused: bool) {
        let regained = !self.window_focused && focused;
        self.window_focused = focused;
        if regained && self.synced {
            if let Some(idx) = self.selected {
                if let Some(chat) = self.chats.get_mut(idx) {
                    chat.unread_count = 0;
                    let thread = chat.thread.clone();
                    self.mark_read(&thread);
                }
            }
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
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Backend::Live { commands } = &self.backend {
            let _ = commands.send(Command::ShutDown);
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.theme.poll(ctx);
        self.set_window_focused(ctx.input(|i| i.focused));
        self.pump_events();
        self.pump_picker();
        self.thumbnails.pump(ctx);
        self.handle_escape(ctx);

        let palette = self.theme.palette;
        match self.backend {
            Backend::Demo | Backend::Live { .. } => {
                // Left sidebar.
                let sidebar_status = self.sidebar_status();
                let block_shortcuts = self.lightbox.is_some();
                let sidebar_action = sidebar::show(
                    ctx,
                    &self.chats,
                    self.selected,
                    &mut self.search,
                    &mut self.filter,
                    &sidebar_status,
                    self.theme.mode,
                    self.theme.omarchy_active,
                    block_shortcuts,
                    &palette,
                );
                if let Some(action) = sidebar_action {
                    match action {
                        SidebarAction::SelectChat(idx) => self.select_chat(idx),
                        SidebarAction::CycleTheme => self.theme.cycle(ctx),
                    }
                }

                let palette = self.theme.palette;

                // Optional dismissible transient error banner.
                if let Some(err) = self.last_error.clone() {
                    let mut dismiss = false;
                    let banner_bg = mix(
                        palette.panel,
                        palette.danger,
                        if palette.dark { 0.22 } else { 0.12 },
                    );
                    egui::TopBottomPanel::top("error_banner")
                        .frame(
                            egui::Frame::new()
                                .fill(banner_bg)
                                .inner_margin(egui::Margin::symmetric(14, 6)),
                        )
                        .show_separator_line(false)
                        .show(ctx, |ui| {
                            ui.horizontal(|ui| {
                                let text_w = (ui.available_width() - 32.0).max(80.0);
                                ui.allocate_ui_with_layout(
                                    egui::Vec2::new(text_w, 24.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(&err)
                                                    .size(12.5)
                                                    .color(palette.text),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(&err);
                                    },
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if icon_button(
                                            ui,
                                            Icon::Close,
                                            24.0,
                                            &palette,
                                            false,
                                            true,
                                            "Dismiss error",
                                        )
                                        .clicked()
                                        {
                                            dismiss = true;
                                        }
                                    },
                                );
                            });
                        });
                    if dismiss {
                        self.last_error = None;
                    }
                }

                // Optional right-side Group Info inspector drawer: docked on
                // wide viewports, right-anchored overlay on compact viewports
                // so the transcript keeps comfortable width down to 640px.
                let compact_drawer = group_info::use_compact_drawer(ctx.viewport_rect().width());
                if self.show_group_info && !compact_drawer {
                    let close_drawer = self
                        .selected
                        .and_then(|idx| self.chats.get(idx))
                        .is_none_or(|chat| match &chat.group {
                            Some(group) => group_info::show(
                                ctx,
                                &chat.thread.to_string(),
                                &chat.title,
                                group,
                                false,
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
                            let staged_size = composer.staged_size(&thread);
                            let draft = composer.draft_mut(&thread);
                            conv_actions = conversation::show(
                                ui,
                                chat,
                                draft,
                                staged.as_deref(),
                                staged_size,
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

                if self.show_group_info && compact_drawer {
                    let close_drawer = self
                        .selected
                        .and_then(|idx| self.chats.get(idx))
                        .is_none_or(|chat| match &chat.group {
                            Some(group) => group_info::show(
                                ctx,
                                &chat.thread.to_string(),
                                &chat.title,
                                group,
                                true,
                                &palette,
                            ),
                            None => true,
                        });
                    if close_drawer {
                        self.show_group_info = false;
                    }
                }

                // Full-window image lightbox overlay.
                if let Some(item) = self.lightbox.clone() {
                    if conversation::show_lightbox(ctx, &item, &mut self.thumbnails, &palette) {
                        self.lightbox = None;
                        self.thumbnails.clear_lightbox();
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

#[cfg(test)]
mod tests {
    use super::*;
    use blip_core::Chat;

    const PEER: &str = "74e246a8-1f2f-4a1a-8e4e-1d6b0a4a5c17";

    fn live_test_app() -> (BlipApp, tokio::sync::mpsc::UnboundedReceiver<Command>) {
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (_ev_tx, ev_rx) = mpsc::channel();
        let app = BlipApp {
            backend: Backend::Live { commands: cmd_tx },
            chats: Vec::new(),
            selected: None,
            composer: Composer::default(),
            status: "connecting…".into(),
            last_error: None,
            in_flight_attachments: 0,
            sending_attachment_label: None,
            inbox: ev_rx,
            last_read: HashMap::new(),
            window_focused: true,
            picker: None,
            downloading: HashSet::new(),
            reacting_in_flight: HashSet::new(),
            pending_updates: PendingUpdates::default(),
            thumbnails: Thumbnails::default(),
            reacting_to: None,
            show_group_info: false,
            theme: ThemeState::for_test(),
            search: String::new(),
            filter: ChatFilter::All,
            synced: false,
            lightbox: None,
        };
        (app, cmd_rx)
    }

    fn sample_msg(thread: Thread, id: u64, outgoing: bool, body: &str) -> Message {
        Message {
            thread,
            id,
            sender_aci: (!outgoing).then(|| PEER.into()),
            sender_name: (!outgoing).then(|| "Peer".into()),
            body: body.into(),
            outgoing,
            status: outgoing.then_some(MessageStatus::Sent),
            sent_at: id,
            attachments: Vec::new(),
            reactions: Vec::new(),
        }
    }

    #[test]
    fn unlinked_event_switches_backend_to_unlinked_and_shuts_down_core() {
        let (mut app, mut cmd_rx) = live_test_app();
        app.handle_event(Event::Unlinked("not linked yet".into()));

        assert!(matches!(app.backend, Backend::Unlinked));
        assert!(!app.synced);
        assert_eq!(app.status, "not linked yet");
        assert!(matches!(cmd_rx.try_recv(), Ok(Command::ShutDown)));
    }

    #[test]
    fn reconnecting_and_transient_errors_do_not_lock_connection_pill_red() {
        let (mut app, _cmd_rx) = live_test_app();
        app.handle_event(Event::Synced);
        assert_eq!(app.status, "synced");

        // Transient runtime error sets dismissible banner without clobbering status.
        app.handle_event(Event::Error("decryption: failed".into()));
        assert_eq!(app.status, "synced");
        assert_eq!(app.last_error.as_deref(), Some("decryption: failed"));

        // Disconnect surfaces Reconnecting; subsequent Synced recovers.
        app.handle_event(Event::Reconnecting("stream closed".into()));
        assert!(app.status.starts_with("reconnecting:"));
        app.handle_event(Event::Synced);
        assert_eq!(app.status, "synced");
    }

    #[test]
    fn mark_read_is_gated_on_sync_and_window_focus() {
        let (mut app, mut cmd_rx) = live_test_app();
        let peer = Thread::Contact(PEER.into());
        app.handle_event(Event::Chats(vec![Chat {
            thread: peer.clone(),
            title: "Peer".into(),
            is_group: false,
            group: None,
        }]));
        app.select_chat(0);

        // History replay before Synced must not emit MarkRead.
        app.handle_event(Event::Message(sample_msg(peer.clone(), 10, false, "old 1")));
        app.handle_event(Event::Message(sample_msg(peer.clone(), 20, false, "old 2")));
        assert!(cmd_rx.try_recv().is_err(), "no MarkRead during replay");

        // Unfocused window suppresses MarkRead even when Synced arrives.
        app.set_window_focused(false);
        app.handle_event(Event::Synced);
        app.handle_event(Event::Message(sample_msg(peer.clone(), 30, false, "live")));
        assert!(cmd_rx.try_recv().is_err(), "no MarkRead while unfocused");

        // Regaining focus acknowledges the unread messages once.
        app.set_window_focused(true);
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(Command::MarkRead { thread }) if thread == peer
        ));
        assert!(cmd_rx.try_recv().is_err());
    }

    #[test]
    fn failed_send_restores_draft_without_clobbering_newer_input() {
        let (mut app, mut cmd_rx) = live_test_app();
        let peer = Thread::Contact(PEER.into());
        app.handle_event(Event::Chats(vec![Chat {
            thread: peer.clone(),
            title: "Peer".into(),
            is_group: false,
            group: None,
        }]));
        app.select_chat(0);

        app.composer.draft_mut(&peer).push_str("lost text");
        app.send_draft();
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(Command::SendText { body, .. }) if body == "lost text"
        ));
        assert_eq!(app.composer.draft_mut(&peer), "");

        app.handle_event(Event::SendFailed {
            thread: peer.clone(),
            body: "lost text".into(),
            path: None,
            error: "send: offline".into(),
        });
        assert_eq!(app.composer.draft_mut(&peer), "lost text");
        assert_eq!(app.last_error.as_deref(), Some("send: offline"));
    }

    #[test]
    fn early_receipt_and_reaction_apply_when_message_echo_arrives() {
        let (mut app, _cmd_rx) = live_test_app();
        let peer = Thread::Contact(PEER.into());
        app.handle_event(Event::Status {
            thread: peer.clone(),
            message_id: 500,
            status: MessageStatus::Delivered,
        });
        app.handle_event(Event::Reaction {
            thread: peer.clone(),
            target_message_id: 500,
            reactor_aci: PEER.into(),
            reactor_name: Some("Peer".into()),
            emoji: "👍".into(),
            remove: false,
            outgoing: false,
        });

        // Message echo arrives after the fast receipt and reaction.
        app.handle_event(Event::Message(sample_msg(peer.clone(), 500, true, "yo")));
        assert_eq!(
            app.chats[0].messages[0].status,
            Some(MessageStatus::Delivered)
        );
        assert_eq!(app.chats[0].messages[0].reactions.len(), 1);
        assert_eq!(app.chats[0].messages[0].reactions[0].emoji, "👍");
    }

    #[test]
    fn in_flight_attachment_status_survives_mirrored_text_until_attachment_echo() {
        let (mut app, mut cmd_rx) = live_test_app();
        let peer = Thread::Contact(PEER.into());
        app.handle_event(Event::Chats(vec![Chat {
            thread: peer.clone(),
            title: "Peer".into(),
            is_group: false,
            group: None,
        }]));
        app.handle_event(Event::Synced);
        app.select_chat(0);

        app.composer.stage(&peer, PathBuf::from("/tmp/photo.png"));
        app.send_draft();
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(Command::SendAttachment { .. })
        ));
        assert_eq!(app.sidebar_status(), "sending photo.png…");

        // Mirrored outgoing text from phone must NOT clear upload status.
        app.handle_event(Event::Message(sample_msg(
            peer.clone(),
            1,
            true,
            "from phone",
        )));
        assert_eq!(app.sidebar_status(), "sending photo.png…");

        // Actual attachment echo clears it back to synced.
        let mut att_msg = sample_msg(peer, 2, true, "");
        att_msg.attachments.push(Attachment {
            content_type: "image/png".into(),
            file_name: Some("photo.png".into()),
            size: Some(12),
            width: None,
            height: None,
            caption: None,
            digest: None,
            local_path: None,
            flags: 0,
        });
        app.handle_event(Event::Message(att_msg));
        assert_eq!(app.sidebar_status(), "synced");
    }

    #[test]
    fn rapid_reaction_clicks_are_guarded_until_echo_or_failure() {
        let (mut app, mut cmd_rx) = live_test_app();
        let peer = Thread::Contact(PEER.into());
        let ctx = egui::Context::default();

        app.apply_conversation_action(
            &ctx,
            ConversationAction::React {
                thread: peer.clone(),
                target_message_id: 77,
                emoji: "👍".into(),
            },
        );
        // Second click while still in flight is dropped.
        app.apply_conversation_action(
            &ctx,
            ConversationAction::React {
                thread: peer.clone(),
                target_message_id: 77,
                emoji: String::new(),
            },
        );
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(Command::SendReaction { emoji, .. }) if emoji == "👍"
        ));
        assert!(cmd_rx.try_recv().is_err());

        // ReactionFailed releases the guard so the user can retry.
        app.handle_event(Event::ReactionFailed {
            thread: peer.clone(),
            target_message_id: 77,
            error: "send reaction: offline".into(),
        });
        assert_eq!(app.last_error.as_deref(), Some("send reaction: offline"));

        app.apply_conversation_action(
            &ctx,
            ConversationAction::React {
                thread: peer,
                target_message_id: 77,
                emoji: "👍".into(),
            },
        );
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(Command::SendReaction { .. })
        ));
    }

    #[test]
    fn on_exit_sends_shutdown_to_live_core() {
        let (mut app, mut cmd_rx) = live_test_app();
        eframe::App::on_exit(&mut app, None);
        assert!(matches!(cmd_rx.try_recv(), Ok(Command::ShutDown)));
    }
}
