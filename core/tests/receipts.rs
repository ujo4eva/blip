//! Receipts: the delivery/read ladder (M3).
//!
//! Two halves, both pinned here:
//!   - reading them: a `ReceiptMessage` from the peer (or from another of our
//!     devices) moves our outgoing messages forward
//!   - writing them: the body blip sends when a chat is read, whose wire shape
//!     would otherwise only be discoverable by texting a phone

mod common;

use blip_core::model::Thread;
use blip_core::reactions::reaction_message;
use blip_core::{last_inbound_message_id, read_receipt_body, receipt_statuses, MessageStatus};
use presage::libsignal_service::content::{Content, ContentBody, ReceiptMessage};
use presage::libsignal_service::protocol::ServiceId;
use presage::proto::receipt_message;
use presage::store::ContentsStore;

use common::{
    aci, attachment_pointer, data_message, data_message_attachments, metadata, presage_thread,
    receipt, sync_sent, typing, TempStore, OUR_ACI, PEER_ACI,
};

#[test]
fn a_read_receipt_body_acknowledges_exactly_one_message() {
    let ContentBody::ReceiptMessage(ReceiptMessage { r#type, timestamp }) =
        read_receipt_body(1_700_000_000_000)
    else {
        panic!("a read receipt is a ReceiptMessage");
    };

    assert_eq!(r#type, Some(receipt_message::Type::Read as i32));
    // The protocol field is named `timestamp` but carries message timestamps.
    assert_eq!(timestamp, vec![1_700_000_000_000]);
}

#[test]
fn a_delivery_receipt_reports_delivered_for_each_referenced_message() {
    let updates = receipt_statuses(
        &receipt(PEER_ACI, receipt_message::Type::Delivery as i32, &[10, 11]),
        OUR_ACI,
    );

    assert_eq!(updates.len(), 2);
    for (update, id) in updates.iter().zip([10, 11]) {
        assert_eq!(update.message_id, id);
        assert_eq!(update.status, MessageStatus::Delivered);
        assert_eq!(update.thread, Thread::Contact(PEER_ACI.into()));
    }
}

#[test]
fn a_read_receipt_reports_read() {
    let updates = receipt_statuses(
        &receipt(PEER_ACI, receipt_message::Type::Read as i32, &[12]),
        OUR_ACI,
    );
    assert_eq!(updates[0].status, MessageStatus::Read);
}

/// Receipts from our own other devices arrive addressed to our ACI, i.e. on
/// the Note to Self thread.
#[test]
fn a_receipt_from_our_own_device_lands_on_note_to_self() {
    let updates = receipt_statuses(
        &receipt(OUR_ACI, receipt_message::Type::Read as i32, &[13]),
        OUR_ACI,
    );
    assert_eq!(updates[0].thread, Thread::NoteToSelf);
}

#[test]
fn ordinary_messages_carry_no_status() {
    assert!(receipt_statuses(&data_message(PEER_ACI, OUR_ACI, 1, "hi"), OUR_ACI).is_empty());
    assert!(receipt_statuses(&sync_sent(OUR_ACI, 2, "mine"), OUR_ACI).is_empty());
}

/// The id a read receipt must refer to: the newest message *they* sent us.
#[tokio::test]
async fn the_newest_inbound_message_is_the_one_we_acknowledge() {
    let temp = TempStore::open().await;
    let store = &temp.store;
    let thread = presage_thread(PEER_ACI);
    let ui_thread = Thread::Contact(PEER_ACI.into());

    store
        .save_message(&thread, data_message(PEER_ACI, OUR_ACI, 100, "first"))
        .await
        .expect("save");
    store
        .save_message(&thread, sync_sent(OUR_ACI, 200, "we replied in between"))
        .await
        .expect("save");
    store
        .save_message(&thread, data_message(PEER_ACI, OUR_ACI, 300, "second"))
        .await
        .expect("save");

    // Our own send is skipped even though it is newer than the first message.
    assert_eq!(
        last_inbound_message_id(store, &ui_thread, OUR_ACI).await,
        Some(300)
    );
}

/// A thread where we spoke last has nothing to acknowledge: no receipt.
#[tokio::test]
async fn nothing_to_acknowledge_when_we_spoke_last() {
    let temp = TempStore::open().await;
    let store = &temp.store;
    let thread = presage_thread(PEER_ACI);
    let ui_thread = Thread::Contact(PEER_ACI.into());

    store
        .save_message(&thread, data_message(PEER_ACI, OUR_ACI, 100, "hello"))
        .await
        .expect("save");
    store
        .save_message(&thread, sync_sent(OUR_ACI, 200, "hi back"))
        .await
        .expect("save");

    assert_eq!(
        last_inbound_message_id(store, &ui_thread, OUR_ACI).await,
        Some(100),
        "only *their* message can be acknowledged"
    );

    let only_ours = TempStore::open().await;
    only_ours
        .store
        .save_message(
            &presage_thread(PEER_ACI),
            sync_sent(OUR_ACI, 300, "talking to myself"),
        )
        .await
        .expect("save");
    assert_eq!(
        last_inbound_message_id(&only_ours.store, &Thread::NoteToSelf, OUR_ACI).await,
        None
    );
}

/// Bug: `last_inbound_message_id` previously took the max timestamp of *any*
/// stored `Content` from the peer, including inbound reactions and non-message
/// control payloads — causing read receipts to acknowledge a reaction's
/// timestamp instead of an actual message.
#[tokio::test]
async fn last_inbound_message_id_ignores_reactions_and_control_payloads() {
    let temp = TempStore::open().await;
    let store = &temp.store;
    let thread = presage_thread(PEER_ACI);
    let ui_thread = Thread::Contact(PEER_ACI.into());

    // Real text message (100) and attachment-only message (200).
    store
        .save_message(&thread, data_message(PEER_ACI, OUR_ACI, 100, "hello"))
        .await
        .expect("save text");
    store
        .save_message(
            &thread,
            data_message_attachments(
                PEER_ACI,
                OUR_ACI,
                200,
                "",
                vec![attachment_pointer("pic.png", "image/png", 42)],
            ),
        )
        .await
        .expect("save attachment");

    // Newer inbound reaction (300), empty message (400), and typing indicator (500).
    let ServiceId::Aci(our_raw_aci) = aci(OUR_ACI) else {
        panic!("expected ACI");
    };
    let reaction = Content {
        metadata: metadata(PEER_ACI, OUR_ACI, 300),
        body: ContentBody::DataMessage(reaction_message(our_raw_aci, 100, "👍".into(), false, 300)),
    };
    store
        .save_message(&thread, reaction)
        .await
        .expect("save reaction");
    store
        .save_message(&thread, data_message(PEER_ACI, OUR_ACI, 400, ""))
        .await
        .expect("save empty");
    store
        .save_message(&thread, typing(PEER_ACI, OUR_ACI, 500))
        .await
        .expect("save typing");

    assert_eq!(
        last_inbound_message_id(store, &ui_thread, OUR_ACI).await,
        Some(200),
        "must acknowledge the attachment message, never reactions or control payloads"
    );
}
