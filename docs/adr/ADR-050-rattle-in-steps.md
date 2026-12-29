# ADR-050 — Decisions are proved in Rattle, one after the other

## Status

**Accepted as a direction** — 2026-12-28, by the founder: the runtime and the
home project shall go over to Rattle as well, and the code may be refactored on
the way.
**Proposed** — the steps below, by the autopilot, until the founder ratifies
them.

Created: 2026-12-28
Amends: Charter §1 and §5 ("single unified Rust binary") once step 6 is
reached, and not before. The Charter is not changed by this record
Superseded by: —

## Context

[Rattle](https://github.com/anthropics/rattle) looks like Rust. A function says
what it needs and what it promises, and the compiler proves that it keeps the
promise. That is worth something in a home: a mistake in a few hundred lines
decides whether a door stays shut or an alarm is heard.

What it is on 2026-12-28, read at its only commit `3237c149`:

| | What upstream says | What it means here |
|---|---|---|
| State | "Research preview. Not maintained and not accepting contributions." "Please do not use either for production use cases." | Nothing that it has built is shipped to a home |
| Computers | "We currently only support x86-64 Linux with no glibc." | It does not run on a Raspberry Pi, and half of what we ship is for ARM64 |
| Libraries | No package registry, procedural macros or build scripts. Its own library has files, sockets and threads, but no TLS, HTTP or JSON | `tokio`, `rustls`, `hyper` and `serde` have no counterpart |
| Foreign code | "Calls to C take their declared contract as an axiom" | Linking the two worlds would take away what the proof is for |
| Ordinary Rust | It has a dialect that takes `.rs` files almost as they are | What has no third-party library should go over without being written again. Nobody has tried it yet |

And what cave-home is, counted on main at `cfd766f0`, source files below `src`
without their tests:

| | Crates | Lines |
|---|---|---|
| all | 87 | 371,337 |
| no third-party library, also not through another crate of ours | 32 | 46,217 |

So the whole program cannot go over today, and a rewrite of 371,000 lines would
leave the homes on a Raspberry Pi without anything. But what a home *decides*
can go over, if it is first separated from what a home *says and hears*.

## Decision

1. **A core that decides, a shell that talks.** What decides about a door, an
   alarm, a sign-in or the data of a home moves into small crates without
   third-party libraries, clocks, files or sockets. They are given the time and
   the facts, and they give back what to do. That is the refactoring, and it is
   good for the Rust code also without any proof.
2. **What is proved is written once.** A decision that goes over is a `.rt`
   file with its contract. The Rust that is built for every computer is made
   from that file by a script that leaves the contracts out and changes nothing
   else, and CI compares the two. So there are no two versions that can differ,
   and no foreign call. Every proved function is `#[total]`, and a promise that
   holds only under a condition does not become Rust.
3. **Compiling, testing and proving are three things.** The lane
   (`.github/workflows/rattle-lane.yml`) compiles the crates of
   `scripts/rattle-lane.txt` with Rattle and runs their tests, on every pull
   request. Green means that those crates compile with Rattle and that the
   tests of `scripts/rattle-lane.tests` pass there, the same as with stable
   Rust. The lane proves nothing. A proof is a check of its own, on x86-64.
   What the contract does not say is not claimed. No page says that cave-home
   is "verified"; it may say which sentence is proved.
4. **What a contract may say.** Contracts say what must never happen, or that
   the code follows a rule about which such sentences are proved. Each has a
   planted mistake that the prover refuses. There is no `requires` on a
   function that others can call.
5. **A release needs two green jobs on the same commit.** The lane, and the
   job `cargo test` of `ci.yml`. A pull request is checked on its merge with
   main. If either result is missing, the release is red. The digest of Rust
   covers the host `rustc` and what `sha256_of_rust` reads: that program, the
   libraries it loads, and the host standard library. It does not cover cargo,
   zig, or the standard library of the other target.
6. **The rest goes over when Rattle can carry it.** All of these have to be
   true: it runs on ARM64 Linux; upstream no longer says that it is not for
   production; there is TLS that others have looked at; and a program of ours
   has run in it for a month beside the Rust one with the same answers. Until
   then the shell stays Rust. The autopilot looks at this with every release of
   Rattle, and once a month.
7. **A move changes nothing that somebody notices.** Tests that are there stay
   and pass. Code is moved in one commit and changed in another. Pull requests
   that are open land first, so nobody has to join them with a move.

## The order

The first core and the ones after it stand in the pull requests that bring them,
each with what it gives: which sentences are proved, how many lines have moved,
and how many went because they existed twice.

## Alternatives

- **All of it now.** See above: no Raspberry Pi, no TLS, no HTTP, and months in
  which nothing new reaches a home.
- **A repository beside this one.** There is one already:
  [cave-smart-home](https://github.com/LordGnomish/cave-smart-home) is a
  research project in Rattle with made-up devices. It learns what the language
  can do. This record is about the program that runs in a home. Neither takes
  code from the other.
- **Rattle as a library in the Rust program.** It would work on x86-64 only,
  and the call between the two is the part that nobody proves.
- **Only more tests.** They stay. A test shows that a limit holds for the cases
  that somebody thought of; a contract says it for all.

## Consequences

- A person who writes for cave-home needs Rattle only for the cores. Without
  it everything still builds, since the Rust is in the repository.
- CI has one more job, on x86-64 only. If the compiler has a mistake, a proof
  may say too much. The tests of the Rust code are there for that as well.
  The lane shows that the crates of its list compile with Rattle and that
  their tests pass. It proves nothing.
- The compiler comes from release v0.2.0 of rattle-tools/rattle-toolchain.
  The one that was built from the sources on 28 December has the same
  checksum, so nobody waits four hours for it any more.
  `.github/workflows/rattle-toolchain.yml` is only started by hand, for a new
  commit of Rattle. If upstream moves, the commit is changed in one place.
- If the script in point 2 turns out not to be enough, the core is written
  twice, and a test gives both the same questions. This record is then amended.
