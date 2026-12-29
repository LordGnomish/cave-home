# ADR-041 — The files of a home, and what an update promises

## Status

**Accepted** — 2026-12-24, autopilot, pending founder ratification.

Created: 2026-12-24
Amends: ADR-023, where it names SQLite for the state of automations: what the
hub keeps is in files of its own
Superseded by: —

## Context

Since December `cave-home run` writes files into its data folder,
`/var/lib/cave-home` in the package. Names and rooms, paired bridges and the
key of a Zigbee network are in them and nowhere else. No record says which
files there are, or what a later program does with those of an earlier one.

Two sentences of the Charter could be read as an answer: "always latest" (§7)
and "We don't ship retrofitted backcompat shims" (§8). Both are about what a
home is built from: upstreams, kernels, hardware, radios. A household can buy a
newer stick. It cannot get a newer version of its own rooms.

There is one release, v0.1.0 of 2026-05-22, and it has no files attached. Every
state of main is built as a package and kept for thirty days. So nobody has a
home yet that was written by a release, and what is decided now costs nothing.

### What the program writes

All of it is in the data folder, for its owner only. A file is written under
another name first, brought to the disk and then given its name (the history
adds records with a checksum instead). One program at a time has the folder
(`hub/src/folder.rs`).

| File | What is in it | Version | A program that finds a newer one | One that finds it damaged |
|---|---|---|---|---|
| `names-and-rooms.json` | rooms, devices, entities and the names a person gave them | 2, reads 1 | the start ends, the file stays | the same |
| `what-devices-can-do.json` | what each device has said that it can do | 1 | as if there was none: they say it again | the same |
| `announced-devices.json` | at which topic each device has introduced itself | 1 | the file stays, and each one that introduces itself first is the right one | learned anew in the same way |
| `portal-sign-in.txt`, `device-sign-in.txt` | the two passwords, for a person to read | text, none | — | the start ends; one that is there is never written over |
| `device-sign-ins.json` | which devices have a sign-in of their own, with the SHA-256 of each password | 1 | the start ends, the file stays | the same |
| `portal-sessions.json` | which browsers are signed in | 1 | everybody signs in once more | the same |
| `configuration.last-good.yaml`, `automations.last-good.yaml` | the two files of the household as they were last in order (ADR-045) | text, none | — | — |
| `added-devices.yaml` | the devices that somebody has added on the page, with the sections of `configuration.yaml` (ADR-045) | text, none | — | the home starts without these devices, the file stays, and nothing is added to it |
| `helpers.json` | what the helpers are worth, scenes of `scene.create` | 1 | the helpers do not start, the file stays | put aside, and they begin anew |
| `alarms.json` | whether the house is armed, and how many wrong codes there were | 1 | there is no alarm, the file stays, and a sentence says so | put aside, and the alarm is `unknown` |
| `history/` | what has happened | 2, reads 1 | nothing is changed, the history does not run | that file is put aside, the others count |
| `hue-bridge.json`, and `hue-bridge-….json` for each further one | the key and the certificate of a bridge | 1 | the bridge does not start: a sentence says to update | the bridge is paired again |
| `free-at-home.json`; `somfy.json` | the certificate of the access point; that of the Somfy box, and which motor has which name | none | — | that part does not start: a sentence says why |
| `zigbee-network.json`, `zigbee-devices.json` | the key of the network and who is in it | 1 | Zigbee does not start, the files stay | the same |
| `found-devices.json`, `ignored-devices.json` | what was found, and what is of no interest | 1 | put aside, and it begins anew | the same |
| `opensprinkler.json` | how long a station of the garden runs | 1 | ten minutes again for each | the same |
| `weather-station.txt` | the path at which a weather station leaves what it measures, for a person to read | text, none | — | that part does not start: a sentence says why |
| `energy.json`, `solar-forecast.json` | where the counters stood at midnight | none | — | the day begins anew |
| `calendars-kept/` | the last answer of each calendar | none | — | as if there was none |
| `calendars/` | the calendars that the home keeps itself, a file for each | that of the standard, `VERSION:2.0` of RFC 5545, which every calendar program reads | what the home does not know stays in the file | the calendar is not available and the file stays: nothing is added to it |
| `lists/` | what to buy, what to do: a file for each list | 1 | the list is not available, the file stays, and a sentence says so | the same |
| `notifications-accounts.json`, `notifications-sign-in.txt` | who signs in for messages; the passwords, told once | none | — | the messages do not start |
| `notifications-messages.jsonl`, `notifications-outbox-…` | messages, and what still has to go out | none | — | a line that is not understood is left out |
| `backup.json`, `backup-status.json` | written by `cave-home backup`: where copies go, and how the last one went | 1 | an error | the same |

What the household writes itself is only read: `configuration.yaml` and what it
includes, `secrets.yaml`, `automations.yaml`, `notifications.yaml`,
`notifications-secrets.yaml`.

Written by crates that the program does not start yet: `messages` of the broker
(#65), `matter-home.json`, `weather-kept.json`, and three files of the heat
pump.

## Decision

1. **The data of a household is no shim.** §7 and §8 of the Charter are about
   what a home is built from. They are no reason to drop what a home has
   written.
2. **From the first release with a package on, every later program reads every
   form that a release has written**, without a question and without a step for
   a person. It may write the newer form as soon as something changes.
3. **Until that release a form may change without a way over.** The pull
   request says so when a home that runs a package of main has to begin
   something anew. A form that no release has written need not be read any
   more.
4. **A program leaves a newer file as it is.** It does not write into it and
   says in a sentence that the file is from a newer version. The part does not
   run; for names and rooms the home does not start, because every rule goes by
   the ids in them. Only what comes back by itself or with one sign-in may
   begin anew.
5. **What a person has entered is never thrown away.** A damaged file is left
   where it is or put aside under another name, and the log says what that
   means for the home.
6. **Every file that is read again has a version number.** A version that adds
   a field counts up, because a program that does not know the field would lose
   it with the next write. A file gets the lowest number that is enough for
   what is in it.
7. **A file of each released form is in the tests** and is read by the program
   of today, as `crates/cave-home-history/tests/store-version-1` does with
   version 1 of the history.
8. **An older program on a newer home is not promised.** Whoever wants to go
   back puts the copy from before the update back (docs/backup.md).

## What was considered

- **No promise before version 1.0.** A household does not know what 0.x means.
  It has given its lamps names.
- **One database for everything**, SQLite, as ADR-023 has it for automations.
  What is kept is small, but for the history, which has a form of its own. With
  a file for each part, one that is damaged costs that part and not the home,
  and a person can read what is in it.
- **The files of Home Assistant (`.storage`).** They are that project's inner
  form, and it changes them as it needs.
- **A command that converts a home.** Somebody would have to know that there is
  one, at the moment the home does not start.

## Consequences

- A form costs a reader and a test for as long as there is a cave-home. That is
  a reason to change one seldom, and to look at all of them once more before
  the first release with a package.
- Before that release, as work: a version number for `free-at-home.json`,
  `somfy.json`, `energy.json`, `solar-forecast.json`, `calendars-kept/` and the
  files of the messages, or a sentence in this table why one needs none;
  `opensprinkler.json` is put aside like the others when it is newer or
  damaged; a file of each form goes into the tests.
- `backup.json` gets version 2 with #162. The table changes with it, and with
  every pull request that starts one of the crates named above.
- The founder says from which release on the promise counts. This record says:
  the first one with a package.
