# ADR-049 — The keys of a Z-Wave network, and which device gets one

## Status

**Accepted** — 2026-12-24, autopilot, pending founder ratification.

Created: 2026-12-24
Amends: ADR-016, by what a Z-Wave lock needs; ADR-041, by two files
Superseded by: —

## Context

A Z-Wave network has four keys. Three belong to Security 2: "Access Control"
for locks and garage doors, "Authenticated" for everything of which somebody has
compared the number on the label, and "Unauthenticated" for the rest. The fourth
belongs to Security 0, which is all that many locks from before 2017 know.

node-zwave-js expects the four keys as text in its settings. It grants a device
whatever a person ticks, and a device that got no key is in the network without
one. ADR-007 says that no family sees a key, and ADR-016 that locks are critical.

## Decision

1. **The keys are made by the hub**, from the random numbers of the operating
   system, when a stick is used with a home for the first time. They are on the
   disk before any device gets one. Nobody is asked for one or shown one.
2. **They are in `zwave-network.json` in the data folder**, for its owner only,
   and nowhere else. ADR-041 holds for the file: it has a version, and one that
   is newer or damaged stays as it is, and Z-Wave does not start. The error names
   the file and never what is in it. The file is in each copy of the home, and
   copies are locked (ADR-039, ADR-044).
3. **The keys belong to one stick.** With another one nothing starts, and
   nothing is overwritten.
4. **The number on the label is what a person enters**: all of it by scanning
   the square, or its first five digits. It is no key. It shows that the device
   in the network is the one in somebody's hand. It is not in the log. The file
   has it for a device that is expected and has not come yet.
5. **A device gets the keys of Security 2 that it asks for**, and never that of
   Security 0 as well. The original offers both.
6. **Without a number** a device gets the key "Unauthenticated", if it asks for
   that one too, and a person is told what that means. A lock gets nothing.
7. **What opens a house** — a lock, a garage door, a gate, a barrier — is used
   with "Access Control" and with nothing less. If it knows Security 2, that is
   the only way. If it knows only Security 0, it is used with that, and the
   person is told that it is an older model that protects itself less well. If it
   knows neither, it is not used. A device tells its kind when it joins, and what
   it can once more with its key; either is enough to be taken for one of these.
8. **Security 0 is only for these.** Each time its key is handed over is a moment
   in which it is less safe, and the locks have the same one. A lamp or a sensor
   that knows nothing newer joins without a key, and the person is told what that
   means. The original does the same.
9. **A device whose keys are not as they should be is not used**: nothing it says
   counts and nothing is said to it. It stays in the list with the reason, because
   it is in the network and only somebody at the device can take it out. The
   original uses it without a key and shows a warning.
10. **What a device says without its key does not count.** With Security 2 that
    is so for everything, with Security 0 for all that it has listed.
11. **A device that asks by itself** ("SmartStart") is let in if somebody has
    scanned its label before. After five attempts that have failed it is ignored
    until somebody says once more that it is expected.

## What was considered

- **The keys in `secrets.yaml`.** That file is what a household writes
  (ADR-045). A key that nobody has to know does not belong where somebody can
  copy it into a forum with the rest.
- **Taking over the keys of another program.** Whoever comes with a stick that
  has a network already keeps the devices without a key, and adds the others
  anew. A step that reads the keys from the files of Home Assistant can come
  with moving house (ADR-007), without anybody seeing them.
- **Removing a device that got no key at once.** The stick removes only devices
  that do not answer.

## Consequences

- Who loses `zwave-network.json` and has no copy adds every device with a key
  once more.
- A lock that asks only for "Authenticated" cannot be used. The specification
  wants "Access Control" for them; one that does otherwise shows up as a lock
  that does not protect itself well enough.
- The sensors of an older house that know only Security 0 speak in the open.
- What a device can is asked anew in the interview, and points 7 and 9 are
  looked at again then.
