//! Attachment downloads and the digest-keyed disk cache (M4 step 2).
//!
//! Receiving a message never fetches bytes: the transcript shows what the
//! pointer describes, and downloading is a user action. History replay is
//! unbounded (there is no backfill), so auto-download would turn a cold
//! start into "download every photo this account ever received".
//!
//! The cache is flat: one file per attachment under `data_dir/attachments`,
//! named by the hex SHA-256 of the ciphertext that `get_attachment` already
//! verifies. A file at that path is therefore the right bytes, and no
//! eviction logic can serve a wrong one. Downloads land as a `.part`
//! sibling and rename on success, so an interrupted download cannot leave
//! a truncated file that later looks cached (M4 spec, decision 5).

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use presage::libsignal_service::content::AttachmentPointer;
use presage::store::{ContentExt, ContentsStore};

use crate::messages::{content_pointers, hex_digest};
use crate::model::Thread;
use crate::store::stored_contents;

/// Where attachment bytes live, inside the blip data dir (next to
/// `store.db3` from [`crate::core::data_dir`]).
pub fn attachments_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("attachments")
}

/// Why a download request failed. The UI only shows the message, so every
/// variant reads sensibly when formatted.
#[derive(Debug)]
pub enum AttachmentError {
    /// The digest is not a SHA-256 hex string. Rejected because a malformed
    /// digest would otherwise shape the cache path itself.
    InvalidDigest,
    /// The (thread, timestamp) pair matched no stored message.
    UnknownMessage,
    /// The message exists but carries no attachment with that digest.
    UnknownAttachment,
    /// Disk failure.
    Io(std::io::Error),
}

impl fmt::Display for AttachmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AttachmentError::InvalidDigest => write!(f, "malformed attachment digest"),
            AttachmentError::UnknownMessage => write!(f, "message not found in history"),
            AttachmentError::UnknownAttachment => {
                write!(f, "no such attachment on that message")
            }
            AttachmentError::Io(e) => write!(f, "attachment cache: {e}"),
        }
    }
}

impl std::error::Error for AttachmentError {}

/// Reject anything that is not a lowercase SHA-256 hex digest.
///
/// The digest comes from the protocol (peer-controlled, persisted through
/// the store) and becomes a filename, so this check is what makes `..`
/// traversal and embedded separators impossible, and pins the cache name to
/// exactly one digest shape.
pub fn validate_digest(digest: &str) -> Result<(), AttachmentError> {
    let is_sha256_hex = digest.len() == 64
        && digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if is_sha256_hex {
        Ok(())
    } else {
        Err(AttachmentError::InvalidDigest)
    }
}

/// The cache path for `digest`, rejecting malformed digests first.
pub fn cache_path(dir: &Path, digest: &str) -> Result<PathBuf, AttachmentError> {
    validate_digest(digest)?;
    Ok(dir.join(digest))
}

/// The cached path of an attachment that is already on disk.
pub fn is_cached(dir: &Path, digest: &str) -> Option<PathBuf> {
    let path = cache_path(dir, digest).ok()?;
    path.is_file().then_some(path)
}

/// Write attachment bytes into the cache atomically: `<digest>.part` first,
/// then rename, so only complete files ever exist under the real name.
pub fn write_cached(dir: &Path, digest: &str, bytes: &[u8]) -> Result<PathBuf, AttachmentError> {
    let path = cache_path(dir, digest)?;
    fs::create_dir_all(dir).map_err(AttachmentError::Io)?;
    let part = dir.join(format!("{digest}.part"));
    fs::write(&part, bytes).map_err(AttachmentError::Io)?;
    fs::rename(&part, &path).map_err(AttachmentError::Io)?;
    Ok(path)
}

/// The stored protocol pointer for `(thread, message_id, digest)`, with its
/// encryption `key` intact — that is what `get_attachment` decrypts with.
///
/// `message_id` is the deterministic send timestamp, the same id receipts
/// attach to. Keying on the triple rather than an index means a redraw, a
/// scroll, or a re-bootstrap cannot mix up which attachment resolved (M4
/// spec, decision 4).
pub async fn find_pointer<S: ContentsStore>(
    store: &S,
    thread: &Thread,
    our_aci: &str,
    message_id: u64,
    digest: &str,
) -> Result<AttachmentPointer, AttachmentError> {
    validate_digest(digest)?;
    let contents = stored_contents(store, thread, our_aci)
        .await
        .ok_or(AttachmentError::UnknownMessage)?;
    let content = contents
        .iter()
        .find(|content| content.timestamp() == message_id)
        .ok_or(AttachmentError::UnknownMessage)?;
    // The hex form is how digests travel everywhere else in blip, so the
    // comparison happens after encoding, never against raw bytes.
    content_pointers(content)
        .into_iter()
        .find(|pointer| {
            pointer.digest.as_ref().map(|bytes| hex_digest(bytes)) == Some(digest.into())
        })
        .ok_or(AttachmentError::UnknownAttachment)
}
