use std::path::PathBuf;

use crate::model::{
    Attachment, Chat, GroupInfo, GroupMember, Message, MessageStatus, Reaction, Thread,
};

/// A small PNG for demo attachments (a flat sunset, 1.4 KB). Embedded so
/// `--demo` renders an inline image with no linked account and no network.
pub const SAMPLE_PHOTO_PNG: &[u8] = include_bytes!("../assets/demo-photo.png");

/// Write [`SAMPLE_PHOTO_PNG`] to a temp file once and return its path, so a
/// demo attachment can point at real bytes the way a downloaded one does.
/// `None` if the temp dir is unwritable; the bubble then shows a file tile.
pub fn sample_photo_path() -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("blip-demo");
    let path = dir.join("sunset.png");
    if !path.is_file() {
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::write(&path, SAMPLE_PHOTO_PNG).ok()?;
    }
    Some(path)
}

/// A demo photo, already "downloaded": it renders inline.
fn sample_photo() -> Attachment {
    Attachment {
        content_type: "image/png".into(),
        file_name: Some("sunset.png".into()),
        size: Some(SAMPLE_PHOTO_PNG.len() as u32),
        width: Some(480),
        height: Some(320),
        caption: None,
        digest: Some("5a".repeat(32)),
        local_path: sample_photo_path(),
        flags: 0,
    }
}

/// A demo document not downloaded yet: it renders as a file tile.
fn sample_document() -> Attachment {
    Attachment {
        content_type: "application/pdf".into(),
        file_name: Some("punch-card-diagrams.pdf".into()),
        size: Some(2_411_520),
        width: None,
        height: None,
        caption: None,
        digest: Some("d0".repeat(32)),
        local_path: None,
        flags: 0,
    }
}

pub fn sample_chats() -> Vec<Chat> {
    vec![
        Chat {
            thread: Thread::NoteToSelf,
            title: "Note to Self".into(),
            is_group: false,
            group: None,
        },
        Chat {
            thread: Thread::Contact("ada-lovelace".into()),
            title: "Ada Lovelace".into(),
            is_group: false,
            group: None,
        },
        Chat {
            thread: Thread::Group([2u8; 32]),
            title: "Analytical Engine Club".into(),
            is_group: true,
            group: Some(GroupInfo {
                description: Some("Notes, punch cards, and scheduling for Engine #2.".into()),
                members: vec![
                    GroupMember {
                        aci: "demo-self".into(),
                        name: "You".into(),
                        is_admin: true,
                        is_self: true,
                    },
                    GroupMember {
                        aci: "ada-lovelace".into(),
                        name: "Ada Lovelace".into(),
                        is_admin: true,
                        is_self: false,
                    },
                    GroupMember {
                        aci: "charles-babbage".into(),
                        name: "Charles Babbage".into(),
                        is_admin: false,
                        is_self: false,
                    },
                ],
                pending_count: 1,
            }),
        },
    ]
}

pub fn sample_messages(thread: &Thread) -> Vec<Message> {
    match thread {
        Thread::NoteToSelf => vec![
            Message {
                thread: thread.clone(),
                id: 1,
                status: Some(MessageStatus::Read),
                sender_aci: None,
                sender_name: None,
                body: "Bless the Lord o my soul".into(),
                outgoing: true,
                sent_at: 1_000,
                attachments: Vec::new(),
                reactions: Vec::new(),
            },
            Message {
                thread: thread.clone(),
                id: 2,
                status: Some(MessageStatus::Delivered),
                sender_aci: None,
                sender_name: None,
                body: "O my soul\nWorship His Holy Name".into(),
                outgoing: true,
                sent_at: 1_060,
                attachments: Vec::new(),
                reactions: Vec::new(),
            },
            Message {
                thread: thread.clone(),
                id: 3,
                status: Some(MessageStatus::Sent),
                sender_aci: None,
                sender_name: None,
                body: String::new(),
                outgoing: true,
                sent_at: 1_120,
                attachments: vec![sample_photo()],
                reactions: Vec::new(),
            },
        ],
        Thread::Contact(_) => vec![
            Message {
                thread: thread.clone(),
                id: 10,
                status: None,
                sender_aci: Some("ada".into()),
                sender_name: Some("Ada".into()),
                body: "The engine weaves algebraic patterns.".into(),
                outgoing: false,
                sent_at: 1_000,
                attachments: Vec::new(),
                reactions: Vec::new(),
            },
            Message {
                thread: thread.clone(),
                id: 11,
                status: Some(MessageStatus::Delivered),
                sender_aci: None,
                sender_name: None,
                body: "Just like the Jacquard loom weaves flowers and leaves.".into(),
                outgoing: true,
                sent_at: 1_060,
                attachments: Vec::new(),
                reactions: Vec::new(),
            },
            Message {
                thread: thread.clone(),
                id: 12,
                status: None,
                sender_aci: Some("ada".into()),
                sender_name: Some("Ada".into()),
                body: "The view from the workshop tonight.".into(),
                outgoing: false,
                sent_at: 1_120,
                attachments: vec![sample_photo()],
                reactions: vec![Reaction {
                    emoji: "❤️".into(),
                    reactor_aci: "demo-self".into(),
                    reactor_name: None,
                    outgoing: true,
                }],
            },
        ],
        Thread::Group(_) => vec![
            Message {
                thread: thread.clone(),
                id: 20,
                status: None,
                sender_aci: Some("charles".into()),
                sender_name: Some("Charles".into()),
                body: "Meeting at 6 to discuss the punch cards?".into(),
                outgoing: false,
                sent_at: 2_000,
                attachments: Vec::new(),
                reactions: vec![
                    Reaction {
                        emoji: "👍".into(),
                        reactor_aci: "ada-lovelace".into(),
                        reactor_name: Some("Ada Lovelace".into()),
                        outgoing: false,
                    },
                    Reaction {
                        emoji: "👍".into(),
                        reactor_aci: "demo-self".into(),
                        reactor_name: None,
                        outgoing: true,
                    },
                ],
            },
            Message {
                thread: thread.clone(),
                id: 23,
                status: None,
                sender_aci: Some("ada-lovelace".into()),
                sender_name: Some("Ada Lovelace".into()),
                body: "Count me in — bringing the Bernoulli tables.".into(),
                outgoing: false,
                sent_at: 2_015,
                attachments: Vec::new(),
                reactions: vec![Reaction {
                    emoji: "😂".into(),
                    reactor_aci: "charles-babbage".into(),
                    reactor_name: Some("Charles Babbage".into()),
                    outgoing: false,
                }],
            },
            Message {
                thread: thread.clone(),
                id: 22,
                status: None,
                sender_aci: Some("charles".into()),
                sender_name: Some("Charles".into()),
                body: String::new(),
                outgoing: false,
                sent_at: 2_030,
                attachments: vec![sample_document()],
                reactions: Vec::new(),
            },
            Message {
                thread: thread.clone(),
                id: 21,
                status: Some(MessageStatus::Delivered),
                sender_aci: None,
                sender_name: None,
                body: "I'll bring the diagrams.".into(),
                outgoing: true,
                sent_at: 2_060,
                attachments: Vec::new(),
                reactions: Vec::new(),
            },
        ],
    }
}
