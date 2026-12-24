# ADR-048 — Clean-room crates: what each was written from, and who says so

## Status

**Accepted** — 2026-12-24, autopilot, pending founder ratification.

**Note** — 2026-12-24, later the same day, autopilot. The row about Zigbee names
the crate `ezsp` 1.2.3. Since #211 its release 24.0.0 (MIT) was read as well, for
the same layouts, and nothing had changed in them. Zigbee R23.2 and Base Device
Behavior 3.1 of the CSA came with it. The sources that were not opened are the
same.

Created: 2026-12-24
Amends: —
Superseded by: —

## Context

Charter §6.1 and ADR-002: for an upstream under GPL, AGPL or EPL nobody reads
the source, and "each clean-room crate's ADR carries an explicit 'implemented
from spec; source not read' declaration". ADR-036 has it for Tasmota and
ADR-013 for OpenSprinkler. ADR-010, 014, 020, 022 and 027 ask for it and do not
say that it was so, and the MQTT broker has no record at all.

A declaration is worth something only from whoever has written the code. The
autopilot can say it for what it has written since 2026-11-10. For what is
older it can only repeat what the crates say about themselves.

## Declarations

Looked up in the texts of the pull requests on 2026-12-24.

| What | Implemented from | Source not opened | Where it is said |
|---|---|---|---|
| **MQTT** (`cave-home-mqtt`): what the broker says and does, since #17 | the OASIS standards MQTT 3.1.1 and 5.0, RFC 6455; for the names of what somebody can set, the manual page of `mosquitto.conf` (#65) | Mosquitto (EPL-2.0) and any other broker | #17, #19, #25, #30, #32, #34, #38, #41, #51, #53, #65. #26, #27, #29 and #100 name the standards and no other source |
| **Tasmota** (`cave-home-tasmota`), all of it | the public documentation for users, MQTT, RFC 8259, RFC 9542 | the firmware (GPL-3.0), its repository, HATasmota | ADR-036, #40, #43, #49. For #49 the integration `tasmota` of Home Assistant (Apache-2.0) was read, because it brings the devices into the home; it changed this crate too, so the sentence of ADR-036 that leaves the integration out holds for #40 and #43 |
| **Zigbee** (`cave-home-zigbee`): the network that runs, and what is on it | Zigbee R23, ZCL 8 and Base Device Behavior 3.0.1 of the CSA; the references of Silicon Labs for its sticks; the crate `ezsp` 1.2.3 (MIT), read and not copied | Zigbee2MQTT, zigbee-herdsman and its converters, zigpy, bellows | #59, `parity.manifest.toml`; #96 and #123 go on with it and name no other source |
| **OpenDTU** (the module `home` of `cave-home-solar-hoymiles`) | the documentation of its web and MQTT interface | OpenDTU and AhoyDTU | #79 |
| **OpenSprinkler** (the module `opensprinkler` of `cave-home-water`) | the documentation of its interface, page by page in `SOURCES.md` | the firmware and the app (GPL-3.0), and integrations by others | ADR-013, #124 |
| **WLED** (`cave-home-lighting-wled`: the modules `home`, `message`, `change` and `white`) | the documentation for users, page by page in `SOURCES.md`; Home Assistant (Apache-2.0) and the library `python-wled` (MIT); in the tests also what strips have said, as Home Assistant has recorded it (#202) | the firmware (EUPL-1.2 since 0.15.0-b7), its repository, its issues and its web page | #55, `SOURCES.md` |
| **OpenGarage** (the module `garage` of `cave-home-cover`) | the public documentation of its interface, version 1.2.7; the integration `opengarage` of Home Assistant (Apache-2.0) and the library `open-garage` 0.2.0 (MIT) | the firmware (GPL) | #125 |
| **Calendars** (the modules `feed` and `home` of `cave-home-calendar`) | RFC 5545, 7986 and 9110; Home Assistant, `ical` (Apache-2.0) and `python-dateutil` | Radicale (GPL-3.0) | #105 |

## From before 10 November 2026

These crates were written between May and July. Each of them says in its
manifest that the source of its upstream was not read. **Nobody has confirmed
that in a record**, and the autopilot cannot.

| Crate | Upstream |
|---|---|
| `cave-home-mqtt`: the packets, the rules of the broker and the listeners as they were in June | Mosquitto |
| `cave-home-zigbee`: frames, clusters and the older coordinator | Zigbee2MQTT and what belongs to it |
| `cave-home-solar-hoymiles`: what an inverter says over the radio | OpenDTU, AhoyDTU |
| `cave-home-lighting-wled`: the model of a strip, its commands and the names of the effects | WLED |
| `cave-home-audio-snapcast` | Snapcast |
| `cave-home-dns-adguard` | AdGuard Home |
| `cave-home-hue-bridge-emu` | diyHue |
| `cave-home-calendar`: the first engine, which a running home does not use | Radicale |

The autopilot has changed them since then only to please the linter, to remove
dependencies that nothing uses, and in the parts named further above.

## Decision

1. **The declarations above count as those that Charter §6.1 asks for.**
2. **A pull request that changes a clean-room crate says in its text what was
   read**, and that the source of the upstream was not. Without that sentence
   it is not merged. A new crate of this kind gets its row here or a record of
   its own.
3. **Whoever has read the source of such an upstream says so** and works on
   something else, as CONTRIBUTING.md has it. That holds for reviewers too.
4. **The documentation of a project is what it publishes for the people who use
   it or connect to it**: its pages and its manuals, read as pages. No file of
   the repository is opened to get at them. Nothing is copied from them but
   names, numbers and the form of messages.
5. **For the older crates the founder is asked.** Either whoever wrote them
   confirms it, and the table gets a name and a date. Or nobody can, and the
   founder says whether a crate stays as it is or is written anew from the
   documents. A home runs two of them today: the broker and Zigbee.

## What was considered

- **A record for each crate**, as ADR-036 is one. For crates that nobody uses
  yet that would be six records with one sentence each.
- **Declaring the older crates as well, by what their manifests say.** It would
  be a statement about somebody else's work.
- **Comparing the older code with the sources** to see whether anything is
  alike. Whoever does that has read the source.

## Consequences

- ADR-036 is not changed. When its note about HATasmota comes (the work that
  follows Tasmota's releases of December), both say the same.
- docs/upstream/REFERENCES.md names licences for some of these upstreams that
  are not those of the projects: OpenDTU, AhoyDTU, diyHue and knxd are among
  them. It has to be corrected, and it changes nothing about the rule: until it
  is certain that a source may be read, it is not read.
- The question of what counts as public documentation has two cases that the
  founder may see otherwise: the pages about OpenSprinkler's interface are made
  from files in the repository of the firmware, and the manual of
  `mosquitto.conf` belongs to Mosquitto. Both were read as published pages.
