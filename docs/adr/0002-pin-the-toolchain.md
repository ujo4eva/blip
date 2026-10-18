# 2. Pin the toolchain to an exact patch

- **Status:** accepted (2026-10-18)
- **Applies to:** whole workspace

## Context

`blip`'s hard dependency `presage` compiles Signal's `libsignal` as native
C++ via cmake and clang/bindgen, and needs `protoc`, `libclang`, and
OpenSSL to do it. That native layer is the part most sensitive to the
compiler version — a new rustc can break `bindgen` output or the C shim, and
the failure surfaces as a link error or a mangled struct layout rather than
anything a version constraint in `Cargo.toml` would catch.

Two gaps made this worse than it needed to be:

- There was **no CI**. Nothing ran `cargo test` on push, so a commit could
  break the build without anyone noticing (M3 did exactly that: it was
  committed without ever compiling).
- The README claimed "Rust (pinned via `rust-toolchain.toml`)" when **no such
  file existed**. Builds were running on whatever newest stable happened to
  be on the machine.

## Decision

Pin an **exact patch** toolchain in `rust-toolchain.toml`, carrying `rustfmt`
and `clippy` on the `minimal` profile:

```toml
[toolchain]
channel = "1.99.1"
components = ["rustfmt", "clippy"]
profile = "minimal"
```

Exact patch, not `stable` and not `1.99`: `channel = "stable"` pins nothing at
all, and `channel = "1.99"` floats forward to 1.99.x patch releases, which is
exactly the drift we are trying to exclude given the native build.

CI (`.github/workflows/ci.yml`) reads this file rather than hardcoding a
version, so there is one source of truth.

## Consequences

**Good:**

- `cargo build` means the same thing on every machine and in CI.
- `rustfmt` and `clippy` are guaranteed present, so formatting and lint state
  cannot drift by contributor.

**Bad, and accepted:**

- Contributors need network access on first use to fetch the toolchain. This
  is visible and annoying rather than silent.
- The pin goes stale; nobody gets new-rustc fixes until it is bumped. There
  is no scheduled bump job — bumping is manual, which is a known gap.
- Windows contributors need MSVC, which the pin does not configure. Nothing
  in CI covers Windows either.

## Bump procedure

```sh
rustup toolchain install <new-version> --profile minimal \
    --component rustfmt --component clippy
cargo +<new-version> test --workspace
cargo +<new-version> clippy --workspace --all-targets -- -D warnings
cargo +<new-version> fmt --all --check
```

If all four are green, edit the `channel` in `rust-toolchain.toml` and commit.
Do not bump without running the suite: the native build is the thing most
likely to break, and only a real build catches it.

## Deferred

- **`rust-version` in `[workspace.package]`.** The pin constrains contributors
  and CI, but Cargo still publishes no MSRV for downstream consumers. Worth
  adding alongside the pin.
- **A scheduled bump job.** Would make "bump the toolchain" a PR instead of a
  memory.