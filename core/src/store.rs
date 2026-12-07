//! Helpers over the presage store: thread mapping, history reads, and the
//! send-echo lookup.
//!
//! These are extracted from the core thread so they can be tested against a
//! real `SqliteStore` without a registered session (see `tests/store_roundtrip.rs`).
//! The chat-list snapshot lives in [`chat_list`].

use presage::libsignal_service::content::Content;
use presage::libsignal_service::protocol::ServiceId;
use presage::store::{ContentExt, ContentsStore, Thread as PresageThread};

pub use crate::core::chat_list;
pub use crate::messages::{content_attachments, content_body};
use crate::model::{Message, MessageStatus, Thread};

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
