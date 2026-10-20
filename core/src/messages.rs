//! Normalization of presage `Content` into the UI's `Message` model.
//!
//! [`message_from_content`] is pure (no store access) so it can be tested
//! with fixtures; the impure parts (contact-name resolution) stay in the
//! core thread and are passed in as `sender_name`.

use presage::libsignal_service::content::{AttachmentPointer, Content, ContentBody};
use presage::store::{ContentExt, Thread as PresageThread};

use crate::model::{Attachment, Message};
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
    match &content.body {
        ContentBody::DataMessage(data) => attachments(&data.attachments),
        ContentBody::SynchronizeMessage(sync) => match sync.content.as_ref() {
            Some(presage::proto::sync_message::Content::Sent(sent)) => sent
                .message
                .as_ref()
                .map_or_else(Vec::new, |message| attachments(&message.attachments)),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

fn attachments(pointers: &[AttachmentPointer]) -> Vec<Attachment> {
    pointers
        .iter()
        .map(|pointer| Attachment {
            content_type: pointer.content_type.clone().unwrap_or_default(),
            file_name: pointer.file_name.clone(),
            size: pointer.size,
            width: pointer.width,
            height: pointer.height,
            caption: pointer.caption.clone(),
            // The pointer digest is raw bytes; hex is stable to persist and log.
            digest: pointer
                .digest
                .as_ref()
                .map(|digest| digest.iter().map(|b| format!("{b:02x}")).collect()),
            local_path: None,
            flags: pointer.flags.unwrap_or_default(),
        })
        .collect()
}

/// Convert one presage `Content` into a blip `Message`, if it carries a
/// message we render. Pure: store lookups are the caller's job.
pub fn message_from_content(
    content: &Content,
    our_aci: &str,
    sender_name: Option<String>,
) -> Option<Message> {
    let thread = to_thread(&PresageThread::try_from(content).ok()?, our_aci);
    let sender_aci = content.metadata.sender.service_id_string();

    let body = content_body(content).unwrap_or_default();
    let attachment_list = content_attachments(content);
    // The gate that makes photos visible: without it, an attachment message
    // (whose body is empty or absent) used to be dropped entirely.
    if body.is_empty() && attachment_list.is_empty() {
        return None;
    }

    let outgoing = sender_aci == our_aci;
    let sent_at = content.timestamp();

    Some(Message {
        thread,
        id: sent_at,
        sender_aci: Some(sender_aci),
        sender_name,
        body,
        outgoing,
        status: None,
        sent_at,
        attachments: attachment_list,
    })
}
