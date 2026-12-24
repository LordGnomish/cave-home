# ADR-044 — Copies of a home: one locked file, and a key on paper

## Status

**Accepted** — 2026-12-24, autopilot, pending founder ratification.

Created: 2026-12-24
Amends: —
Superseded by: —

## Context

The home is on one small disk, often an SD card, and such cards break. Charter
§3 has "Backup / restore. Config snapshots + history-database snapshots" as
part of the scope and says nothing else about it. How a copy looks, who can
open it and how many are kept was decided in #84 (`cave-home-backup`,
docs/backup.md) and stands in no record.

It is hard to take back. A copy that is made today shall be opened by a program
that is written in ten years, with a key that was written on paper today.

## Decision

1. **A copy is the whole home in one file**: everything in the data folder, the
   history, the sign-ins and the paired devices too. Left out are the program,
   what can be made again, unfinished files, and what is about this disk only.
   `/etc/default/cave-home` is outside of the folder and not in it.
2. **A public form that opens without cave-home.** It is a `tar` archive in the
   `age` format (<https://age-encryption.org/v1>). At the beginning it says of
   which form and version it is and when it was made, then comes `home/`, and
   at the end `contents.json` with every file, its size and its SHA-256. The
   tools `age` and `tar` open it on any computer. The form of the archive has a
   number of its own, today 1 (`crates/cave-home-backup/src/contents.rs`).
3. **Every copy is locked.** The keys of the house are in it. The hub keeps
   only the half of the key that locks, so it can make a copy at night without
   anybody. The half that opens is shown once, for paper.
4. **The target for the key is that of ADR-033, ML-KEM-768**, here together
   with X25519, as the `age` format has it. Today it is X25519 alone. ADR-039
   (#162) says why, and when that changes. What is still missing is below.
5. **A copy counts only after it was read again in full and found whole.** Then
   it gets its name. Whatever goes wrong before leaves the older copies as they
   are.
6. **How many are kept**: all of two days, and the last one of each of seven
   days, four weeks and twelve months.
7. **Bringing back is all or nothing.** The new home is put together and
   checked next to its place, and the two change places in one step. A home
   that is there is kept aside. A copy from a newer program is refused, one
   from an older program is read: for what is in it the promise of ADR-041
   holds.
8. **By itself, every night**, at a minute between 3:10 and 4:50, once somebody
   has said where the copies go. The home that runs makes them, as the user it
   runs as, with the same function as the command. A copy that something else has
   made since 3:10 is that of this night.
9. **To a folder**: a USB stick, or a disk of another computer that is mounted.
   Never to a service that the project has chosen. The unit of the package opens
   `/media`, `/mnt` and `/run/media` for that, where a system puts disks, and no
   other folder. The command, which is root's, gives a folder of root on such a
   disk to the home, asks the home that runs whether it can write there, and says
   what to do if it cannot.
10. **A home without copies says so, and not on its first evening.** Whoever sets
    a home up has a lamp to add. When a night has gone by without a place for the
    copies, it is a problem like any other. Since when that is so stands in a file,
    so that no start begins to count anew, and a clock that is put right is no
    night.
11. **What is wrong stands on the page**, at the end, in the language of its
    reader, with what to do, and in `binary_sensor.backup_problem` for rules. A
    message to a phone takes a rule, as everything that the home writes to
    somebody: docs/backup.md has one for nine in the morning.

### What is missing for the key of ADR-033

| What | Today | Needed |
|---|---|---|
| the lowest Rust of the workspace (`rust-version` in `Cargo.toml`) | 1.85 | 1.87, which `age` 0.13 asks for |
| the crate `age` | 0.11 | 0.13 or newer. 0.12 cannot be in one program with the `ml-kem` 0.3 of `cave-home-orchestration` |
| a new key (`cave-home backup new-key`) | X25519 | ML-KEM-768 and X25519 |
| opening | one kind of key | both, because the older copies stay as they are |
| docs/backup.md | any version of the tool `age` | the first version that knows the new keys |

The first line is the one that decides. 1.85 is the first Rust with the edition
2024 that the workspace uses. The program itself is built with the newest
stable one (Charter §7, `rust-toolchain.toml`), so the number counts only for
whoever builds with an older Rust. It is one line for the whole workspace, and
a question for the founder.

## What was considered

- **A picture of the whole card.** Everything is in it, also the system. It has
  the size of the card, the home has to stand still for it, and it is of no use
  on another kind of computer.
- **The archive without a lock**, as docs/install.md makes it by hand with
  `tar`. It is easy to open. The stick in a drawer then has the sign-ins of the
  house in it.
- **A passphrase.** The hub would have to keep it to make a copy at night.
- **Snapshots of the file system.** They are quick and take little room, and
  they are on the card that breaks.
- **A service on the internet.** Charter §9 has no cloud in the critical path.
  A household that has its own server can mount it.
- **A timer of the system that makes the copies as root.** It could write to every
  stick. It would be a program of root that goes every night over what the home has
  written, for something that a user can do as soon as the stick is open for it.

## Consequences

- Whoever loses the paper cannot open a copy, and nobody can help. `cave-home
  backup new-key` makes another key for the copies after that.
- A stick without owners (FAT32, exFAT) that a desktop has opened belongs to the
  person at the screen, and the home cannot write there at night. The command shows
  the line for `/etc/fstab` that has the system open it for the home, and leaves it
  to the person to write it: the computer needs that file to start.
- docs/backup.md had a line for cron as long as `cave-home run` made no copies. One
  that is still there does no harm: at worst there is a copy more.
- The way by hand with `tar` leaves docs/install.md, so that a household learns
  one way. #162 points from there to docs/backup.md.
- What a part of the home writes must be a form that can be copied while the
  home runs. A part for which that is not so has to say how (`Part` in
  `cave-home-backup`).
