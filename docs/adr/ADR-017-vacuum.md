# ADR-017 — Robot vacuum (Valetudo port)

## Status

**Accepted** — 2026-05-15, founder wholesale approval (Charter v6
expansion).

**Corrected** — 2026-12-23, autopilot: Valetudo is Apache-2.0 and not MIT
(`LICENSE` of `Hypfer/Valetudo`), and what cave-home has of it is a
behavioural reimplementation and not a line-by-line port. The decision
is the same.

**Note** — 2026-12-24, autopilot, pending founder ratification. The
correction above says that the decision is the same. That is so for what is
taken over, and not for the way: in May this record had "line-by-line", and
since #115 it has "behavioural reimplementation". That is a change of substance,
and it waits for the founder together with ADR-047.

What is built (#98, #115, #134) speaks with robots that run Valetudo 2026.12.0,
over HTTP or MQTT, and is a part of `cave-home run`. The integration
`xiaomi_miio` is not there: a robot without Valetudo has no way into the home yet.

## Context

Xiaomi / Roborock / Dreame / Viomi robot vacuums ship with
proprietary, cloud-locked stacks by default. **Valetudo** is the
OSS firmware-replacement that lets these vacuums run locally
with no vendor cloud — exactly the Charter §9 privacy posture.

## Decision

`cave-home-vacuum` — an adapter for Valetudo's REST/MQTT control
surface (Apache-2.0), and the `vacuum` domain as HA has it.

- Valetudo upstream (`Hypfer/Valetudo`) — Apache-2.0, behavioural
  reimplementation.
- HA `xiaomi_miio` / vacuum-domain integrations — Apache-2.0,
  behavioural reimplementation.

Port method: **behavioural reimplementation** (all permissive).

cave-home does *not* attempt to re-flash vacuum firmware itself
— that remains a user-side operation. The crate talks to a
Valetudo-flashed vacuum over local network.

## Consequences

### Accepted gains
- Cloud-free vacuum operation matches Charter §9.
- Map + room-aware cleaning integrates with the automation
  engine (clean kitchen after dinner; skip baby room during
  nap).

### Accepted costs
- Vacuum must already be Valetudo-flashed; cave-home does not
  handle the rooting process.
- Hardware support is whatever Valetudo supports upstream.

### Charter §6.3 / ADR-007 compliance
UI says "Süpürgeyi salona gönder", "Mutfak temizle", "Şarja
dön" — never "Valetudo REST endpoint", "Xiaomi miio token".

## Alternatives considered

- (a) Direct Xiaomi cloud integration. Rejected — violates §9.
- (b) Defer vacuum until Matter Robot Vacuum is mature.
  Deferred separately; ADR-017 ships the Valetudo path now.

## Notes

[ASSUMPTION: Valetudo's "private cloud" posture is a stable
upstream design; if Valetudo upstream pivots, this ADR is
amended.]
