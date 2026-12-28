use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::{
    Attachment, Chat, GroupInfo, GroupMember, Message, MessageStatus, Reaction, Thread,
};

/// A small PNG for demo attachments (a flat sunset, 1.4 KB). Embedded so
/// `--demo` renders an inline image with no linked account and no network.
pub const SAMPLE_PHOTO_PNG: &[u8] = include_bytes!("../assets/demo-photo.png");

/// Write [`SAMPLE_PHOTO_PNG`] once into a fresh, owner-only per-process temp
/// directory (never a shared predictable path under `/tmp`) and return its
/// path, so a demo attachment points at real bytes the way a downloaded one
/// does. `None` if the temp dir is unwritable; the bubble then shows a tile.
pub fn sample_photo_path() -> Option<PathBuf> {
    static SAMPLE_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    SAMPLE_PATH.get_or_init(create_private_demo_photo).clone()
}

fn create_private_demo_photo() -> Option<PathBuf> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();

    let mut dir_builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir_builder.mode(0o700);
    }

    for attempt in 0..32u64 {
        let dir = base.join(format!("blip-demo-{pid}-{nonce:x}-{attempt}"));
        match dir_builder.create(&dir) {
            Ok(()) => {
                let path = dir.join("sunset.png");
                let mut opts = std::fs::OpenOptions::new();
                opts.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    opts.mode(0o600);
                }
                let Ok(mut file) = opts.open(&path) else {
                    let _ = std::fs::remove_dir_all(&dir);
                    return None;
                };
                if file.write_all(SAMPLE_PHOTO_PNG).is_err() {
                    let _ = std::fs::remove_dir_all(&dir);
                    return None;
                }
                return Some(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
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
                id: 1_000,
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
                id: 1_060,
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
                id: 1_120,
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
                id: 1_000,
                status: None,
                sender_aci: Some("ada-lovelace".into()),
                sender_name: Some("Ada".into()),
                body: "The engine weaves algebraic patterns.".into(),
                outgoing: false,
                sent_at: 1_000,
                attachments: Vec::new(),
                reactions: Vec::new(),
            },
            Message {
                thread: thread.clone(),
                id: 1_060,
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
                id: 1_120,
                status: None,
                sender_aci: Some("ada-lovelace".into()),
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
        // Our reply sits before the two latest inbound messages, so a derived
        // unread count of 2 matches the badge `--demo` shows on this row.
        Thread::Group(_) => vec![
            Message {
                thread: thread.clone(),
                id: 2_000,
                status: None,
                sender_aci: Some("charles-babbage".into()),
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
                id: 2_030,
                status: Some(MessageStatus::Delivered),
                sender_aci: None,
                sender_name: None,
                body: "I'll bring the diagrams.".into(),
                outgoing: true,
                sent_at: 2_030,
                attachments: Vec::new(),
                reactions: Vec::new(),
            },
            Message {
                thread: thread.clone(),
                id: 2_060,
                status: None,
                sender_aci: Some("ada-lovelace".into()),
                sender_name: Some("Ada Lovelace".into()),
                body: "Count me in — bringing the Bernoulli tables.".into(),
                outgoing: false,
                sent_at: 2_060,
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
                id: 2_090,
                status: None,
                sender_aci: Some("charles-babbage".into()),
                sender_name: Some("Charles".into()),
                body: String::new(),
                outgoing: false,
                sent_at: 2_090,
                attachments: vec![sample_document()],
                reactions: Vec::new(),
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_messages_match_roster_acis_and_increase_in_time() {
        for chat in sample_chats() {
            let messages = sample_messages(&chat.thread);
            let mut previous = 0_u64;
            for message in &messages {
                assert_eq!(message.id, message.sent_at);
                assert!(message.sent_at >= previous);
                previous = message.sent_at;
                assert_eq!(message.thread, chat.thread);
            }
            if let Some(info) = &chat.group {
                let acis: Vec<&str> = info.members.iter().map(|m| m.aci.as_str()).collect();
                for message in &messages {
                    if let Some(aci) = &message.sender_aci {
                        assert!(acis.contains(&aci.as_str()), "sender {aci} not in roster");
                    }
                    for reaction in &message.reactions {
                        assert!(
                            acis.contains(&reaction.reactor_aci.as_str()),
                            "reactor {} not in roster",
                            reaction.reactor_aci
                        );
                    }
                }
            }
            if let Thread::Contact(aci) = &chat.thread {
                for message in messages.iter().filter(|m| !m.outgoing) {
                    assert_eq!(message.sender_aci.as_deref(), Some(aci.as_str()));
                }
            }
        }
    }

    #[test]
    fn sample_photo_uses_private_non_predictable_temp_path() {
        let path = sample_photo_path().expect("demo photo path");
        assert_ne!(
            path,
            std::env::temp_dir().join("blip-demo").join("sunset.png")
        );
        assert_eq!(std::fs::read(&path).expect("read png"), SAMPLE_PHOTO_PNG);
        assert_eq!(
            sample_photo_path().as_ref(),
            Some(&path),
            "reused per process"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            let dir_mode = std::fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
    }
}
