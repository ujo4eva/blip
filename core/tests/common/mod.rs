//! Builders for presage `Content` fixtures.
//!
//! Timestamps are milliseconds since the epoch, matching what the store's
//! `ts` column holds: `save_message` keys rows on
//! `metadata.client_timestamp.timestamp_millis()`, so every fixture sets
//! `client_timestamp` to the timestamp it wants the message stored under.

#![allow(dead_code)]

use chrono::TimeZone;
use presage::libsignal_service::content::{
    AttachmentPointer, Content, ContentBody, DataMessage, Metadata, ReceiptMessage, SyncMessage,
};
use presage::libsignal_service::protocol::{DeviceId, ServiceId};
use presage::model::identity::OnNewIdentity;
use presage::store::Thread as PresageThread;
use presage_store_sqlite::SqliteStore;
use tempfile::TempDir;

/// Our own ACI, in the shape `ServiceId::service_id_string` produces.
pub const OUR_ACI: &str = "40dba174-2a56-4a6b-9a4e-2f8b26f9a0d3";
/// A peer ACI.
pub const PEER_ACI: &str = "74e246a8-1f2f-4a1a-8e4e-1d6b0a4a5c17";

pub fn aci(id: &str) -> ServiceId {
    ServiceId::parse_from_service_id_string(id).expect("fixture service id")
}

fn ts_millis(ts: u64) -> chrono::DateTime<chrono::Utc> {
    chrono::Utc
        .timestamp_millis_opt(ts as i64)
        .single()
        .expect("valid ms")
}

/// Metadata for a message sent by `sender` to `destination` at `ts`.
pub fn metadata(sender: &str, destination: &str, ts: u64) -> Metadata {
    Metadata {
        sender: aci(sender),
        destination: aci(destination),
        sender_device: DeviceId::new(1).expect("valid device id"),
        pni_verified: None,
        client_timestamp: ts_millis(ts),
        server_timestamp: ts_millis(ts),
        needs_receipt: false,
        unidentified_sender: false,
        was_plaintext: false,
        server_guid: None,
    }
}

/// A plain text `DataMessage` from `sender`, stored under timestamp `ts`.
pub fn data_message(sender: &str, destination: &str, ts: u64, body: &str) -> Content {
    data_message_attachments(sender, destination, ts, body, Vec::new())
}

/// A `DataMessage` carrying attachment pointers, stored under timestamp `ts`.
pub fn data_message_attachments(
    sender: &str,
    destination: &str,
    ts: u64,
    body: &str,
    attachments: Vec<AttachmentPointer>,
) -> Content {
    Content {
        metadata: metadata(sender, destination, ts),
        body: ContentBody::DataMessage(DataMessage {
            body: Some(body.to_string()),
            timestamp: Some(ts),
            attachments,
            ..Default::default()
        }),
    }
}

/// One `AttachmentPointer` as peers send them: a stable 32-byte digest to
/// key the cache on later, plus the metadata the transcript shows.
pub fn attachment_pointer(file_name: &str, content_type: &str, size: u32) -> AttachmentPointer {
    AttachmentPointer {
        content_type: Some(content_type.to_string()),
        file_name: Some(file_name.to_string()),
        size: Some(size),
        digest: Some(vec![7u8; 32]),
        ..Default::default()
    }
}

/// The shape of an *outgoing* message mirrored back by our primary device:
/// a `SynchronizeMessage` carrying `Sent`.
pub fn sync_sent(sender: &str, ts: u64, body: &str) -> Content {
    sync_sent_attachments(sender, ts, body, Vec::new())
}

/// A mirrored send carrying attachment pointers, as the primary device sends
/// when it uploads a photo.
pub fn sync_sent_attachments(
    sender: &str,
    ts: u64,
    body: &str,
    attachments: Vec<AttachmentPointer>,
) -> Content {
    Content {
        // client_timestamp == the Sent timestamp, because `save_message` keys
        // rows on client_timestamp while `ContentExt::timestamp` reports the
        // Sent timestamp.
        metadata: metadata(sender, sender, ts),
        body: ContentBody::SynchronizeMessage(SyncMessage {
            content: Some(presage::proto::sync_message::Content::Sent(
                presage::proto::sync_message::Sent {
                    destination_service_id: None,
                    timestamp: Some(ts),
                    message: Some(DataMessage {
                        body: Some(body.to_string()),
                        timestamp: Some(ts),
                        attachments,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )),
            ..Default::default()
        }),
    }
}

/// A `TypingMessage`, which blip does not render.
pub fn typing(sender: &str, destination: &str, ts: u64) -> Content {
    Content {
        metadata: metadata(sender, destination, ts),
        body: ContentBody::TypingMessage(Default::default()),
    }
}

/// A delivery/read receipt from `sender` referring to `ids`.
pub fn receipt(sender: &str, typ: i32, ids: &[u64]) -> Content {
    Content {
        metadata: metadata(sender, OUR_ACI, 1_700_000_000_000),
        body: ContentBody::ReceiptMessage(ReceiptMessage {
            r#type: Some(typ),
            timestamp: ids.to_vec(),
        }),
    }
}

pub struct TempStore {
    #[allow(dead_code)]
    pub dir: TempDir,
    pub store: SqliteStore,
}

impl TempStore {
    pub async fn open() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = dir.path().join("store.db3");
        let store =
            SqliteStore::open_with_passphrase(&db.to_string_lossy(), None, OnNewIdentity::Trust)
                .await
                .expect("open temp store");
        Self { dir, store }
    }
}

pub fn presage_thread(id: &str) -> PresageThread {
    PresageThread::Contact(aci(id))
}
