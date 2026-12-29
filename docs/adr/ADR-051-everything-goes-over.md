# ADR-051 — Everything that we write goes over to Rattle, step by step

## Status

**Accepted** — 2026-12-29, by the founder: the whole code becomes Rattle.
**Proposed** — the order in `docs/rattle-map.md`, by the autopilot, until its
review has answered.

Created: 2026-12-29
Amends: ADR-050, its Context and its points 1 and 6. That record stays as it is
Superseded by: —

## Context

ADR-050 says that "the whole program cannot go over today", but "what a home
*decides* can go over". Now the lane compiles 36 crates as they are, one line in
eight, and none of it had to be written again.

## Decision

1. **Everything that we write becomes Rattle**, part by part. Nothing is thrown
   away and begun again, and the tests of today stay.
2. **What counts.** Code is Rattle when the lane compiles it on every pull
   request, with the same tests as stable Rust, name by name. The lane has no
   feature on, so what stands behind one does not count. What decides something
   is proved on top of that.
3. **What cannot go over today.** Rattle has no TLS, no HTTP, no JSON, no tokio,
   no procedural macros and no registry of packages. It runs only on x86-64
   Linux, and its authors say that it is not for production. So stable Rust
   still builds the program that people run, from the same text. Libraries of
   others stay, and we never write TLS or other cryptography ourselves. The code
   that touches them becomes a thin edge: it carries bytes, decides nothing, and
   goes over last.
4. **The number** is the share of our lines that are Rattle, without the tests.
   `scripts/rattle-map.py` counts it, never a person. It only grows: a pull
   request that takes a crate out of the lane is not merged.
5. **How a part moves.** One commit only moves code into a core, word for word.
   A small one follows with what the cut needs. Then the core enters the lane.
   No behaviour changes, and each test keeps its name.
6. **The order** in `docs/rattle-map.md` is an estimate that the script writes,
   and a proposal until whoever reviews it has answered.

## What no longer holds in ADR-050

- "But what a home *decides* can go over, if it is first separated from what a
  home *says and hears*": that is the beginning, and no longer the limit. A core
  (point 1) takes all code that needs no library of others.
- "Until then the shell stays Rust" (point 6) is now about the edge, and about
  building with Rattle what runs in a home. The rest does not wait for that.

Its points on contracts (2, 4), the lane (3), the release (5) and moves (7) stay.

## Alternatives

- **Only what decides.** Most of our lines would stay outside for good.
- **All of it at once.** Nothing new would reach a home for months.

## Consequences

- New code keeps what needs a library of others in a file of its own.
- The page is old after the next merge. Whoever plans a step writes it anew.
