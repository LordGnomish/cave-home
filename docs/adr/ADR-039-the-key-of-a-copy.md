# ADR-039 — The key of a copy of the home: X25519 for now

## Status

**Accepted** — 2026-12-24, autopilot, pending founder ratification.

Created: 2026-12-24
Amends: ADR-033, for the copies of a home only
Amended by: ADR-051. The workspace asks for no old Rust any more, so the condition below is met
Superseded by: —

## Context

ADR-033 wraps the keys of stored Secrets with ML-KEM-768 and rejects a wrap with
elliptic curves alone, because it would have to be replaced later. A copy of a
home (`cave-home-backup`, docs/backup.md) is a file in the `age` format, and the
key of that file is wrapped with X25519 alone. So the two do not agree, and this
says why.

A copy has two needs that a stored Secret does not have:

1. A person has to be able to open it without cave-home, with tools that anybody
   can install. That asks for a public format with more than one implementation.
2. The other half of the key is on paper, and somebody types it in.

The `age` format has a kind of key with ML-KEM-768 and X25519 together. The crate
`age` writes it from 0.13 on, which was released on 2026-12-01 and needs Rust
1.87. The workspace builds with Rust 1.85. Version 0.12 cannot be in one program
with the `ml-kem` 0.3 of `cave-home-orchestration`, so the program has 0.11.

## Decision

- Copies are locked with the X25519 keys of the `age` format until the workspace
  asks for Rust 1.87 or later.
- With that step `age` goes to 0.13 or later, whose `hpke` has the same `ml-kem`
  0.3 as the workspace, and a new key is one with ML-KEM-768 and X25519. That is
  the hybrid which ADR-033 has considered as its alternative (b).
- No form of our own is made up meanwhile, and nothing is wrapped around the
  format.

## Consequences

- A copy that is made before that step stays as it is. Whoever keeps copies for
  many years makes a new key and a new copy after it, with `cave-home backup
  new-key`, and deletes the older ones.
- The program has to open copies with either kind of key from then on.
- A key of the new kind and a copy that is locked with it need a version of the
  `age` tool that knows them. docs/backup.md has to name it then.
- The form of a copy (`FORMAT` in `src/contents.rs`) does not change: the key is
  outside of the archive.

## Alternatives considered

- **Wait with the copies.** Rejected: a home without a copy is lost with its SD
  card.
- **An envelope of our own with ML-KEM-768 now.** Rejected: no other program could
  open a copy, and it would have to be kept for ever.
- **A passphrase (`scrypt` in the `age` format), which has no public key.**
  Rejected: the hub would have to keep the passphrase to make a copy at night.

## Sources

- <https://age-encryption.org/v1>
- <https://crates.io/crates/age>, versions 0.11.5, 0.12.1 and 0.13.0
- ADR-033
