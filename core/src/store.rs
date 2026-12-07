//! Helpers over the presage store: thread mapping, history reads, and the
//! send-echo lookup.
//!
//! These are extracted from the core thread so they can be tested against a
//! real `SqliteStore` without a registered session (see `tests/store_roundtrip.rs`).
//! The chat-list snapshot lives in [`chat_list`].

use std::collections::HashMap;

use presage::libsignal_service::content::{Content, ContentBody};
use presage::libsignal_service::groups_v2::Role;
use presage::libsignal_service::protocol::ServiceId;
use presage::store::{ContentExt, ContentsStore, Thread as PresageThread};

pub use crate::core::chat_list;
pub use crate::messages::{content_attachments, content_body};
use crate::model::{Chat, GroupInfo, GroupMember, Message, MessageStatus, Thread};

/// Errors from mapping a [`Thread`] back to presage's representation.
#[derive(Debug, PartialEq, Eq)]
pub enum ThreadError {
    /// The thread was a contact with a malformed service-id string.
    InvalidServiceId(String),
    /// `Thread::NoteToSelf` was mapped without a session ACI.
    MissingAci,
}

impl std::fmt::Display for ThreadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThreadError::InvalidServiceId(id) => write!(f, "invalid service id: {id:?}"),
            ThreadError::MissingAci => write!(f, "note-to-self requires our ACI"),
        }
    }
}

impl std::error::Error for ThreadError {}

/// Map a presage thread to the UI's representation, collapsing our own ACI
/// into [`Thread::NoteToSelf`].
pub fn to_thread(thread: &PresageThread, our_aci: &str) -> Thread {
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

/// Map a UI thread back to presage's representation.
///
/// Returns an error instead of panicking: an empty or malformed ACI used to
/// be an `expect()` that silently killed the core thread (regression-tested
/// in `tests/regression.rs::from_thread_*`).
pub fn from_thread(thread: &Thread, our_aci: &str) -> Result<PresageThread, ThreadError> {
    match thread {
        Thread::Contact(id) => {
            let service_id = ServiceId::parse_from_service_id_string(id)
                .ok_or_else(|| ThreadError::InvalidServiceId(id.clone()))?;
            Ok(PresageThread::Contact(service_id))
        }
        Thread::Group(key) => Ok(PresageThread::Group(*key)),
        Thread::NoteToSelf => {
            if our_aci.is_empty() {
                return Err(ThreadError::MissingAci);
            }
            Ok(PresageThread::Contact(
                ServiceId::parse_from_service_id_string(our_aci)
                    .ok_or_else(|| ThreadError::InvalidServiceId(our_aci.to_string()))?,
            ))
        }
    }
}

/// All stored messages in a thread, oldest-first.
///
/// An **unbounded** range is essential: `0..u64::MAX` binds as `ts < -1` in
/// SQLite (i64) and matches nothing — that silently broke the send echo
/// (regression-tested in `tests/store_roundtrip.rs`).
pub async fn stored_contents<S: ContentsStore>(
    store: &S,
    thread: &Thread,
    our_aci: &str,
) -> Option<Vec<Content>> {
    let presage_thread = from_thread(thread, our_aci).ok()?;
    let range = (
        std::ops::Bound::<u64>::Unbounded,
        std::ops::Bound::<u64>::Unbounded,
    );
    let iter = store.messages(&presage_thread, range).await.ok()?;
    // presage yields newest-first (ORDER BY ts DESC)
    let mut contents: Vec<Content> = iter.flatten().collect();
    contents.reverse();
    Some(contents)
}

/// The newest message in a thread that *they* sent us — the one a read
/// receipt must refer to.
///
/// A read receipt acknowledges one message id, and Signal clients acknowledge
/// the last one they displayed. Returns `None` when there is nothing to
/// acknowledge (we last spoke, or the thread is empty), so the UI does not
/// send a pointless receipt.
pub async fn last_inbound_message_id<S: ContentsStore>(
    store: &S,
    thread: &Thread,
    our_aci: &str,
) -> Option<u64> {
    let contents = stored_contents(store, thread, our_aci).await?;
    contents
        .iter()
        // Our own sends are stored with our ACI as sender (and mirrored to
        // self as a sync message), so anything else came from them.
        .filter(|content| content.metadata.sender.service_id_string() != our_aci)
        .map(|content| content.timestamp())
        .max()
}

/// Look up a message we just sent by its timestamp.
///
/// The timestamp is deterministic (computed before sending), which replaces
/// the old text-body string-match heuristic that could misattribute echoes.
/// Both shapes are accepted: our own `DataMessage` (what presage stores when
/// we send) and a `SynchronizeMessage::Sent` mirrored by another of our devices.
pub async fn sent_message<S: ContentsStore>(
    store: &S,
    thread: &Thread,
    sent_at: u64,
    our_aci: &str,
) -> Option<Message> {
    let contents = stored_contents(store, thread, our_aci).await?;
    let content = contents
        .iter()
        .find(|content| content.timestamp() == sent_at)?;
    let body = content_body(content).unwrap_or_default();
    Some(Message {
        thread: thread.clone(),
        id: sent_at,
        sender_aci: None,
        sender_name: None,
        body,
        outgoing: true,
        status: Some(MessageStatus::Sent),
        sent_at,
        attachments: content_attachments(content),
        reactions: Vec::new(),
    })
}

/// Short readable label for an ACI when no contact name or phone number is
/// available (e.g. a group member not in our address book).
pub fn short_aci(aci: &str) -> String {
    aci.chars().take(8).collect()
}

/// Whether `content` carries a Signal GroupV2 context (direct or mirrored).
pub fn content_has_group_context(content: &Content) -> bool {
    match &content.body {
        ContentBody::DataMessage(data) => data.group_v2.is_some(),
        ContentBody::SynchronizeMessage(sync) => matches!(
            sync.content.as_ref(),
            Some(presage::proto::sync_message::Content::Sent(sent))
                if sent.message.as_ref().is_some_and(|m| m.group_v2.is_some())
        ),
        _ => false,
    }
}

/// Resolve a contact's display label from the store: contact name first, then
/// phone number, or `None` when unknown.
pub async fn display_name<S: ContentsStore>(store: &S, aci: &str) -> Option<String> {
    let service_id = ServiceId::parse_from_service_id_string(aci)?;
    let contact = store.contact_by_id(&service_id).await.ok()??;
    if !contact.name.is_empty() {
        Some(contact.name)
    } else {
        contact.phone_number.map(|p| p.to_string())
    }
}

/// The locally stored revision for a group, or `0` if not yet cached.
pub async fn group_revision<S: ContentsStore>(store: &S, key: [u8; 32]) -> u32 {
    store
        .group(key)
        .await
        .ok()
        .flatten()
        .map_or(0, |group| group.revision)
}

/// Build the UI chat list directly from a [`ContentsStore`]: Note to Self,
/// synced contacts, and cached groups with resolved [`GroupInfo`] rosters.
pub async fn chat_list_from_store<S: ContentsStore>(store: &S, our_aci: &str) -> Vec<Chat> {
    let mut chats = vec![Chat {
        thread: Thread::NoteToSelf,
        title: "Note to Self".into(),
        is_group: false,
        group: None,
    }];

    // Index contact names once so group member rosters don't re-query SQLite
    // for every member of every group.
    let mut known_names: HashMap<String, String> = HashMap::new();
    if let Ok(iter) = store.contacts().await {
        for contact in iter.flatten() {
            let aci = ServiceId::Aci(contact.uuid.into()).service_id_string();
            let title = if !contact.name.is_empty() {
                contact.name
            } else {
                contact
                    .phone_number
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| aci.clone())
            };
            known_names.insert(aci.clone(), title.clone());
            if aci == our_aci {
                continue;
            }
            chats.push(Chat {
                thread: Thread::Contact(aci),
                title,
                is_group: false,
                group: None,
            });
        }
    }

    if let Ok(iter) = store.groups().await {
        for (key, group) in iter.flatten() {
            let mut members: Vec<GroupMember> = group
                .members
                .into_iter()
                .map(|member| {
                    let aci = ServiceId::Aci(member.aci).service_id_string();
                    let is_self = aci == our_aci;
                    let name = if is_self {
                        "You".to_string()
                    } else {
                        known_names
                            .get(&aci)
                            .cloned()
                            .unwrap_or_else(|| short_aci(&aci))
                    };
                    GroupMember {
                        aci,
                        name,
                        is_admin: member.role == Role::Administrator,
                        is_self,
                    }
                })
                .collect();
            members.sort_by(|a, b| {
                b.is_self
                    .cmp(&a.is_self)
                    .then_with(|| b.is_admin.cmp(&a.is_admin))
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });

            let description = group
                .description
                .map(|d| d.trim().to_string())
                .filter(|d| !d.is_empty());

            chats.push(Chat {
                thread: Thread::Group(key),
                title: if group.title.is_empty() {
                    "Unnamed group".into()
                } else {
                    group.title
                },
                is_group: true,
                group: Some(GroupInfo {
                    description,
                    members,
                    pending_count: group.pending_members.len(),
                }),
            });
        }
    }
    chats
}
