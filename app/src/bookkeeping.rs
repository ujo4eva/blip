//! Chat-list and message bookkeeping, kept free of egui so it can be tested.
//!
//! These are the state-machine rules the window draws from: chats appear in
//! list order, messages land in their thread, and nothing is ever rendered
//! twice. Live bugs pinned by the tests below:
//!   - a chat could be appended twice (duplicate rows in the sidebar)
//!   - a message arriving twice (stream echo *and* send echo) rendered twice
//!   - a message for an unknown thread created a chat with a `contact:…`
//!     title instead of the sender's name

use std::collections::VecDeque;

use blip_core::{Chat, GroupInfo, Message, MessageStatus, Reaction, Thread};

/// Maximum buffered out-of-order status/reaction updates kept per queue while
/// waiting for their target message to arrive (e.g. a fast delivery receipt
/// racing ahead of a send echo).
const MAX_PENDING_UPDATES: usize = 256;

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

/// A title produced from [`Thread`]'s `Display` (or a blank string) is not a
/// name anyone chose. Never let one overwrite a real title or sender label.
fn is_placeholder_title(title: &str) -> bool {
    let title = title.trim();
    title.is_empty() || title.starts_with("contact:") || title.starts_with("group:")
}

fn fallback_title(thread: &Thread) -> String {
    match thread {
        Thread::NoteToSelf => "Note to Self".to_string(),
        other => other.to_string(),
    }
}

/// Readable label for a participant. Blank names fall back to a short ACI so
/// a group bubble or drawer row is never empty.
pub fn participant_label(name: &str, aci: &str) -> String {
    let trimmed = name.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    let short: String = aci.chars().take(8).collect();
    if short.is_empty() {
        "?".to_string()
    } else {
        short
    }
}

/// Add a chat if it isn't in the list yet, or refresh its title and group
/// metadata in place without reordering or dropping its messages.
///
/// When refreshed group members or contact titles resolve a participant's
/// name (e.g. after background Signal profile hydration), existing inbound
/// messages and reaction tooltips in that thread are updated in place too.
/// An empty or placeholder title never clobbers a name we already have.
pub fn upsert_chat(chats: &mut Vec<ChatEntry>, chat: Chat) {
    if let Some(entry) = chats.iter_mut().find(|entry| entry.thread == chat.thread) {
        if !is_placeholder_title(&chat.title) {
            entry.title = chat.title;
        } else if is_placeholder_title(&entry.title) {
            entry.title = fallback_title(&entry.thread);
        }
        entry.is_group = chat.is_group;
        entry.group = chat.group;
        refresh_participant_names(entry);
        return;
    }
    let title = if is_placeholder_title(&chat.title) {
        fallback_title(&chat.thread)
    } else {
        chat.title
    };
    chats.push(ChatEntry {
        thread: chat.thread,
        title,
        is_group: chat.is_group,
        group: chat.group,
        messages: Vec::new(),
        unread_count: 0,
    });
}

/// Backfill `sender_name` and `reactor_name` on already-loaded messages once
/// `Event::Chats` resolves human names for participants.
fn usable_name(name: &str) -> Option<String> {
    if name.trim().is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn refresh_participant_names(entry: &mut ChatEntry) {
    if let Some(group) = &entry.group {
        for message in &mut entry.messages {
            if !message.outgoing {
                if let Some(aci) = message.sender_aci.as_deref() {
                    if let Some(member) = group.members.iter().find(|m| m.aci == aci) {
                        if let Some(name) = usable_name(&member.name) {
                            message.sender_name = Some(name);
                        }
                    }
                }
            }
            for reaction in &mut message.reactions {
                if !reaction.outgoing {
                    if let Some(member) =
                        group.members.iter().find(|m| m.aci == reaction.reactor_aci)
                    {
                        if let Some(name) = usable_name(&member.name) {
                            reaction.reactor_name = Some(name);
                        }
                    }
                }
            }
        }
    } else if let Thread::Contact(contact_aci) = &entry.thread {
        if is_placeholder_title(&entry.title) {
            return;
        }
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
                Thread::NoteToSelf => fallback_title(&message.thread),
                Thread::Group(_) => fallback_title(&message.thread),
                Thread::Contact(_) => message
                    .sender_name
                    .as_deref()
                    .and_then(usable_name)
                    .unwrap_or_else(|| fallback_title(&message.thread)),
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

/// Sort key for a message. A real `sent_at` wins over `id`: demo fixtures and
/// a late-arriving message can disagree, and the sidebar must follow the time
/// the bubble shows. `id` is the fallback when `sent_at` was never set.
pub fn activity_ts(message: &Message) -> u64 {
    if message.sent_at != 0 {
        message.sent_at
    } else {
        message.id
    }
}

/// Newest message timestamp in a chat (`0` when empty), used for sorting.
pub fn last_activity_ts(entry: &ChatEntry) -> u64 {
    entry.messages.iter().map(activity_ts).max().unwrap_or(0)
}

/// The message the sidebar should preview: latest by [`activity_ts`], then id.
pub fn latest_message(entry: &ChatEntry) -> Option<&Message> {
    entry
        .messages
        .iter()
        .max_by_key(|message| (activity_ts(message), message.id))
}

/// Indices of `messages` in transcript order (sent time, then id, then the
/// original position so equal timestamps stay stable).
pub fn transcript_indices(messages: &[Message]) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..messages.len()).collect();
    indices.sort_by(|&a, &b| {
        activity_ts(&messages[a])
            .cmp(&activity_ts(&messages[b]))
            .then(messages[a].id.cmp(&messages[b].id))
            .then(a.cmp(&b))
    });
    indices
}

/// Inbound messages after our latest outgoing one, in transcript order.
///
/// This is the unread seed for `--demo`. A hardcoded badge lied when the
/// latest message in that chat was our own reply.
pub fn incoming_since_last_outgoing(messages: &[Message]) -> usize {
    let order = transcript_indices(messages);
    let last_out = order.iter().rposition(|&idx| messages[idx].outgoing);
    let tail = match last_out {
        Some(pos) => &order[pos + 1..],
        None => order.as_slice(),
    };
    tail.iter().filter(|&&idx| !messages[idx].outgoing).count()
}

/// Whether a just-inserted live message should increment a chat's badge.
///
/// History replay happens before `synced`. The open chat is read by being
/// open. Outgoing echoes and duplicate deliveries never count.
pub fn should_bump_unread(
    selected: Option<&Thread>,
    message_thread: &Thread,
    inserted: bool,
    outgoing: bool,
    synced: bool,
) -> bool {
    inserted && !outgoing && synced && selected != Some(message_thread)
}

/// A demo (or any local) send id that does not collide with one already shown.
pub fn next_message_id(existing: &[Message], now: u64) -> u64 {
    let mut id = now;
    while existing.iter().any(|message| message.id == id) {
        id = id.saturating_add(1);
    }
    id
}

/// Chip counts for the sidebar. Both respect `query`, so the number on the
/// chip matches the list that chip will show.
pub struct FilterCounts {
    pub unread: usize,
    pub groups: usize,
}

pub fn filter_counts(chats: &[ChatEntry], query: &str) -> FilterCounts {
    let needle = query.trim().to_lowercase();
    let mut unread = 0;
    let mut groups = 0;
    for entry in chats {
        let is_unread = entry.unread_count > 0;
        let is_group = entry.is_group;
        if !is_unread && !is_group {
            continue;
        }
        if needle.is_empty() || chat_matches_needle(entry, &needle) {
            if is_unread {
                unread += 1;
            }
            if is_group {
                groups += 1;
            }
        }
    }
    FilterCounts { unread, groups }
}

/// Case-insensitive match against the title, member roster, every message
/// body, sender labels, and attachment file names — not just the preview line.
#[cfg(test)]
pub fn chat_matches_query(entry: &ChatEntry, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    chat_matches_needle(entry, &needle)
}

fn chat_matches_needle(entry: &ChatEntry, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if entry.title.to_lowercase().contains(needle) {
        return true;
    }
    if let Some(group) = &entry.group {
        if group.members.iter().any(|member| {
            member.name.to_lowercase().contains(needle)
                || member.aci.to_lowercase().contains(needle)
        }) {
            return true;
        }
    }
    entry.messages.iter().any(|message| {
        message.body.to_lowercase().contains(needle)
            || message
                .sender_name
                .as_deref()
                .is_some_and(|name| name.to_lowercase().contains(needle))
            || message.attachments.iter().any(|attachment| {
                attachment
                    .file_name
                    .as_deref()
                    .is_some_and(|name| name.to_lowercase().contains(needle))
                    || attachment_preview_label(attachment)
                        .to_lowercase()
                        .contains(needle)
            })
    })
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
        .filter(|(_, entry)| chat_matches_needle(entry, &needle))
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
    let Some(last) = latest_message(entry) else {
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
        let label = participant_label(
            last.sender_name.as_deref().unwrap_or(""),
            last.sender_aci.as_deref().unwrap_or(""),
        );
        if label == "?" {
            content
        } else {
            let short = label.split_whitespace().next().unwrap_or(label.as_str());
            if content.is_empty() {
                short.to_string()
            } else {
                format!("{short}: {content}")
            }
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
/// forward. Returns `true` when the target message was found and updated.
pub fn set_status(
    chats: &mut [ChatEntry],
    thread: &Thread,
    message_id: u64,
    status: MessageStatus,
) -> bool {
    let Some(entry) = chats.iter_mut().find(|entry| &entry.thread == thread) else {
        return false;
    };
    let Some(message) = entry.messages.iter_mut().find(|m| m.id == message_id) else {
        return false;
    };
    message.status = Some(match message.status {
        Some(current) => current.merge(status),
        None => status,
    });
    true
}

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
/// `remove` is true). Returns `true` when the target message was found.
pub fn apply_reaction(
    chats: &mut [ChatEntry],
    thread: &Thread,
    target_message_id: u64,
    reaction: Reaction,
    remove: bool,
) -> bool {
    let Some(entry) = chats.iter_mut().find(|entry| &entry.thread == thread) else {
        return false;
    };
    let Some(message) = entry
        .messages
        .iter_mut()
        .find(|m| m.id == target_message_id)
    else {
        return false;
    };
    message
        .reactions
        .retain(|existing| existing.reactor_aci != reaction.reactor_aci);
    if !remove {
        message.reactions.push(reaction);
    }
    true
}

/// Bounded buffer for receipts and reactions that arrive before their target
/// message has been inserted into `chats` (e.g. a fast delivery receipt racing
/// ahead of `sent_message_event`).
#[derive(Debug, Default)]
pub struct PendingUpdates {
    statuses: VecDeque<(Thread, u64, MessageStatus)>,
    reactions: VecDeque<(Thread, u64, Reaction, bool)>,
}

impl PendingUpdates {
    pub fn record_status(&mut self, thread: Thread, message_id: u64, status: MessageStatus) {
        if let Some((_, _, existing)) = self
            .statuses
            .iter_mut()
            .find(|(t, id, _)| *t == thread && *id == message_id)
        {
            *existing = existing.merge(status);
            return;
        }
        if self.statuses.len() >= MAX_PENDING_UPDATES {
            self.statuses.pop_front();
        }
        self.statuses.push_back((thread, message_id, status));
    }

    pub fn record_reaction(
        &mut self,
        thread: Thread,
        target_message_id: u64,
        reaction: Reaction,
        remove: bool,
    ) {
        if self.reactions.len() >= MAX_PENDING_UPDATES {
            self.reactions.pop_front();
        }
        self.reactions
            .push_back((thread, target_message_id, reaction, remove));
    }

    /// Apply and remove any buffered updates targeting `(thread, message_id)`.
    pub fn drain_for_message(&mut self, chats: &mut [ChatEntry], thread: &Thread, message_id: u64) {
        let mut matched_statuses = Vec::new();
        self.statuses.retain(|(t, id, status)| {
            if t == thread && *id == message_id {
                matched_statuses.push(*status);
                false
            } else {
                true
            }
        });
        for status in matched_statuses {
            set_status(chats, thread, message_id, status);
        }

        let mut matched_reactions = Vec::new();
        self.reactions.retain(|(t, id, reaction, remove)| {
            if t == thread && *id == message_id {
                matched_reactions.push((reaction.clone(), *remove));
                false
            } else {
                true
            }
        });
        for (reaction, remove) in matched_reactions {
            apply_reaction(chats, thread, message_id, reaction, remove);
        }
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

    #[test]
    fn preview_and_transcript_follow_sent_time_not_arrival_order() {
        let thread = Thread::Contact(ACI.into());
        let mut earlier = message(thread.clone(), 2, "earlier body", Some(ACI));
        earlier.sent_at = 100;
        let mut later = message(thread.clone(), 1, "later body", Some(ACI));
        later.sent_at = 500;
        // Stored newest-first, and `id` disagrees with `sent_at`.
        let entry = ChatEntry {
            thread: thread.clone(),
            title: "Peer".into(),
            is_group: false,
            group: None,
            unread_count: 0,
            messages: vec![later, earlier.clone()],
        };
        assert_eq!(chat_preview(&entry).1, "later body");
        assert_eq!(transcript_indices(&entry.messages), vec![1, 0]);
        assert_eq!(last_activity_ts(&entry), 500);

        let mut undated = earlier;
        undated.sent_at = 0;
        undated.id = 9_000;
        undated.body = "by id".into();
        assert_eq!(activity_ts(&undated), 9_000);
    }

    #[test]
    fn search_finds_older_bodies_attachment_names_and_ignores_blank_queries() {
        use blip_core::model::Attachment;

        let thread = Thread::Group([1u8; 32]);
        let entry = ChatEntry {
            thread: thread.clone(),
            title: "Club".into(),
            is_group: true,
            group: None,
            unread_count: 2,
            messages: vec![
                Message {
                    thread: thread.clone(),
                    id: 1,
                    sender_aci: Some("ada".into()),
                    sender_name: Some("Ada".into()),
                    body: "bringing the Bernoulli tables".into(),
                    outgoing: false,
                    status: None,
                    sent_at: 1,
                    attachments: Vec::new(),
                    reactions: Vec::new(),
                },
                Message {
                    thread,
                    id: 2,
                    sender_aci: Some("charles".into()),
                    sender_name: Some("Charles".into()),
                    body: String::new(),
                    outgoing: false,
                    status: None,
                    sent_at: 2,
                    attachments: vec![Attachment {
                        content_type: "application/pdf".into(),
                        file_name: Some("punch-card-diagrams.pdf".into()),
                        size: Some(10),
                        width: None,
                        height: None,
                        caption: None,
                        digest: None,
                        local_path: None,
                        flags: 0,
                    }],
                    reactions: Vec::new(),
                },
            ],
        };
        let chats = vec![entry];
        assert!(chat_matches_query(&chats[0], "  "));
        assert!(chat_matches_query(&chats[0], "bernoulli"));
        assert!(chat_matches_query(&chats[0], "PUNCH-CARD"));
        assert_eq!(
            visible_chat_indices(&chats, "bernoulli", ChatFilter::All),
            vec![0]
        );
        assert!(visible_chat_indices(&chats, "nope", ChatFilter::All).is_empty());
        assert_eq!(filter_counts(&chats, "bernoulli").unread, 1);
        assert_eq!(filter_counts(&chats, "nope").unread, 0);
        assert_eq!(filter_counts(&chats, "nope").groups, 0);
        assert_eq!(filter_counts(&chats, "").groups, 1);
    }

    #[test]
    fn empty_names_do_not_clobber_resolved_labels() {
        use blip_core::GroupMember;

        let thread = Thread::Group([7u8; 32]);
        let mut chats = Vec::new();
        push_message(&mut chats, message(thread.clone(), 1, "hello", Some(ACI)));
        let expected_sender = format!("{ACI} name");
        assert_eq!(
            chats[0].messages[0].sender_name.as_deref(),
            Some(expected_sender.as_str())
        );

        upsert_chat(
            &mut chats,
            Chat {
                thread: thread.clone(),
                title: "   ".into(),
                is_group: true,
                group: Some(GroupInfo {
                    description: None,
                    members: vec![GroupMember {
                        aci: ACI.into(),
                        name: "  ".into(),
                        is_admin: false,
                        is_self: false,
                    }],
                    pending_count: 0,
                }),
            },
        );
        assert!(
            !is_placeholder_title(&chats[0].title) || chats[0].title.starts_with("group:"),
            "blank title must not wipe the row, got {:?}",
            chats[0].title
        );
        assert_eq!(
            chats[0].messages[0].sender_name.as_deref(),
            Some(expected_sender.as_str()),
            "blank roster name must not wipe the sender"
        );

        let mut direct = Vec::new();
        let mut named = message(Thread::Contact(ACI.into()), 3, "hi", Some(ACI));
        named.sender_name = Some("Ada".into());
        push_message(&mut direct, named);
        // A real sender name is the row title. A later placeholder must not
        // replace it or the name already on the message.
        assert_eq!(direct[0].title, "Ada");
        upsert_chat(
            &mut direct,
            Chat {
                thread: Thread::Contact(ACI.into()),
                title: "contact:should-not-stick".into(),
                is_group: false,
                group: None,
            },
        );
        assert_eq!(direct[0].messages[0].sender_name.as_deref(), Some("Ada"));
        assert_eq!(direct[0].title, "Ada");
    }

    #[test]
    fn blank_sender_name_falls_back_to_the_thread_title() {
        let mut chats = Vec::new();
        let mut msg = message(Thread::Contact(ACI.into()), 1, "hi", Some(ACI));
        msg.sender_name = Some("  ".into());
        push_message(&mut chats, msg);
        assert!(chats[0].title.starts_with("contact:"), "{}", chats[0].title);
    }

    #[test]
    fn unread_bump_skips_history_the_open_chat_and_our_own_sends() {
        let thread = Thread::Contact(ACI.into());
        let other = Thread::NoteToSelf;
        assert!(!should_bump_unread(None, &thread, true, false, false));
        assert!(!should_bump_unread(
            Some(&thread),
            &thread,
            true,
            false,
            true
        ));
        assert!(!should_bump_unread(None, &thread, true, true, true));
        assert!(!should_bump_unread(None, &thread, false, false, true));
        assert!(should_bump_unread(Some(&other), &thread, true, false, true));
        assert!(should_bump_unread(None, &thread, true, false, true));
    }

    #[test]
    fn incoming_since_last_outgoing_uses_transcript_order() {
        let thread = Thread::Contact(ACI.into());
        let inbound = |id, sent_at, body: &str| {
            let mut msg = message(thread.clone(), id, body, Some(ACI));
            msg.sent_at = sent_at;
            msg
        };
        let mut outgoing = outgoing_message(2, Some(MessageStatus::Sent));
        outgoing.sent_at = 50;
        // Arrival order is not time order: the reply is stored before an
        // older inbound and after a newer one.
        let messages = vec![inbound(3, 80, "after"), outgoing, inbound(1, 10, "before")];
        assert_eq!(incoming_since_last_outgoing(&messages), 1);
        assert_eq!(incoming_since_last_outgoing(&[]), 0);
        assert_eq!(incoming_since_last_outgoing(&[inbound(1, 10, "only")]), 1);
    }

    #[test]
    fn next_message_id_skips_ids_already_on_screen() {
        let existing = vec![outgoing_message(5, None), outgoing_message(6, None)];
        assert_eq!(next_message_id(&existing, 5), 7);
        assert_eq!(next_message_id(&existing, 8), 8);
        assert_eq!(next_message_id(&[], u64::MAX), u64::MAX);
    }

    #[test]
    fn participant_label_trims_and_falls_back_to_a_short_aci() {
        assert_eq!(participant_label("  Ada Lovelace  ", "ada"), "Ada Lovelace");
        assert_eq!(participant_label("   ", "charles-babbage"), "charles-");
        assert_eq!(participant_label("", ""), "?");
    }

    #[test]
    fn demo_fixtures_seed_truthful_unread_and_are_searchable() {
        use blip_core::demo;

        let chats = demo::sample_chats();
        let mut seeded = Vec::new();
        for chat in chats {
            let messages = demo::sample_messages(&chat.thread);
            let unread = incoming_since_last_outgoing(&messages);
            seeded.push(ChatEntry {
                thread: chat.thread,
                title: chat.title,
                is_group: chat.is_group,
                group: chat.group,
                messages,
                unread_count: unread,
            });
        }
        let group = seeded.iter().find(|c| c.is_group).expect("demo group");
        let contact = seeded
            .iter()
            .find(|c| matches!(c.thread, Thread::Contact(_)))
            .expect("demo contact");
        let note = seeded
            .iter()
            .find(|c| matches!(c.thread, Thread::NoteToSelf))
            .expect("note");
        assert_eq!(
            group.unread_count, 2,
            "two inbound messages follow our reply"
        );
        assert_eq!(contact.unread_count, 1);
        assert_eq!(note.unread_count, 0);
        assert!(chat_matches_query(group, "Bernoulli"));
        assert!(chat_matches_query(group, "punch-card"));
        assert!(chat_matches_query(contact, "algebraic"));
        assert!(chat_matches_query(note, "sunset"));
        assert_eq!(
            filter_counts(&seeded, "").unread,
            2,
            "group and Ada both have trailing inbound messages"
        );
    }

    #[test]
    fn pending_updates_apply_early_receipts_and_reactions_when_message_arrives() {
        let thread = Thread::Contact(ACI.into());
        let mut chats = Vec::new();
        let mut pending = PendingUpdates::default();

        // Fast delivery + read receipts and a reaction arrive before the message echo.
        assert!(!set_status(
            &mut chats,
            &thread,
            42,
            MessageStatus::Delivered
        ));
        pending.record_status(thread.clone(), 42, MessageStatus::Delivered);
        pending.record_status(thread.clone(), 42, MessageStatus::Read);
        pending.record_status(thread.clone(), 42, MessageStatus::Delivered);

        let react = Reaction {
            emoji: "👍".into(),
            reactor_aci: ACI.into(),
            reactor_name: Some("Peer".into()),
            outgoing: false,
        };
        assert!(!apply_reaction(
            &mut chats,
            &thread,
            42,
            react.clone(),
            false
        ));
        pending.record_reaction(thread.clone(), 42, react.clone(), false);

        // Now the send echo arrives with initial `Sent` status.
        push_message(&mut chats, outgoing_message(42, Some(MessageStatus::Sent)));
        pending.drain_for_message(&mut chats, &thread, 42);

        assert_eq!(chats[0].messages[0].status, Some(MessageStatus::Read));
        assert_eq!(chats[0].messages[0].reactions, vec![react]);

        // Buffer stays bounded when unknown pre-link receipts flood in.
        for id in 0..(MAX_PENDING_UPDATES as u64 + 50) {
            pending.record_status(thread.clone(), 1000 + id, MessageStatus::Delivered);
        }
        assert_eq!(pending.statuses.len(), MAX_PENDING_UPDATES);
    }
}
