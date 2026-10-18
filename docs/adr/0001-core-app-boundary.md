# 1. Core owns the protocol; the UI owns pixels

- **Status:** accepted (in force since M1, 2026-10)
- **Applies to:** `core/` (`blip-core`), `app/` (`blip`)

## Context

Three constraints make a naive layout impossible:

1. **egui owns the main thread.** egui state (`egui::Context`) is not `Send` and
   must be driven from the thread that runs the platform event loop.
2. **presage's futures are `!Send`.** `Manager::receive_messages` yields a
   stream whose items borrow session state, so it has to live on a
   `tokio::task::LocalSet`, not on a multi-thread runtime.
3. **libsignal needs a huge stack.** The protocol futures overflow the default
   2 MB spawned-thread stack; `core.rs` runs the core on a dedicated thread
   with `CORE_STACK_SIZE` (32 MB) after this actually blew up in production.

Also, the interesting logic (thread mapping, receipt parsing, message
normalization) was tangled up with an initialised session and a SQLite store,
so none of it could be tested.

## Decision

**`blip-core` owns every piece of Signal protocol logic. `blip` never sees a
presage or libsignal type.**

Three threads, and only three:

| Thread | Owns | Talks via |
| --- | --- | --- |
| `blip-core` | `Manager`, SQLite store, tokio runtime + `LocalSet`, the receive stream, command loop | `Command` in, `Event` out |
| `blip-events` | drains `SignalCore::events`, forwards to the UI, calls `ctx.request_repaint()` | `std::sync::mpsc` |
| main (egui) | `egui::Context`, chat list, message bubbles, composer | polls `mpsc::Receiver` each frame |

The contract between core and UI is two enums and the model types:

- `Command` (UI → core): `Link`, `SendText`, `SendAttachment`, `SendReaction`,
  `MarkRead`, `ShutDown`
- `Event` (core → UI): `Linked`, `LinkFailed`, `Chats`, `Message`, `Status`,
  `Synced`, `QrCode`, `Error`
- `model::{Thread, Chat, Message, MessageStatus}` — blip's own types, with
  `Thread` collapsing presage's contact/group distinction into
  `Contact | Group | NoteToSelf`

### Rules that follow from this

- **No presage type crosses into `app/`.** `app/Cargo.toml` depends on
  `blip-core`, `eframe`, and `tokio` — nothing else. This is checkable:
  `grep -r presage app/` must return nothing.
- **Normalize at the boundary, not in the UI.** Every `Content` is funnelled
  through `normalize()` in `core.rs`, which fans one presage content out into
  zero or more `Event`s: a text message yields `Event::Message`, a receipt
  yields one `Event::Status` per acknowledged message, anything else yields
  nothing. The UI never pattern-matches on wire types.
- **Keep pure logic pure, and test it without a session.** Anything that can
  be written as a pure function of its arguments takes no store and no
  manager, so it can be fixture-tested with no network and no linked account:
  `receipts::receipt_statuses`, `core::read_receipt_body`, `store::to_thread`
  / `from_thread`, `messages::message_from_content`. Impure lookups
  (contact names, send echo) stay in the core thread and are passed in.
- **The UI is repaint-driven, not callback-driven.** There is no
  `on_message(move |msg| ...)` API crossing the boundary. The core emits
  events; the UI drains whatever has queued and repaints. This keeps the
  `Event` enum a plain snapshot/delta type with no closures or lifetimes.
- **Errors are events, not panics.** `Event::Error(String)` carries
  user-visible failure. The one exception is the store-failure path, which
  degrades to `Err(String)` rather than panicking — see the `ThreadError`
  rationale in `store.rs`.
- **The receive loop never gives up.** `stream::run_stream_loop` retries
  forever on stream end or factory error, because returning once left the
  client permanently deaf while the window stayed open. Regression-tested
  with a mock stream factory.

## Consequences

**Good:**

- The UI is testable without Signal, and the protocol logic is testable
  without a session. `core/tests/` runs in ~50 ms with no network.
- `app/` stays small and boring; `core/` can be reasoned about as "the part
  that can be wrong about Signal".
- Because the enums are the whole interface, adding M4 attachments or M5
  reactions is additive: new `Command` variants and `Message` fields, no
  signature changes.

**Bad, and accepted:**

- `Event`/`Command` are a hand-rolled API with no compile-time check that the
  UI handles every variant. M3 shipped with an unreachable
  `Event::Status { .. }` arm in `handle_event` that the compiler flagged as a
  warning and nobody read. CI now runs `clippy -D warnings`, which is the only
  reason that class of bug gets caught.
- Fusing `Content` into `Message` means attachment/reaction metadata is lost
  unless `Message` grows fields (M4's central design problem — see
  `docs/m4-attachments.md`).
- `Chats` is a full snapshot rather than a delta, so contact sync rewrites the
  whole chat list. Fine at this scale; revisit if sync ever becomes chatty.

## Alternatives considered

- **Let `app/` call presage directly.** Rejected: it puts `!Send` futures and
  a 32 MB stack requirement inside the UI thread's process, makes the UI
  untestable without a live account, and leaks wire types into rendering code.
- **Async `Handle<T>` callbacks instead of event enums** (the pattern
  `tracing::Span` uses). Rejected: it would put closures and lifetimes in the
  boundary type, which forces `Event` to carry boxed trait objects and makes
  "drain everything that happened" impossible. The polling model suits egui's
  immediate-mode repaint loop.
- **Run egui from the core thread.** Rejected: `Context` is not `Send`, so this
  means egui must live in the core's runtime anyway, with no isolation left.

## How to check this ADR still holds

```sh
grep -r presage app/          # must be empty
cargo clippy --workspace --all-targets -- -D warnings
```