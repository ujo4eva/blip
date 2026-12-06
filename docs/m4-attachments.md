# M4 — Attachments

- **Status:** completed (2026-12-06) — steps 1 (model + normalization, #3), 2
  (download path, #4), 3 (send path + presage bump, #5, #7), 4–5 (UI + demo
  parity, #9), and live acceptance fixes (#10) are merged and verified on a
  linked device
- **Depends on:** [ADR 0001](adr/0001-core-app-boundary.md)
- **Milestone:** M4 on the README roadmap

## Goal

Send an image or file to a 1:1 or group thread, and receive one — with the
attachment visible in the transcript, its bytes downloadable on demand, and
the caption rendering the way Signal does.

## Non-goals for M4

Explicitly **not** in this milestone, so the scope is falsifiable:

- Voice notes (needs `AttachmentPointerFlags::VoiceMessage` handling and a
  recorder/player)
- GIF, borderless, and view-once rendering (`Gif`, `Borderless`, `is_view_once`)
- Stickers, polls, quotes, and the other `DataMessage` oneofs we do not model
- Automatic download on receive (see Decision 4)
- Multiple attachments per message (one per message for M4)
- Opening/saving an attachment in an external application
- Cache eviction and disk quotas
- M5 reactions, which reuse the same `Command`/`Event` plumbing

## Current state

All five implementation steps and the live linked-device acceptance pass are
complete (#3, #4, #5, #7, #9, #10).

- Done: `model::Attachment` exists on `Message.attachments`;
  `content_attachments` / `content_pointers` surface pointers from both
  `DataMessage` and mirrored `SynchronizeMessage::Sent` (right, old text:
  *"an inbound photo is invisible"*, no longer true); the gate in
  `message_from_content` is now *body or attachments*.
- Done: `Command::DownloadAttachment { thread, message_id, digest }` and
  `Event::AttachmentReady` (spec decision 4); digest-keyed cache in
  `core/src/attachments.rs` under `<data dir>/attachments` (decision 5),
  `.part`-then-rename, digests validated as lowercase SHA-256 hex before
  they can shape a path; the send echo (`sent_message`) carries pointers;
  a `TempStore` roundtrip test proves pointers replay from the presage
  store, resolving risk 2 by test as well as by construction.
- Done, and verified on a real phone (see risk 1): `Command::SendAttachment` reads the
  file through `read_for_upload` (100 MiB cap checked from metadata before
  reading, decision 3), uploads it, and sends `attachment_message` — one
  pointer, the caption as `body`, `DataMessage.flags` unset — to a contact or
  group via the shared `send_data_message`. The echo reuses the text path
  (decision 6). MIME type comes from the file extension; width/height are not
  sent (no image decoder in core).
- To exercise the send path without a UI: `cargo run -p blip-core --example
  send_attachment -- "<chat title>" <file> [caption]` sends through the real
  `SignalCore` command path and waits for a receipt (no arguments lists the
  chats).
- Done (UI, step 4): bubbles draw an image inline once its bytes are local
  and decodable (`app/src/attachment_view.rs`: decoded off the UI thread,
  bounded to 512 px, one texture per path), otherwise a file tile with
  name, size, and a Download button that shows a spinner until
  `AttachmentReady`. 📎 opens the `rfd` portal dialog off-thread and stages
  the file as a chip; the draft becomes the caption. History replay fills
  `local_path` from the cache (`fill_cached_paths`), and a successful send
  copies the file into the cache under its new digest
  (`copy_into_cache`), so images survive restarts and our own render at
  once.
- Done (demo parity, step 5): `demo::sample_messages` has a captioned
  inbound photo, a caption-less outgoing photo, and an undownloaded PDF,
  from a 1.4 KB embedded PNG (`core/assets/demo-photo.png`).
- Resolved: a failed download now emits `Event::AttachmentFailed` keyed on
  (thread, message_id, digest), so only the clicked button is re-enabled;
  other in-flight downloads keep their spinner.
- Done (live acceptance pass, #10): verified inbound photo download, 1:1
  outbound photo + caption, group outbound photo, non-image PDF send, and
  restart persistence on a linked device. The restart check caught that
  `PresageThread::try_from` mapped outgoing 1:1 `DataMessage`s to Note to Self
  instead of `metadata.destination`, and that `sent_message_event` omitted
  `fill_cached_paths`; both are fixed and regression-tested.

## What presage gives us

Verified by reading the pinned dependency
(`presage` rev `32ffc65`, `libsignal-service` rev `fb92b13`), and unchanged
at the current pin (`presage` `4b81740`, `libsignal-service` `7a75267`). The
older pin cannot upload at all: Signal-Server now rejects an upload-form
request without a positive `uploadLength`, which `7a75267` is the first to
send.

**Upload** — `Manager::upload_attachment`:

```rust
pub async fn upload_attachment(
    &self,
    spec: AttachmentSpec,
    contents: Vec<u8>,           // whole file, in memory, by value
) -> Result<Result<AttachmentPointer, AttachmentUploadError>, Error<S::Error>>
```

The double `Result` is deliberate: the outer error is a protocol/session
failure, the inner is a per-attachment CDN failure.

`AttachmentSpec` (`libsignal_service::sender`):

| field | type | notes |
| --- | --- | --- |
| `content_type` | `String` | required; MIME type |
| `length` | `usize` | plaintext length |
| `file_name` | `Option<String>` | |
| `preview` | `Option<Vec<u8>>` | unused by the uploader |
| `voice_note` / `borderless` | `Option<bool>` | set the corresponding flags |
| `width` / `height` | `Option<u32>` | pixel dimensions for images |
| `caption` | `Option<String>` | |
| `blur_hash` | `Option<String>` | |

The uploader generates its own AES key and IV, **pads to Signal's exponential
bracketing length** (`max(541, floor(1.05^ceil(log(len)/log(1.05))))`, roughly
+7 % at 100 MB), encrypts in place, uploads, and returns an `AttachmentPointer`
carrying `key`, `size`, `digest`, `content_type`, `file_name`, `flags`,
`width`, `height`, `caption`, `blur_hash`, `upload_timestamp`, and
`client_uuid`.

**Link into a message** — set `DataMessage.attachments: Vec<AttachmentPointer>`
(the field is `tag = 11` in the generated proto) and send via the existing
`send_message` / `send_message_to_group`.

**Download** — `Manager::get_attachment`:

```rust
pub async fn get_attachment(&self, pointer: &AttachmentPointer) -> Result<Vec<u8>, Error<S::Error>>
```

It streams the ciphertext, **verifies the SHA-256 digest against
`pointer.digest`**, decrypts with `pointer.key`, and returns plaintext bytes.
A digest mismatch is an error, so a corrupted download fails loudly.

Useful on the pointer without any download: `thumbnail` (a JPEG blob in the
protocol itself), `blur_hash`, `file_name`, `content_type`, `size`, `width`,
`height`, `caption`, `flags`.

`AttachmentPointerFlags` values: `VoiceMessage = 1`, `Borderless = 2`,
`Gif = 8`.

## Decisions

### 1. Model: an `Attachment` on `Message`, not a string

```rust
pub struct Attachment {
    pub content_type: String,
    pub file_name: Option<String>,
    pub size: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub caption: Option<String>,
    /// Hex SHA-256 of the ciphertext, as sent. Doubles as our cache key.
    pub digest: Option<String>,
    /// Present once the bytes are on local disk.
    pub local_path: Option<PathBuf>,
    pub flags: u32,
}

pub struct Message {
    // …existing fields…
    pub attachments: Vec<Attachment>,
}
```

`body` stays a `String` and may legitimately be empty for an attachment-only
message. `message_from_content` changes its gate from "body is non-empty" to
"body is non-empty **or** there is at least one attachment", which is the
single line that makes photos visible. `content_body` stays pure and keeps its
"caller decides what an empty body means" contract.

`Attachment` carries **no `key`** — that field is the symmetric encryption
key for this one file and must not be persisted into anything long-lived or
logged. It is read from the `AttachmentPointer` only at download time.

### 2. One attachment per message in M4

`DataMessage.attachments` is a `Vec`, so multiple is representable. M4 sends
exactly one: the command carries a single `PathBuf`. Widening `Command` to
`Vec<PathBuf>` later is source-compatible for the UI and an internal change in
the core, so this is a deferral, not a redesign.

### 3. Size cap at 100 MiB, enforced before reading the file

```rust
pub const MAX_ATTACHMENT_BYTES: u64 = 100 * 1024 * 1024;
```

Signal Desktop's limit is 100 MB and peers will reject more. Enforce it with a
`metadata()` length check **before** `fs::read`, so an oversized file is
rejected without being loaded.

Memory is the real reason for the cap. `upload_attachment` takes
`Vec<u8>` **by value**, pads it, and encrypts in place — so a file is fully
resident, and the padding pass allocates the padded copy too. At 100 MB that
is ~107 MB padded, roughly twice over during the resize. The cap bounds
peak core-thread memory at a few hundred MB rather than an amount set by
whatever the peer sends us.

### 4. Lazy download, explicit command

Receiving a message does **not** fetch bytes. The transcript shows what the
pointer describes — thumbnail if present, otherwise content type, file name,
and a human-readable size — and downloading is a user action.

This is not just politeness about bandwidth. `core.rs` bootstraps by replaying
**every stored message in every chat** at startup, and history is unbounded
precisely because we cannot backfill it (see the README's known limitations).
Auto-download would turn a cold start into "download every photo this account
has ever received".

```rust
Command::DownloadAttachment { thread, message_id, digest }
Event::AttachmentReady { thread, message_id, digest, path }   // or Event::AttachmentFailed
```

Keying on `(thread, message_id, digest)` rather than an index means a redraw,
a scroll, or a re-bootstrap cannot mix up which attachment resolved.

### 5. Cache on disk, keyed by digest

`~/.local/share/blip/attachments/<digest-hex>`, next to `store.db3` from
`core::data_dir()`.

`pointer.digest` is the SHA-256 of the ciphertext, which the server sends and
`get_attachment` already verifies against — so the path is deterministic and
self-checking: a file already at that path is the right bytes. Download
writes to a `.part` sibling and renames on success, so an interrupted download
cannot leave a truncated file that later looks cached.

No eviction in M4 (non-goal), but note it: the cache is unbounded until M6.

### 6. Reuse the send echo rather than inventing a second mechanism

Outgoing attachments are found by the **deterministic send timestamp**, exactly
like `SendText`: look the `Content` up in the store and re-normalize it. That
is why `message_from_content` must surface attachments — the echo path and the
history path are the same function, and there is no new matching logic to get
wrong.

### 7. New app dependencies, and why

`app/` currently has `blip-core`, `eframe`, `tokio` only.

- **File picker:** `rfd`. egui has no native file dialog, and shelling out to
  a platform helper is worse.
- **Decoding images to a texture:** `image` (already in the dependency tree at
  0.25 via eframe, so no new compile cost) plus `egui::ColorImage::from_bytes`,
  cached in `egui::Context::load_texture` keyed by digest.
  **Not** `egui_extras::install_image_loaders`: eframe 0.33 does not re-export
  `egui_extras` (it is absent from `Cargo.lock`), so that path means adopting
  and wiring another crate for one loader registration.

Both are UI-side only; per ADR 0001 they stay in `app/`.

## Risks and open questions

Ordered by how likely they are to cost time.

1. **Resolved (2026-11-06): no `DataMessage.flags` bit is needed.** A PNG
   with a caption, a PNG without one, and a PDF with a caption, sent to
   Note to Self from a linked device with `flags` unset, all rendered on the
   phone (captions once, PDF opened) and downloaded back byte-identical. Not
   yet exercised: a send to *another* person's phone and to a group (risk 3),
   though both use the same `DataMessage`. Verifying also surfaced a
   server-side break, now fixed by the presage bump: uploads failed with
   HTTP 400 until libsignal-service sent `uploadLength`. Original note:
   **`DataMessage.flags` may need an attachment bit — verify against a real
   phone first.** The generated proto has `flags: Option<u32>` but no typed
   constants, and nothing in presage or libsignal-service sets it for
   attachments (the only `flags:` assignment in either crate is
   `AttachmentPointer.flags` in `sender.rs`). Signal's own clients set flag
   bits on `DataMessage` for attachment/voice/quote. If the bit is required,
   omitting it may mean the peer receives a message with a pointer it does not
   render. **Do this before writing UI code:** send a real attachment to a real
   phone and confirm it appears. Budget a day, not an afternoon.
2. **Resolved (#4): `DataMessage.attachments` survive SQLite store replay.**
   Proven by `attachment_pointers_survive_a_store_roundtrip` in
   `core/tests/attachments.rs` and confirmed live across app restarts.
   (Live restart testing also surfaced #10: `PresageThread::try_from` ignored
   `metadata.destination` for outgoing 1:1 `DataMessage`s, fixed in
   `message_from_content`.) Original note: **History and attachments.** Does
   the presage SQLite store persist `DataMessage.attachments` so that a later
   `stored_contents` replay still sees them, or does it strip them? Verify with
   `store_roundtrip.rs` before relying on lazy download for old messages — if
   they are stripped, old attachments become un-downloadable and Decision 4
   needs a caveat.
3. **Resolved (2026-12-06): group attachments work live.** A photo sent to a
   group chat from blip appeared on other linked/primary devices and survived
   app restart. Original note: **Group attachments.** `send_message_to_group`
   takes the same `DataMessage`, so the shape works, but group attachment
   quotas and dimensions have not been tested. If group sending proves flaky,
   ship M4 for 1:1 and say so.
4. **Resolved (#3): mirrored sends normalize outgoing attachments.**
   `content_pointers` extracts pointers from `SynchronizeMessage::Sent`'s inner
   `DataMessage`, covered by `mirrored_sent_attachments_normalize_outgoing` in
   `core/tests/attachments.rs`. Original note: **Mirrored sends from our own
   phone.** When the primary device sends a photo, we get a
   `SynchronizeMessage::Sent`. `content_body` handles that variant for text;
   the attachment equivalent needs the same treatment or photos sent from the
   phone will be invisible in our transcript.

## Implementation order

Each step is independently shippable and leaves `main` green.

1. **Model + normalization** — add `Attachment`/`Message.attachments`, extend
   `content_body` and `message_from_content` with fixtures in
   `core/tests/receipts.rs` (or a new `core/tests/attachments.rs`). This alone
   makes inbound attachments *visible as metadata* with no network work, and
   is pure-function testable per ADR 0001. Also resolves risk 2.
2. **Download path** — `Command::DownloadAttachment` / `Event::AttachmentReady`,
   the digest-keyed cache, `local_path` populated. Testable against a
   `TempStore` for the cache mechanics.
3. **Send path** — `upload_attachment` + `DataMessage.attachments` + the
   existing timestamp echo. Verify against a real phone (risk 1) before
   building any UI on top.
4. **UI** — attachment row in the bubble (thumbnail / file tile), `rfd` picker,
   `image` decode + texture cache, download button, size formatting.
5. **Demo parity** — `demo::sample_messages` gains an attachment message, so
   `--demo` exercises the whole rendering path with no linked account.

## Acceptance criteria

- An inbound photo from a peer appears in the transcript of a linked device,
  with file name, type, and size, and no bytes downloaded until asked.
- Clicking it downloads, decrypts, digest-verifies, and renders the image.
- An outbound photo appears in our own transcript via the send echo, with a
  delivery glyph, and is readable on the phone.
- Attachments survive an app restart (cache path + store persistence).
- A caption renders as the message body; a caption-less attachment renders
  as an attachment-only bubble.
- An image over `MAX_ATTACHMENT_BYTES` is rejected without being read into
  memory (checked on pick in the UI and via `read_for_upload` → `Event::Error`
  in core; download failures surface as `Event::AttachmentFailed`).
- A file (non-image) renders as a labelled tile, not a broken image.
- `--demo` shows an attachment without a linked account.
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets
  -- -D warnings`, and `cargo test --workspace` are all green.