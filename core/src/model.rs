use std::fmt;
use std::path::PathBuf;

/// A Signal conversation: 1:1 with a contact, or a group.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Thread {
    /// 1:1 chat with a contact, identified by their ACI service-id string.
    Contact(String),
    /// Group chat, identified by its 32-byte master key.
    Group([u8; 32]),
    /// Note to Self (a 1:1 chat with our own ACI).
    NoteToSelf,
}

impl fmt::Display for Thread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Thread::Contact(id) => write!(f, "contact:{id}"),
            Thread::Group(key) => write!(f, "group:{:x?}", &key[..4]),
            Thread::NoteToSelf => write!(f, "note-to-self"),
        }
    }
}

/// One participant in a Signal group, with display name resolved in `core`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMember {
    pub aci: String,
    pub name: String,
    pub is_admin: bool,
    pub is_self: bool,
}

/// Group metadata surfaced to the UI for group threads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInfo {
    pub description: Option<String>,
    pub members: Vec<GroupMember>,
    pub pending_count: usize,
}

/// A chat as shown in the UI list, with display metadata resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chat {
    pub thread: Thread,
    pub title: String,
    pub is_group: bool,
    pub group: Option<GroupInfo>,
}

/// A message, normalized across inbound / outbound / sync paths.
#[derive(Debug, Clone)]
pub struct Message {
    pub thread: Thread,
    pub id: u64,
    pub sender_aci: Option<String>,
    pub sender_name: Option<String>,
    pub body: String,
    pub outgoing: bool,
    /// Delivery state for outgoing messages; `None` for inbound ones and for
    /// outgoing messages we have not confirmed yet.
    pub status: Option<MessageStatus>,
    pub sent_at: u64,
    /// Attachments on this message, in protocol order. An attachment-only
    /// message has an empty `body` but is not empty.
    pub attachments: Vec<Attachment>,
    /// Active emoji reactions on this message, at most one per reactor.
    pub reactions: Vec<Reaction>,
}

/// One emoji reaction placed on a message by a single participant.
///
/// Signal allows at most one active reaction per reactor per message:
/// reacting with a new emoji replaces the previous one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reaction {
    pub emoji: String,
    pub reactor_aci: String,
    pub reactor_name: Option<String>,
    pub outgoing: bool,
}

/// One attachment on a message, as described by the protocol pointer.
///
/// This never carries the attachment's symmetric encryption `key`: that is
/// per-file secret material from the `AttachmentPointer` and must not be
/// persisted or logged. It is read from the pointer only at download time.
#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    pub content_type: String,
    pub file_name: Option<String>,
    pub size: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub caption: Option<String>,
    /// Hex SHA-256 of the ciphertext, as sent. Doubles as our cache key.
    pub digest: Option<String>,
    /// Present once the bytes are on local disk.
    pub local_path: Option<PathBuf>,
    pub flags: u32,
}

/// A message status indicator for outgoing messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MessageStatus {
    Sent,
    Delivered,
    Read,
}

impl MessageStatus {
    /// Glyph shown next to an outgoing message. `Delivered` and `Read` share
    /// a glyph; the UI tells them apart by colour, the way Signal does.
    pub fn glyph(self) -> &'static str {
        match self {
            MessageStatus::Sent => "✓",
            MessageStatus::Delivered => "✓✓",
            MessageStatus::Read => "✓✓",
        }
    }

    /// Keep the furthest state reached: receipts can arrive out of order (a
    /// read receipt from another of our devices before the peer's delivery
    /// receipt), and a message must never appear to go backwards.
    pub fn merge(self, other: MessageStatus) -> MessageStatus {
        self.max(other)
    }
}
