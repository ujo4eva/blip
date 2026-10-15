use std::fmt;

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

/// A chat as shown in the UI list, with display metadata resolved.
#[derive(Debug, Clone)]
pub struct Chat {
    pub thread: Thread,
    pub title: String,
    pub is_group: bool,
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
