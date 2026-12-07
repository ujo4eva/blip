//! Group metadata, revision lookup, sender fallback, and chat-list tests (M5 step 3).

mod common;

use blip_core::model::{GroupInfo, GroupMember, Thread};
use blip_core::{
    chat_list_from_store, content_has_group_context, display_name, group_revision, short_aci,
};
use presage::libsignal_service::content::{
    Content, ContentBody, DataMessage, GroupContextV2, SyncMessage,
};
use presage::libsignal_service::groups_v2::Role;
use presage::libsignal_service::prelude::{ProfileKey, Uuid};
use presage::libsignal_service::protocol::{Aci, ServiceId};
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
