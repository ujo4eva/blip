use std::{env, fmt, fs, path::PathBuf, sync::mpsc};

use futures::{pin_mut, StreamExt};
use presage::libsignal_service::content::{Content, ContentBody};
use presage::libsignal_service::protocol::ServiceId;
use presage::libsignal_service::{configuration::SignalServers, content::GroupContextV2};
use presage::manager::Registered;
use presage::model::contacts::Contact;
use presage::model::identity::OnNewIdentity;
use presage::model::messages::Received;
use presage::proto::DataMessage;
use presage::store::{ContentExt, ContentsStore, Thread as PresageThread};
use presage::Manager;
use presage_store_sqlite::SqliteStore;

use crate::commands::Command;
use crate::events::Event;
use crate::model::{Chat, Message, Thread};

pub fn data_dir() -> PathBuf {
    let home = env::var("HOME").expect("HOME not set");
    PathBuf::from(home).join(".local/share/blip")
}

async fn open_store() -> Result<SqliteStore, String> {
    let dir = data_dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let db = dir.join("store.db3");
    let passphrase = env::var("BLIP_PASSPHRASE").ok();
    SqliteStore::open_with_passphrase(
        &db.to_string_lossy(),
        passphrase.as_deref(),
        OnNewIdentity::Trust,
    )
    .await
    .map_err(|e| e.to_string())
}

pub(crate) fn to_thread(thread: &PresageThread, our_aci: &str) -> Thread {
    match thread {
        PresageThread::Contact(id) => {
            let id = id.service_id_string();
            if id == our_aci {
                Thread::NoteToSelf
            } else {
                Thread::Contact(id)
            }
        }
        PresageThread::Group(key) => Thread::Group(*key),
    }
}

pub(crate) fn from_thread(thread: &Thread, our_aci: &str) -> PresageThread {
    match thread {
        Thread::Contact(id) => PresageThread::Contact(
            ServiceId::parse_from_service_id_string(id).expect("invalid service id"),
        ),
        Thread::Group(key) => PresageThread::Group(*key),
        Thread::NoteToSelf => PresageThread::Contact(
            ServiceId::parse_from_service_id_string(our_aci).expect("our ACI is valid"),
        ),
    }
}

/// Snapshot of all known chats: Note to Self, synced contacts, cached groups.
pub(crate) async fn chat_list(
    manager: &Manager<SqliteStore, Registered>,
    our_aci: &str,
) -> Vec<Chat> {
    let mut chats = vec![Chat {
        thread: Thread::NoteToSelf,
        title: "Note to Self".into(),
        is_group: false,
    }];

    let store = manager.store();
    if let Ok(iter) = store.contacts().await {
        for contact in iter.flatten() {
            let aci = ServiceId::Aci(contact.uuid.into()).service_id_string();
            if aci == our_aci {
                continue;
            }
            let title = if contact.name.is_empty() {
                contact
                    .phone_number
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| aci.clone())
            } else {
                contact.name
            };
            chats.push(Chat {
                thread: Thread::Contact(aci),
                title,
                is_group: false,
            });
        }
    }
    if let Ok(iter) = store.groups().await {
        for (key, group) in iter.flatten() {
            chats.push(Chat {
                thread: Thread::Group(key),
                title: if group.title.is_empty() {
                    "Unnamed group".into()
                } else {
                    group.title
                },
                is_group: true,
            });
        }
    }
    chats
}

/// Look for the most recent stored copy of a sent message in a thread.
async fn recent_message(
    manager: &Manager<SqliteStore, Registered>,
    thread: &Thread,
    body: &str,
    our_aci: &str,
) -> Option<Message> {
    let presage_thread = from_thread(thread, our_aci);
    let store = manager.store();
    let range = 0..u64::MAX;
    let iter = store
        .messages(&presage_thread, range)
        .await
        .ok()?;
    // collect then scan newest-first (the box dyn iterator isn't double-ended)
    let mut contents: Vec<_> = iter.flatten().collect();
    while let Some(content) = contents.pop() {
        let sent = content.timestamp();
        if let ContentBody::DataMessage(data) = &content.body {
            if data.body.as_deref() == Some(body) {
                return Some(Message {
                    thread: thread.clone(),
                    id: sent,
                    sender_aci: None,
                    sender_name: None,
                    body: body.to_string(),
                    outgoing: true,
                    sent_at: sent,
                });
            }
        }
    }
    None
}

struct Session {
    manager: Manager<SqliteStore, Registered>,
    our_aci: String,
}

impl Session {
    async fn load() -> Result<Self, String> {
        let store = open_store().await?;
        let manager = Manager::load_registered(store)
            .await
            .map_err(|e| format!("not linked yet: {e:?}"))?;
        let aci = manager.registration_data().service_ids.aci;
        Ok(Self { manager, our_aci: aci.to_string() })
    }

    /// Read back the message we just sent from the store, as a UI event.
    ///
    /// presage saves outgoing messages into the store (that's why Signal
    /// Desktop sees them), but it doesn't echo them on the message stream,
    /// so we emit the event ourselves.
    async fn last_sent_message(&self, thread: &Thread, body: &str) -> Option<Message> {
        let our_aci = self.our_aci.clone();
        let mut attempts = 0;
        loop {
            let recent = recent_message(&self.manager, thread, body, &our_aci).await;
            if let Some(message) = recent {
                return Some(message);
            }
            attempts += 1;
            if attempts > 3 {
                return None;
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }

    async fn send_text(&mut self, thread: &Thread, body: &str) -> Result<(), String> {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time went backwards")
            .as_millis() as u64;

        let mut message = DataMessage {
            body: Some(body.to_string()),
            ..Default::default()
        };
        message.timestamp = Some(timestamp);

        match from_thread(thread, &self.our_aci) {
            PresageThread::Contact(id) => {
                self.manager
                    .send_message(id, message, timestamp)
                    .await
                    .map_err(|e| format!("{e:?}"))?;
            }
            PresageThread::Group(key) => {
                message.group_v2 = Some(GroupContextV2 {
                    master_key: Some(key.to_vec()),
                    revision: Some(0),
                    ..Default::default()
                });
                self.manager
                    .send_message_to_group(&key, message, timestamp)
                    .await
                    .map_err(|e| format!("{e:?}"))?;
            }
        }
        Ok(())
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session").field("our_aci", &self.our_aci).finish()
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
    /// Spawn the core thread. Blocks until the session is loaded (or fails).
    pub fn spawn() -> Result<Self, String> {
        let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel();
        let (event_tx, event_rx) = mpsc::channel();

        // presage's protocol futures are very large: the default 2 MB spawned
        // thread stack overflows inside libsignal. 32 MB matches what other
        // presage-based clients need.
        std::thread::Builder::new()
            .name("blip-core".into())
            .stack_size(32 * 1024 * 1024)
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("failed to build core runtime");
                runtime.block_on(async_main(command_rx, event_tx));
            })
            .map_err(|e| e.to_string())?;

        Ok(Self { commands: command_tx, events: event_rx })
    }
}

async fn async_main(
    mut command_rx: tokio::sync::mpsc::UnboundedReceiver<Command>,
    event_tx: mpsc::Sender<Event>,
) {
    let mut session = match Session::load().await {
        Ok(s) => s,
        Err(e) => {
            let _ = event_tx.send(Event::Error(format!("session: {e}")));
            drain_until_shutdown(command_rx).await;
            return;
        }
    };

    let _ = event_tx.send(Event::Linked {
        aci: session.our_aci.clone(),
        phone: session
            .manager
            .registration_data()
            .phone_number
            .to_string(),
    });

    // Chat list bootstrap: Note to Self + synced contacts + known groups.
    let chats = chat_list(&session.manager, &session.our_aci).await;
    let _ = event_tx.send(Event::Chats(chats));

    // The message stream has !Send futures: it must live on a LocalSet task.
    let stream_manager = session.manager.clone();
    let our_aci = session.our_aci.clone();
    let stream_events = event_tx.clone();

    let local = tokio::task::LocalSet::new();
    let command_task = local.spawn_local(async move {
        loop {
            match receive_loop(stream_manager.clone(), our_aci.clone(), stream_events.clone())
                .await
            {
                Ok(()) => {
                    tracing_like_error("message stream ended; reconnecting in 5s");
                }
                Err(e) => {
                    tracing_like_error(&format!("receive error: {e}; reconnecting in 5s"));
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    });

    // Process commands until ShutDown, on the same LocalSet.
    local
        .run_until(async move {
            while let Some(command) = command_rx.recv().await {
                match command {
                    Command::SendText { thread, body } => {
                        if let Err(e) = session.send_text(&thread, &body).await {
                            let _ = event_tx.send(Event::Error(format!("send: {e}")));
                        } else if let Some(message) =
                            session.last_sent_message(&thread, &body).await
                        {
                            let _ = event_tx.send(Event::Message(message));
                        }
                    }
                    Command::Link { .. } => {
                        let _ = event_tx.send(Event::Error(
                            "already linked - unlink first".to_string(),
                        ));
                    }
                    Command::MarkRead { .. } => {}    // M3
                    Command::SendReaction { .. } => {} // M5
                    Command::SendAttachment { .. } => {} // M4
                    Command::ShutDown => break,
                }
            }
        })
        .await;

    command_task.abort();
}

async fn drain_until_shutdown(mut command_rx: tokio::sync::mpsc::UnboundedReceiver<Command>) {
    while let Some(command) = command_rx.recv().await {
        if matches!(command, Command::ShutDown) {
            break;
        }
    }
}

/// Minimal error logging until we add a tracing subscriber.
fn tracing_like_error(message: &str) {
    eprintln!("blip-core error: {message}");
}

async fn receive_loop(
    mut manager: Manager<SqliteStore, Registered>,
    our_aci: String,
    event_tx: mpsc::Sender<Event>,
) -> Result<(), String> {
    let messages = manager
        .receive_messages()
        .await
        .map_err(|e| format!("receive: {e:?}"))?;
    pin_mut!(messages);

    while let Some(received) = messages.next().await {
        match received {
            Received::QueueEmpty => {
                let _ = event_tx.send(Event::Synced);
            }
            Received::Contacts => {}
            Received::Content(ref content) => {
                if let Some(event) = normalize(content, &our_aci, &manager).await {
                    let _ = event_tx.send(event);
                }
            }
            Received::DecryptionError(ref e) => {
                let _ = event_tx.send(Event::Error(format!("decryption: {e:?}")));
            }
        }
    }
    Ok(())
}

/// Convert one presage Content into a blip event, if it carries a text message.
async fn normalize(
    content: &Content,
    our_aci: &str,
    manager: &Manager<SqliteStore, Registered>,
) -> Option<Event> {
    let thread = to_thread(&PresageThread::try_from(content).ok()?, our_aci);
    let sender_aci = content.metadata.sender.service_id_string();

    let body = match &content.body {
        // Direct message from someone else (or from us on another device).
        ContentBody::DataMessage(data) => data.body.clone()?,
        // Our own message, mirrored from the primary device.
        ContentBody::SynchronizeMessage(sync) => {
            let content = sync.content.as_ref()?;
            let presage::proto::sync_message::Content::Sent(sent) = content else {
                return None;
            };
            sent.message.as_ref()?.body.clone()?
        }
        _ => return None,
    };

    if body.is_empty() {
        return None;
    }

    let outgoing = sender_aci == our_aci;
    let sent_at = content.timestamp();
    let sender_name = if outgoing {
        None
    } else {
        contact_name(&sender_aci, manager).await
    };

    Some(Event::Message(Message {
        thread,
        id: sent_at,
        sender_aci: Some(sender_aci),
        sender_name,
        body,
        outgoing,
        sent_at,
    }))
}

async fn contact_name(aci: &str, manager: &Manager<SqliteStore, Registered>) -> Option<String> {
    let service_id = ServiceId::parse_from_service_id_string(aci)?;
    let contact: Option<Contact> = manager.store().contact_by_id(&service_id).await.ok()?;
    let contact = contact?;
    (!contact.name.is_empty()).then_some(contact.name)
}

#[allow(dead_code)]
fn unused_signal_servers() -> SignalServers {
    SignalServers::Production
}
