# blip docs

Design records and specifications. The README is the entry point for
building and running; this directory is the entry point for **why the code is
the way it is** and **what the next milestone is supposed to do**.

## Architecture decisions

Decisions we made and would otherwise have to re-derive. Each records the
context, the decision, the consequences we accepted, and the alternatives we
rejected — so the reasoning survives the person who made it.

| # | Decision | Status |
| --- | --- | --- |
| [0001](adr/0001-core-app-boundary.md) | Core owns the protocol; the UI owns pixels. `Event`/`Command` enums are the entire boundary, and no presage type crosses into `app/` | accepted, in force since M1 |
| [0002](adr/0002-pin-the-toolchain.md) | Pin the toolchain to an exact patch, not `stable` — `presage` builds `libsignal` natively, so compiler drift breaks the build | accepted |

## Specifications

Written before implementation, with acceptance criteria and the risks named
up front.

| Milestone | Spec | Status |
| --- | --- | --- |
| M4 — attachments | [m4-attachments.md](m4-attachments.md) | completed |
| M5 — reactions + groups | [m5-reactions-groups.md](m5-reactions-groups.md) | completed |

## Conventions

- **`master` is protected.** Changes land through a pull request whose `verify`
  check passes; direct pushes are blocked, including for the repo owner. Branch
  per change, merge the PR yourself once CI is green.
- **An ADR is immutable once accepted.** If a decision changes, write a new
  ADR that supersedes it and leave the old one readable — the history is the
  point.
- **Specs are written to be falsifiable.** Each has explicit non-goals and
  acceptance criteria, so "done" is checkable rather than a matter of taste.
- **Uncertainty gets written down.** Where something must be verified against
  a real Signal client (a protocol flag bit, a persistence behaviour), the
  spec says so and puts it near the top of the risk list instead of quietly
  guessing.
- **Comments carry the why.** The code's doc comments record the production
  bugs behind each design (the deaf-on-drop receive loop, the SQLite
  `0..u64::MAX` range that matched nothing, the 32 MB stack overflow). That
  stays in the code; ADRs capture the decisions that span files.