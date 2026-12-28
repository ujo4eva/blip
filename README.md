# blip

[![CI](https://github.com/ujo4eva/blip/actions/workflows/ci.yml/badge.svg)](https://github.com/ujo4eva/blip/actions/workflows/ci.yml)

An unofficial, native [Signal](https://signal.org) messenger client written in Rust with [egui](https://github.com/emilk/egui), linking to your phone as a companion device (the same role Signal Desktop plays). No browser engine. Developed and CI-tested on Linux (with cross-platform data paths for macOS and Windows, though macOS/Windows builds are currently experimental).

> **Status:** working end to end on a linked device: linking, live messaging in both directions, history, delivery/read receipts, attachments (photos and files, 1:1 and groups), reactions, and group metadata with Signal profile names. Hardening, notifications, and packaging (M6) are next; see the roadmap below.

**blip is not affiliated with, endorsed by, or connected to Signal Messenger, LLC.** It deliberately uses its own name, logo, and trade dress.

## Building

Prerequisites: Rust (pinned via `rust-toolchain.toml`), `build-essential` (or C/C++ toolchain), `pkg-config`, `protoc`, `cmake`, `perl`, `clang`/`libclang`, and OpenSSL development headers (`libssl-dev`).

```
cargo run -p blip -- --demo    # offline sample chats, no Signal connection
cargo run -p blip              # linked device: link, then chat
```

Linking is a separate step — it writes a temporary owner-only (`0600`) QR SVG, opens it in your default viewer, prints the raw provisioning URL, and removes the SVG automatically when linking exits:

```
cargo run -p blip-core --example link
```

Tests (unit + regression suite, no network or linked account required):

```
cargo test --workspace
```

CI runs the same gates on every push and pull request: `cargo fmt --check`,
`cargo clippy --workspace --all-targets -- -D warnings`, an architecture
boundary check (see ADR 0001), `cargo test --workspace`, and a release build.
It reads `rust-toolchain.toml` rather than hardcoding a version.

`master` is protected: changes land as pull requests that must pass CI, and
direct pushes are blocked for everyone.

## Design documentation

- [docs/](docs/) — index of design records and specs
- [ADR 0001: core owns the protocol, the UI owns pixels](docs/adr/0001-core-app-boundary.md)
- [ADR 0002: pin the toolchain to an exact patch](docs/adr/0002-pin-the-toolchain.md)
- [M4 spec: attachments](docs/m4-attachments.md) — completed; records protocol verification and resolved risks
- [M5 spec: reactions + groups](docs/m5-reactions-groups.md) — completed; records protocol verification and resolved risks

## Architecture

```
+------------------+   Event / Command channels   +--------------------+
|  app/  eframe    | <--------------------------> |  core/  tokio +    |
|  egui UI shell   |      (repaint-driven)        |  presage/libsignal |
+------------------+                              +--------------------+
```

- **core/** (`blip-core`) — every piece of Signal protocol logic: linking, sync, send/receive, attachments, reactions. Wraps [presage](https://github.com/whisperfish/presage), which wraps the official Rust [libsignal](https://github.com/signalapp/libsignal).
- **app/** (`blip`) — the egui frontend: chat list, message bubbles, composer, demo mode.

## Roadmap

- [x] M0 — dependency spike: presage builds and links a device
- [x] M1 — core `Event`/`Command` API + local message cache
- [x] M2 — read path UI (chat list, history, live inbound)
- [x] M3 — send path + delivery/read receipts
- [x] M4 — attachments ([spec](docs/m4-attachments.md))
- [x] M5 — reactions + groups ([spec](docs/m5-reactions-groups.md))
- [ ] M6 — hardening, notifications, packaging

Read markers synced *from* the phone are not available: the underlying
libsignal-service build has no sync-message read variant, so a chat read on
the phone does not tick our bubbles (and vice versa). Receipts sent by the
peer still do.

### Security & privacy

- **Local store encryption (`BLIP_PASSPHRASE`):** By default, `store.db3` (which holds Signal keys and message history) is opened without a passphrase. Set `BLIP_PASSPHRASE` in the environment when linking and running `blip` to encrypt the SQLite database at rest. On Unix, blip restricts the data directory and attachment cache to `0700` and created files to `0600`. OS keyring integration is planned for M6.
- **Attachment cache:** Downloaded and sent attachments are cached as plaintext files under `<data_dir>/attachments/` (`0700`/`0600` on Unix), even when `BLIP_PASSPHRASE` is set.
- **Identity key changes (`OnNewIdentity::Trust`):** blip currently accepts changed contact identity keys automatically without an interactive safety-number verification prompt. Interactive trust/verification handling is planned for M6.

### Known limitations (planned)

Freshly linked devices start with empty history — backfill requires Signal's message-backups protocol, which is not implemented in the underlying libraries yet. Groups appear as they receive traffic.

Delivery/read receipts are 1:1 only (Signal does not send them for groups).

## License

AGPL-3.0-only. blip's protocol stack (`presage`, `libsignal`) is AGPL, so blip is too. See `LICENSE-AGPL-3.0`.
