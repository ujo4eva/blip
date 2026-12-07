//! Reaction normalization, wire-message construction, and store lookups.
//!
//! Signal carries reactions as a `DataMessage` whose `reaction` field names
//! the target message (`target_sent_timestamp` + `target_author_aci[_binary]`),
//! the emoji, and whether the reaction is being removed. `presage` persists
//! both inbound/outbound `DataMessage` reactions and mirrored
//! `SynchronizeMessage::Sent` reactions in SQLite verbatim, so replaying
//! history oldest-first reconstructs the current reaction set with no extra
//! tables.
//!
//! Everything except [`find_target_author`] and [`active_reaction_emoji`] is
//! pure and fixture-tested in `core/tests/reactions.rs`.

use std::fmt;

use presage::libsignal_service::content::{Content, ContentBody, DataMessage};
use presage::libsignal_service::protocol::{Aci, ServiceId};
use presage::proto::data_message::Reaction as ProtoReaction;
use presage::store::{ContentExt, ContentsStore};

use crate::messages::{content_attachments, content_body, content_thread};
use crate::model::Thread;
use crate::store::stored_contents;

/// One reaction add, replacement, or removal extracted from a `Content`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReactionUpdate {
    pub thread: Thread,
    pub target_message_id: u64,
    /// Author of the target message, when carried by the protocol payload.
    pub target_author_aci: Option<String>,
    pub reactor_aci: String,
    pub emoji: String,
    pub remove: bool,
    pub outgoing: bool,
}

/// Errors from resolving a reaction send against the local store.
#[derive(Debug, PartialEq, Eq)]
pub enum ReactionError {
    /// No stored message in the thread matches `target_message_id`.
    TargetNotFound,
    /// The target message's sender is not an ACI (e.g. a PNI-only sender).
    InvalidTargetAuthor(String),
    /// Asked to remove our reaction, but we have no active reaction on that
    /// message in the store.
    NoActiveReaction,
}

impl fmt::Display for ReactionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReactionError::TargetNotFound => write!(f, "target message not found in store"),
            ReactionError::InvalidTargetAuthor(id) => {
                write!(f, "target message sender is not an ACI: {id}")
            }
            ReactionError::NoActiveReaction => {
                write!(f, "no active reaction to remove on that message")
            }
        }
    }
}

impl std::error::Error for ReactionError {}

/// The raw protocol reaction on a `Content`, if any.
///
/// Covers both direct `DataMessage` reactions (inbound or our own sends) and
/// `SynchronizeMessage::Sent` reactions mirrored from our primary device.
pub fn content_reaction(content: &Content) -> Option<&ProtoReaction> {
    match &content.body {
        ContentBody::DataMessage(data) => data.reaction.as_ref(),
        ContentBody::SynchronizeMessage(sync) => {
            let presage::proto::sync_message::Content::Sent(sent) = sync.content.as_ref()? else {
                return None;
            };
            sent.message.as_ref()?.reaction.as_ref()
        }
        _ => None,
    }
}

/// Convert one presage `Content` into a [`ReactionUpdate`], if it carries a
/// valid reaction. Pure: contact-name resolution stays in the core thread.
pub fn reaction_from_content(content: &Content, our_aci: &str) -> Option<ReactionUpdate> {
    let reaction = content_reaction(content)?;
    let target_message_id = reaction.target_sent_timestamp?;
    let remove = reaction.remove.unwrap_or(false);
    let emoji = reaction.emoji.clone().unwrap_or_default();
    // Adding a reaction requires a non-empty emoji; removals are keyed by
    // reactor so an empty emoji from another client is still accepted.
    if !remove && emoji.is_empty() {
        return None;
    }

    let thread = content_thread(content, our_aci)?;
    let reactor_aci = content.metadata.sender.service_id_string();
    let outgoing = reactor_aci == our_aci;
    let target_author_aci = reaction
        .parse_target_author_aci()
        .map(|aci| ServiceId::Aci(aci).service_id_string());

    Some(ReactionUpdate {
        thread,
        target_message_id,
        target_author_aci,
        reactor_aci,
        emoji,
        remove,
        outgoing,
    })
}

/// Build the `DataMessage` carrying a reaction (add/replace or remove).
///
/// Populates both `target_author_aci` (legacy UTF-8 UUID) and
/// `target_author_aci_binary` (16 raw UUID bytes, per `libsignal-service`'s
/// `parse_aci_with_fallback`) so both older and newer Signal clients match the
/// target message.
pub fn reaction_message(
    target_author: Aci,
    target_sent_timestamp: u64,
    emoji: String,
    remove: bool,
    timestamp: u64,
) -> DataMessage {
    let service_id = ServiceId::Aci(target_author);
    DataMessage {
        timestamp: Some(timestamp),
        reaction: Some(ProtoReaction {
            emoji: Some(emoji),
            remove: Some(remove),
            target_author_aci: Some(service_id.service_id_string()),
            target_sent_timestamp: Some(target_sent_timestamp),
            target_author_aci_binary: Some(service_id.raw_uuid().as_bytes().to_vec()),
        }),
        ..Default::default()
    }
}

/// Look up the author ACI of `target_message_id` in `thread`.
///
/// Only real messages (carrying a body or attachment, not reaction payloads
/// themselves) qualify as targets.
pub async fn find_target_author<S: ContentsStore>(
    store: &S,
    thread: &Thread,
    our_aci: &str,
    target_message_id: u64,
) -> Result<Aci, ReactionError> {
    let contents = stored_contents(store, thread, our_aci)
        .await
        .ok_or(ReactionError::TargetNotFound)?;
    let content = contents
        .iter()
        .find(|content| {
            content.timestamp() == target_message_id
                && content_reaction(content).is_none()
                && (content_body(content).is_some_and(|b| !b.is_empty())
                    || !content_attachments(content).is_empty())
        })
        .ok_or(ReactionError::TargetNotFound)?;
    match content.metadata.sender {
        ServiceId::Aci(aci) => Ok(aci),
        other => Err(ReactionError::InvalidTargetAuthor(
            other.service_id_string(),
        )),
    }
}

/// Return our currently active reaction emoji on `target_message_id`, if any.
///
/// Replays stored reactions by `our_aci` in chronological order so removals
/// can carry the emoji being removed (Signal clients expect `emoji` to be
/// populated alongside `remove: true`).
pub async fn active_reaction_emoji<S: ContentsStore>(
    store: &S,
    thread: &Thread,
    our_aci: &str,
    target_message_id: u64,
) -> Option<String> {
    let contents = stored_contents(store, thread, our_aci).await?;
    let mut active: Option<String> = None;
    for content in &contents {
        let Some(update) = reaction_from_content(content, our_aci) else {
            continue;
        };
        if update.outgoing && update.target_message_id == target_message_id {
            if update.remove {
                active = None;
            } else {
                active = Some(update.emoji);
            }
        }
    }
    active
}
