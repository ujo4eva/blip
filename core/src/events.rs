use crate::model::{Chat, Message, MessageStatus, Thread};
use std::path::PathBuf;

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
    /// A reaction was added, replaced, or removed on a message.
    Reaction {
        thread: Thread,
        target_message_id: u64,
        reactor_aci: String,
        reactor_name: Option<String>,
        emoji: String,
        remove: bool,
        outgoing: bool,
    },
    /// Initial sync of the queue drained; safe to send now.
    Synced,
    /// The bytes of a requested attachment are on disk.
    AttachmentReady {
        thread: Thread,
        message_id: u64,
        /// Hex SHA-256 of the ciphertext, as requested.
        digest: String,
        /// Where the plaintext now lives in the cache.
        path: PathBuf,
    },
    /// A requested attachment failed to download/decrypt/verify, keyed so the
    /// UI can re-enable only the button that was clicked.
    AttachmentFailed {
        thread: Thread,
        message_id: u64,
        /// Hex SHA-256 of the ciphertext, as requested.
        digest: String,
        error: String,
    },
    /// A linkable QR code is available during provisioning.
    QrCode {
        url: String,
    },
    Error(String),
}
