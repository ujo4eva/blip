# M5 — Reactions and Groups

- **Status:** completed (2026-12-07) — spec (#12), step 1 (reactions model +
  normalization, #13), step 2 (reaction send/remove + live phone check, #15),
  step 3 (group metadata, real revision, live refresh + bookkeeping, #16),
  step 4 (reactions & group info UI + demo parity, #17), and live acceptance
  profile-name hydration fix (#18) are merged and verified on a linked device
- **Depends on:** [ADR 0001](adr/0001-core-app-boundary.md)
- **Milestone:** M5 on the README roadmap

## Goal

React to any message (1:1 or group) with an emoji — add, change, or remove,
with reactions from peers, our phone, and blip itself all syncing and surviving
restarts — and bring group chats to first-class parity: real group revisions,
live group discovery and title updates, reliable sender labels for every
member, and a group info panel showing description and membership.

## Non-goals for M5

Explicitly **not** in this milestone, so the scope is falsifiable:

- **Creating, renaming, editing, or leaving groups, or adding/removing
  members.** The pinned `presage` (`4b81740`) keeps `groups_manager()` private
  and exposes no public group-mutation API on `Manager`. Supporting mutations
  requires either upstream `presage` APIs or a fork, which is out of scope for
  M5.
- **Group avatars** (`Manager::retrieve_group_avatar` exists, deferred to keep
  M5 focused on transcript and roster usability).
- **Decoding encrypted `GroupContextV2.group_change` system banners** (e.g.
  *"Alice changed the group name"* inline in the transcript). M5 refreshes the
  group's live title, description, and member list from the store instead.
- **Full Unicode emoji picker / search dialog.** M5 ships Signal's quick-react
  set plus clicking an existing pill to toggle your reaction; a full searchable
  picker or custom emoji font loading is deferred unless testing shows egui's
  built-in glyphs are unreadable (see Risk 3).
- **Color emoji rendering** beyond what egui's default font stack provides
  (unless Risk 3 forces loading a system fallback font).
- **Group delivery/read receipts** (Signal protocol limitation; already
  documented in the README).

## What presage gives us

Verified by reading the pinned dependencies (`presage` rev `4b81740`,
`libsignal-service` rev `7a75267`, and generated `signalservice.rs`).

### Reactions

`DataMessage.reaction: Option<presage::proto::data_message::Reaction>`:

```rust
pub struct Reaction {
    pub emoji: Option<String>,
    pub remove: Option<bool>,
    pub target_author_aci: Option<String>,
    pub target_sent_timestamp: Option<u64>,
    /// 16-byte UUID
    pub target_author_aci_binary: Option<Vec<u8>>,
}
```

- **Reading `target_author_aci`:** `libsignal-service` already provides
  `Reaction::parse_target_author_aci(&self) -> Option<Aci>`, which tries the
  16-byte `target_author_aci_binary` first and falls back to the UTF-8
  `target_author_aci` string. Newer Signal clients send only the binary field.
- **Writing `target_author_aci`:** populate **both** `target_author_aci`
  (`aci.service_id_string()`) and `target_author_aci_binary`
  (`aci.raw_uuid().as_bytes().to_vec()`, 16 raw UUID bytes — not the 17-byte
  prefixed `service_id_binary`).
- **Sending:** a reaction is an ordinary `DataMessage` with `reaction: Some(...)`
  and `timestamp: Some(now_millis())`, sent through the existing
  `send_data_message` helper (so 1:1, Note to Self, and groups share one path).
- **Persistence & replay:** `presage`'s `save_message` persists both
  `ContentBody::DataMessage` and `SynchronizeMessage::Sent` (whose inner
  `DataMessage` carries the reaction) verbatim into SQLite under the reaction's
  timestamp. On startup, `stored_contents` replays everything oldest-first: the
  target message arrives first, followed by each add/change/remove reaction in
  chronological order. **No new SQLite tables or migrations are needed.**
- **Existing normalization gate:** `message_from_content` already returns `None`
  for reaction `DataMessage`s (empty body, no attachments), so reactions never
  create stray empty chat bubbles.

### Groups

- **`presage::model::groups::Group`** (`store.groups()`, `store.group(key)`):
  carries `title: String`, `description: Option<String>`, `revision: u32`,
  `members: Vec<Member>` (`aci`, `role: Role`, `label`, `label_emoji`),
  `pending_members`, `requesting_members`, `disappearing_messages_timer`, and
  `avatar`.
- **Automatic sync inside `receive_messages`:**
  - When a `DataMessage` or `SynchronizeMessage::Sent` arrives with
    `group_v2.master_key` and `revision`, `presage` calls `upsert_group`
    **before** yielding `Received::Content`, fetching and saving the updated
    `Group` whenever the local revision is missing or stale.
  - When the primary device sends `FetchLatest(StorageManifest)`, `presage`
    runs `sync_groups_from_storage_service` and saves unknown groups.
  - When contacts sync finishes, `receive_messages` yields `Received::Contacts`.
- **Current blip bugs / gaps in groups:**
  1. `core/src/core.rs::send_data_message` hardcodes `revision: Some(0)` on
     outgoing `GroupContextV2` instead of reading `group.revision` from the
     store.
  2. `core/src/core.rs` ignores `Received::Contacts` and never re-emits
     `Event::Chats` when a new group arrives or an existing group is updated.
  3. `app/src/bookkeeping.rs::upsert_chat` returns early when a thread already
     exists, so a fallback title like `"group:[7, 7, 7, 7]"` (created if a
     message arrives before chat-list refresh) or an old group name is never
     replaced.
  4. `core/src/core.rs::contact_name` returns `None` when a group sender is not
     in our contacts or has an empty name, leaving their group bubbles with no
     sender label at all.
  5. `model::Chat` has no member list or description, so the UI cannot display
     who is in a group.

## Decisions

### 1. Reaction model and contract

Keep `Command::SendReaction` as already defined in `core/src/commands.rs`:

```rust
Command::SendReaction {
    thread: Thread,
    target_message_id: u64,
    emoji: String, // empty = remove our reaction
}
```

Add one `model::Reaction` struct, a `reactions: Vec<Reaction>` field on
`model::Message`, and one `Event::Reaction` variant (paralleling `Event::Status`
from M3):

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reaction {
    pub emoji: String,
    pub reactor_aci: String,
    pub reactor_name: Option<String>,
    pub outgoing: bool,
}

pub enum Event {
    // ...existing variants...
    Reaction {
        thread: Thread,
        target_message_id: u64,
        reactor_aci: String,
        reactor_name: Option<String>,
        emoji: String,
        remove: bool,
        outgoing: bool,
    },
}
```

Pure normalization lives in a new `core/src/reactions.rs` module (mirroring
`core/src/receipts.rs`):

- `reaction_from_content(content: &Content, our_aci: &str) -> Option<ReactionUpdate>`
  extracts reactions from both `ContentBody::DataMessage` and
  `ContentBody::SynchronizeMessage::Sent`, resolving outgoing 1:1 `DataMessage`
  threads from `metadata.destination` using the same rule as
  `message_from_content` (PR #10).
- **One reaction per reactor per message:** applying a reaction to a message
  replaces any existing reaction from the same `reactor_aci` on that message;
  applying `remove: true` removes that `reactor_aci`'s reaction. This matches
  Signal's invariant and keeps history replay idempotent.

### 2. Resolving target author and removed emoji in `core`

`Command::SendReaction` does not ask the UI to supply `target_author_aci` or
the previously-sent emoji on removal:

- **Target author:** `core` looks up `target_message_id` in
  `stored_contents(store, thread, our_aci)` (same pattern as `find_pointer` in
  M4) and reads `content.metadata.sender` (which is the author's ACI for
  inbound `DataMessage`s, our own sent `DataMessage`s, and mirrored
  `SynchronizeMessage::Sent` messages). If the target message is not found,
  `core` emits `Event::Error` without touching the network.
- **Remove (`emoji.is_empty()`):** Signal clients expect `Reaction.remove =
  Some(true)` alongside the emoji being removed in `Reaction.emoji` (see Risk
  1). `core` scans `stored_contents` for the latest reaction by `our_aci`
  targeting `target_message_id` to recover that emoji before sending. If we
  have no active reaction on that message, removing is a clean no-op / error
  rather than sending an empty emoji.
- **Send echo:** because `presage` saves outgoing `DataMessage`s without
  echoing them on `receive_messages`, `core` emits `Event::Reaction` once
  `send_data_message` returns `Ok(())`.

### 3. Group metadata model and live updates

Extend `model::Chat` (or attach an optional `GroupInfo` on `Chat`) so `app/`
stays free of presage types per ADR 0001:

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMember {
    pub aci: String,
    pub name: String,
    pub is_admin: bool,
    pub is_self: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInfo {
    pub description: Option<String>,
    pub members: Vec<GroupMember>,
    pub pending_count: usize,
}

pub struct Chat {
    pub thread: Thread,
    pub title: String,
    pub is_group: bool,
    pub group: Option<GroupInfo>,
}
```

- **Chat-list refresh:** `core` re-emits `Event::Chats(chat_list(...))` on
  `Received::Contacts` and whenever an inbound/synced `Content` carries a
  `group_v2` context (so new groups, renames, description edits, and membership
  changes appear live without restarting).
- **`upsert_chat` updates in place:** when a `Chat` arrives for an existing
  `Thread`, `upsert_chat` keeps its sidebar position and existing `messages`,
  while updating `title` and `group` metadata.
- **Group revision on send:** `send_data_message` reads `group.revision` from
  `store.group(key)` (falling back to `0` if absent) instead of hardcoding `0`.
- **Group sender labels:** extract a shared helper `display_name(aci, store,
  our_aci)` used for both group member rosters and message `sender_name`
  resolution: `"You"` for `our_aci` in rosters, contact `name` if non-empty,
  otherwise `phone_number`, otherwise a shortened ACI (`&aci[..8]`). Every
  inbound group bubble gets a non-empty sender header.

### 4. UI presentation (reactions + group info)

- **Reaction pills under bubbles:** grouped by `emoji` in order of first
  appearance, showing `<emoji>` (or `<emoji> <count>` when count > 1). Pills
  containing our own reaction are visually highlighted; hovering lists the
  reactors' names. Clicking a pill toggles our reaction for that emoji (removes
  if ours, adds/switches if not).
- **Quick-react trigger:** a subtle button (e.g. `+`) alongside each bubble
  opens a compact popup with Signal's default quick-react set (`👍`, `❤️`,
  `😂`, `😮`, `😢`, `🙏`); picking one sends `Command::SendReaction` (and in
  `--demo` updates local state directly).
- **Group header & info panel:** group threads show `<title>` and a subtle
  member count / `Info` toggle in the thread header. Toggling it reveals a
  compact panel with the group description (if any), member list (sorted with
  admins / "You" clearly badged), and pending invite count.
- **Demo parity:** `demo::sample_chats` populates `GroupInfo` on *"Analytical
  Engine Club"* (Ada, Charles, You with admin badge and description), and
  `demo::sample_messages` includes pre-existing reactions on both 1:1 and group
  messages plus multi-sender group messages, so `--demo` exercises the entire
  UI offline.

## Risks and open questions

Ordered by how likely they are to cost time.

1. **Resolved (2026-12-07, #15): sent, replaced, removed, and received
   reactions work live on a real phone and survive restarts.** Populating both
   `target_author_aci` (UTF-8) and `target_author_aci_binary` (16 raw UUID
   bytes) interoperates cleanly in both directions; `core/examples/send_reaction.rs`
   verified the wire path before UI work, and the full GUI pass confirmed
   blip→phone, phone→blip, and restart replay. Original note: **Wire
   interoperability of sent reactions (verify on a real phone before building
   UI).** Signal's `DataMessage.reaction` has both `target_author_aci` (string)
   and `target_author_aci_binary` (16-byte UUID), plus `remove: true` behaviour
   with `emoji`.
2. **Resolved (2026-12-07, #16): `send_data_message` uses `group_revision()`
   from SQLite.** Verified live in group chats and pinned by
   `group_revision_reads_stored_revision_and_defaults_to_zero` in
   `core/tests/groups.rs`. Original note: **Group `revision` and stale store
   entries.**
3. **Resolved (2026-12-07, #17): `epaint` 0.33 bundles `NotoEmoji-Regular` and
   `emoji-icon-font`, but omits `U+FE0E`/`U+FE0F` from `invisible_char`.**
   `app/src/reaction_view.rs::display_emoji` strips variation selectors for
   display (preventing tofu boxes beside `❤️`) while keeping canonical strings
   on the wire. Original note: **Emoji glyph coverage in egui's default font.**
4. **Resolved (#16): unknown targets are silently ignored.** Covered by
   `apply_reaction_adds_replaces_removes_and_ignores_unknown_targets` in
   `app/src/bookkeeping.rs`. Original note: **Reactions targeting messages
   before history exists.**
5. **Resolved (#13): Note to Self, 1:1, mirrored, and group target-author /
   thread replay all tested.** Covered by `core/tests/reactions.rs`. (Live
   acceptance testing also surfaced #18: Signal Connections saved in
   `store.contacts()` with `name == ""` and a `profile_key` showed up as raw
   UUIDs until background `hydrate_profiles` fetched and cached their Signal
   profile via `Manager::retrieve_profile_by_uuid`; verified live to match the
   mobile app.) Original note: **Sender ACI for `DataMessage` vs
   `SynchronizeMessage::Sent` on Note to Self.**

## Implementation order

Each step is independently shippable as a small PR and leaves `master` green.

1. **Reactions: model + pure normalization** — add `model::Reaction`,
   `Message.reactions`, `Event::Reaction`, and `core/src/reactions.rs`
   (`reaction_from_content`, `reaction_message`, target-author lookup, active
   reaction lookup for removals). Wire `normalize` in `core/src/core.rs` to
   emit `Event::Reaction` on live stream and history replay. Fixture- and
   `TempStore`-tested in `core/tests/reactions.rs`.
2. **Reactions: send path + live verification** — implement
   `Command::SendReaction` in `core/src/core.rs` (1:1, Note to Self, and group)
   plus `core/examples/send_reaction.rs`. Verify add, change, and remove
   against a real phone (Risk 1) before wiring UI.
3. **Groups: core metadata, real revision, and live refresh** — add
   `GroupMember`/`GroupInfo` on `model::Chat`, populate `group.revision` in
   `send_data_message`, improve `display_name` fallback for group senders, and
   refresh `Event::Chats` on `Received::Contacts` and group updates. Update
   `app/src/bookkeeping.rs::upsert_chat` to update existing chats in place and
   add `apply_reaction` with pure unit tests.
4. **UI + demo parity** — render reaction pills with hover tooltips and
   click-to-toggle, add the quick-react popup on bubbles, add the collapsible
   group info panel (description + members), and update `core/src/demo.rs` so
   `--demo` exercises reactions and group info offline. Verify emoji glyphs
   (Risk 3).
5. **Live acceptance pass & M5 close-out** — run the acceptance checklist on a
   linked device (1:1 + group reactions, restart persistence, live group
   updates), fix any edge cases found, and mark M5 complete.

## Acceptance criteria

- An inbound reaction from a peer (1:1 or group) or mirrored from our phone
  renders as a pill under the target message; changing it replaces the old
  emoji; removing it clears the pill.
- Clicking the quick-react button or an existing pill sends a reaction (or
  removes ours), updates the transcript immediately, and renders accurately on
  a real phone (1:1 and group).
- Reactions survive an app restart (replayed chronologically from SQLite with
  no duplicate or resurrected removed reactions).
- Reactions referencing a message not in local history are ignored without
  errors or stray bubbles.
- Group messages send with the group's stored `revision` rather than `0`.
- A new or renamed group updates its sidebar title and member list live without
  restarting (never stuck on `group:[...]`).
- Every inbound message in a group chat shows a non-empty sender label, even
  for members not in the local contact list.
- Opening the group info panel displays the group's description (when set) and
  resolved member list (marking admins and "You").
- `--demo` showcases reactions (including toggle/quick-react offline) and group
  info without a linked account.
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked
  -- -D warnings`, `cargo test --workspace`, and `grep -rn presage app/` are
  all green.
