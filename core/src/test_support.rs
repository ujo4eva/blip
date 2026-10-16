//! Fixture builders for unit tests inside the library.
//!
//! Integration tests have their own copy in `tests/common/mod.rs`; keep the
//! two in sync when adding a builder.

use chrono::TimeZone;
use presage::libsignal_service::content::{
    Content, ContentBody, DataMessage, Metadata, ReceiptMessage,
};
use presage::libsignal_service::protocol::{DeviceId, ServiceId};

fn ts_millis(ts: u64) -> chrono::DateTime<chrono::Utc> {
    chrono::Utc
        .timestamp_millis_opt(ts as i64)
        .single()
        .expect("valid timestamp")
}

/// Metadata for a message sent by `sender` at `ts`.
pub fn metadata(sender: &str, ts: u64) -> Metadata {
    Metadata {
        sender: ServiceId::parse_from_service_id_string(sender).expect("service id"),
        destination: ServiceId::parse_from_service_id_string(sender).expect("service id"),
        sender_device: DeviceId::new(1).expect("device id"),
        pni_verified: None,
        client_timestamp: ts_millis(ts),
        server_timestamp: ts_millis(ts),
        needs_receipt: false,
        unidentified_sender: false,
        was_plaintext: false,
        server_guid: None,
    }
}

/// A plain text message.
pub fn data_message(sender: &str, ts: u64, body: &str) -> Content {
    Content {
        metadata: metadata(sender, ts),
        body: ContentBody::DataMessage(DataMessage {
            body: Some(body.to_string()),
            timestamp: Some(ts),
            ..Default::default()
        }),
    }
}

/// A delivery/read receipt referring to `ids`.
pub fn receipt(from: &str, typ: i32, ids: &[u64]) -> Content {
    Content {
        metadata: metadata(from, 1_700_000_000_000),
        body: ContentBody::ReceiptMessage(ReceiptMessage {
            r#type: Some(typ),
            timestamp: ids.to_vec(),
        }),
    }
}
