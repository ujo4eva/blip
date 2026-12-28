//! Normalization of presage `Content` into the UI's `Message` model.
//!
//! [`message_from_content`] is pure (no store access) so it can be tested
//! with fixtures; the impure parts (contact-name resolution) stay in the
//! core thread and are passed in as `sender_name`.

use presage::libsignal_service::content::{AttachmentPointer, Content, ContentBody};
use presage::store::{ContentExt, Thread as PresageThread};

use crate::model::{Attachment, Message, MessageStatus, Thread};
use crate::store::to_thread;

/// The text body of a `Content`, if it carries a message at all.
///
/// Returns the body even when empty: callers decide what an empty body means.
pub fn content_body(content: &Content) -> Option<String> {
    match &content.body {
        // Direct message from someone else (or from us on another device).
        ContentBody::DataMessage(data) => data.body.clone(),
        // Our own message, mirrored from the primary device.
        ContentBody::SynchronizeMessage(sync) => {
            let presage::proto::sync_message::Content::Sent(sent) = sync.content.as_ref()? else {
                return None;
            };
            sent.message.as_ref()?.body.clone()
        }
        _ => None,
    }
}

/// The attachments of a `Content`, in protocol order.
///
/// Returned even when the message body is empty: an empty `body` alongside a
/// non-empty result is an attachment-only message, not a text message.
/// Mirrored sends are covered the same way as text is: our primary device
/// sends a `SynchronizeMessage::Sent` whose inner `DataMessage` carries the
/// pointers. `Sent.attachments` (a second, older shape) is not modeled;
/// nothing we have seen in the pinned store uses it.
pub fn content_attachments(content: &Content) -> Vec<Attachment> {
    content_pointers(content)
        .iter()
        .map(attachment_from_pointer)
        .collect()
}

/// The raw protocol pointers on a message, in protocol order.
///
/// Unlike [`content_attachments`], these still carry the per-file encryption
/// `key`: they are handed to `get_attachment` at download time and must
/// never be persisted into anything long-lived or logged.
pub fn content_pointers(content: &Content) -> Vec<AttachmentPointer> {
    match &content.body {
        ContentBody::DataMessage(data) => data.attachments.clone(),
        ContentBody::SynchronizeMessage(sync) => match sync.content.as_ref() {
            Some(presage::proto::sync_message::Content::Sent(sent)) => sent
                .message
                .as_ref()
                .map_or_else(Vec::new, |message| message.attachments.clone()),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Hex-encode a digest: the cache filename and UI-facing form.
pub fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn attachment_from_pointer(pointer: &AttachmentPointer) -> Attachment {
    Attachment {
        content_type: pointer.content_type.clone().unwrap_or_default(),
        file_name: pointer.file_name.clone(),
        size: pointer.size,
        width: pointer.width,
        height: pointer.height,
        caption: pointer.caption.clone(),
        // Hex is stable to persist, log, and share with the UI; the raw
        // bytes stay inside the pointer.
        digest: pointer.digest.as_ref().map(|bytes| hex_digest(bytes)),
        local_path: None,
        flags: pointer.flags.unwrap_or_default(),
    }
}

/// Resolve the UI thread for a presage `Content`.
///
/// `presage::Manager::send_message` saves our outgoing 1:1 `DataMessage`s under
/// `Thread::Contact(recipient)` via `override_thread`, while
/// `PresageThread::try_from` falls through to `metadata.sender` (our ACI).
/// Without resolving outgoing 1:1 `DataMessage`s from `metadata.destination`,
/// every 1:1 message or reaction sent from blip replays into Note to Self
/// after a restart.
pub fn content_thread(content: &Content, our_aci: &str) -> Option<Thread> {
    let outgoing = content.metadata.sender.service_id_string() == our_aci;
    let presage_thread = match PresageThread::try_from(content).ok()? {
        PresageThread::Contact(_)
            if outgoing && matches!(content.body, ContentBody::DataMessage(_)) =>
        {
            PresageThread::Contact(content.metadata.destination)
        }
        other => other,
    };
    Some(to_thread(&presage_thread, our_aci))
}

/// Convert one presage `Content` into a blip `Message`, if it carries a
/// message we render. Pure: store lookups are the caller's job.
pub fn message_from_content(
    content: &Content,
    our_aci: &str,
    sender_name: Option<String>,
) -> Option<Message> {
    let sender_aci = content.metadata.sender.service_id_string();
    let outgoing = sender_aci == our_aci;
    let thread = content_thread(content, our_aci)?;

    let body = content_body(content).unwrap_or_default();
    let attachment_list = content_attachments(content);
    // The gate that makes photos visible: without it, an attachment message
    // (whose body is empty or absent) used to be dropped entirely.
    if body.is_empty() && attachment_list.is_empty() {
        return None;
    }

    let sent_at = content.timestamp();

    Some(Message {
        thread,
        id: sent_at,
        sender_aci: Some(sender_aci),
        sender_name,
        body,
        outgoing,
        status: outgoing.then_some(MessageStatus::Sent),
        sent_at,
        attachments: attachment_list,
        reactions: Vec::new(),
    })
}
