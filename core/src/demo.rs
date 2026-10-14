use crate::model::{Chat, ChatKind, Message};

pub fn sample_chats() -> Vec<Chat> {
    vec![
        Chat { id: 1, name: "Ada Lovelace".into(), kind: ChatKind::OneToOne },
        Chat { id: 2, name: "Analytical Engine Club".into(), kind: ChatKind::Group },
    ]
}

pub fn sample_messages(chat_id: u64) -> Vec<Message> {
    match chat_id {
        1 => vec![
            Message { id: 10, chat_id, sender: Some("Ada".into()), body: "The engine weaves algebraic patterns.".into(), outgoing: false, sent_at: 1_000 },
            Message { id: 11, chat_id, sender: None, body: "Just like the Jacquard loom weaves flowers and leaves.".into(), outgoing: true, sent_at: 1_060 },
        ],
        2 => vec![
            Message { id: 20, chat_id, sender: Some("Charles".into()), body: "Meeting at 6 to discuss the punch cards?".into(), outgoing: false, sent_at: 2_000 },
            Message { id: 21, chat_id, sender: None, body: "I'll bring the diagrams.".into(), outgoing: true, sent_at: 2_060 },
        ],
        _ => Vec::new(),
    }
}
