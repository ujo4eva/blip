//! Chat-list and message bookkeeping, kept free of egui so it can be tested.
//!
//! These are the state-machine rules the window draws from: chats appear in
//! list order, messages land in their thread, and nothing is ever rendered
//! twice. Live bugs pinned by the tests below:
//!   - a chat could be appended twice (duplicate rows in the sidebar)
//!   - a message arriving twice (stream echo *and* send echo) rendered twice
//!   - a message for an unknown thread created a chat with a `contact:…`
//!     title instead of the sender's name

use blip_core::{Chat, Message, Thread};

/// One row in the sidebar, plus the messages it holds.
pub struct ChatEntry {
    pub thread: Thread,
    pub title: String,
    pub is_group: bool,
    pub messages: Vec<Message>,
}

/// Add a chat if it isn't in the list yet. Never reorders, never duplicates.
pub fn upsert_chat(chats: &mut Vec<ChatEntry>, chat: Chat) {
    if chats.iter().any(|entry| entry.thread == chat.thread) {
        return;
    }
    chats.push(ChatEntry {
        thread: chat.thread,
        title: chat.title,
        is_group: chat.is_group,
        messages: Vec::new(),
    });
}

/// Add a message to its thread, creating the thread if it is new.
/// Messages already present (same `id`) are dropped.
pub fn push_message(chats: &mut Vec<ChatEntry>, message: Message) {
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
                messages: Vec::new(),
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
    }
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
            sent_at: id,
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
            messages: Vec::new(),
        }];
        let peer = Thread::Contact(ACI.into());
        chats.push(ChatEntry {
            thread: peer.clone(),
            title: "Peer".into(),
            is_group: false,
            messages: Vec::new(),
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
            messages: Vec::new(),
        }];
        let sent = message(Thread::Contact(ACI.into()), 42, "mine", None);

        upsert_chat(&mut chats, chat(Thread::Contact(ACI.into()), "Peer"));
        push_message(&mut chats, sent.clone());
        // The same message arrives again from the store replay.
        push_message(&mut chats, sent);

        assert_eq!(chats.len(), 1, "no duplicate chat row");
        assert_eq!(chats[0].messages.len(), 1);
    }
}
