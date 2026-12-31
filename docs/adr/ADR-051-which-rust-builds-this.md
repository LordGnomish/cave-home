# ADR-051 — Which Rust builds this program: the newest stable one

## Status

**Accepted** — 2026-12-31, by the architect, from the rule that the Charter has.

Created: 2026-12-31
Amends: ADR-039 and ADR-044, which wait for a higher number in `Cargo.toml`
Superseded by: —

## Context

Charter §7 says that the Rust toolchain follows `stable` and no fixed version.
`rust-toolchain.toml`, the checks and the release do that. `Cargo.toml` said
something else beside it: `rust-version = "1.85"`, so everybody could think that
a Rust of February 2025 builds this program.

- **Nobody has ever tried it, and it was not true any more.** The library for
  SQLite (`rusqlite` 0.44) asks for Rust 1.89, and the one that locks the copies
  of a home (`age` 0.13) for 1.87.
- **The number stood in 121 files.** 91 were a `Cargo.toml`, 30 the record of a
  part. Two of them said 1.87.
- **It has kept libraries back,** among them the one that makes certificates
  (`rcgen`) and two for the encryption of Matter (`aes`, `ccm`).

Beside that there were parts that nobody builds in the checks, because they are
behind a switch that the program does not set: gRPC, PostgreSQL and MySQL in
`cave-home-kine-rs`, the connection to a container runtime in
`cave-home-kubelet-rs`, TLS in `cave-home-apiserver-rs`.

## Decision

1. The program is built and tested with the newest stable Rust, and with no
   other one. When a new one breaks something, the code is repaired and the Rust
   is not held back.
2. No `Cargo.toml` has a `rust-version`, and no record of a part names one.
3. Every part behind a switch is built and tested in the checks as well.
4. A library that stays behind only because of the old number is raised in a step
   of its own.

## Consequences

- Whoever takes an older Rust gets an error from some library. Nobody promises
  that it works, and now nobody says so either.
- A household that installs the package needs no Rust at all.
- The first line of the table in ADR-044 is done, and so is the condition of
  ADR-039. The new kind of key for a copy waits for nothing any more.
- Clippy still looks with the eyes of 1.85 (`clippy.toml`), so that this step
  changes no code. With the eyes of today it has 581 things more to say.

## Alternatives considered

- **Say 1.89, and try it in every pull request.** Rejected: one more run over
  about a hundred crates for somebody whom we do not know, and the next library
  raises the number again.
- **Write the number of today's stable into `Cargo.toml`.** Rejected: it would be
  old six weeks later, and somebody would have to raise it every time.
