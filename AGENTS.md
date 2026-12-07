# AGENTS.md

Working rules for agents in this repo. The design documentation lives in
[docs/](docs/) — read `docs/README.md` first, then the ADRs. This file is
about *how to work here*, not what the code means.

## Workflow — master is protected

- **Never push to `master`.** It is rejected: changes land as pull requests
  that must pass the `verify` CI check. Branch per change, open a PR, merge
  once green. No approvals are required, so you can merge your own PR.
- Keep PRs small and single-purpose; squash-merge with `--delete-branch`.
- Commit messages explain *why*, in the body. Look at `git log` for the house
  style.

## Gates — run these before pushing anything

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace          # offline: no network, no linked account
grep -rn presage app/           # must be empty (ADR 0001)
```

CI runs all of these plus a release build. A red CI on your PR means one of
these was skipped locally.

## Toolchain

Pinned to an exact patch in `rust-toolchain.toml` (ADR 0002). Never override
it with `cargo +stable` — the pin exists because `presage` compiles
`libsignal` as native C++, and compiler drift breaks that build. Bumping is a
documented procedure in the ADR, not something to do incidentally.

## Architecture boundary (ADR 0001 — enforced by CI)

- `core/` owns every presage/libsignal type; `app/` is egui only.
- The core↔UI contract is exactly two enums: `Command` and `Event` in
  `core/src/commands.rs` and `core/src/events.rs`, plus `model::` types.
- No presage type may appear under `app/`. CI fails the build if it does.
- Keep pure logic pure: normalization functions take no store, no manager,
  and are fixture-tested in `core/tests/`.

## The dependency stack — read it, don't guess it

`presage` and `libsignal-service` are git dependencies pinned by rev in the
workspace `Cargo.toml`. Their actual sources are on this machine after a
build:

```sh
ls ~/.cargo/git/checkouts/presage-*/*/
ls ~/.cargo/git/checkouts/libsignal-service-rs-*/*/
```

When an API question comes up ("does `DataMessage.flags` have an attachment
bit?"), **read the pinned sources** — they are the ground truth, and their
docs online may describe a different rev. `docs/m4-attachments.md` records
which APIs were already verified against the pinned revs.

Generated protobuf types (e.g. `AttachmentPointer`) land in
`target/debug/build/libsignal-service-*/out/signalservice.rs` after a build.

## UI work without a Signal account

```sh
cargo run -p blip -- --demo    # offline sample chats
```

Use demo mode for anything visual; `demo.rs` provides the fixtures. Live
testing (a real linked device, a real phone) is a human-only step — flag it
in the PR instead of faking it.

## Where things stand

- Roadmap: the checklist in `README.md`. M0–M5 done.
- Next: **M6 — hardening, notifications, packaging** (spec not yet written;
  follow the spec-first pattern in `docs/m4-attachments.md` and
  `docs/m5-reactions-groups.md` before coding).
- Known protocol limitations (no history backfill, receipts 1:1 only, no public
  `presage` group-mutation API) are in the README and M5 spec; do not plan
  around fixing them here — they are upstream.

## Things that bite

- The core thread needs a 32 MB stack (`CORE_STACK_SIZE`) or libsignal
  overflows it. Tested in `tests/regression.rs`.
- SQLite range queries: `0..u64::MAX` binds as `ts < -1` and matches nothing.
  Tested in `tests/store_roundtrip.rs`.
- The receive loop must never return; it reconnects forever. Tested in
  `tests/regression.rs::stream_loop_*`.
- Don't add `egui_extras` image loaders — eframe 0.33 doesn't re-export it;
  use `image` + `ColorImage::from_bytes` (see the M4 spec, decision 7).
- `presage::store::Thread::try_from(&Content)` falls through to
  `metadata.sender` for outgoing 1:1 `DataMessage`s (it only knows the
  recipient via `override_thread` on save). `content_thread` resolves them from
  `metadata.destination` for both messages and reactions; tested in
  `tests/store_roundtrip.rs` and `tests/reactions.rs`.
- `epaint` 0.33 omits Unicode variation selectors (`U+FE0E`/`U+FE0F`) from
  `invisible_char`, so emojis like `❤️` draw a tofu box unless stripped for
  display (`app/src/reaction_view.rs::display_emoji`); keep canonical strings
  on the wire.
- Signal Connections (not in phone address book) land in `store.contacts()`
  with `name == ""` and a 32-byte `profile_key`; `presage` does not fetch their
  Signal profile automatically. `core`'s `hydrate_profiles` fetches and caches
  them via `Manager::retrieve_profile_by_uuid` and `store.profile` resolves
  them (tested in `tests/groups.rs`).