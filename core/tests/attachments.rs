//! Attachment normalization (M4 step 1) and the download cache (M4 step 2).
//!
//! Before this milestone an inbound photo dropped on the floor: its body was
//! empty or absent, and `message_from_content` gated on a non-empty body, so
//! the message never reached the transcript. These fixtures pin the new gate —
//! *"body non-empty or attachments non-empty"* — and the pointer mapping.
//!
//! The download side is exercised through its offline parts: digest
//! validation, the atomic cache write, and the (thread, message, digest)
//! pointer lookup. The network call itself (`get_attachment`) needs a live
//! session; the send-path verification against a real phone covers it then.
//!
//! The send side (M4 step 3) is likewise tested through its pure parts: the
//! size cap enforced before reading, the upload spec, and the `DataMessage`
//! that links a pointer. `upload_attachment` and the send itself need a live
//! session, and whether peers render the result is the spec's risk 1.

mod common;

use blip_core::attachments::{
    attachment_message, attachment_spec, cache_path, content_type_for, copy_into_cache,
    fill_cached_paths, find_pointer, is_cached, read_for_upload, validate_digest, write_cached,
    AttachmentError, StagedCacheFile, MAX_ATTACHMENT_BYTES,
};
use blip_core::model::Thread;
use blip_core::{message_from_content, sent_message, stored_contents};
use presage::libsignal_service::content::Content;
use presage::libsignal_service::content::ContentBody;
use presage::store::{ContentExt, ContentsStore};
use std::path::Path;

use common::{
    attachment_pointer, data_message_attachments, metadata, presage_thread, sync_sent_attachments,
    TempStore, OUR_ACI, PEER_ACI,
};

/// The hex digest the fixture pointers carry: `vec![7u8; 32]`.
fn fixture_digest() -> String {
    "07".repeat(32)
}

/// An inbound photo with no text is a real message, not noise.
#[test]
fn attachment_only_inbound_message_normalizes() {
    let pointer = attachment_pointer("sunset.jpg", "image/jpeg", 123_456);
    let content = data_message_attachments(PEER_ACI, OUR_ACI, 1_700_000_000_000, "", vec![pointer]);

    let message = message_from_content(&content, OUR_ACI, Some("Peer".into()))
        .expect("attachment-only message is visible");

    assert_eq!(message.body, "");
    assert!(!message.outgoing);
    assert_eq!(message.attachments.len(), 1);
    let attachment = &message.attachments[0];
    assert_eq!(attachment.content_type, "image/jpeg");
    assert_eq!(attachment.file_name.as_deref(), Some("sunset.jpg"));
    assert_eq!(attachment.size, Some(123_456));
    assert_eq!(
        attachment.digest.as_deref(),
        Some(fixture_digest().as_str())
    );
    assert_eq!(attachment.caption, None);
    assert_eq!(attachment.flags, 0);
    assert_eq!(
        attachment.local_path, None,
        "nothing populates local_path until the download step"
    );
}

/// A caption is carried in the body: the attachment rides along.
#[test]
fn captioned_attachment_keeps_body_and_pointer() {
    let pointer = attachment_pointer("notes.pdf", "application/pdf", 9_999);
    let content = data_message_attachments(
        PEER_ACI,
        OUR_ACI,
        1_700_000_000_001,
        "here you go",
        vec![pointer],
    );

    let message = message_from_content(&content, OUR_ACI, None).expect("captioned message");
    assert_eq!(message.body, "here you go");
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(message.attachments[0].caption, None);
}

/// The old gate stays strict for text: whitespace-only bodies with no
/// attachments still normalize (regression.rs covers the exact opposite
/// directions; this guards the combined condition).
#[test]
fn blank_body_without_attachments_is_still_a_message() {
    let content = data_message_attachments(PEER_ACI, OUR_ACI, 1_700_000_000_002, "  ", Vec::new());
    assert!(message_from_content(&content, OUR_ACI, None).is_some());
}

/// A mirrored photo sent from the phone: the pointers live on the inner
/// `DataMessage` of the `SynchronizeMessage::Sent`, not in a separate field.
#[test]
fn mirrored_sent_attachments_normalize_outgoing() {
    let pointer = attachment_pointer("beach.jpg", "image/jpeg", 500_000);
    let content = sync_sent_attachments(OUR_ACI, 1_700_000_000_003, "from my phone", vec![pointer]);

    let message =
        message_from_content(&content, OUR_ACI, None).expect("mirrored attachment message");
    assert!(message.outgoing);
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(
        message.attachments[0].digest.as_deref(),
        Some(fixture_digest().as_str())
    );
}

/// Non-message bodies carry no attachments, so a receipt never grows one.
#[test]
fn non_message_bodies_have_no_attachments() {
    use blip_core::content_attachments;
    use common::receipt;

    let content = receipt(PEER_ACI, 0, &[42]);
    assert!(content_attachments(&content).is_empty());
}

/// A file adaptation of the send-echo lookup: the pointer survives a store
/// replay, so lazy download works for old messages too. Verifies by
/// construction that the presage store persists the whole `ContentBody`
/// proto (M4 spec, risk 2).
#[tokio::test]
async fn attachment_pointers_survive_a_store_roundtrip() {
    // The `TempStore` must stay alive: it owns the temp directory with the db.
    let temp = TempStore::open().await;
    let store = &temp.store;
    let thread = presage_thread(PEER_ACI);
    let ui_thread = Thread::Contact(PEER_ACI.into());
    let sent_at = 1_700_000_000_004;

    let pointer = attachment_pointer("report.pdf", "application/pdf", 4096);
    store
        .save_message(
            &thread,
            data_message_attachments(PEER_ACI, OUR_ACI, sent_at, "", vec![pointer]),
        )
        .await
        .expect("save");

    let contents = stored_contents(store, &ui_thread, OUR_ACI)
        .await
        .expect("read back");
    assert_eq!(contents.len(), 1, "attachment-only message was stored");
    assert_eq!(contents[0].timestamp(), sent_at);
    // And the raw store has the pointer too: normalization could not have
    // dropped it, the bytes were persisted. A stripped pointer would make old
    // attachments un-downloadable (M4 spec, risk 2).
    let replayed = match &contents[0].body {
        ContentBody::DataMessage(data) => data,
        other => panic!("expected a data message, got {other:?}"),
    };
    let raw_pointer = replayed
        .attachments
        .first()
        .expect("pointer survived the roundtrip");
    assert_eq!(raw_pointer.size, Some(4096));
    assert_eq!(raw_pointer.content_type.as_deref(), Some("application/pdf"));

    // And the normalized view of that history has the attachment, not nothing.
    let message =
        message_from_content(&contents[0], OUR_ACI, None).expect("replayed message normalizes");
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(
        message.attachments[0].digest.as_deref(),
        Some(fixture_digest().as_str())
    );

    // The echo lookup shares the same recovery: an outgoing attachment sent
    // by us comes back with its pointer, per the send-echo reuse decision.
    store
        .save_message(
            &thread,
            sync_sent_attachments(
                OUR_ACI,
                sent_at + 1,
                "",
                vec![attachment_pointer("mine.png", "image/png", 8)],
            ),
        )
        .await
        .expect("save sent");
    let echo = sent_message(store, &ui_thread, sent_at + 1, OUR_ACI)
        .await
        .expect("echo found");
    assert_eq!(echo.attachments.len(), 1);
    assert_eq!(echo.attachments[0].content_type, "image/png");
}

/// The digest becomes a filename, and it arrives peer-controlled through the
/// store: anything that is not a lowercase SHA-256 hex string must be
/// rejected before it can shape a path.
#[test]
fn malformed_digests_are_rejected_at_the_boundary() {
    for digest in [
        "../evil",
        "/etc/passwd",
        "",
        "0".repeat(63).as_str(),          // one hex short
        "0".repeat(65).as_str(),          // one hex long
        "0".repeat(32).as_str(),          // half a sha-256
        "A".repeat(64).as_str(),          // uppercase is not our hex form
        &format!("0{}g", "0".repeat(62)), // not a hex digit at all
    ] {
        assert!(
            matches!(validate_digest(digest), Err(AttachmentError::InvalidDigest)),
            "digest {digest:?} must be rejected"
        );
        assert!(
            cache_path(std::path::Path::new("/tmp/x"), digest).is_err(),
            "cache_path must fail closed for {digest:?}"
        );
    }

    assert!(validate_digest(&fixture_digest()).is_ok());
}

/// Correct bytes, never a partial file: interrupted downloads cannot leave
/// a truncated file that later looks cached.
#[test]
fn cache_write_is_atomic_and_idempotent() {
    let temp = tempfile::tempdir().expect("temp dir");
    let dir = temp.path();

    assert!(is_cached(dir, &fixture_digest()).is_none());

    let path = write_cached(dir, &fixture_digest(), b"plaintext").expect("first write");
    assert_eq!(path, cache_path(dir, &fixture_digest()).unwrap());
    assert_eq!(
        std::fs::read(&path).expect("read back"),
        b"plaintext",
        "the bytes the sender hashed are the bytes on disk"
    );
    assert!(
        !path.with_extension("part").exists()
            && !dir.join(format!("{}.part", fixture_digest())).exists(),
        "no .part sibling lingers after a succesful rename"
    );

    // A second download of the same digest overwrites cleanly.
    write_cached(dir, &fixture_digest(), b"plaintext").expect("overwrite");
    assert_eq!(std::fs::read(&path).unwrap(), b"plaintext");

    assert!(is_cached(dir, &fixture_digest()).is_some());
}

/// The lookup keys on (thread, message, digest), not on an index: a redraw
/// or re-bootstrap cannot resolve the wrong attachment.
#[tokio::test]
async fn find_pointer_keys_on_thread_message_and_digest() {
    // The `TempStore` must stay alive: it owns the temp directory with the db.
    let temp = TempStore::open().await;
    let store = &temp.store;
    let thread = presage_thread(PEER_ACI);
    let ui_thread = Thread::Contact(PEER_ACI.into());
    let sent_at = 1_700_000_000_005;

    store
        .save_message(
            &thread,
            data_message_attachments(
                PEER_ACI,
                OUR_ACI,
                sent_at,
                "",
                vec![
                    attachment_pointer("first.jpg", "image/jpeg", 101),
                    attachment_pointer("second.png", "image/png", 202),
                ],
            ),
        )
        .await
        .expect("save");

    let found = find_pointer(store, &ui_thread, OUR_ACI, sent_at, &fixture_digest())
        .await
        .expect("digest present on the message");
    assert_eq!(found.content_type.as_deref(), Some("image/jpeg"));

    // Wrong digest on a real message, and wrong message for a real digest.
    let stray = find_pointer(store, &ui_thread, OUR_ACI, sent_at, &"ab".repeat(32))
        .await
        .expect_err("no such attachment here");
    assert!(matches!(stray, AttachmentError::UnknownAttachment));
    let stray = find_pointer(store, &ui_thread, OUR_ACI, sent_at + 1, &fixture_digest())
        .await
        .expect_err("no message stored under that timestamp");
    assert!(matches!(stray, AttachmentError::UnknownMessage));

    // Even in an empty thread: an unknown request is an error, not a panic.
    let empty = find_pointer(store, &Thread::NoteToSelf, OUR_ACI, 1, &fixture_digest())
        .await
        .expect_err("nothing stored");
    assert!(matches!(empty, AttachmentError::UnknownMessage));
}

/// The upload spec names the file and declares a renderable MIME type, and
/// leaves the caption off the pointer (it travels as the message body).
#[test]
fn upload_spec_describes_the_file() {
    let spec = attachment_spec(Path::new("/tmp/holiday/Sunset.JPG"), 42);
    assert_eq!(
        spec.content_type, "image/jpeg",
        "extension match ignores case"
    );
    assert_eq!(spec.length, 42);
    assert_eq!(spec.file_name.as_deref(), Some("Sunset.JPG"));
    assert_eq!(
        spec.caption, None,
        "caption goes in the body, not the pointer"
    );

    assert_eq!(content_type_for(Path::new("notes.pdf")), "application/pdf");
    assert_eq!(
        content_type_for(Path::new("no-extension")),
        "application/octet-stream",
        "unknown types are sent as a generic file"
    );
}

/// A file within the cap is read whole, with a spec matching its length.
#[test]
fn small_file_reads_for_upload() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("photo.png");
    std::fs::write(&path, b"not really a png").expect("write");

    let (spec, bytes) = read_for_upload(&path).expect("within the cap");
    assert_eq!(bytes, b"not really a png");
    assert_eq!(spec.length, bytes.len());
    assert_eq!(spec.content_type, "image/png");
    assert_eq!(spec.file_name.as_deref(), Some("photo.png"));
}

/// An oversized file is rejected from its metadata alone. The file here is
/// sparse (`set_len`), so the test costs no disk and would take a long time
/// and a lot of memory if the bytes were actually read.
#[test]
fn oversized_file_is_rejected_without_reading() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("huge.bin");
    let file = std::fs::File::create(&path).expect("create");
    file.set_len(MAX_ATTACHMENT_BYTES + 1)
        .expect("sparse resize");

    match read_for_upload(&path) {
        Err(AttachmentError::TooLarge { size }) => assert_eq!(size, MAX_ATTACHMENT_BYTES + 1),
        other => panic!(
            "expected TooLarge, got {:?}",
            other.map(|(spec, _)| spec.length)
        ),
    }
}

/// Exactly at the cap is allowed: the limit is inclusive.
#[test]
fn file_at_the_cap_is_not_rejected_by_metadata() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("edge.bin");
    let file = std::fs::File::create(&path).expect("create");
    file.set_len(MAX_ATTACHMENT_BYTES).expect("sparse resize");

    let (spec, _) = read_for_upload(&path).expect("at the cap is allowed");
    assert_eq!(spec.length as u64, MAX_ATTACHMENT_BYTES);
}

/// Directories and missing paths fail cleanly instead of panicking.
#[test]
fn non_files_are_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    assert!(matches!(
        read_for_upload(dir.path()),
        Err(AttachmentError::NotAFile)
    ));
    assert!(matches!(
        read_for_upload(&dir.path().join("missing.jpg")),
        Err(AttachmentError::Io(_))
    ));
}

/// The sent message carries one pointer, the caption as its body, and the
/// send timestamp; a blank caption is dropped rather than sent as "".
#[test]
fn attachment_message_links_the_pointer() {
    let pointer = attachment_pointer("photo.jpg", "image/jpeg", 2048);
    let message = attachment_message(pointer.clone(), Some("look!".into()), 1_700_000_000_100);
    assert_eq!(message.body.as_deref(), Some("look!"));
    assert_eq!(message.attachments, vec![pointer.clone()]);
    assert_eq!(message.timestamp, Some(1_700_000_000_100));
    assert_eq!(
        message.flags, None,
        "risk 1: no flag bit until a phone says so"
    );

    let bare = attachment_message(pointer.clone(), Some("   ".into()), 1);
    assert_eq!(bare.body, None, "whitespace caption is not a body");
    assert_eq!(attachment_message(pointer, None, 1).body, None);
}

/// What we send normalizes back to what the transcript shows: the echo path
/// and the history path are the same function (M4 spec, decision 6).
#[test]
fn sent_attachment_message_normalizes_as_outgoing() {
    let sent_at = 1_700_000_000_200;
    let pointer = attachment_pointer("photo.jpg", "image/jpeg", 2048);
    let content = Content {
        metadata: metadata(OUR_ACI, PEER_ACI, sent_at),
        body: ContentBody::DataMessage(attachment_message(pointer, Some("hi".into()), sent_at)),
    };

    let message = message_from_content(&content, OUR_ACI, None).expect("normalizes");
    assert_eq!(message.thread, Thread::Contact(PEER_ACI.into()));
    assert!(message.outgoing);
    assert_eq!(message.id, sent_at);
    assert_eq!(message.body, "hi");
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(
        message.attachments[0].file_name.as_deref(),
        Some("photo.jpg")
    );

    // Caption-less renders as an attachment-only bubble, not nothing.
    let pointer = attachment_pointer("photo.jpg", "image/jpeg", 2048);
    let bare = Content {
        metadata: metadata(OUR_ACI, PEER_ACI, sent_at + 1),
        body: ContentBody::DataMessage(attachment_message(pointer, None, sent_at + 1)),
    };
    let message = message_from_content(&bare, OUR_ACI, None).expect("attachment-only");
    assert_eq!(message.thread, Thread::Contact(PEER_ACI.into()));
    assert_eq!(message.body, "");
    assert_eq!(message.attachments.len(), 1);
}

/// A message replayed after a restart points at bytes already downloaded,
/// and only those: an uncached attachment stays a download button.
#[test]
fn cached_paths_are_filled_on_replay_and_only_for_cached_bytes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cached = "ab".repeat(32);
    write_cached(dir.path(), &cached, b"bytes").expect("cache");

    let content = data_message_attachments(
        PEER_ACI,
        OUR_ACI,
        1_700_000_000_300,
        "",
        vec![
            presage::libsignal_service::content::AttachmentPointer {
                digest: Some(vec![0xab; 32]),
                ..attachment_pointer("cached.jpg", "image/jpeg", 5)
            },
            attachment_pointer("not-yet.jpg", "image/jpeg", 5),
        ],
    );
    let mut message = message_from_content(&content, OUR_ACI, None).expect("normalizes");
    assert!(
        message.attachments.iter().all(|a| a.local_path.is_none()),
        "normalization itself stays pure"
    );

    fill_cached_paths(&mut message, dir.path());
    assert_eq!(
        message.attachments[0].local_path,
        Some(dir.path().join(&cached))
    );
    assert_eq!(message.attachments[1].local_path, None);
}

/// After an upload the sent file is copied under its new digest, so our own
/// photo is local; a bad digest is refused before touching the filesystem.
#[test]
fn a_sent_file_is_copied_into_the_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("photo.png");
    std::fs::write(&src, b"png bytes").expect("write");
    let cache = dir.path().join("attachments");
    let digest = "cd".repeat(32);

    let path = copy_into_cache(&cache, &digest, &src).expect("copied");
    assert_eq!(std::fs::read(&path).expect("read"), b"png bytes");
    assert_eq!(is_cached(&cache, &digest), Some(path));
    assert!(!cache.join(format!("{digest}.part")).exists());

    assert!(matches!(
        copy_into_cache(&cache, "../escape", &src),
        Err(AttachmentError::InvalidDigest)
    ));
}

#[test]
fn cache_files_and_directory_have_private_permissions_and_clean_staging() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cache = dir.path().join("attachments");
    let d1 = "11".repeat(32);
    let d2 = "22".repeat(32);
    let d3 = "33".repeat(32);

    let p1 = write_cached(&cache, &d1, b"secret-download").expect("write_cached");

    let src = dir.path().join("world-readable.txt");
    std::fs::write(&src, b"secret-upload").expect("write src");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let p2 = copy_into_cache(&cache, &d2, &src).expect("copy_into_cache");

    // Staged upload commits exact bytes and cleans up on drop if uncommitted.
    let staged = StagedCacheFile::write(&cache, b"exact-uploaded-bytes").expect("stage");
    let p3 = staged.commit(&d3).expect("commit");
    assert_eq!(std::fs::read(&p3).unwrap(), b"exact-uploaded-bytes");

    {
        let _uncommitted = StagedCacheFile::write(&cache, b"abandoned").expect("stage abandoned");
    }
    let bad = StagedCacheFile::write(&cache, b"bad-digest").expect("stage bad");
    assert!(matches!(
        bad.commit("../bad"),
        Err(AttachmentError::InvalidDigest)
    ));

    // No lingering `.part` files in the cache directory.
    let lingering: Vec<_> = std::fs::read_dir(&cache)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
        .collect();
    assert!(lingering.is_empty(), "lingering .part files: {lingering:?}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = std::fs::metadata(&cache).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "cache dir must be owner-only");
        for path in [&p1, &p2, &p3] {
            let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{} must be 0600", path.display());
        }
    }
}
