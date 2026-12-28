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
//!
//! The send side (M4 step 3) lives here too, as pure functions:
//! [`read_for_upload`] enforces the size cap before reading a byte, and
//! [`attachment_message`] builds the `DataMessage` that links an uploaded
//! pointer. Only the upload and send calls themselves need a live session.

use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use presage::libsignal_service::content::AttachmentPointer;
use presage::libsignal_service::sender::AttachmentSpec;
use presage::proto::DataMessage;
use presage::store::{ContentExt, ContentsStore};

use crate::core::ensure_private_dir;
use crate::messages::{content_pointers, hex_digest};
use crate::model::{Message, Thread};
use crate::store::stored_contents;

static PART_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_part_path(dir: &Path, prefix: &str) -> PathBuf {
    let seq = PART_SEQ.fetch_add(1, Ordering::Relaxed);
    dir.join(format!("{prefix}.{}-{seq}.part", std::process::id()))
}

fn create_private_part(path: &Path) -> std::io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// Largest attachment we will send, in bytes (M4 spec, decision 3).
///
/// Signal Desktop caps at 100 MB and peers reject more. Memory is the real
/// reason: `upload_attachment` takes the whole file by value and pads it in
/// place, so a send is fully resident, roughly twice over during the resize.
pub const MAX_ATTACHMENT_BYTES: u64 = 100 * 1024 * 1024;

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
    /// The file to send is over [`MAX_ATTACHMENT_BYTES`]; it was not read.
    TooLarge { size: u64 },
    /// The path to send is not a regular file (a directory, say).
    NotAFile,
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
            AttachmentError::TooLarge { size } => write!(
                f,
                "file is {size} bytes; the limit is {MAX_ATTACHMENT_BYTES} bytes (100 MiB)"
            ),
            AttachmentError::NotAFile => write!(f, "not a regular file"),
            AttachmentError::Io(e) => write!(f, "attachment I/O: {e}"),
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

/// Write attachment bytes into the cache atomically: a unique owner-only
/// (`0600`) `.part` sibling first, then rename, so only complete files ever
/// exist under the real name and concurrent downloads cannot clobber each
/// other's partial file.
pub fn write_cached(dir: &Path, digest: &str, bytes: &[u8]) -> Result<PathBuf, AttachmentError> {
    let path = cache_path(dir, digest)?;
    ensure_private_dir(dir).map_err(AttachmentError::Io)?;
    let part = next_part_path(dir, digest);
    let write_res = create_private_part(&part).and_then(|mut file| file.write_all(bytes));
    if let Err(err) = write_res {
        let _ = fs::remove_file(&part);
        return Err(AttachmentError::Io(err));
    }
    if let Err(err) = fs::rename(&part, &path) {
        let _ = fs::remove_file(&part);
        return Err(AttachmentError::Io(err));
    }
    Ok(path)
}

/// Copy a local file into the cache under `digest`, atomically, with `0600`
/// permissions (never inheriting world-readable mode bits from `src`).
///
/// Used when seeding the cache from a file on disk.
pub fn copy_into_cache(dir: &Path, digest: &str, src: &Path) -> Result<PathBuf, AttachmentError> {
    let path = cache_path(dir, digest)?;
    ensure_private_dir(dir).map_err(AttachmentError::Io)?;
    let part = next_part_path(dir, digest);
    let copy_res = (|| -> std::io::Result<()> {
        let mut reader = fs::File::open(src)?;
        let mut writer = create_private_part(&part)?;
        std::io::copy(&mut reader, &mut writer)?;
        Ok(())
    })();
    if let Err(err) = copy_res {
        let _ = fs::remove_file(&part);
        return Err(AttachmentError::Io(err));
    }
    if let Err(err) = fs::rename(&part, &path) {
        let _ = fs::remove_file(&part);
        return Err(AttachmentError::Io(err));
    }
    Ok(path)
}

/// Owner-only temporary file holding exact uploaded plaintext bytes until the
/// server returns the ciphertext digest, eliminating any TOCTOU mismatch if
/// the original file changes during upload. Cleaned up on drop if uncommitted.
pub struct StagedCacheFile {
    dir: PathBuf,
    part: PathBuf,
    committed: bool,
}

impl StagedCacheFile {
    /// Write `bytes` to a unique `0600` staging file inside `dir`.
    pub fn write(dir: &Path, bytes: &[u8]) -> Result<Self, AttachmentError> {
        ensure_private_dir(dir).map_err(AttachmentError::Io)?;
        let part = next_part_path(dir, ".upload");
        let write_res = create_private_part(&part).and_then(|mut file| file.write_all(bytes));
        if let Err(err) = write_res {
            let _ = fs::remove_file(&part);
            return Err(AttachmentError::Io(err));
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            part,
            committed: false,
        })
    }

    /// Atomically publish the staged bytes under `digest`.
    pub fn commit(mut self, digest: &str) -> Result<PathBuf, AttachmentError> {
        let path = cache_path(&self.dir, digest)?;
        fs::rename(&self.part, &path).map_err(AttachmentError::Io)?;
        self.committed = true;
        Ok(path)
    }
}

impl Drop for StagedCacheFile {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.part);
        }
    }
}

/// Point each attachment at its cached file, when there is one.
///
/// Normalization is pure and always yields `local_path: None`; this is the
/// impure step after it, so a photo downloaded in an earlier session renders
/// after a restart without being asked for again. It only looks, never
/// fetches (decision 4).
pub fn fill_cached_paths(message: &mut Message, dir: &Path) {
    for attachment in &mut message.attachments {
        if attachment.local_path.is_none() {
            if let Some(digest) = attachment.digest.as_deref() {
                attachment.local_path = is_cached(dir, digest);
            }
        }
    }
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

/// The MIME type to declare for a file, from its extension.
///
/// Deliberately a short table rather than a dependency: the peer only uses
/// this to pick a renderer, and anything unknown is sent as a generic file
/// (`application/octet-stream`), which every Signal client shows as a
/// download tile. Images are listed so they render inline on the phone.
pub fn content_type_for(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("heic") => "image/heic",
        Some("bmp") => "image/bmp",
        Some("mp4") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("m4a") => "audio/mp4",
        Some("ogg") => "audio/ogg",
        Some("pdf") => "application/pdf",
        Some("zip") => "application/zip",
        Some("txt") => "text/plain",
        _ => "application/octet-stream",
    }
}

/// The upload spec for a file of `length` bytes at `path`.
///
/// The caption is **not** put on the spec: Signal clients carry a caption as
/// the message `body`, and `AttachmentPointer.caption` is a legacy field.
/// Setting both would render the caption twice on some clients. Width and
/// height are left unset (the core has no image decoder); receiving clients
/// read dimensions from the decoded image.
pub fn attachment_spec(path: &Path, length: usize) -> AttachmentSpec {
    AttachmentSpec {
        content_type: content_type_for(path).to_string(),
        length,
        file_name: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        preview: None,
        voice_note: None,
        borderless: None,
        width: None,
        height: None,
        caption: None,
        blur_hash: None,
    }
}

/// Read a file for upload, enforcing [`MAX_ATTACHMENT_BYTES`] **before**
/// reading it, so an oversized file is rejected without being loaded.
pub fn read_for_upload(path: &Path) -> Result<(AttachmentSpec, Vec<u8>), AttachmentError> {
    let metadata = fs::metadata(path).map_err(AttachmentError::Io)?;
    if !metadata.is_file() {
        return Err(AttachmentError::NotAFile);
    }
    if metadata.len() > MAX_ATTACHMENT_BYTES {
        return Err(AttachmentError::TooLarge {
            size: metadata.len(),
        });
    }
    let bytes = fs::read(path).map_err(AttachmentError::Io)?;
    // Re-check after reading: the file may have grown between the two calls.
    if bytes.len() as u64 > MAX_ATTACHMENT_BYTES {
        return Err(AttachmentError::TooLarge {
            size: bytes.len() as u64,
        });
    }
    Ok((attachment_spec(path, bytes.len()), bytes))
}

/// The `DataMessage` that links one uploaded pointer, with an optional
/// caption as its body (M4 spec, decision 2: one attachment per message).
///
/// `flags` is left unset. Whether Signal's clients need a `DataMessage`
/// flag bit for attachments is the spec's open risk 1, and it can only be
/// settled by sending to a real phone; nothing in the pinned presage or
/// libsignal-service sets one.
pub fn attachment_message(
    pointer: AttachmentPointer,
    caption: Option<String>,
    timestamp: u64,
) -> DataMessage {
    DataMessage {
        body: caption.filter(|c| !c.trim().is_empty()),
        attachments: vec![pointer],
        timestamp: Some(timestamp),
        ..Default::default()
    }
}
