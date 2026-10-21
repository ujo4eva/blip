use crate::model::Thread;
use std::path::PathBuf;

/// Commands flowing from the UI to the Signal core.
#[derive(Debug)]
pub enum Command {
    /// Begin provisioning: emits [crate::Event::QrCode], then Linked or LinkFailed.
    Link {
        device_name: String,
    },
    /// Send a text message to a thread.
    SendText {
        thread: Thread,
        body: String,
    },
    /// Send an attachment (image/file) with optional caption.
    SendAttachment {
        thread: Thread,
        path: PathBuf,
        caption: Option<String>,
    },
    /// Download the bytes of a previously received attachment.
    ///
    /// Keyed on the (thread, message, digest) triple rather than an index so
    /// a redraw or re-bootstrap cannot resolve the wrong one.
    DownloadAttachment {
        thread: Thread,
        message_id: u64,
        /// Hex SHA-256 of the ciphertext, as shown on the message.
        digest: String,
    },
    /// React to a message (empty emoji = remove).
    SendReaction {
        thread: Thread,
        target_message_id: u64,
        emoji: String,
    },
    /// Mark a thread as read (sends read receipts + syncs the phone).
    MarkRead {
        thread: Thread,
    },
    ShutDown,
}
