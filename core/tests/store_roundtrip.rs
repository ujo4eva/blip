//! Round-trips against a real (temporary) SQLite store.
//!
//! These cover the send-echo bug: the echo lookup read the store with the
//! range `0..u64::MAX`, which SQLite binds as `ts < -1` (u64::MAX casts to
//! i64 -1), matching nothing. Sends therefore appeared to vanish from the UI.
//! `stored_contents` must use an unbounded range.

mod common;

use std::ops::Bound;

use blip_core::model::{MessageStatus, Thread};
use blip_core::{message_from_content, sent_message, stored_contents};
use presage::store::{ContentExt, ContentsStore};

use common::{data_message, presage_thread, sync_sent, TempStore, OUR_ACI, PEER_ACI};

#[tokio::test]
async fn saved_messages_come_back_oldest_first() {
    // The `TempStore` must stay alive: it owns the temp directory with the db.
    let temp = TempStore::open().await;
    let store = &temp.store;
    let thread = presage_thread(PEER_ACI);

    for (ts, body) in [(100u64, "first"), (200, "second"), (300, "third")] {
        store
            .save_message(&thread, data_message(PEER_ACI, OUR_ACI, ts, body))
            .await
            .expect("save");
    }

    let contents = stored_contents(store, &Thread::Contact(PEER_ACI.into()), OUR_ACI)
        .await
        .expect("read back");
    assert_eq!(contents.len(), 3);

    // presage yields newest-first (ORDER BY ts DESC); we reverse for the UI.
    let timestamps: Vec<u64> = contents.iter().map(|c| c.timestamp()).collect();
    assert_eq!(timestamps, vec![100, 200, 300]);
}

/// The bug itself: a bounded `0..u64::MAX` range silently matches nothing.
#[tokio::test]
async fn bounded_u64_max_range_matches_nothing() {
    // The `TempStore` must stay alive: it owns the temp directory with the db.
    let temp = TempStore::open().await;
    let store = &temp.store;
    let thread = presage_thread(PEER_ACI);

    store
        .save_message(
            &thread,
            data_message(PEER_ACI, OUR_ACI, 1_700_000_000_000, "hello"),
        )
        .await
        .expect("save");

    // What the old code did: `0..u64::MAX` -> `ts >= 0 AND ts < -1`.
    let bounded = store
        .messages(&thread, (Bound::Included(0u64), Bound::Excluded(u64::MAX)))
        .await
        .expect("query")
        .flatten()
        .count();
    assert_eq!(bounded, 0, "u64::MAX upper bound is the bug, not the data");

    // What the code does now: unbounded on both ends.
    let unbounded = store
        .messages(&thread, (Bound::<u64>::Unbounded, Bound::<u64>::Unbounded))
        .await
        .expect("query")
        .flatten()
        .count();
    assert_eq!(unbounded, 1);
}

#[tokio::test]
async fn sent_message_is_found_by_timestamp() {
    // The `TempStore` must stay alive: it owns the temp directory with the db.
    let temp = TempStore::open().await;
    let store = &temp.store;
    let thread = presage_thread(PEER_ACI);
    let ui_thread = Thread::Contact(PEER_ACI.into());

    // An inbound message and our own outgoing one (mirrored by the primary
    // device as SynchronizeMessage::Sent), 5 minutes apart.
    store
        .save_message(
            &thread,
            data_message(PEER_ACI, OUR_ACI, 1_700_000_000_000, "their message"),
        )
        .await
        .expect("save inbound");
    let sent_at = 1_700_000_300_000;
    store
        .save_message(&thread, sync_sent(OUR_ACI, sent_at, "our message"))
        .await
        .expect("save sent");

    let echo = sent_message(store, &ui_thread, sent_at, OUR_ACI)
        .await
        .expect("echo found by timestamp");
    assert_eq!(echo.body, "our message");
    assert!(echo.outgoing);
    assert_eq!(echo.id, sent_at);
    assert_eq!(echo.sent_at, sent_at);
    assert_eq!(echo.thread, ui_thread);

    // No body-matching heuristics left: an unknown timestamp finds nothing,
    // and re-sending the same text twice cannot cross-attribute the echo.
    assert!(sent_message(store, &ui_thread, 42, OUR_ACI).await.is_none());

    store
        .save_message(&thread, sync_sent(OUR_ACI, sent_at + 1, "our message"))
        .await
        .expect("save duplicate body");
    let second = sent_message(store, &ui_thread, sent_at + 1, OUR_ACI)
        .await
        .expect("second echo");
    assert_eq!(second.sent_at, sent_at + 1);
    assert_ne!(second.id, echo.id);
}

#[tokio::test]
async fn note_to_self_history_is_readable() {
    // The `TempStore` must stay alive: it owns the temp directory with the db.
    let temp = TempStore::open().await;
    let store = &temp.store;
    let thread = presage_thread(OUR_ACI);

    store
        .save_message(
            &thread,
            data_message(OUR_ACI, OUR_ACI, 1_700_000_000_000, "note to self"),
        )
        .await
        .expect("save");

    let contents = stored_contents(store, &Thread::NoteToSelf, OUR_ACI)
        .await
        .expect("read note to self");
    assert_eq!(contents.len(), 1);

    // Without an ACI there is nothing to map NoteToSelf onto: no panic.
    assert!(stored_contents(store, &Thread::NoteToSelf, "")
        .await
        .is_none());
}

/// Bug: `presage::Manager::send_message` saves our outgoing 1:1 `DataMessage`
/// under `Thread::Contact(recipient)` with `sender = OUR_ACI` and
/// `destination = PEER_ACI`, but `presage::store::Thread::try_from(&Content)`
/// falls through to `metadata.sender`. On restart, history replay dropped the
/// message into Note to Self instead of the 1:1 chat.
#[tokio::test]
async fn outgoing_1on1_data_message_replays_into_contact_thread() {
    let temp = TempStore::open().await;
    let store = &temp.store;
    let peer_thread = presage_thread(PEER_ACI);
    let self_thread = presage_thread(OUR_ACI);

    store
        .save_message(
            &peer_thread,
            data_message(OUR_ACI, PEER_ACI, 1_700_000_000_001, "sent to peer"),
        )
        .await
        .expect("save outgoing 1:1");
    store
        .save_message(
            &self_thread,
            data_message(OUR_ACI, OUR_ACI, 1_700_000_000_002, "note to self"),
        )
        .await
        .expect("save note to self");

    let peer_contents = stored_contents(store, &Thread::Contact(PEER_ACI.into()), OUR_ACI)
        .await
        .expect("read peer thread");
    let replayed = message_from_content(&peer_contents[0], OUR_ACI, None).expect("normalizes");
    assert_eq!(replayed.thread, Thread::Contact(PEER_ACI.into()));
    assert!(replayed.outgoing);
    assert_eq!(replayed.status, Some(MessageStatus::Sent));
    assert_eq!(replayed.body, "sent to peer");

    let self_contents = stored_contents(store, &Thread::NoteToSelf, OUR_ACI)
        .await
        .expect("read note to self");
    let note = message_from_content(&self_contents[0], OUR_ACI, None).expect("normalizes");
    assert_eq!(note.thread, Thread::NoteToSelf);
    assert!(note.outgoing);
}
