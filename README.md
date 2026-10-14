# blip

An unofficial, native [Signal](https://signal.org) messenger client for Linux, macOS, and Windows — written in Rust with [egui](https://github.com/emilk/egui), linking to your phone as a companion device (the same role Signal Desktop plays). No browser engine.

> **Status:** early scaffold. Linking, messaging, and attachments land over the coming milestones; see the roadmap below.

**blip is not affiliated with, endorsed by, or connected to Signal Messenger, LLC.** It deliberately uses its own name, logo, and trade dress.

## Building

Prerequisites: Rust (pinned via `rust-toolchain.toml`), `protoc`, `cmake`, `perl`, `clang`/`libclang`, OpenSSL, and CMake.

```
cargo run -p blip -- --demo    # offline sample chats, no Signal connection
cargo run -p blip              # (once implemented) link as a companion device
```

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

- [ ] M0 — dependency spike: presage builds and links a device
- [ ] M1 — core `Event`/`Command` API + local message cache
- [ ] M2 — read path UI (chat list, history, live inbound)
- [ ] M3 — send path + receipts
- [ ] M4 — attachments
- [ ] M5 — reactions + groups
- [ ] M6 — hardening, notifications, packaging

### Known limitations (planned)

Freshly linked devices start with empty history — backfill requires Signal's message-backups protocol, which is not implemented in the underlying libraries yet. Groups appear as they receive traffic.

## License

AGPL-3.0-only. blip's protocol stack (`presage`, `libsignal`) is AGPL, so blip is too. See `LICENSE-AGPL-3.0`.
