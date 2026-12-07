//! Reaction normalization, wire-message building, and store round-trips (M5 step 1).
//!
//! Signal carries reactions as a `DataMessage` with `reaction: Some(...)` and
//! no text body. `presage` persists them in SQLite alongside normal messages,
//! so replaying a thread oldest-first reconstructs the active reaction set
//! without any extra tables.

mod common;

use blip_core::model::Thread;
use blip_core::reactions::{
    active_reaction_emoji, find_target_author, reaction_from_content, reaction_message,
    ReactionError,
};
use blip_core::{message_from_content, stored_contents};
use presage::libsignal_service::content::{
    Content, ContentBody, DataMessage, GroupContextV2, SyncMessage,
};
use presage::libsignal_service::protocol::{Aci, ServiceId};
use presage::proto::data_message::Reaction as ProtoReaction;
use presage::store::{ContentsStore, Thread as PresageThread};

use common::{
    aci, attachment_pointer, data_message, data_message_attachments, metadata, presage_thread,
    sync_sent, TempStore, OUR_ACI, PEER_ACI,
};

fn raw_aci(id: &str) -> Aci {
    match aci(id) {
        ServiceId::Aci(aci) => aci,
        other => panic!("expected ACI, got {other:?}"),
    }
}

fn reaction_content(
    sender: &str,
    destination: &str,
    ts: u64,
    reaction: ProtoReaction,
    group_key: Option<[u8; 32]>,
) -> Content {
    Content {
        metadata: metadata(sender, destination, ts),
        body: ContentBody::DataMessage(DataMessage {
            timestamp: Some(ts),
            reaction: Some(reaction),
            group_v2: group_key.map(|key| GroupContextV2 {
                master_key: Some(key.to_vec()),
                revision: Some(1),
                ..Default::default()
            }),
            ..Default::default()
        }),
    }
}

/// Modern Signal clients populate the 16-byte `target_author_aci_binary` field
/// and may leave the legacy string field unset.
#[test]
fn inbound_reaction_with_binary_target_aci_normalizes() {
    let target_aci = aci(OUR_ACI);
    let content = reaction_content(
        PEER_ACI,
        OUR_ACI,
        1_700_000_000_050,
        ProtoReaction {
            emoji: Some("👍".into()),
            remove: Some(false),
            target_author_aci: None,
            target_sent_timestamp: Some(1_700_000_000_001),
            target_author_aci_binary: Some(target_aci.raw_uuid().as_bytes().to_vec()),
        },
        None,
    );

    let update = reaction_from_content(&content, OUR_ACI).expect("reaction normalizes");
    assert_eq!(update.thread, Thread::Contact(PEER_ACI.into()));
    assert_eq!(update.target_message_id, 1_700_000_000_001);
    assert_eq!(update.target_author_aci.as_deref(), Some(OUR_ACI));
    assert_eq!(update.reactor_aci, PEER_ACI);
    assert_eq!(update.emoji, "👍");
    assert!(!update.remove);
    assert!(!update.outgoing);
}

/// Legacy clients send the UTF-8 `target_author_aci` string without the binary field.
#[test]
fn inbound_reaction_with_legacy_string_target_aci_normalizes() {
    let content = reaction_content(
        PEER_ACI,
        OUR_ACI,
        1_700_000_000_051,
        ProtoReaction {
            emoji: Some("❤️".into()),
            remove: None,
            target_author_aci: Some(OUR_ACI.into()),
            target_sent_timestamp: Some(1_700_000_000_002),
            target_author_aci_binary: None,
        },
        None,
    );

    let update = reaction_from_content(&content, OUR_ACI).expect("reaction normalizes");
    assert_eq!(update.target_author_aci.as_deref(), Some(OUR_ACI));
    assert_eq!(update.emoji, "❤️");
    assert!(!update.remove);
}

#[test]
fn group_reaction_resolves_group_thread() {
    let group_key = [9u8; 32];
    let content = reaction_content(
        PEER_ACI,
        OUR_ACI,
        1_700_000_000_052,
        ProtoReaction {
            emoji: Some("😂".into()),
            remove: Some(false),
            target_author_aci: Some(OUR_ACI.into()),
            target_sent_timestamp: Some(1_700_000_000_010),
            target_author_aci_binary: None,
        },
        Some(group_key),
    );

    let update = reaction_from_content(&content, OUR_ACI).expect("group reaction normalizes");
    assert_eq!(update.thread, Thread::Group(group_key));
    assert!(!update.outgoing);
}

/// Reactions placed on our phone arrive as `SynchronizeMessage::Sent`.
#[test]
fn mirrored_phone_reaction_normalizes_as_outgoing() {
    let target_aci = raw_aci(PEER_ACI);
    let content = Content {
        metadata: metadata(OUR_ACI, OUR_ACI, 1_700_000_000_060),
        body: ContentBody::SynchronizeMessage(SyncMessage {
            content: Some(presage::proto::sync_message::Content::Sent(
                presage::proto::sync_message::Sent {
                    destination_service_id: Some(PEER_ACI.into()),
                    timestamp: Some(1_700_000_000_060),
                    message: Some(reaction_message(
                        target_aci,
                        1_700_000_000_001,
                        "🔥".into(),
                        false,
                        1_700_000_000_060,
                    )),
                    ..Default::default()
                },
            )),
            ..Default::default()
        }),
    };

    let update = reaction_from_content(&content, OUR_ACI).expect("mirrored reaction normalizes");
    assert_eq!(update.thread, Thread::Contact(PEER_ACI.into()));
    assert!(update.outgoing);
    assert_eq!(update.reactor_aci, OUR_ACI);
    assert_eq!(update.emoji, "🔥");
    assert!(!update.remove);
}

/// Same PresageThread::try_from trap as outgoing 1:1 text/photos (PR #10):
/// an outgoing 1:1 reaction saved by `Manager::send_message` must replay into
/// `Thread::Contact(PEER_ACI)`, not Note to Self.
#[test]
fn outgoing_1on1_reaction_replays_into_contact_thread() {
    let target_aci = raw_aci(PEER_ACI);
    let content = Content {
        metadata: metadata(OUR_ACI, PEER_ACI, 1_700_000_000_070),
        body: ContentBody::DataMessage(reaction_message(
            target_aci,
            1_700_000_000_001,
            "👍".into(),
            false,
            1_700_000_000_070,
        )),
    };

    let update = reaction_from_content(&content, OUR_ACI).expect("outgoing 1:1 reaction");
    assert_eq!(update.thread, Thread::Contact(PEER_ACI.into()));
    assert!(update.outgoing);

    // Note to Self still collapses onto NoteToSelf.
    let self_content = Content {
        metadata: metadata(OUR_ACI, OUR_ACI, 1_700_000_000_071),
        body: ContentBody::DataMessage(reaction_message(
            raw_aci(OUR_ACI),
            1_700_000_000_002,
            "👍".into(),
            false,
            1_700_000_000_071,
        )),
    };
    let self_update = reaction_from_content(&self_content, OUR_ACI).expect("self reaction");
    assert_eq!(self_update.thread, Thread::NoteToSelf);
    assert!(self_update.outgoing);
}

#[test]
fn reaction_removal_normalizes_with_or_without_emoji() {
    let with_emoji = reaction_content(
        PEER_ACI,
        OUR_ACI,
        1_700_000_000_080,
        ProtoReaction {
            emoji: Some("👍".into()),
            remove: Some(true),
            target_author_aci: Some(OUR_ACI.into()),
            target_sent_timestamp: Some(1_700_000_000_001),
            target_author_aci_binary: None,
        },
        None,
    );
    let update = reaction_from_content(&with_emoji, OUR_ACI).expect("removal with emoji");
    assert!(update.remove);
    assert_eq!(update.emoji, "👍");

    let without_emoji = reaction_content(
        PEER_ACI,
        OUR_ACI,
        1_700_000_000_081,
        ProtoReaction {
            emoji: None,
            remove: Some(true),
            target_author_aci: Some(OUR_ACI.into()),
            target_sent_timestamp: Some(1_700_000_000_001),
            target_author_aci_binary: None,
        },
        None,
    );
    let update = reaction_from_content(&without_emoji, OUR_ACI).expect("removal without emoji");
    assert!(update.remove);
    assert_eq!(update.emoji, "");
}

#[test]
fn adding_empty_or_missing_emoji_is_ignored() {
    for emoji in [None, Some(String::new())] {
        let content = reaction_content(
            PEER_ACI,
            OUR_ACI,
            1_700_000_000_090,
            ProtoReaction {
                emoji,
                remove: Some(false),
                target_author_aci: Some(OUR_ACI.into()),
                target_sent_timestamp: Some(1_700_000_000_001),
                target_author_aci_binary: None,
            },
            None,
        );
        assert!(reaction_from_content(&content, OUR_ACI).is_none());
    }
}

#[test]
fn reaction_payload_does_not_create_a_chat_message() {
    let content = Content {
        metadata: metadata(PEER_ACI, OUR_ACI, 1_700_000_000_100),
        body: ContentBody::DataMessage(reaction_message(
            raw_aci(OUR_ACI),
            1_700_000_000_001,
            "👍".into(),
            false,
            1_700_000_000_100,
        )),
    };
    assert!(
        message_from_content(&content, OUR_ACI, Some("Peer".into())).is_none(),
        "a reaction must never produce an empty bubble"
    );
}

#[test]
fn reaction_message_sets_both_string_and_binary_target_author() {
    let target = raw_aci(PEER_ACI);
    let msg = reaction_message(target, 42, "🎉".into(), false, 99);
    assert_eq!(msg.timestamp, Some(99));
    assert_eq!(msg.body, None);

    let proto = msg.reaction.expect("reaction populated");
    assert_eq!(proto.emoji.as_deref(), Some("🎉"));
    assert_eq!(proto.remove, Some(false));
    assert_eq!(proto.target_sent_timestamp, Some(42));
    assert_eq!(proto.target_author_aci.as_deref(), Some(PEER_ACI));
    let binary = proto
        .target_author_aci_binary
        .as_deref()
        .expect("binary ACI");
    assert_eq!(
        binary.len(),
        16,
        "raw 16-byte UUID, not prefixed service id"
    );
    assert_eq!(proto.parse_target_author_aci(), Some(target));
}

#[tokio::test]
async fn reactions_survive_store_roundtrip_in_chronological_order() {
    let temp = TempStore::open().await;
    let store = &temp.store;
    let peer_thread = presage_thread(PEER_ACI);
    let ui_thread = Thread::Contact(PEER_ACI.into());

    let msg_ts = 1_700_000_000_001;
    store
        .save_message(
            &peer_thread,
            data_message(PEER_ACI, OUR_ACI, msg_ts, "hello"),
        )
        .await
        .expect("save target");

    // Outgoing add, then replacement, then removal.
    for (ts, emoji, remove) in [
        (msg_ts + 10, "👍", false),
        (msg_ts + 20, "❤️", false),
        (msg_ts + 30, "❤️", true),
    ] {
        let content = Content {
            metadata: metadata(OUR_ACI, PEER_ACI, ts),
            body: ContentBody::DataMessage(reaction_message(
                raw_aci(PEER_ACI),
                msg_ts,
                emoji.into(),
                remove,
                ts,
            )),
        };
        store
            .save_message(&peer_thread, content)
            .await
            .expect("save reaction");
    }

    let contents = stored_contents(store, &ui_thread, OUR_ACI)
        .await
        .expect("read thread");
    assert_eq!(contents.len(), 4);
    assert!(message_from_content(&contents[0], OUR_ACI, None).is_some());

    let updates: Vec<_> = contents[1..]
        .iter()
        .map(|c| reaction_from_content(c, OUR_ACI).expect("reaction"))
        .collect();
    assert_eq!(updates.len(), 3);
    assert!(updates.iter().all(|u| u.thread == ui_thread && u.outgoing));
    assert_eq!(
        updates
            .iter()
            .map(|u| (u.emoji.as_str(), u.remove))
            .collect::<Vec<_>>(),
        vec![("👍", false), ("❤️", false), ("❤️", true)]
    );
}

#[tokio::test]
async fn find_target_author_resolves_inbound_sent_and_mirrored_messages() {
    let temp = TempStore::open().await;
    let store = &temp.store;
    let peer_thread = presage_thread(PEER_ACI);
    let ui_thread = Thread::Contact(PEER_ACI.into());

    // Inbound message from peer.
    store
        .save_message(
            &peer_thread,
            data_message(PEER_ACI, OUR_ACI, 100, "from peer"),
        )
        .await
        .expect("save inbound");
    // Outgoing message sent from blip.
    store
        .save_message(
            &peer_thread,
            data_message(OUR_ACI, PEER_ACI, 200, "from blip"),
        )
        .await
        .expect("save outgoing");
    // Mirrored message sent from phone.
    store
        .save_message(&peer_thread, sync_sent(OUR_ACI, 300, "from phone"))
        .await
        .expect("save sync");
    // Attachment-only message with empty body.
    store
        .save_message(
            &peer_thread,
            data_message_attachments(
                PEER_ACI,
                OUR_ACI,
                400,
                "",
                vec![attachment_pointer("pic.png", "image/png", 123)],
            ),
        )
        .await
        .expect("save attachment");
    // A reaction itself is not a valid reaction target.
    store
        .save_message(
            &peer_thread,
            Content {
                metadata: metadata(PEER_ACI, OUR_ACI, 500),
                body: ContentBody::DataMessage(reaction_message(
                    raw_aci(OUR_ACI),
                    200,
                    "👍".into(),
                    false,
                    500,
                )),
            },
        )
        .await
        .expect("save reaction");

    assert_eq!(
        find_target_author(store, &ui_thread, OUR_ACI, 100).await,
        Ok(raw_aci(PEER_ACI))
    );
    assert_eq!(
        find_target_author(store, &ui_thread, OUR_ACI, 200).await,
        Ok(raw_aci(OUR_ACI))
    );
    assert_eq!(
        find_target_author(store, &ui_thread, OUR_ACI, 300).await,
        Ok(raw_aci(OUR_ACI))
    );
    assert_eq!(
        find_target_author(store, &ui_thread, OUR_ACI, 400).await,
        Ok(raw_aci(PEER_ACI))
    );
    assert_eq!(
        find_target_author(store, &ui_thread, OUR_ACI, 500).await,
        Err(ReactionError::TargetNotFound)
    );
    assert_eq!(
        find_target_author(store, &ui_thread, OUR_ACI, 999).await,
        Err(ReactionError::TargetNotFound)
    );
}

#[tokio::test]
async fn active_reaction_emoji_tracks_add_replace_and_remove() {
    let temp = TempStore::open().await;
    let store = &temp.store;
    let group_key = [3u8; 32];
    let presage_group = PresageThread::Group(group_key);
    let ui_thread = Thread::Group(group_key);
    let msg_ts = 1_700_000_000_001;

    // Peer reacts — must not count as our active reaction.
    store
        .save_message(
            &presage_group,
            reaction_content(
                PEER_ACI,
                OUR_ACI,
                msg_ts + 1,
                ProtoReaction {
                    emoji: Some("😂".into()),
                    remove: Some(false),
                    target_author_aci: Some(OUR_ACI.into()),
                    target_sent_timestamp: Some(msg_ts),
                    target_author_aci_binary: None,
                },
                Some(group_key),
            ),
        )
        .await
        .expect("save peer reaction");
    assert_eq!(
        active_reaction_emoji(store, &ui_thread, OUR_ACI, msg_ts).await,
        None
    );

    // We add 👍.
    store
        .save_message(
            &presage_group,
            reaction_content(
                OUR_ACI,
                OUR_ACI,
                msg_ts + 2,
                ProtoReaction {
                    emoji: Some("👍".into()),
                    remove: Some(false),
                    target_author_aci: Some(PEER_ACI.into()),
                    target_sent_timestamp: Some(msg_ts),
                    target_author_aci_binary: None,
                },
                Some(group_key),
            ),
        )
        .await
        .expect("save add");
    assert_eq!(
        active_reaction_emoji(store, &ui_thread, OUR_ACI, msg_ts)
            .await
            .as_deref(),
        Some("👍")
    );

    // We replace with ❤️.
    store
        .save_message(
            &presage_group,
            reaction_content(
                OUR_ACI,
                OUR_ACI,
                msg_ts + 3,
                ProtoReaction {
                    emoji: Some("❤️".into()),
                    remove: Some(false),
                    target_author_aci: Some(PEER_ACI.into()),
                    target_sent_timestamp: Some(msg_ts),
                    target_author_aci_binary: None,
                },
                Some(group_key),
            ),
        )
        .await
        .expect("save replace");
    assert_eq!(
        active_reaction_emoji(store, &ui_thread, OUR_ACI, msg_ts)
            .await
            .as_deref(),
        Some("❤️")
    );

    // We remove ❤️.
    store
        .save_message(
            &presage_group,
            reaction_content(
                OUR_ACI,
                OUR_ACI,
                msg_ts + 4,
                ProtoReaction {
                    emoji: Some("❤️".into()),
                    remove: Some(true),
                    target_author_aci: Some(PEER_ACI.into()),
                    target_sent_timestamp: Some(msg_ts),
                    target_author_aci_binary: None,
                },
                Some(group_key),
            ),
        )
        .await
        .expect("save remove");
    assert_eq!(
        active_reaction_emoji(store, &ui_thread, OUR_ACI, msg_ts).await,
        None
    );
}
