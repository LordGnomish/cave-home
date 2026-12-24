# ADR-043 — The Debian package: which systems it is for, and how a home is updated

## Status

**Accepted** — 2026-12-24, autopilot, pending founder ratification.

Created: 2026-12-24
Amends: ADR-005, by one more way to install a home. Charter §6.2 and ADR-003
stand as they are
Superseded by: —

## Context

A household installs cave-home as one file, a Debian package for arm64 or amd64
(#61, #82, #131). It brings the program, a systemd unit, a user of its own
(`cave-home`) and the settings file `/etc/default/cave-home`. The home is in
`/var/lib/cave-home`. ADR-005 has an image for the empty card as the usual way
to a home, then a command and the Portal, and no package.

ADR-003 has the floor: Linux 7.1, 64 bits, ARM from the Raspberry Pi 5 on, a
current system such as Debian 14 or newer, and CI on Linux 7.1 or newer only.
Charter §6.2 makes it a golden rule. The package was made for what a household
can install today: it is linked against the C library of Debian 12
(`packaging/build.sh:25-27`), it is tried in containers of Debian 12 and 13,
and docs/install.md asks for "a Raspberry Pi 4 or 5". #61 said openly that this
is not what ADR-003 asks for.

Looked up on 2026-12-24, in the package lists of the distributions and in the
list of what GitHub's machines have:

| System | Linux | C library | systemd |
|---|---|---|---|
| Debian 12 | 6.1 | 2.36 | 252 |
| Debian 13, the released one | 6.12 (7.3 from its backports) | 2.41 | 257 |
| Debian 14, not released yet | 7.3 | 2.44 | 262 |
| Raspberry Pi OS (Debian 13), for a Raspberry Pi 4 and 5 alike | 6.18 | 2.41 | 257 |
| GitHub's machines for the checks (`ubuntu-latest`, `ubuntu-24.04`) | 7.0 | | |

So no released Debian and no Raspberry Pi OS meets the floor today, also not on
a Raspberry Pi 5, and neither does a machine on which the checks run. The
package was tried on arm64 and amd64 machines in CI. Nobody has tried it on a
Raspberry Pi yet.

## Decision

1. **The floor of ADR-003 is the floor of the package.** Supported is Linux 7.1
   or newer, 64 bits, on Debian 14 or newer or another system of ADR-003 that
   takes a Debian package, from the class of a Raspberry Pi 5 on. Supported
   means that it is tried there, and that a fault there is one of cave-home.
2. **Below the floor it may start, without a promise.** With the systems of
   Debian 12 and 13 it does: the trial has shown it, in containers. On a
   Raspberry Pi 4 nothing in the package keeps it from starting. That is not
   support: no line of the program is written for such a system, no part is
   left out or built twice for it, and a fault that is only there is not worked
   on. The first part that needs more ends it, without another record.
3. **The page for households says both**, in this order: what is supported, and
   what may work without a promise. The program says once at its start, in one
   line of the log, when Linux is older than 7.1.
4. **The trial and the checks move to the floor.** The package is tried on
   Debian 14 with Linux 7.1 or newer, and that trial decides. Debian 12 and 13
   are no longer what a change is measured by.
5. **One package, installed and updated with the same command**: `apt install`
   with the newer file. The home stops, starts again and reads its files
   (ADR-041). A removal keeps the home, a purge deletes it. The settings file
   is never replaced and never asked about.
6. **The home does not update itself** and does not ask anybody whether there
   is a newer version. An apt repository of our own, with which updates would
   come like those of the system, needs a key that somebody keeps for years.
   That is a decision for the first release and not of this record.
7. **Every version is higher than the one before.** A release has the number of
   the program (`v0.2.0`); a state of main has the time and the commit
   (`0.0.0+20261223133634.a8adfbd`). There is no promise for going back to an
   older one: whoever wants to does it with the copy from before (ADR-041,
   decision 8).

## What has to change

A list for whoever does it. The lines are those of main at `0d40697f6`.

| Place | Today | Then |
|---|---|---|
| `docs/install.md:12-19` and step 2 of "Prepare the card" | Raspberry Pi 4 or 5, Raspberry Pi OS | a Raspberry Pi 5 or a small PC, Debian 14; one sentence about what may work without a promise |
| `docs/install.md`, "On a small PC" | Debian 12 or 13 | Debian 14 |
| `README.md:49` | "On Debian, Ubuntu or Raspberry Pi OS" | the floor |
| `packaging/trial/run.sh:19`, `.github/workflows/release.yml:89, 94` | containers of Debian 12 and 13 on Linux 7.0 | Debian 14 in a virtual machine with Linux 7.1 or newer |
| `packaging/trial/limits.sh:93` | an exception for Debian 12 | none |
| `packaging/build.sh:25-27, 116`, `packaging/README.md` | "The oldest glibc among the systems the package is for", systemd 252 | another reason: a low number costs nothing. Both go up as soon as a part needs more |
| `.github/workflows/ci.yml:22, 32, 48, 60`, `release.yml:41, 114` | `ubuntu-latest` | at least one job that runs the tests on Linux 7.1 or newer |
| `crates/cave-home-binary/src/options.rs:90-102` | a path for systemd before 254, which only Debian 12 has | goes |
| the start of the program | says nothing about Linux | decision 3 |

## What was considered

- **A lower floor: Debian 12 and a Raspberry Pi 4.** ADR-003 has looked at it.
  Cameras, voice and the inner parts of the broker are to be built on what is
  new, and each older system would be a second way through them.
- **A package that refuses to be installed below the floor.** Today that is
  every released Debian and every Raspberry Pi OS. Nobody could try the home,
  and the first faults would be found by the first households.
- **The image of ADR-005 first**, with a kernel of its own. It would bring a
  Raspberry Pi 5 above the floor without the household knowing about kernels,
  and it stays the better way for whoever begins with an empty card. It is more
  work than a package, needs somebody who keeps its kernel up to date, and does
  not help whoever has Debian on a small PC already.
- **musl instead of glibc.** Compared in #61: the same size and the same speed.
  glibc finds devices by names such as `lamp.local`, and the system keeps it up
  to date.

## Consequences

- Until the trial has moved, what is tried is not supported, and what is
  supported is not tried. The list above begins there.
- Until Debian 14 is released there is no finished system that this package
  supports. Whoever installs it before then has a home without a promise, and
  docs/install.md has to say that in its first lines.
- Which system with Linux 7.1 somebody can put onto a Raspberry Pi 5 has to be
  tried before docs/install.md can name it. The first release with a package
  needs a trial on that board, by a person and with a real card.
- "Update / rollback model (atomic + snapshot-aware)" stands in ROADMAP.md
  under the number ADR-034, which another record has. It is still to come: this
  one says only what `apt` does.
