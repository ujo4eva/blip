//! Chat-list and message bookkeeping, kept free of egui so it can be tested.
//!
//! These are the state-machine rules the window draws from: chats appear in
//! list order, messages land in their thread, and nothing is ever rendered
//! twice. Live bugs pinned by the tests below:
//!   - a chat could be appended twice (duplicate rows in the sidebar)
//!   - a message arriving twice (stream echo *and* send echo) rendered twice
//!   - a message for an unknown thread created a chat with a `contact:…`
//!     title instead of the sender's name

use blip_core::{Chat, GroupInfo, Message, MessageStatus, Reaction, Thread};

/// Sidebar filter chip selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChatFilter {
    #[default]
    All,
    Unread,
    Groups,
}

/// One row in the sidebar, plus the messages it holds.
pub struct ChatEntry {
    pub thread: Thread,
    pub title: String,
    pub is_group: bool,
    pub group: Option<GroupInfo>,
    pub messages: Vec<Message>,
    pub unread_count: usize,
}

/// Add a chat if it isn't in the list yet, or refresh its title and group
/// metadata in place without reordering or dropping its messages.
///
/// When refreshed group members or contact titles resolve a participant's
/// name (e.g. after background Signal profile hydration), existing inbound
/// messages and reaction tooltips in that thread are updated in place too.
pub fn upsert_chat(chats: &mut Vec<ChatEntry>, chat: Chat) {
    if let Some(entry) = chats.iter_mut().find(|entry| entry.thread == chat.thread) {
        entry.title = chat.title;
        entry.is_group = chat.is_group;
        entry.group = chat.group;
        refresh_participant_names(entry);
        return;
    }
    chats.push(ChatEntry {
        thread: chat.thread,
        title: chat.title,
        is_group: chat.is_group,
        group: chat.group,
        messages: Vec::new(),
        unread_count: 0,
    });
}

/// Backfill `sender_name` and `reactor_name` on already-loaded messages once
/// `Event::Chats` resolves human names for participants.
fn refresh_participant_names(entry: &mut ChatEntry) {
    if let Some(group) = &entry.group {
        for message in &mut entry.messages {
            if !message.outgoing {
                if let Some(aci) = message.sender_aci.as_deref() {
                    if let Some(member) = group.members.iter().find(|m| m.aci == aci) {
                        message.sender_name = Some(member.name.clone());
                    }
                }
            }
            for reaction in &mut message.reactions {
                if !reaction.outgoing {
                    if let Some(member) =
                        group.members.iter().find(|m| m.aci == reaction.reactor_aci)
                    {
                        reaction.reactor_name = Some(member.name.clone());
                    }
                }
            }
        }
    } else if let Thread::Contact(contact_aci) = &entry.thread {
        let title = entry.title.clone();
        for message in &mut entry.messages {
            if !message.outgoing && message.sender_aci.as_deref() == Some(contact_aci.as_str()) {
                message.sender_name = Some(title.clone());
            }
            for reaction in &mut message.reactions {
                if !reaction.outgoing && reaction.reactor_aci == *contact_aci {
                    reaction.reactor_name = Some(title.clone());
                }
            }
        }
    }
}

/// Add a message to its thread, creating the thread if it is new.
/// Messages already present (same `id`) are dropped.
/// Returns `(chat_index, inserted)` so callers can update unread state for
/// genuinely new live inbound messages.
pub fn push_message(chats: &mut Vec<ChatEntry>, message: Message) -> (usize, bool) {
    let idx = match chats
        .iter()
        .position(|entry| entry.thread == message.thread)
    {
        Some(idx) => idx,
        None => {
            // A message can arrive before the chat list does; give the row a
            // usable title even then.
            let title = match &message.thread {
                Thread::NoteToSelf => "Note to Self".to_string(),
                Thread::Group(_) => message.thread.to_string(),
                Thread::Contact(_) => match &message.sender_name {
                    Some(name) => name.clone(),
                    None => message.thread.to_string(),
                },
            };
            chats.push(ChatEntry {
                thread: message.thread.clone(),
                title,
                is_group: matches!(message.thread, Thread::Group(_)),
                group: None,
                messages: Vec::new(),
                unread_count: 0,
            });
            chats.len() - 1
        }
    };
    let entry = &mut chats[idx];
    if entry
        .messages
        .iter()
        .all(|existing| existing.id != message.id)
    {
        entry.messages.push(message);
        (idx, true)
    } else {
        (idx, false)
    }
}

/// Newest message timestamp in a chat (`0` when empty), used for sorting.
pub fn last_activity_ts(entry: &ChatEntry) -> u64 {
    entry
        .messages
        .iter()
        .map(|m| m.sent_at.max(m.id))
        .max()
        .unwrap_or(0)
}

/// Indices into `chats` matching `filter` and case-insensitive `query`,
/// sorted by most recent activity descending (with original order as tie-breaker).
pub fn visible_chat_indices(chats: &[ChatEntry], query: &str, filter: ChatFilter) -> Vec<usize> {
    let needle = query.trim().to_lowercase();
    let mut indices: Vec<usize> = chats
        .iter()
        .enumerate()
        .filter(|(_, entry)| match filter {
            ChatFilter::All => true,
            ChatFilter::Unread => entry.unread_count > 0,
            ChatFilter::Groups => entry.is_group,
        })
        .filter(|(_, entry)| {
            if needle.is_empty() {
                return true;
            }
            if entry.title.to_lowercase().contains(&needle) {
                return true;
            }
            if let Some(group) = &entry.group {
                if group
                    .members
                    .iter()
                    .any(|m| m.name.to_lowercase().contains(&needle))
                {
                    return true;
                }
            }
            let (_, preview) = chat_preview(entry);
            preview.to_lowercase().contains(&needle)
        })
        .map(|(idx, _)| idx)
        .collect();

    indices.sort_by(|&a, &b| {
        last_activity_ts(&chats[b])
            .cmp(&last_activity_ts(&chats[a]))
            .then_with(|| a.cmp(&b))
    });
    indices
}

/// Single-line preview and optional outgoing delivery status for a chat row.
pub fn chat_preview(entry: &ChatEntry) -> (Option<MessageStatus>, String) {
    let Some(last) = entry.messages.last() else {
        return (None, String::new());
    };
    let status = last.status.filter(|_| last.outgoing);
    let collapsed = collapse_whitespace(&last.body);

    let content = if !collapsed.is_empty() {
        if let Some(att) = last.attachments.first() {
            format!("{}: {collapsed}", attachment_preview_label(att))
        } else {
            collapsed
        }
    } else if let Some(att) = last.attachments.first() {
        attachment_preview_label(att)
    } else {
        String::new()
    };

    let preview = if entry.is_group && !last.outgoing {
        if let Some(sender) = last.sender_name.as_deref().filter(|s| !s.is_empty()) {
            let short = sender.split_whitespace().next().unwrap_or(sender);
            if content.is_empty() {
                short.to_string()
            } else {
                format!("{short}: {content}")
            }
        } else {
            content
        }
    } else {
        content
    };

    (status, preview)
}

fn attachment_preview_label(att: &blip_core::model::Attachment) -> String {
    match att.content_type.split('/').next().unwrap_or_default() {
        "image" => "Photo".to_string(),
        "video" => "Video".to_string(),
        "audio" => "Audio".to_string(),
        _ => att
            .file_name
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or("File")
            .to_string(),
    }
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Apply a delivery/read status to one of our outgoing messages.
///
/// Receipts can arrive out of order (a read receipt from another of our
/// devices before the peer's delivery receipt), so status only ever moves
/// forward. Unknown message ids are ignored: a receipt may refer to a message
/// that is not in the open transcript.
pub fn set_status(
    chats: &mut [ChatEntry],
    thread: &Thread,
    message_id: u64,
    status: MessageStatus,
) {
    let Some(entry) = chats.iter_mut().find(|entry| &entry.thread == thread) else {
        return;
    };
    let Some(message) = entry.messages.iter_mut().find(|m| m.id == message_id) else {
        return;
    };
    message.status = Some(match message.status {
        Some(current) => current.merge(status),
        None => status,
    });
}

/// Record that a downloaded attachment is now on disk.
///
/// A download can finish after more messages arrived, so the message is
/// found by id and the attachment by digest, not by position. Unknown
/// combinations are ignored: the transcript may have changed since the
/// download was requested.
/// Record that a downloaded attachment is now on disk.
///
/// A download can finish after more messages arrived, so the message is
/// found by id and the attachment by digest, not by position. Unknown
/// combinations are ignored: the transcript may have changed since the
/// download was requested.
pub fn set_attachment_path(
    chats: &mut [ChatEntry],
    thread: &Thread,
    message_id: u64,
    digest: &str,
    path: &std::path::Path,
) {
    let Some(entry) = chats.iter_mut().find(|entry| &entry.thread == thread) else {
        return;
    };
    let Some(message) = entry.messages.iter_mut().find(|m| m.id == message_id) else {
        return;
    };
    for attachment in &mut message.attachments {
        if attachment.digest.as_deref() == Some(digest) {
            attachment.local_path = Some(path.to_path_buf());
        }
    }
}

/// Apply one reaction add, replacement, or removal to its target message.
///
/// Signal allows at most one active reaction per reactor per message, so any
/// previous reaction from the same `reactor_aci` is replaced (or cleared when
/// `remove` is true). Unknown threads or message ids are silently ignored —
/// peers may react to messages sent before blip was linked.
pub fn apply_reaction(
    chats: &mut [ChatEntry],
    thread: &Thread,
    target_message_id: u64,
    reaction: Reaction,
    remove: bool,
) {
    let Some(entry) = chats.iter_mut().find(|entry| &entry.thread == thread) else {
        return;
    };
    let Some(message) = entry
        .messages
        .iter_mut()
        .find(|m| m.id == target_message_id)
    else {
        return;
    };
    message
        .reactions
        .retain(|existing| existing.reactor_aci != reaction.reactor_aci);
    if !remove {
        message.reactions.push(reaction);
    }
}

/// The newest message id in a thread that still needs a read receipt.
///
/// Returns `None` when there is nothing new to acknowledge, so the UI does not
/// ask the core to send a receipt for a message already acknowledged.
pub fn unread_message_id(
    chats: &[ChatEntry],
    thread: &Thread,
    last_read: Option<u64>,
) -> Option<u64> {
    let entry = chats.iter().find(|entry| &entry.thread == thread)?;
    entry
        .messages
        .iter()
        // Only their messages need a receipt from us.
        .filter(|message| !message.outgoing)
        .map(|message| message.id)
        .filter(|id| last_read.is_none_or(|last| *id > last))
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACI: &str = "74e246a8-1f2f-4a1a-8e4e-1d6b0a4a5c17";

    fn chat(thread: Thread, title: &str) -> Chat {
        Chat {
            is_group: matches!(thread, Thread::Group(_)),
            thread,
            title: title.to_string(),
            group: None,
        }
    }

    fn message(thread: Thread, id: u64, body: &str, sender: Option<&str>) -> Message {
        Message {
            thread,
            id,
            sender_aci: sender.map(|s| s.to_string()),
            sender_name: sender.map(|s| format!("{s} name")),
            body: body.to_string(),
            outgoing: sender.is_none(),
            status: None,
            sent_at: id,
            attachments: Vec::new(),
            reactions: Vec::new(),
        }
    }

    #[test]
    fn upsert_keeps_bootstrap_order_and_never_duplicates() {
        let mut chats = Vec::new();
        let nts = Thread::NoteToSelf;
        let peer = Thread::Contact(ACI.into());
        upsert_chat(&mut chats, chat(nts.clone(), "Note to Self"));
        upsert_chat(&mut chats, chat(peer.clone(), "Peer"));

        // Chats arrive repeatedly (reconnect, re-bootstrap): no dupes.
        upsert_chat(&mut chats, chat(nts.clone(), "Note to Self"));
        upsert_chat(&mut chats, chat(peer.clone(), "Peer"));

        assert_eq!(chats.len(), 2);
        assert_eq!(chats[0].thread, nts);
        assert_eq!(chats[1].thread, peer);
    }

    #[test]
    fn messages_land_in_their_thread_in_event_order() {
        let mut chats = vec![ChatEntry {
            thread: Thread::NoteToSelf,
            title: "Note to Self".into(),
            is_group: false,
            group: None,
            messages: Vec::new(),
            unread_count: 0,
        }];
        let peer = Thread::Contact(ACI.into());
        chats.push(ChatEntry {
            thread: peer.clone(),
            title: "Peer".into(),
            is_group: false,
            group: None,
            messages: Vec::new(),
            unread_count: 0,
        });

        push_message(&mut chats, message(peer.clone(), 2, "second", Some(ACI)));
        push_message(&mut chats, message(peer.clone(), 1, "first", Some(ACI)));
        push_message(&mut chats, message(Thread::NoteToSelf, 3, "self", None));

        // History bootstrap replays oldest-first, so order is event order.
        let bodies: Vec<&str> = chats[1].messages.iter().map(|m| m.body.as_str()).collect();
        assert_eq!(bodies, vec!["second", "first"]);
        assert_eq!(chats[0].messages.len(), 1);
    }

    /// Bug: an echo arriving both from the stream and from the store showed up
    /// twice in the transcript.
    #[test]
    fn a_message_is_never_pushed_twice() {
        let mut chats = Vec::new();
        let peer = Thread::Contact(ACI.into());
        let msg = message(peer.clone(), 1_700_000_000_000, "hi", Some(ACI));

        push_message(&mut chats, msg.clone());
        push_message(&mut chats, msg.clone());
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].messages.len(), 1);
    }

    /// A download finishing late must still land on the right message and
    /// the right attachment, and must leave other attachments alone.
    #[test]
    fn a_downloaded_path_lands_on_its_message_and_digest() {
        use blip_core::model::Attachment;

        let mut chats = vec![ChatEntry {
            thread: Thread::Contact(ACI.into()),
            title: "Peer".into(),
            is_group: false,
            group: None,
            unread_count: 0,
            messages: vec![
                message(Thread::Contact(ACI.into()), 1, "text", Some(ACI)),
                {
                    let mut m = message(Thread::Contact(ACI.into()), 2, "", Some(ACI));
                    m.attachments = vec![
                        Attachment {
                            content_type: "image/jpeg".into(),
                            file_name: Some("a.jpg".into()),
                            size: Some(10),
                            width: None,
                            height: None,
                            caption: None,
                            digest: Some("a".repeat(64)),
                            local_path: None,
                            flags: 0,
                        },
                        Attachment {
                            content_type: "image/png".into(),
                            file_name: Some("b.png".into()),
                            size: Some(20),
                            width: None,
                            height: None,
                            caption: None,
                            digest: Some("b".repeat(64)),
                            local_path: None,
                            flags: 0,
                        },
                    ];
                    m
                },
            ],
        }];

        set_attachment_path(
            &mut chats,
            &Thread::Contact(ACI.into()),
            2,
            "a".repeat(64).as_str(),
            std::path::Path::new("/tmp/cache/a"),
        );

        let attachments = &chats[0].messages[1].attachments;
        assert_eq!(
            attachments[0].local_path.as_deref(),
            Some(std::path::Path::new("/tmp/cache/a")),
        );
        assert_eq!(attachments[1].local_path, None, "untouched attachment");
        assert_eq!(chats[0].messages[0].attachments.len(), 0);

        // Unknown message / thread combinations are no-ops, never panics.
        set_attachment_path(
            &mut chats,
            &Thread::Contact(ACI.into()),
            99,
            "b".repeat(64).as_str(),
            std::path::Path::new("/tmp/cache/b"),
        );
        set_attachment_path(
            &mut chats,
            &Thread::NoteToSelf,
            2,
            "b".repeat(64).as_str(),
            std::path::Path::new("/tmp/cache/b"),
        );
    }

    /// The chat list is not always bootstrapped before history arrives.
    #[test]
    fn an_unknown_thread_is_created_with_a_sensible_title() {
        let mut chats = Vec::new();
        push_message(
            &mut chats,
            message(Thread::Contact(ACI.into()), 1, "first ever", Some(ACI)),
        );
        assert_eq!(chats[0].title, format!("{ACI} name"), "sender name wins");

        let mut chats = Vec::new();
        push_message(&mut chats, message(Thread::NoteToSelf, 1, "note", None));
        assert_eq!(chats[0].title, "Note to Self");
        assert!(!chats[0].is_group);

        let mut chats = Vec::new();
        push_message(
            &mut chats,
            message(Thread::Group([7u8; 32]), 1, "in a group", Some(ACI)),
        );
        assert!(chats[0].is_group);
        assert!(
            chats[0].title.starts_with("group:"),
            "got {:?}",
            chats[0].title
        );
    }

    /// The send echo and the history replay must land in the same row, not two.
    #[test]
    fn echo_and_history_replay_collapse_into_one_entry() {
        let mut chats = vec![ChatEntry {
            thread: Thread::Contact(ACI.into()),
            title: "Peer".into(),
            is_group: false,
            group: None,
            messages: Vec::new(),
            unread_count: 0,
        }];
        let sent = message(Thread::Contact(ACI.into()), 42, "mine", None);

        upsert_chat(&mut chats, chat(Thread::Contact(ACI.into()), "Peer"));
        push_message(&mut chats, sent.clone());
        // The same message arrives again from the store replay.
        push_message(&mut chats, sent);

        assert_eq!(chats.len(), 1, "no duplicate chat row");
        assert_eq!(chats[0].messages.len(), 1);
    }

    fn outgoing_message(id: u64, status: Option<MessageStatus>) -> Message {
        Message {
            thread: Thread::Contact(ACI.into()),
            id,
            sender_aci: None,
            sender_name: None,
            body: format!("mine {id}"),
            outgoing: true,
            status,
            sent_at: id,
            attachments: Vec::new(),
            reactions: Vec::new(),
        }
    }

    fn chat_with(messages: Vec<Message>) -> Vec<ChatEntry> {
        vec![ChatEntry {
            thread: Thread::Contact(ACI.into()),
            title: "Peer".into(),
            is_group: false,
            group: None,
            messages,
            unread_count: 0,
        }]
    }

    #[test]
    fn a_receipt_moves_the_message_forward() {
        let mut chats = chat_with(vec![outgoing_message(1, Some(MessageStatus::Sent))]);
        let thread = Thread::Contact(ACI.into());

        set_status(&mut chats, &thread, 1, MessageStatus::Delivered);
        assert_eq!(chats[0].messages[0].status, Some(MessageStatus::Delivered));

        set_status(&mut chats, &thread, 1, MessageStatus::Read);
        assert_eq!(chats[0].messages[0].status, Some(MessageStatus::Read));
    }

    /// Bug class: a late delivery receipt must not un-read a message.
    #[test]
    fn status_never_goes_backwards() {
        let mut chats = chat_with(vec![outgoing_message(1, Some(MessageStatus::Read))]);
        let thread = Thread::Contact(ACI.into());

        set_status(&mut chats, &thread, 1, MessageStatus::Delivered);
        assert_eq!(chats[0].messages[0].status, Some(MessageStatus::Read));
    }

    #[test]
    fn a_receipt_for_an_unknown_message_is_ignored() {
        let mut chats = chat_with(vec![outgoing_message(1, Some(MessageStatus::Sent))]);

        // Unknown message id.
        set_status(
            &mut chats,
            &Thread::Contact(ACI.into()),
            999,
            MessageStatus::Read,
        );
        // Unknown thread.
        set_status(
            &mut chats,
            &Thread::Contact("someone-else".into()),
            1,
            MessageStatus::Read,
        );
        assert_eq!(chats[0].messages[0].status, Some(MessageStatus::Sent));
    }

    #[test]
    fn a_message_with_no_status_yet_takes_the_first_receipt() {
        let mut chats = chat_with(vec![outgoing_message(1, None)]);
        set_status(
            &mut chats,
            &Thread::Contact(ACI.into()),
            1,
            MessageStatus::Delivered,
        );
        assert_eq!(chats[0].messages[0].status, Some(MessageStatus::Delivered));
    }

    #[test]
    fn the_newest_inbound_message_is_the_one_to_acknowledge() {
        let thread = Thread::Contact(ACI.into());
        let chats = chat_with(vec![
            message(thread.clone(), 1, "one", Some(ACI)),
            message(thread.clone(), 5, "five", Some(ACI)),
            outgoing_message(9, Some(MessageStatus::Sent)),
            message(thread.clone(), 7, "seven", Some(ACI)),
        ]);

        assert_eq!(unread_message_id(&chats, &thread, None), Some(7));
        assert_eq!(unread_message_id(&chats, &thread, Some(7)), None);
        assert_eq!(unread_message_id(&chats, &thread, Some(5)), Some(7));
        assert_eq!(
            unread_message_id(&chats, &Thread::NoteToSelf, None),
            None,
            "an unknown thread has nothing to acknowledge"
        );
    }

    /// Bug: if a group message arrived before the chat list refresh, the row
    /// was stuck forever with a `group:[...]` fallback title and no metadata.
    #[test]
    fn upsert_chat_updates_title_and_group_info_in_place_preserving_messages() {
        use blip_core::GroupMember;

        let group_thread = Thread::Group([7u8; 32]);
        let mut chats = Vec::new();
        push_message(
            &mut chats,
            message(group_thread.clone(), 1, "hello group", Some(ACI)),
        );
        assert!(chats[0].title.starts_with("group:"));
        assert_eq!(chats[0].messages.len(), 1);

        let info = GroupInfo {
            description: Some("Team chat".into()),
            members: vec![GroupMember {
                aci: ACI.into(),
                name: "Peer".into(),
                is_admin: true,
                is_self: false,
            }],
            pending_count: 1,
        };
        upsert_chat(
            &mut chats,
            Chat {
                thread: group_thread.clone(),
                title: "Engineering".into(),
                is_group: true,
                group: Some(info.clone()),
            },
        );

        assert_eq!(chats.len(), 1, "updated in place, never duplicated");
        assert_eq!(chats[0].title, "Engineering");
        assert_eq!(chats[0].group, Some(info));
        assert_eq!(chats[0].messages.len(), 1, "existing messages preserved");
        assert_eq!(
            chats[0].messages[0].sender_name.as_deref(),
            Some("Peer"),
            "existing inbound message sender name refreshed from resolved member roster"
        );
    }

    #[test]
    fn apply_reaction_adds_replaces_removes_and_ignores_unknown_targets() {
        let thread = Thread::Contact(ACI.into());
        let mut chats = chat_with(vec![message(thread.clone(), 10, "hi", Some(ACI))]);

        let ours = |emoji: &str| Reaction {
            emoji: emoji.into(),
            reactor_aci: "self-aci".into(),
            reactor_name: None,
            outgoing: true,
        };
        let theirs = |emoji: &str| Reaction {
            emoji: emoji.into(),
            reactor_aci: ACI.into(),
            reactor_name: Some("Peer".into()),
            outgoing: false,
        };

        // Add our reaction and peer's reaction.
        apply_reaction(&mut chats, &thread, 10, ours("👍"), false);
        apply_reaction(&mut chats, &thread, 10, theirs("😂"), false);
        assert_eq!(chats[0].messages[0].reactions.len(), 2);

        // Changing our reaction replaces only ours (1 per reactor per message).
        apply_reaction(&mut chats, &thread, 10, ours("❤️"), false);
        let emojis: Vec<(&str, &str)> = chats[0].messages[0]
            .reactions
            .iter()
            .map(|r| (r.reactor_aci.as_str(), r.emoji.as_str()))
            .collect();
        assert_eq!(emojis, vec![(ACI, "😂"), ("self-aci", "❤️")]);

        // Removing clears only ours.
        apply_reaction(&mut chats, &thread, 10, ours("❤️"), true);
        assert_eq!(chats[0].messages[0].reactions, vec![theirs("😂")]);

        // Unknown message id or thread is silently ignored (pre-link history).
        apply_reaction(&mut chats, &thread, 999, ours("🔥"), false);
        apply_reaction(&mut chats, &Thread::NoteToSelf, 10, ours("🔥"), false);
        assert_eq!(chats[0].messages[0].reactions, vec![theirs("😂")]);
    }

    #[test]
    fn visible_chats_sorts_by_activity_and_filters_by_chip_and_query() {
        let mut chats = vec![
            ChatEntry {
                thread: Thread::NoteToSelf,
                title: "Note to Self".into(),
                is_group: false,
                group: None,
                messages: vec![outgoing_message(100, Some(MessageStatus::Read))],
                unread_count: 0,
            },
            ChatEntry {
                thread: Thread::Group([9u8; 32]),
                title: "Rust Berlin".into(),
                is_group: true,
                group: None,
                messages: vec![message(
                    Thread::Group([9u8; 32]),
                    500,
                    "Meeting at 6",
                    Some("ada"),
                )],
                unread_count: 3,
            },
            ChatEntry {
                thread: Thread::Contact(ACI.into()),
                title: "Ada Lovelace".into(),
                is_group: false,
                group: None,
                messages: vec![message(
                    Thread::Contact(ACI.into()),
                    300,
                    "Engine works",
                    Some(ACI),
                )],
                unread_count: 0,
            },
        ];

        assert_eq!(
            visible_chat_indices(&chats, "", ChatFilter::All),
            vec![1, 2, 0]
        );
        assert_eq!(
            visible_chat_indices(&chats, "", ChatFilter::Unread),
            vec![1]
        );
        assert_eq!(
            visible_chat_indices(&chats, "", ChatFilter::Groups),
            vec![1]
        );
        assert_eq!(
            visible_chat_indices(&chats, "ada", ChatFilter::All),
            vec![1, 2]
        );
        chats[0].unread_count = 1;
        assert_eq!(
            visible_chat_indices(&chats, "note", ChatFilter::Unread),
            vec![0]
        );
    }

    #[test]
    fn chat_preview_formats_multiline_group_sender_and_attachments() {
        use blip_core::model::Attachment;

        let group = ChatEntry {
            thread: Thread::Group([1u8; 32]),
            title: "Club".into(),
            is_group: true,
            group: None,
            unread_count: 0,
            messages: vec![Message {
                thread: Thread::Group([1u8; 32]),
                id: 1,
                sender_aci: Some("ada".into()),
                sender_name: Some("Ada Lovelace".into()),
                body: "First line\n  second line".into(),
                outgoing: false,
                status: None,
                sent_at: 1,
                attachments: Vec::new(),
                reactions: Vec::new(),
            }],
        };
        assert_eq!(
            chat_preview(&group),
            (None, "Ada: First line second line".into())
        );

        let photo_only = ChatEntry {
            thread: Thread::NoteToSelf,
            title: "Note to Self".into(),
            is_group: false,
            group: None,
            unread_count: 0,
            messages: vec![Message {
                thread: Thread::NoteToSelf,
                id: 2,
                sender_aci: None,
                sender_name: None,
                body: String::new(),
                outgoing: true,
                status: Some(MessageStatus::Delivered),
                sent_at: 2,
                attachments: vec![Attachment {
                    content_type: "image/png".into(),
                    file_name: Some("sunset.png".into()),
                    size: Some(1234),
                    width: None,
                    height: None,
                    caption: None,
                    digest: None,
                    local_path: None,
                    flags: 0,
                }],
                reactions: Vec::new(),
            }],
        };
        assert_eq!(
            chat_preview(&photo_only),
            (Some(MessageStatus::Delivered), "Photo".into())
        );
    }
}
