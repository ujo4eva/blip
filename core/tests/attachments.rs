//! Attachment normalization (M4 step 1).
//!
//! Before this milestone an inbound photo dropped on the floor: its body was
//! empty or absent, and `message_from_content` gated on a non-empty body, so
//! the message never reached the transcript. These fixtures pin the new gate —
//! *"body non-empty or attachments non-empty"* — and the pointer mapping.

mod common;

use blip_core::model::Thread;
use blip_core::{message_from_content, sent_message, stored_contents};
use presage::libsignal_service::content::ContentBody;
use presage::store::{ContentExt, ContentsStore};

use common::{
    attachment_pointer, data_message_attachments, presage_thread, sync_sent_attachments, TempStore,
    OUR_ACI, PEER_ACI,
};

/// The hex digest the fixture pointers carry: `vec![7u8; 32]`.
fn fixture_digest() -> String {
    "07".repeat(32)
}

/// An inbound photo with no text is a real message, not noise.
#[test]
fn attachment_only_inbound_message_normalizes() {
    let pointer = attachment_pointer("sunset.jpg", "image/jpeg", 123_456);
    let content = data_message_attachments(PEER_ACI, OUR_ACI, 1_700_000_000_000, "", vec![pointer]);

    let message = message_from_content(&content, OUR_ACI, Some("Peer".into()))
        .expect("attachment-only message is visible");

    assert_eq!(message.body, "");
    assert!(!message.outgoing);
    assert_eq!(message.attachments.len(), 1);
    let attachment = &message.attachments[0];
    assert_eq!(attachment.content_type, "image/jpeg");
    assert_eq!(attachment.file_name.as_deref(), Some("sunset.jpg"));
    assert_eq!(attachment.size, Some(123_456));
    assert_eq!(
        attachment.digest.as_deref(),
        Some(fixture_digest().as_str())
    );
    assert_eq!(attachment.caption, None);
    assert_eq!(attachment.flags, 0);
    assert_eq!(
        attachment.local_path, None,
        "nothing populates local_path until the download step"
    );
}

/// A caption is carried in the body: the attachment rides along.
#[test]
fn captioned_attachment_keeps_body_and_pointer() {
    let pointer = attachment_pointer("notes.pdf", "application/pdf", 9_999);
    let content = data_message_attachments(
        PEER_ACI,
        OUR_ACI,
        1_700_000_000_001,
        "here you go",
        vec![pointer],
    );

    let message = message_from_content(&content, OUR_ACI, None).expect("captioned message");
    assert_eq!(message.body, "here you go");
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(message.attachments[0].caption, None);
}

/// The old gate stays strict for text: whitespace-only bodies with no
/// attachments still normalize (regression.rs covers the exact opposite
/// directions; this guards the combined condition).
#[test]
fn blank_body_without_attachments_is_still_a_message() {
    let content = data_message_attachments(PEER_ACI, OUR_ACI, 1_700_000_000_002, "  ", Vec::new());
    assert!(message_from_content(&content, OUR_ACI, None).is_some());
}

/// A mirrored photo sent from the phone: the pointers live on the inner
/// `DataMessage` of the `SynchronizeMessage::Sent`, not in a separate field.
#[test]
fn mirrored_sent_attachments_normalize_outgoing() {
    let pointer = attachment_pointer("beach.jpg", "image/jpeg", 500_000);
    let content = sync_sent_attachments(OUR_ACI, 1_700_000_000_003, "from my phone", vec![pointer]);

    let message =
        message_from_content(&content, OUR_ACI, None).expect("mirrored attachment message");
    assert!(message.outgoing);
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(
        message.attachments[0].digest.as_deref(),
        Some(fixture_digest().as_str())
    );
}

/// Non-message bodies carry no attachments, so a receipt never grows one.
#[test]
fn non_message_bodies_have_no_attachments() {
    use blip_core::content_attachments;
    use common::receipt;

    let content = receipt(PEER_ACI, 0, &[42]);
    assert!(content_attachments(&content).is_empty());
}

/// A file adaptation of the send-echo lookup: the pointer survives a store
/// replay, so lazy download works for old messages too. Verifies by
/// construction that the presage store persists the whole `ContentBody`
/// proto (M4 spec, risk 2).
#[tokio::test]
async fn attachment_pointers_survive_a_store_roundtrip() {
    // The `TempStore` must stay alive: it owns the temp directory with the db.
    let temp = TempStore::open().await;
    let store = &temp.store;
    let thread = presage_thread(PEER_ACI);
    let ui_thread = Thread::Contact(PEER_ACI.into());
    let sent_at = 1_700_000_000_004;

    let pointer = attachment_pointer("report.pdf", "application/pdf", 4096);
    store
        .save_message(
            &thread,
            data_message_attachments(PEER_ACI, OUR_ACI, sent_at, "", vec![pointer]),
        )
        .await
        .expect("save");

    let contents = stored_contents(store, &ui_thread, OUR_ACI)
        .await
        .expect("read back");
    assert_eq!(contents.len(), 1, "attachment-only message was stored");
    assert_eq!(contents[0].timestamp(), sent_at);
    // And the raw store has the pointer too: normalization could not have
    // dropped it, the bytes were persisted. A stripped pointer would make old
    // attachments un-downloadable (M4 spec, risk 2).
    let replayed = match &contents[0].body {
        ContentBody::DataMessage(data) => data,
        other => panic!("expected a data message, got {other:?}"),
    };
    let raw_pointer = replayed
        .attachments
        .first()
        .expect("pointer survived the roundtrip");
    assert_eq!(raw_pointer.size, Some(4096));
    assert_eq!(raw_pointer.content_type.as_deref(), Some("application/pdf"));

    // And the normalized view of that history has the attachment, not nothing.
    let message =
        message_from_content(&contents[0], OUR_ACI, None).expect("replayed message normalizes");
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(
        message.attachments[0].digest.as_deref(),
        Some(fixture_digest().as_str())
    );

    // The echo lookup shares the same recovery: an outgoing attachment sent
    // by us comes back with its pointer, per the send-echo reuse decision.
    store
        .save_message(
            &thread,
            sync_sent_attachments(
                OUR_ACI,
                sent_at + 1,
                "",
                vec![attachment_pointer("mine.png", "image/png", 8)],
            ),
        )
        .await
        .expect("save sent");
    let echo = sent_message(store, &ui_thread, sent_at + 1, OUR_ACI)
        .await
        .expect("echo found");
    assert_eq!(echo.attachments.len(), 1);
    assert_eq!(echo.attachments[0].content_type, "image/png");
}
