use crate::model::Message;

pub enum Event {
    Linked,
    LinkFailed(String),
    MessageIn(Message),
    Receipt { message_id: u64, kind: ReceiptKind },
    AttachmentReady { message_id: u64 },
    Error(String),
}

pub enum ReceiptKind {
    Delivered,
    Read,
}
