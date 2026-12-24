# ADR-038 — An empty house: `unknown` is not zero

## Status

**Accepted** — 2026-12-23, autopilot, pending founder ratification.

Created: 2026-12-23
Amends: ADR-035, decision 4, for the state of a zone
Superseded by: —

## Context

The state of a zone is how many people are in it. In Home Assistant, release
2026.12.3 (`components/zone/__init__.py`, `Zone.state`), that is the length of
a list of those who are known to be there. While nobody knows where anybody is,
the list is empty and the state is `0`.

`zone.home` below 1 is the usual way to say "nobody is at home". So a rule for
an empty house also starts in a house full of people whose phones were not seen
yet. In Home Assistant that is seldom noticed, because a person keeps the last
state over a restart. Here where somebody was is not kept (Charter §9), so
everybody is `unknown` after each start; and no part that the program starts
today shows a phone, so they stay it.

ADR-035 says that the home behaves as Home Assistant does where a rule meets
it. Charter §7 asks for an ADR where we do something else.

## Decision

1. **A zone is `0` only when it is known that nobody is there.** If it counts
   nobody, it is `unknown` as long as somebody who is followed is not known, or
   nobody at all is known, which includes a home without people.
2. **A number above 0 stays a number.** It says how many are there at least.
3. **Whoever is not followed does not keep it from `0`.** They are never known,
   and the others could never leave.
4. **`persons_unknown` says how many people are not known**, with those who are
   not followed. Home Assistant has no such attribute.

## What was considered

- **`0`, as there, and a word on the page.** The rule that goes wrong is the one
  most people write, and it goes wrong without a word: lamps go off, the heating
  goes down, a robot sets out.
- **The number of those who are known, and only the attribute.** The same rules
  go wrong, and nobody who brings theirs along looks for an attribute.
- **`unknown` as long as anybody at all is not known.** Then one person who does
  not want to be followed takes the rule for an empty house from everybody.
- **Keep where somebody was over a restart.** Charter §9 is against it, and it
  would be a guess about somebody who has moved since.

## What somebody with rules from Home Assistant has to change

Most rules stay as they are. `below: 1`, `above: 0` and the state `"0"` do what
they say, and none of them is met by `unknown`.

| In the rule | What to write instead |
| --- | --- |
| not above 0 | `below: 1`: "not" is also true while it is `unknown` |
| `states('zone.home') \| int(0) == 0`, or a count of `persons` | `is_state('zone.home', '0')` |
| `below: 1` as the trigger of something that shall happen once | `trigger: state` from `"1"` to `"0"`: the number can go from `0` to `unknown` and back while everybody is away |

## Consequences

- After a start, and after a device could not be reached, `below: 1` starts once
  more when everybody turns out to be away.
- Somebody who is followed and has no device keeps `zone.home` from ever being
  `0`. `check-config` says so.
- If Home Assistant ever tells the two apart, we take its way and this ADR is
  superseded.
