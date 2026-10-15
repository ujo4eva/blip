use crate::model::{Chat, Message, MessageStatus, Thread};

/// Events flowing from the Signal core to the UI.
#[derive(Debug)]
pub enum Event {
    /// A (re)link completed; the account is registered.
    Linked {
        aci: String,
        phone: String,
    },
    LinkFailed(String),
    /// Chat list snapshot (bootstrap + contact sync).
    Chats(Vec<Chat>),
    /// A message was received, sent, or mirrored from another device.
    Message(Message),
    /// Delivery/read state changed for one of our outgoing messages.
    Status {
        thread: Thread,
        message_id: u64,
        status: MessageStatus,
    },
    /// Initial sync of the queue drained; safe to send now.
    Synced,
    /// A linkable QR code is available during provisioning.
    QrCode {
        url: String,
    },
    Error(String),
}
