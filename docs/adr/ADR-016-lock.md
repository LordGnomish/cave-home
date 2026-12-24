# ADR-016 — Smart-lock integration

## Status

**Accepted** — 2026-05-15, founder wholesale approval (Charter v6
expansion).

**Note** — 2026-12-24, autopilot, pending founder ratification. What is
built is not in every point what the sentences below say. They stay as they
are; on main (`0d40697f6`) it is this:

- `cave-home-lock` has the states of a lock, its orders and the words for them.
  It has no way to a device. Nuki is on its way in #104 and #149, SwitchBot is
  not there.
- A lock comes into the home with the part for its protocol: ESPHome, and the
  door opener of free@home, both in `cave-home run`. MQTT discovery and Matter
  know locks as well, and the program does not start them yet.
- The record asks for tests against what real locks have said. The tests on main
  use devices that were written for them. Recordings of real locks come with
  #166.
- `pynuki`, the library behind the integration `nuki` of Home Assistant, is
  GPL-3.0. It is not read. What is written for Nuki stands on the maker's
  documentation and on Home Assistant itself.

**Note** — 2026-12-24, later the same day, autopilot, pending founder
ratification. Three points of the note above are over; on main (`3bb7b6985`, and
#119) it is this:

- Nuki (#104, #149), MQTT discovery (#110), Matter (#119) and the locks of Zigbee
  (#145) are in `cave-home run`.
- Two Matter locks (#166, an Aqara U200 and a Secuyou) and five with Zigbee (#145)
  are tried with what real ones have said about themselves. Their answers to an
  order were not recorded and are those of a device written for the tests. For
  Nuki (#104) there is what people have shown in its forum, answers as well.
- For locks with ESPHome, door openers of free@home and locks that introduce
  themselves over MQTT no recording was found under a licence that fits. A new
  one comes into the home when somebody writes `locks: true`; one that the home
  has from before stays until somebody writes `locks: false`. `[[unrecorded]]` in
  the manifests says what was looked at.

## Context

Front-door / interior smart locks (Nuki, SwitchBot Lock, August,
Yale, Aqara, ESPHome-flashed custom locks) are core Charter §2
persona-1 / 2 surface — "did the front door lock when I left?",
"let the cleaner in remotely". HA's `lock` entity domain already
abstracts these.

UniFi Access (Charter §3.1 / ADR-009) covers commercial / multi-
door installations; ADR-016 is about the residential lock
surface where UniFi Access is overkill.

## Decision

`cave-home-lock` — line-by-line port of the HA lock-domain
integrations:

- **Nuki** HA integration + Nuki Smart Lock REST API —
  Apache-2.0 / public API
- **SwitchBot** HA integration + SwitchBot Lock API — Apache-2.0
- **ESPHome** lock components — MIT (covered transitively by
  ESPHome adapter; `cave-home-lock` adds the lock-domain entity
  bindings)
- Zigbee / Z-Wave / Matter locks → handled via existing protocol
  pillars; this crate adds the lock-domain entity abstractions.

Port method: **line-by-line** (all permissive).

## Consequences

### Accepted gains
- All common residential lock vendors covered in one crate.
- Automations like "auto-lock at 22:00" or "unlock when family
  member arrives" compose cleanly with `cave-home-zigbee` /
  presence detection.

### Accepted costs
- Lock state is **safety-critical**; clean-room test fixtures
  are non-negotiable (Charter §6 golden rule). PRs that ship
  without integration tests against captured-trace fixtures
  are rejected.
- Vendor-cloud-dependent locks (Nuki Web, SwitchBot Cloud) mean
  some users will trade-off privacy for convenience; cave-home
  surfaces the trade-off in UI, does not silently route through
  the cloud.

### Charter §6.3 / ADR-007 compliance
UI says "Ön kapı kilitle", "Misafir için aç", "Çocuk eve geldi mi?" —
never "Nuki Web API token", "SwitchBot bot UUID".

## Alternatives considered

- (a) Defer locks to UniFi Access only. Rejected — UniFi Access
  is commercial-tier; residential locks need a separate path.
- (b) Single-vendor focus. Rejected — vendor lock-in is exactly
  what cave-home avoids.

## Notes

[ASSUMPTION: Nuki / SwitchBot public REST APIs are stable enough
to track upstream. If a vendor breaks API compatibility, the
crate tracks the breakage per Charter §7 always-latest mandate.]
