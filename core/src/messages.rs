//! Normalization of presage `Content` into the UI's `Message` model.
//!
//! [`message_from_content`] is pure (no store access) so it can be tested
//! with fixtures; the impure parts (contact-name resolution) stay in the
//! core thread and are passed in as `sender_name`.

use presage::libsignal_service::content::{Content, ContentBody};
use presage::store::{ContentExt, Thread as PresageThread};

use crate::model::Message;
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

/// Convert one presage `Content` into a blip `Message`, if it carries a text
/// message. Pure: store lookups are the caller's job.
pub fn message_from_content(
    content: &Content,
    our_aci: &str,
    sender_name: Option<String>,
) -> Option<Message> {
    let thread = to_thread(&PresageThread::try_from(content).ok()?, our_aci);
    let sender_aci = content.metadata.sender.service_id_string();

    let body = content_body(content)?;
    if body.is_empty() {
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
    })
}
