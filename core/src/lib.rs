pub mod attachments;
pub mod commands;
pub mod core;
pub mod demo;
pub mod events;
pub mod messages;
pub mod model;
pub mod reactions;
pub mod receipts;
pub mod store;
pub mod stream;

#[cfg(test)]
mod test_support;

pub use commands::Command;
pub use core::{now_millis, read_receipt_body, SignalCore, CORE_STACK_SIZE, RECONNECT_DELAY};
pub use events::Event;
pub use messages::{
    content_attachments, content_body, content_pointers, content_thread, message_from_content,
};
pub use model::{Chat, Message, MessageStatus, Reaction, Thread};
pub use reactions::{
    active_reaction_emoji, content_reaction, find_target_author, reaction_from_content,
    reaction_message, ReactionError, ReactionUpdate,
};
pub use receipts::{receipt_statuses, status_of, StatusUpdate};
pub use store::{
    chat_list, from_thread, last_inbound_message_id, sent_message, stored_contents, to_thread,
    ThreadError,
};
pub use stream::run_stream_loop;
