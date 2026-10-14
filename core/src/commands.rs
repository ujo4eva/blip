use std::path::PathBuf;

pub enum Command {
    Link,
    SendText { chat_id: u64, body: String },
    SendAttachment { chat_id: u64, path: PathBuf, caption: Option<String> },
    SendReaction { message_id: u64, emoji: String, remove: bool },
    MarkRead { chat_id: u64 },
    ShutDown,
}
