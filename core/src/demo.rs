use crate::model::{Chat, Message, Thread};

pub fn sample_chats() -> Vec<Chat> {
    vec![
        Chat {
            thread: Thread::NoteToSelf,
            title: "Note to Self".into(),
            is_group: false,
        },
        Chat {
            thread: Thread::Contact("ada-lovelace".into()),
            title: "Ada Lovelace".into(),
            is_group: false,
        },
        Chat {
            thread: Thread::Group([2u8; 32]),
            title: "Analytical Engine Club".into(),
            is_group: true,
        },
    ]
}

pub fn sample_messages(thread: &Thread) -> Vec<Message> {
    match thread {
        Thread::NoteToSelf => vec![
            Message {
                thread: thread.clone(),
                id: 1,
                sender_aci: None,
                sender_name: None,
                body: "Bless the Lord o my soul".into(),
                outgoing: true,
                sent_at: 1_000,
            },
            Message {
                thread: thread.clone(),
                id: 2,
                sender_aci: None,
                sender_name: None,
                body: "O my soul\nWorship His Holy Name".into(),
                outgoing: true,
                sent_at: 1_060,
            },
        ],
        Thread::Contact(_) => vec![
            Message {
                thread: thread.clone(),
                id: 10,
                sender_aci: Some("ada".into()),
                sender_name: Some("Ada".into()),
                body: "The engine weaves algebraic patterns.".into(),
                outgoing: false,
                sent_at: 1_000,
            },
            Message {
                thread: thread.clone(),
                id: 11,
                sender_aci: None,
                sender_name: None,
                body: "Just like the Jacquard loom weaves flowers and leaves.".into(),
                outgoing: true,
                sent_at: 1_060,
            },
        ],
        Thread::Group(_) => vec![
            Message {
                thread: thread.clone(),
                id: 20,
                sender_aci: Some("charles".into()),
                sender_name: Some("Charles".into()),
                body: "Meeting at 6 to discuss the punch cards?".into(),
                outgoing: false,
                sent_at: 2_000,
            },
            Message {
                thread: thread.clone(),
                id: 21,
                sender_aci: None,
                sender_name: None,
                body: "I'll bring the diagrams.".into(),
                outgoing: true,
                sent_at: 2_060,
            },
        ],
    }
}
