use std::{
    cell::RefCell,
    collections::HashSet,
    env, fmt, fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc,
    time::Duration,
};

use presage::libsignal_service::content::{
    AttachmentPointer, ContentBody, GroupContextV2, ReceiptMessage,
};
use presage::libsignal_service::protocol::Aci;
use presage::manager::Registered;
use presage::model::identity::OnNewIdentity;
use presage::model::messages::Received;
use presage::proto::{receipt_message, DataMessage};
use presage::store::{ContentsStore, Thread as PresageThread};
use presage::Manager;
use presage_store_sqlite::SqliteStore;

use crate::commands::Command;
use crate::events::Event;
use crate::messages::{attachment_from_pointer, message_from_content};
use crate::model::{Attachment, Chat, Message, MessageStatus, Thread};
use crate::reactions::reaction_from_content;
use crate::receipts::receipt_statuses;
use crate::store::{
    chat_list_from_store, content_has_group_context, display_name, filter_unattempted_targets,
    from_thread, group_revision, last_inbound_message_id, profile_display_name, sent_message,
    short_aci, stored_contents, uncached_profile_targets,
};
use crate::stream::run_stream_loop;

/// Snapshot of all known chats: Note to Self, synced contacts, cached groups.
pub async fn chat_list(manager: &Manager<SqliteStore, Registered>, our_aci: &str) -> Vec<Chat> {
    chat_list_from_store(manager.store(), our_aci).await
}

/// The presage protocol futures are very large: the default 2 MB spawned
/// thread stack overflows inside libsignal (this actually happened — the
/// core thread aborted with `has overflowed its stack` on first run).
/// Regression-tested in `tests/regression.rs::core_stack_size_is_not_default`.
pub const CORE_STACK_SIZE: usize = 32 * 1024 * 1024;

/// Pause between receive-stream reconnects.
pub const RECONNECT_DELAY: Duration = Duration::from_secs(5);

/// Target OS conventions for [`data_dir_for`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataDirPlatform {
    Linux,
    MacOs,
    Windows,
}

/// Resolve the blip data directory from explicit environment values, pure so
/// every platform's fallback chain is unit-testable without mutating env vars.
pub fn data_dir_for(
    platform: DataDirPlatform,
    xdg_data_home: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
    local_app_data: Option<&std::ffi::OsStr>,
    user_profile: Option<&std::ffi::OsStr>,
) -> Result<PathBuf, String> {
    match platform {
        DataDirPlatform::Windows => {
            let base = local_app_data
                .filter(|v| !v.is_empty())
                .or_else(|| user_profile.filter(|v| !v.is_empty()))
                .ok_or_else(|| "LOCALAPPDATA / USERPROFILE not set".to_string())?;
            Ok(PathBuf::from(base).join("blip"))
        }
        DataDirPlatform::MacOs => {
            let home = home
                .filter(|v| !v.is_empty())
                .ok_or_else(|| "HOME not set".to_string())?;
            Ok(PathBuf::from(home).join("Library/Application Support/blip"))
        }
        DataDirPlatform::Linux => {
            if let Some(xdg) = xdg_data_home.filter(|v| !v.is_empty()) {
                return Ok(PathBuf::from(xdg).join("blip"));
            }
            let home = home
                .filter(|v| !v.is_empty())
                .ok_or_else(|| "HOME not set".to_string())?;
            Ok(PathBuf::from(home).join(".local/share/blip"))
        }
    }
}

/// Platform-appropriate directory for blip's local store and attachment cache.
pub fn data_dir() -> Result<PathBuf, String> {
    #[cfg(target_os = "windows")]
    let platform = DataDirPlatform::Windows;
    #[cfg(target_os = "macos")]
    let platform = DataDirPlatform::MacOs;
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let platform = DataDirPlatform::Linux;

    let xdg_data_home = env::var_os("XDG_DATA_HOME");
    let home = env::var_os("HOME");
    let local_app_data = env::var_os("LOCALAPPDATA");
    let user_profile = env::var_os("USERPROFILE");
    data_dir_for(
        platform,
        xdg_data_home.as_deref(),
        home.as_deref(),
        local_app_data.as_deref(),
        user_profile.as_deref(),
    )
}

/// Create `dir` (and any missing parents) and restrict it to owner-only
/// (`0700`) on Unix so local keys, history, and cached files are not readable
/// by other local users.
pub fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Restrict an existing file to owner read/write (`0600`) on Unix.
pub fn restrict_private_file(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

async fn open_store(dir: &Path) -> Result<SqliteStore, String> {
    ensure_private_dir(dir).map_err(|e| format!("data dir: {e}"))?;
    let db = dir.join("store.db3");
    let passphrase = env::var("BLIP_PASSPHRASE").ok();
    let store = SqliteStore::open_with_passphrase(
        &db.to_string_lossy(),
        passphrase.as_deref(),
        OnNewIdentity::Trust,
    )
    .await
    .map_err(|e| e.to_string())?;
    if db.exists() {
        let _ = restrict_private_file(&db);
    }
    Ok(store)
}

/// Milliseconds since the epoch: the unit every Signal timestamp uses.
pub fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// The content body of a read receipt acknowledging `message_id`.
///
/// Pure, so the wire shape is pinned by a test instead of only being
/// discoverable by sending to a real phone.
pub fn read_receipt_body(message_id: u64) -> ContentBody {
    ContentBody::ReceiptMessage(ReceiptMessage {
        r#type: Some(receipt_message::Type::Read as i32),
        timestamp: vec![message_id],
    })
}

/// Fallback outgoing [`Message`] synthesized when a send succeeded on the
/// wire but `presage`'s SQLite write was not visible within the echo retry
/// window, so sent messages and upload status indicators never vanish.
pub fn fallback_sent_message(
    thread: &Thread,
    sent_at: u64,
    body: String,
    attachment: Option<Attachment>,
) -> Message {
    Message {
        thread: thread.clone(),
        id: sent_at,
        sender_aci: None,
        sender_name: None,
        body,
        outgoing: true,
        status: Some(MessageStatus::Sent),
        sent_at,
        attachments: attachment.into_iter().collect(),
        reactions: Vec::new(),
    }
}

enum SessionLoadError {
    /// No registration data exists in the local store yet.
    Unlinked(String),
    /// Store open or session load failed for another reason (e.g. bad passphrase).
    Fatal(String),
}

struct UploadedAttachment {
    thread: Thread,
    path: PathBuf,
    caption: Option<String>,
    pointer: AttachmentPointer,
    cached_path: Option<PathBuf>,
}

struct Session {
    manager: Manager<SqliteStore, Registered>,
    our_aci: String,
    data_dir: PathBuf,
}

impl Session {
    async fn load() -> Result<Self, SessionLoadError> {
        let data_dir = data_dir().map_err(SessionLoadError::Fatal)?;
        let store = open_store(&data_dir)
            .await
            .map_err(SessionLoadError::Fatal)?;
        let manager = Manager::load_registered(store).await.map_err(|e| match e {
            presage::Error::NotYetRegisteredError => {
                SessionLoadError::Unlinked("not linked yet".to_string())
            }
            other => SessionLoadError::Fatal(format!("load registered: {other:?}")),
        })?;
        let aci = manager.registration_data().service_ids.aci;
        Ok(Self {
            manager,
            our_aci: aci.to_string(),
            data_dir,
        })
    }

    /// Read back the message we just sent from the store, as a UI event.
    ///
    /// presage saves outgoing messages into the store (that's why Signal
    /// Desktop sees them), but it doesn't echo them on the message stream,
    /// so we emit the event ourselves. The lookup is by the deterministic
    /// send timestamp, with a short retry in case the save lands late.
    async fn sent_message_event(&self, thread: &Thread, sent_at: u64) -> Option<Message> {
        let store = self.manager.store();
        let dir = crate::attachments::attachments_dir(&self.data_dir);
        for _ in 0..3 {
            if let Some(mut message) = sent_message(store, thread, sent_at, &self.our_aci).await {
                crate::attachments::fill_cached_paths(&mut message, &dir);
                return Some(message);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        None
    }

    /// Tell the peer we read up to `message_id` in a thread.
    ///
    /// presage has no read-receipt helper, but a receipt is just another
    /// content body: a `ReceiptMessage` of type Read whose repeated
    /// `timestamp` field lists the messages being acknowledged (the protocol
    /// field name is historical). Regression-tested via
    /// `read_receipt_body` in `tests/receipts.rs`.
    async fn mark_read(&mut self, thread: &Thread, message_id: u64) -> Result<(), String> {
        match from_thread(thread, &self.our_aci) {
            Ok(PresageThread::Contact(id)) => {
                let timestamp = now_millis();
                self.manager
                    .send_message(id, read_receipt_body(message_id), timestamp)
                    .await
                    .map_err(|e| format!("{e:?}"))?;
                Ok(())
            }
            // Signal does not send read receipts for groups.
            Ok(PresageThread::Group(_)) => {
                Err("read receipts are only sent for 1:1 threads".into())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// Send a text message; returns the message timestamp on success.
    async fn send_text(&mut self, thread: &Thread, body: &str) -> Result<u64, String> {
        let timestamp = now_millis();
        let message = DataMessage {
            body: Some(body.to_string()),
            timestamp: Some(timestamp),
            ..Default::default()
        };
        self.send_data_message(thread, message, timestamp).await?;
        Ok(timestamp)
    }

    /// Deliver an already-uploaded attachment pointer as a Signal message;
    /// returns the message timestamp on success.
    async fn deliver_uploaded_attachment(
        &mut self,
        thread: &Thread,
        pointer: AttachmentPointer,
        caption: Option<String>,
    ) -> Result<u64, String> {
        use crate::attachments::attachment_message;

        let timestamp = now_millis();
        let message = attachment_message(pointer, caption, timestamp);
        self.send_data_message(thread, message, timestamp).await?;
        Ok(timestamp)
    }

    /// Send (or remove, when `emoji` is empty) a reaction to `target_message_id`.
    ///
    /// Resolves the target message's author ACI — and, for removals, our
    /// previously active emoji — from the local store before hitting the
    /// network.
    async fn send_reaction(
        &mut self,
        thread: &Thread,
        target_message_id: u64,
        emoji: &str,
    ) -> Result<Event, String> {
        use crate::reactions::{
            active_reaction_emoji, find_target_author, reaction_message, ReactionError,
        };

        let store = self.manager.store();
        let target_author = find_target_author(store, thread, &self.our_aci, target_message_id)
            .await
            .map_err(|e| e.to_string())?;
        let (wire_emoji, remove) = if emoji.is_empty() {
            let previous = active_reaction_emoji(store, thread, &self.our_aci, target_message_id)
                .await
                .ok_or_else(|| ReactionError::NoActiveReaction.to_string())?;
            (previous, true)
        } else {
            (emoji.to_string(), false)
        };

        let timestamp = now_millis();
        let message = reaction_message(
            target_author,
            target_message_id,
            wire_emoji.clone(),
            remove,
            timestamp,
        );
        self.send_data_message(thread, message, timestamp).await?;
        Ok(Event::Reaction {
            thread: thread.clone(),
            target_message_id,
            reactor_aci: self.our_aci.clone(),
            reactor_name: None,
            emoji: wire_emoji,
            remove,
            outgoing: true,
        })
    }

    /// Send a prepared `DataMessage` to a 1:1 or group thread.
    async fn send_data_message(
        &mut self,
        thread: &Thread,
        mut message: DataMessage,
        timestamp: u64,
    ) -> Result<(), String> {
        match from_thread(thread, &self.our_aci) {
            Ok(PresageThread::Contact(id)) => self
                .manager
                .send_message(id, message, timestamp)
                .await
                .map_err(|e| format!("{e:?}")),
            Ok(PresageThread::Group(key)) => {
                let revision = group_revision(self.manager.store(), key).await;
                message.group_v2 = Some(GroupContextV2 {
                    master_key: Some(key.to_vec()),
                    revision: Some(revision),
                    ..Default::default()
                });
                self.manager
                    .send_message_to_group(&key, message, timestamp)
                    .await
                    .map_err(|e| format!("{e:?}"))
            }
            Err(e) => Err(e.to_string()),
        }
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("our_aci", &self.our_aci)
            .finish()
    }
}

/// Handle to the running core: send commands, receive events.
pub struct SignalCore {
    /// Send commands to the core thread (non-blocking).
    pub commands: tokio::sync::mpsc::UnboundedSender<Command>,
    /// Events from the core (also drives repaints).
    pub events: mpsc::Receiver<Event>,
}

impl SignalCore {
    /// Spawn the core thread asynchronously; session load results arrive as
    /// [`Event`]s (`Linked`, `Unlinked`, or `Error`).
    pub fn spawn() -> Result<Self, String> {
        let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel();
        let (event_tx, event_rx) = mpsc::channel();

        std::thread::Builder::new()
            .name("blip-core".into())
            .stack_size(CORE_STACK_SIZE)
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("failed to build core runtime");
                runtime.block_on(async_main(command_rx, event_tx));
            })
            .map_err(|e| e.to_string())?;

        Ok(Self {
            commands: command_tx,
            events: event_rx,
        })
    }
}

async fn async_main(
    mut command_rx: tokio::sync::mpsc::UnboundedReceiver<Command>,
    event_tx: mpsc::Sender<Event>,
) {
    let mut session = match Session::load().await {
        Ok(s) => s,
        Err(SessionLoadError::Unlinked(reason)) => {
            let _ = event_tx.send(Event::Unlinked(reason));
            drain_until_shutdown(command_rx, &event_tx).await;
            return;
        }
        Err(SessionLoadError::Fatal(e)) => {
            let _ = event_tx.send(Event::Error(format!("session: {e}")));
            drain_until_shutdown(command_rx, &event_tx).await;
            return;
        }
    };

    let _ = event_tx.send(Event::Linked {
        aci: session.our_aci.clone(),
        phone: session.manager.registration_data().phone_number.to_string(),
    });

    // Chat list bootstrap: Note to Self + synced contacts + known groups.
    let chats = chat_list(&session.manager, &session.our_aci).await;
    let _ = event_tx.send(Event::Chats(chats.clone()));

    // History bootstrap: replay every stored message, oldest-first, so the
    // UI shows existing conversations instead of only new traffic.
    for chat in &chats {
        if let Some(contents) =
            stored_contents(session.manager.store(), &chat.thread, &session.our_aci).await
        {
            for content in contents {
                for event in normalize(
                    &content,
                    &session.our_aci,
                    session.manager.store(),
                    &session.data_dir,
                )
                .await
                {
                    let _ = event_tx.send(event);
                }
            }
        }
    }

    // The message stream has !Send futures: it must live on a LocalSet task.
    let stream_manager = session.manager.clone();
    let our_aci = session.our_aci.clone();
    let stream_data_dir = session.data_dir.clone();
    let stream_events = event_tx.clone();

    let local = tokio::task::LocalSet::new();
    // Hydrate Signal profile names for Signal Connections and group members
    // not saved in the address book, both at startup and whenever new contacts
    // or group updates arrive live. Cached permanently in SQLite once fetched.
    let hydrator = ProfileHydrator::new(
        session.manager.clone(),
        session.our_aci.clone(),
        event_tx.clone(),
    );
    hydrator.trigger(&local);

    let stream_hydrator = hydrator.clone();
    let stream_events_err = event_tx.clone();
    let command_task = local.spawn_local(async move {
        let store = stream_manager.store().clone();
        run_stream_loop(
            || {
                let mut manager = stream_manager.clone();
                async move {
                    manager
                        .receive_messages()
                        .await
                        .map_err(|e| format!("{e:?}"))
                }
            },
            RECONNECT_DELAY,
            usize::MAX,
            |received: Received| {
                let store = store.clone();
                let our_aci = our_aci.clone();
                let data_dir = stream_data_dir.clone();
                let event_tx = stream_events.clone();
                let hydrator = stream_hydrator.clone();
                async move {
                    match received {
                        Received::QueueEmpty => {
                            let _ = event_tx.send(Event::Synced);
                        }
                        Received::Contacts => {
                            let chats = chat_list_from_store(&store, &our_aci).await;
                            let _ = event_tx.send(Event::Chats(chats));
                            hydrator.trigger_current();
                        }
                        Received::Content(ref content) => {
                            // presage upserts groups before yielding content, so
                            // refreshing chats here surfaces new/renamed groups
                            // and membership updates before the message lands.
                            if content_has_group_context(content) {
                                let chats = chat_list_from_store(&store, &our_aci).await;
                                let _ = event_tx.send(Event::Chats(chats));
                                hydrator.trigger_current();
                            }
                            for event in normalize(content, &our_aci, &store, &data_dir).await {
                                let _ = event_tx.send(event);
                            }
                        }
                        Received::DecryptionError(ref e) => {
                            let _ = event_tx.send(Event::Error(format!("decryption: {e:?}")));
                        }
                    }
                }
            },
            move |err| {
                tracing_like_error(err);
                let _ = stream_events_err.send(Event::Reconnecting(err.to_string()));
            },
        )
        .await;
    });

    // Attachment downloads and CDN uploads run as spawned LocalSet tasks so a
    // slow media transfer never blocks text sends, reactions, read receipts, or
    // shutdown. Completed CDN uploads flow back into this loop so Signal
    // ratchet mutations (`send_data_message`) remain strictly serialized.
    let (upload_done_tx, mut upload_done_rx) =
        tokio::sync::mpsc::unbounded_channel::<UploadedAttachment>();
    let mut transfer_tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();

    // Process commands until ShutDown, on the same LocalSet.
    local
        .run_until(async {
            loop {
                tokio::select! {
                    biased;
                    maybe_cmd = command_rx.recv() => {
                        let Some(command) = maybe_cmd else {
                            break;
                        };
                        match command {
                            Command::SendText { thread, body } => {
                                match session.send_text(&thread, &body).await {
                                    Ok(sent_at) => {
                                        let message = match session.sent_message_event(&thread, sent_at).await {
                                            Some(message) => message,
                                            None => {
                                                tracing_like_error("send echo not found in store; emitting fallback");
                                                fallback_sent_message(&thread, sent_at, body, None)
                                            }
                                        };
                                        let _ = event_tx.send(Event::Message(message));
                                    }
                                    Err(e) => {
                                        let _ = event_tx.send(Event::SendFailed {
                                            thread,
                                            body,
                                            path: None,
                                            error: format!("send: {e}"),
                                        });
                                    }
                                }
                            }
                            Command::Link { .. } => {
                                let _ = event_tx.send(Event::Error(
                                    "already linked - unlink first".to_string(),
                                ));
                            }
                            Command::MarkRead { thread } => {
                                let store = session.manager.store();
                                match last_inbound_message_id(store, &thread, &session.our_aci).await {
                                    // Nothing new to acknowledge: stay quiet rather
                                    // than send a receipt for a message we never saw.
                                    None => {}
                                    Some(message_id) => {
                                        if let Err(e) = session.mark_read(&thread, message_id).await {
                                            let _ = event_tx.send(Event::Error(format!("mark read: {e}")));
                                        }
                                    }
                                }
                            }
                            Command::SendReaction {
                                thread,
                                target_message_id,
                                emoji,
                            } => match session
                                .send_reaction(&thread, target_message_id, &emoji)
                                .await
                            {
                                Ok(event) => {
                                    let _ = event_tx.send(event);
                                }
                                Err(e) => {
                                    let _ = event_tx.send(Event::ReactionFailed {
                                        thread,
                                        target_message_id,
                                        error: format!("send reaction: {e}"),
                                    });
                                }
                            },
                            Command::SendAttachment {
                                thread,
                                path,
                                caption,
                            } => {
                                // Validate the thread up front so invalid targets fail fast.
                                if let Err(e) = from_thread(&thread, &session.our_aci) {
                                    let _ = event_tx.send(Event::SendFailed {
                                        thread,
                                        body: caption.unwrap_or_default(),
                                        path: Some(path),
                                        error: format!("send attachment: {e}"),
                                    });
                                    continue;
                                }
                                transfer_tasks.retain(|handle| !handle.is_finished());
                                let manager = session.manager.clone();
                                let data_dir = session.data_dir.clone();
                                let tx = upload_done_tx.clone();
                                let events = event_tx.clone();
                                transfer_tasks.push(tokio::task::spawn_local(async move {
                                    match upload_attachment_for_send(&manager, &data_dir, &path).await {
                                        Ok((pointer, cached_path)) => {
                                            let _ = tx.send(UploadedAttachment {
                                                thread,
                                                path,
                                                caption,
                                                pointer,
                                                cached_path,
                                            });
                                        }
                                        Err(e) => {
                                            let _ = events.send(Event::SendFailed {
                                                thread,
                                                body: caption.unwrap_or_default(),
                                                path: Some(path),
                                                error: format!("send attachment: {e}"),
                                            });
                                        }
                                    }
                                }));
                            }
                            Command::DownloadAttachment {
                                thread,
                                message_id,
                                digest,
                            } => {
                                transfer_tasks.retain(|handle| !handle.is_finished());
                                let manager = session.manager.clone();
                                let our_aci = session.our_aci.clone();
                                let data_dir = session.data_dir.clone();
                                let events = event_tx.clone();
                                transfer_tasks.push(tokio::task::spawn_local(async move {
                                    match download_attachment_with(
                                        &manager,
                                        &our_aci,
                                        &data_dir,
                                        &thread,
                                        message_id,
                                        &digest,
                                    )
                                    .await
                                    {
                                        Ok(path) => {
                                            let _ = events.send(Event::AttachmentReady {
                                                thread,
                                                message_id,
                                                digest,
                                                path,
                                            });
                                        }
                                        Err(e) => {
                                            let _ = events.send(Event::AttachmentFailed {
                                                thread,
                                                message_id,
                                                digest,
                                                error: e,
                                            });
                                        }
                                    }
                                }));
                            }
                            Command::ShutDown => break,
                        }
                    }
                    Some(uploaded) = upload_done_rx.recv() => {
                        let UploadedAttachment {
                            thread,
                            path,
                            caption,
                            pointer,
                            cached_path,
                        } = uploaded;
                        let mut fallback_att = attachment_from_pointer(&pointer);
                        fallback_att.local_path = cached_path;
                        match session
                            .deliver_uploaded_attachment(&thread, pointer, caption.clone())
                            .await
                        {
                            Ok(sent_at) => {
                                let message = match session.sent_message_event(&thread, sent_at).await {
                                    Some(message) => message,
                                    None => {
                                        tracing_like_error(
                                            "attachment echo not found in store; emitting fallback",
                                        );
                                        fallback_sent_message(
                                            &thread,
                                            sent_at,
                                            caption.unwrap_or_default(),
                                            Some(fallback_att),
                                        )
                                    }
                                };
                                let _ = event_tx.send(Event::Message(message));
                            }
                            Err(e) => {
                                let _ = event_tx.send(Event::SendFailed {
                                    thread,
                                    body: caption.unwrap_or_default(),
                                    path: Some(path),
                                    error: format!("send attachment: {e}"),
                                });
                            }
                        }
                    }
                }
            }
        })
        .await;

    for task in transfer_tasks {
        task.abort();
    }
    command_task.abort();
    hydrator.abort();
}

/// Read, stage, upload to Signal CDN, and atomically commit an outgoing
/// attachment into the local cache. Runs concurrently on the core `LocalSet`.
async fn upload_attachment_for_send(
    manager: &Manager<SqliteStore, Registered>,
    data_dir: &Path,
    path: &Path,
) -> Result<(AttachmentPointer, Option<PathBuf>), String> {
    use crate::attachments::{read_for_upload, StagedCacheFile};

    let (spec, bytes) = read_for_upload(path).map_err(|e| e.to_string())?;
    // Stage the exact bytes we are about to upload before handing the buffer to
    // `upload_attachment`, avoiding both a 100 MiB RAM clone and any TOCTOU
    // mismatch if `path` changes on disk during upload.
    let cache_dir = crate::attachments::attachments_dir(data_dir);
    let staged_cache = match StagedCacheFile::write(&cache_dir, &bytes) {
        Ok(staged) => Some(staged),
        Err(e) => {
            tracing_like_error(&format!("staging sent attachment for cache: {e}"));
            None
        }
    };

    // Outer error: session/protocol failure. Inner: the CDN upload.
    let pointer = manager
        .upload_attachment(spec, bytes)
        .await
        .map_err(|e| format!("upload: {e:?}"))?
        .map_err(|e| format!("upload: {e}"))?;

    // Commit the staged upload bytes under the returned digest so the echo
    // renders locally. Best effort: a failure here costs a later download, not
    // the send.
    let cached_path = if let (Some(staged), Some(digest)) = (
        staged_cache,
        pointer.digest.as_deref().map(crate::messages::hex_digest),
    ) {
        match staged.commit(&digest) {
            Ok(committed) => Some(committed),
            Err(e) => {
                tracing_like_error(&format!("caching sent attachment: {e}"));
                None
            }
        }
    } else {
        None
    };

    Ok((pointer, cached_path))
}

/// Download and decrypt one stored attachment into the digest-keyed cache.
/// Runs concurrently on the core `LocalSet`.
async fn download_attachment_with(
    manager: &Manager<SqliteStore, Registered>,
    our_aci: &str,
    data_dir: &Path,
    thread: &Thread,
    message_id: u64,
    digest: &str,
) -> Result<PathBuf, String> {
    use crate::attachments::{find_pointer, is_cached, write_cached};

    let dir = crate::attachments::attachments_dir(data_dir);
    ensure_private_dir(&dir).map_err(|e| format!("attachment cache: {e}"))?;

    // Resolve the request to a real stored pointer first: the cache is named
    // by digest, but a request that names no message we hold is an error even
    // if the bytes happen to be cached.
    let pointer = find_pointer(manager.store(), thread, our_aci, message_id, digest)
        .await
        .map_err(|e| e.to_string())?;

    if let Some(path) = is_cached(&dir, digest) {
        return Ok(path);
    }

    // Downloads and decrypts, and verifies the SHA-256 digest against
    // `pointer.digest`, so the cached bytes are what the sender hashed.
    // The pointer carries the per-file encryption key, sourced from the store
    // at this moment and kept out of any persistence or log.
    let bytes = manager
        .get_attachment(&pointer)
        .await
        .map_err(|e| format!("attachment download: {e:?}"))?;
    write_cached(&dir, digest, &bytes).map_err(|e| e.to_string())
}

struct ProfileHydratorState {
    attempted: HashSet<(Aci, [u8; 32])>,
    running: bool,
    pending: bool,
    task: Option<tokio::task::JoinHandle<()>>,
}

/// Coalesced, deduplicated background Signal profile hydrator living on the
/// core thread's [`tokio::task::LocalSet`].
#[derive(Clone)]
struct ProfileHydrator {
    manager: Manager<SqliteStore, Registered>,
    our_aci: String,
    event_tx: mpsc::Sender<Event>,
    state: Rc<RefCell<ProfileHydratorState>>,
}

impl ProfileHydrator {
    fn new(
        manager: Manager<SqliteStore, Registered>,
        our_aci: String,
        event_tx: mpsc::Sender<Event>,
    ) -> Self {
        Self {
            manager,
            our_aci,
            event_tx,
            state: Rc::new(RefCell::new(ProfileHydratorState {
                attempted: HashSet::new(),
                running: false,
                pending: false,
                task: None,
            })),
        }
    }

    /// Schedule a hydration pass on `local` (used before `local.run_until`).
    fn trigger(&self, local: &tokio::task::LocalSet) {
        let mut state = self.state.borrow_mut();
        if state.running {
            state.pending = true;
            return;
        }
        state.running = true;
        let this = self.clone();
        state.task = Some(local.spawn_local(async move {
            this.run().await;
        }));
    }

    /// Schedule a hydration pass on the currently active `LocalSet`.
    fn trigger_current(&self) {
        let mut state = self.state.borrow_mut();
        if state.running {
            state.pending = true;
            return;
        }
        state.running = true;
        let this = self.clone();
        state.task = Some(tokio::task::spawn_local(async move {
            this.run().await;
        }));
    }

    fn abort(&self) {
        if let Some(task) = self.state.borrow_mut().task.take() {
            task.abort();
        }
    }

    async fn run(self) {
        let mut manager = self.manager.clone();
        loop {
            let uncached = uncached_profile_targets(manager.store(), &self.our_aci).await;
            let targets = {
                let mut state = self.state.borrow_mut();
                filter_unattempted_targets(uncached, &mut state.attempted)
            };

            if !targets.is_empty() {
                let mut resolved_any = false;
                for (aci, key) in targets {
                    if let Ok(profile) = manager.retrieve_profile_by_uuid(aci, key).await {
                        if profile_display_name(&profile).is_some() {
                            resolved_any = true;
                        }
                    }
                }
                if resolved_any {
                    let chats = chat_list_from_store(manager.store(), &self.our_aci).await;
                    let _ = self.event_tx.send(Event::Chats(chats));
                }
            }

            let mut state = self.state.borrow_mut();
            if state.pending {
                state.pending = false;
            } else {
                state.running = false;
                state.task = None;
                break;
            }
        }
    }
}

async fn drain_until_shutdown(
    mut command_rx: tokio::sync::mpsc::UnboundedReceiver<Command>,
    event_tx: &mpsc::Sender<Event>,
) {
    while let Some(command) = command_rx.recv().await {
        match command {
            Command::Link { .. } => {
                let _ = event_tx.send(Event::LinkFailed(
                    "in-app linking is not implemented yet; run `cargo run -p blip-core --example link`"
                        .to_string(),
                ));
            }
            Command::ShutDown => break,
            _ => {}
        }
    }
}

/// Minimal error logging until we add a tracing subscriber.
fn tracing_like_error(message: &str) {
    eprintln!("blip-core error: {message}");
}

/// Convert one presage `Content` into UI events.
///
/// A text message yields one [`Event::Message`]; a receipt yields one
/// [`Event::Status`] per message it acknowledges; anything else yields none.
async fn normalize<S: ContentsStore>(
    content: &presage::libsignal_service::content::Content,
    our_aci: &str,
    store: &S,
    data_dir: &Path,
) -> Vec<Event> {
    let mut events: Vec<Event> = receipt_statuses(content, our_aci)
        .into_iter()
        .map(|update| Event::Status {
            thread: update.thread,
            message_id: update.message_id,
            status: update.status,
        })
        .collect();

    let sender_aci = content.metadata.sender.service_id_string();
    let outgoing = sender_aci == our_aci;
    let sender_name = if outgoing {
        None
    } else {
        match display_name(store, &sender_aci).await {
            Some(name) => Some(name),
            // In a group, every inbound bubble/reaction needs a readable label
            // even when the member is not in our address book.
            None if content_has_group_context(content) => Some(short_aci(&sender_aci)),
            None => None,
        }
    };
    if let Some(mut message) = message_from_content(content, our_aci, sender_name.clone()) {
        let dir = crate::attachments::attachments_dir(data_dir);
        crate::attachments::fill_cached_paths(&mut message, &dir);
        events.push(Event::Message(message));
    }
    if let Some(update) = reaction_from_content(content, our_aci) {
        events.push(Event::Reaction {
            thread: update.thread,
            target_message_id: update.target_message_id,
            reactor_aci: update.reactor_aci,
            reactor_name: sender_name,
            emoji: update.emoji,
            remove: update.remove,
            outgoing: update.outgoing,
        });
    }
    events
}
