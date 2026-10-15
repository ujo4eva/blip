//! Delivery and read receipts.
//!
//! Signal reports the state of *our* outgoing messages with a
//! `ReceiptMessage`: the `type` says how far it got and the repeated
//! `timestamp` field holds the timestamps of the messages it refers to (the
//! field is named after the protocol, not after what it means).
//!
//! Everything here is pure so the mapping can be tested with fixtures; the
//! sending half lives in `Session::mark_read`.

use presage::libsignal_service::content::{Content, ContentBody, ReceiptMessage};
use presage::proto::receipt_message::Type;
use presage::store::Thread as PresageThread;

use crate::model::{MessageStatus, Thread};
use crate::store::to_thread;

/// One outgoing message's state moved forward.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusUpdate {
    pub thread: Thread,
    pub message_id: u64,
    pub status: MessageStatus,
}

/// Map a `ReceiptMessage` type onto our status ladder.
///
/// `Viewed` is a story receipt; it means at least as much as `Read`.
pub fn status_of(typ: i32) -> Option<MessageStatus> {
    match Type::try_from(typ).ok()? {
        Type::Delivery => Some(MessageStatus::Delivered),
        Type::Read | Type::Viewed => Some(MessageStatus::Read),
    }
}

/// The status updates a received `Content` carries, if it is a receipt.
pub fn receipt_statuses(content: &Content, our_aci: &str) -> Vec<StatusUpdate> {
    let ContentBody::ReceiptMessage(ReceiptMessage {
        r#type,
        timestamp,
    }) = &content.body
    else {
        return Vec::new();
    };
    let Some(status) = r#type.and_then(|typ| status_of(*typ)) else {
        return Vec::new();
    };
    // A receipt refers to messages *we* sent, so it belongs to the thread of
    // whoever sent the receipt (the peer, or us for our own other device).
    let Ok(thread) = PresageThread::try_from(content) else {
        return Vec::new();
    };
    let thread = to_thread(&thread, our_aci);
    timestamp
        .iter()
        .map(|message_id| StatusUpdate {
            thread: thread.clone(),
            message_id: *message_id,
            status,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::ThreadError;
    use crate::test_support::{data_message, receipt};

    const PEER: &str = "74e246a8-1f2f-4a1a-8e4e-1d6b0a4a5c17";
    const US: &str = "40dba174-2a56-4a6b-9a4e-2f8b26f9a0d3";

    #[test]
    fn delivery_receipt_marks_every_referenced_message() {
        let updates = receipt_statuses(&receipt(PEER, Type::Delivery as i32, &[1, 2]), US);
        assert_eq!(
            updates,
            vec![
                StatusUpdate {
                    thread: Thread::Contact(PEER.into()),
                    message_id: 1,
                    status: MessageStatus::Delivered,
                },
                StatusUpdate {
                    thread: Thread::Contact(PEER.into()),
                    message_id: 2,
                    status: MessageStatus::Delivered,
                },
            ]
        );
    }

    #[test]
    fn read_and_viewed_receipts_both_mean_read() {
        assert_eq!(status_of(Type::Read as i32), Some(MessageStatus::Read));
        assert_eq!(status_of(Type::Viewed as i32), Some(MessageStatus::Read));
        assert_eq!(status_of(Type::Delivery as i32), Some(MessageStatus::Delivered));
        assert_eq!(status_of(99), None, "unknown receipt types are ignored");
        assert_eq!(status_of(-1), None);
    }

    /// A receipt from one of our other devices collapses onto Note to Self.
    #[test]
    fn receipt_from_our_own_device_is_note_to_self() {
        let updates = receipt_statuses(&receipt(US, Type::Read as i32, &[7]), US);
        assert_eq!(updates[0].thread, Thread::NoteToSelf);
        assert_eq!(updates[0].status, MessageStatus::Read);
    }

    #[test]
    fn non_receipts_carry_no_status() {
        let content = data_message(PEER, 1, "hi");
        assert!(receipt_statuses(&content, US).is_empty());
    }

    #[test]
    fn a_receipt_with_no_type_is_ignored() {
        let mut content = receipt(PEER, Type::Delivery as i32, &[1]);
        if let ContentBody::ReceiptMessage(receipt) = &mut content.body {
            receipt.r#type = None;
        }
        assert!(receipt_statuses(&content, US).is_empty());
    }

    #[test]
    fn an_empty_receipt_reports_nothing() {
        let content = receipt(PEER, Type::Read as i32, &[]);
        assert!(receipt_statuses(&content, US).is_empty());
    }

    #[test]
    fn status_merge_never_goes_backwards() {
        assert_eq!(
            MessageStatus::Read.merge(MessageStatus::Delivered),
            MessageStatus::Read
        );
        assert_eq!(
            MessageStatus::Delivered.merge(MessageStatus::Read),
            MessageStatus::Read
        );
        assert_eq!(
            MessageStatus::Sent.merge(MessageStatus::Delivered),
            MessageStatus::Delivered
        );
    }

    #[test]
    fn thread_errors_are_unrelated_to_receipts() {
        // Guards the refactor: from_thread no longer panics.
        assert!(matches!(
            crate::store::from_thread(&Thread::NoteToSelf, ""),
            Err(ThreadError::MissingAci)
        ));
    }
}