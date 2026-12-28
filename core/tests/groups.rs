//! Group metadata, revision lookup, sender fallback, and chat-list tests (M5 step 3).

mod common;

use blip_core::model::{GroupInfo, GroupMember, Thread};
use blip_core::{
    chat_list_from_store, content_has_group_context, display_name, filter_unattempted_targets,
    group_revision, short_aci, uncached_profile_targets,
};
use presage::libsignal_service::content::{
    Content, ContentBody, DataMessage, GroupContextV2, SyncMessage,
};
use presage::libsignal_service::groups_v2::Role;
use presage::libsignal_service::prelude::{ProfileKey, Uuid};
use presage::libsignal_service::profile_name::ProfileName;
use presage::libsignal_service::protocol::{Aci, ServiceId};
use presage::libsignal_service::Profile;
use presage::model::contacts::Contact;
use presage::model::groups::{Group, Member, PendingMember};
use presage::store::ContentsStore;

use common::{aci, data_message, metadata, TempStore, OUR_ACI, PEER_ACI};

const UNKNOWN_ACI: &str = "11111111-2222-3333-4444-555555555555";
const ADMIN_ACI: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

fn raw_aci(id: &str) -> Aci {
    match aci(id) {
        ServiceId::Aci(aci) => aci,
        other => panic!("expected ACI, got {other:?}"),
    }
}

fn contact(id: &str, name: &str) -> Contact {
    Contact {
        uuid: Uuid::parse_str(id).expect("uuid"),
        phone_number: None,
        name: name.to_string(),
        verified: Default::default(),
        profile_key: Vec::new(),
        expire_timer: 0,
        expire_timer_version: 2,
        inbox_position: 0,
        avatar: None,
    }
}

fn member(id: &str, role: Role) -> Member {
    Member {
        aci: raw_aci(id),
        role,
        profile_key: ProfileKey::create([0u8; 32]),
        joined_at_revision: 0,
        label: None,
        label_emoji: None,
    }
}

#[tokio::test]
async fn chat_list_includes_group_metadata_and_resolved_members() {
    let mut temp = TempStore::open().await;
    let store = &mut temp.store;

    store
        .save_contact(&contact(PEER_ACI, "Bob"))
        .await
        .expect("save bob");
    store
        .save_contact(&contact(ADMIN_ACI, "Alice"))
        .await
        .expect("save alice");

    let key = [42u8; 32];
    let group = Group {
        title: "Design Review".into(),
        avatar: String::new(),
        disappearing_messages_timer: None,
        access_control: None,
        revision: 7,
        members: vec![
            member(UNKNOWN_ACI, Role::Default),
            member(PEER_ACI, Role::Default),
            member(OUR_ACI, Role::Default),
            member(ADMIN_ACI, Role::Administrator),
        ],
        pending_members: vec![PendingMember {
            uuid: Uuid::nil(),
            service_id_type: Default::default(),
            role: Role::Default,
            added_by_aci: raw_aci(ADMIN_ACI),
            timestamp: 1_700_000_000_000,
        }],
        requesting_members: Vec::new(),
        invite_link_password: Vec::new(),
        description: Some("  Weekly architecture sync  ".into()),
    };
    store.save_group(key, group).await.expect("save group");

    let chats = chat_list_from_store(store, OUR_ACI).await;
    let group_chat = chats
        .iter()
        .find(|c| c.thread == Thread::Group(key))
        .expect("group chat present");

    assert_eq!(group_chat.title, "Design Review");
    assert!(group_chat.is_group);
    assert_eq!(
        group_chat.group,
        Some(GroupInfo {
            description: Some("Weekly architecture sync".into()),
            pending_count: 1,
            // Sorted: You first, then admins, then members alphabetically.
            members: vec![
                GroupMember {
                    aci: OUR_ACI.into(),
                    name: "You".into(),
                    is_admin: false,
                    is_self: true,
                },
                GroupMember {
                    aci: ADMIN_ACI.into(),
                    name: "Alice".into(),
                    is_admin: true,
                    is_self: false,
                },
                GroupMember {
                    aci: UNKNOWN_ACI.into(),
                    name: short_aci(UNKNOWN_ACI),
                    is_admin: false,
                    is_self: false,
                },
                GroupMember {
                    aci: PEER_ACI.into(),
                    name: "Bob".into(),
                    is_admin: false,
                    is_self: false,
                },
            ],
        })
    );
}

#[tokio::test]
async fn group_revision_reads_stored_revision_and_defaults_to_zero() {
    let temp = TempStore::open().await;
    let store = &temp.store;
    let key = [5u8; 32];

    assert_eq!(group_revision(store, key).await, 0);

    let group = Group {
        title: "Ops".into(),
        avatar: String::new(),
        disappearing_messages_timer: None,
        access_control: None,
        revision: 12,
        members: Vec::new(),
        pending_members: Vec::new(),
        requesting_members: Vec::new(),
        invite_link_password: Vec::new(),
        description: None,
    };
    store.save_group(key, group).await.expect("save group");

    assert_eq!(group_revision(store, key).await, 12);
}

#[tokio::test]
async fn display_name_resolves_saved_contact_and_returns_none_for_unknown() {
    let mut temp = TempStore::open().await;
    let store = &mut temp.store;
    store
        .save_contact(&contact(PEER_ACI, "Ada"))
        .await
        .expect("save contact");

    assert_eq!(display_name(store, PEER_ACI).await.as_deref(), Some("Ada"));
    assert_eq!(display_name(store, UNKNOWN_ACI).await, None);
    assert_eq!(short_aci(UNKNOWN_ACI), "11111111");
}

#[test]
fn content_has_group_context_detects_direct_and_mirrored_group_messages() {
    let dm = data_message(PEER_ACI, OUR_ACI, 1, "hi");
    assert!(!content_has_group_context(&dm));

    let group_dm = Content {
        metadata: metadata(PEER_ACI, OUR_ACI, 2),
        body: ContentBody::DataMessage(DataMessage {
            body: Some("in group".into()),
            timestamp: Some(2),
            group_v2: Some(GroupContextV2 {
                master_key: Some(vec![1u8; 32]),
                revision: Some(3),
                ..Default::default()
            }),
            ..Default::default()
        }),
    };
    assert!(content_has_group_context(&group_dm));

    let mirrored_group = Content {
        metadata: metadata(OUR_ACI, OUR_ACI, 3),
        body: ContentBody::SynchronizeMessage(SyncMessage {
            content: Some(presage::proto::sync_message::Content::Sent(
                presage::proto::sync_message::Sent {
                    timestamp: Some(3),
                    message: Some(DataMessage {
                        body: Some("mirrored".into()),
                        timestamp: Some(3),
                        group_v2: Some(GroupContextV2 {
                            master_key: Some(vec![1u8; 32]),
                            revision: Some(3),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )),
            ..Default::default()
        }),
    };
    assert!(content_has_group_context(&mirrored_group));
}

/// Signal Connections (not saved in the phone address book, no phone number)
/// arrive in `store.contacts()` with `name == ""` and a 32-byte `profile_key`.
/// Once their profile is cached, both the chat list / group info panel and
/// `display_name` must show their Signal profile name — and before hydration,
/// both must use `short_aci` rather than a raw 36-char UUID.
#[tokio::test]
async fn signal_connection_resolves_cached_profile_name_or_short_aci() {
    let mut temp = TempStore::open().await;
    let store = &mut temp.store;

    let key_bytes = [7u8; 32];
    let profile_key = ProfileKey::create(key_bytes);
    let mut conn = contact(PEER_ACI, "");
    conn.profile_key = key_bytes.to_vec();
    store.save_contact(&conn).await.expect("save connection");

    let group_key = [88u8; 32];
    let group = Group {
        title: "Signal Connections".into(),
        avatar: String::new(),
        disappearing_messages_timer: None,
        access_control: None,
        revision: 2,
        members: vec![
            member(OUR_ACI, Role::Administrator),
            Member {
                aci: raw_aci(PEER_ACI),
                role: Role::Default,
                profile_key,
                joined_at_revision: 1,
                label: None,
                label_emoji: None,
            },
        ],
        pending_members: Vec::new(),
        requesting_members: Vec::new(),
        invite_link_password: Vec::new(),
        description: None,
    };
    store
        .save_group(group_key, group)
        .await
        .expect("save group");

    // Before profile hydration: uncached_profile_targets queues PEER_ACI once,
    // and both sidebar + group info fall back to short_aci (never full UUID).
    assert_eq!(
        uncached_profile_targets(store, OUR_ACI).await,
        vec![(raw_aci(PEER_ACI), profile_key)]
    );
    let before = chat_list_from_store(store, OUR_ACI).await;
    let before_dm = before
        .iter()
        .find(|c| c.thread == Thread::Contact(PEER_ACI.into()))
        .expect("dm");
    assert_eq!(before_dm.title, short_aci(PEER_ACI));
    let before_group = before
        .iter()
        .find(|c| c.thread == Thread::Group(group_key))
        .expect("group");
    assert_eq!(
        before_group.group.as_ref().unwrap().members[1].name,
        short_aci(PEER_ACI)
    );

    // After profile hydration caches the profile in SQLite:
    store
        .save_profile(
            Uuid::parse_str(PEER_ACI).unwrap(),
            profile_key,
            Profile {
                name: Some(ProfileName {
                    given_name: "Grace".into(),
                    family_name: Some("Hopper".into()),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("save profile");

    assert!(uncached_profile_targets(store, OUR_ACI).await.is_empty());
    assert_eq!(
        display_name(store, PEER_ACI).await.as_deref(),
        Some("Grace Hopper")
    );
    let after = chat_list_from_store(store, OUR_ACI).await;
    let after_dm = after
        .iter()
        .find(|c| c.thread == Thread::Contact(PEER_ACI.into()))
        .expect("dm");
    assert_eq!(after_dm.title, "Grace Hopper");
    let after_group = after
        .iter()
        .find(|c| c.thread == Thread::Group(group_key))
        .expect("group");
    assert_eq!(
        after_group.group.as_ref().unwrap().members[1].name,
        "Grace Hopper"
    );
}

#[test]
fn filter_unattempted_targets_deduplicates_until_profile_key_changes() {
    use std::collections::HashSet;

    let peer = raw_aci(PEER_ACI);
    let other = raw_aci(UNKNOWN_ACI);
    let key_v1 = ProfileKey::create([1u8; 32]);
    let key_v2 = ProfileKey::create([2u8; 32]);

    let mut attempted = HashSet::new();
    let first = filter_unattempted_targets(vec![(peer, key_v1), (other, key_v1)], &mut attempted);
    assert_eq!(first, vec![(peer, key_v1), (other, key_v1)]);

    // Repeating the same (aci, key) pairs is skipped so failed lookups are not
    // hammered on every live contact/group refresh.
    let second = filter_unattempted_targets(vec![(peer, key_v1), (other, key_v1)], &mut attempted);
    assert!(second.is_empty());

    // A rotated profile key for an existing peer is accepted again.
    let rotated = filter_unattempted_targets(vec![(peer, key_v2)], &mut attempted);
    assert_eq!(rotated, vec![(peer, key_v2)]);
}
