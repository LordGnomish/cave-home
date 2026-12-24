# ADR-036 — Tasmota: the messages, from the public documentation only

## Status

**Accepted** — 2026-12-23, autopilot, pending founder ratification.

Created: 2026-12-23
Amends: —
Superseded by: —

## Context

Milestone M1 needs a Tasmota lamp: it signs in at the hub's broker, the
Portal shows it, and an automation can toggle it. Nothing in the repository
knew what such a lamp says and understands.

Tasmota is GPL-3.0. Charter §6.1 and ADR-002 allow a reimplementation from
public documentation only, and ask each such crate's ADR to say so.

## Clean-room declaration

`cave-home-tasmota` is **implemented from the documentation; the source was
not read.**

- The sources are the public documentation for people who use Tasmota,
  <https://tasmota.github.io/docs/>, read on 2026-12-23, and the standards
  MQTT 3.1.1 and 5.0, RFC 8259 (JSON) and RFC 9542 (MAC addresses). The
  crate's `SOURCES.md` lists every page and what was taken from it.
- Not opened: the firmware, its repository, its issues and tests, and any
  other implementation, Home Assistant's `tasmota` integration and HATasmota
  among them. The documentation's pages for people who develop the firmware
  were left out as well, because they are likely to quote it.
- One page that was read, DeepSleep, has a section for authors of drivers
  with a few lines of a sensor driver. They are about switching a sensor off,
  not about messages, and nothing was taken from them.
- Tests are written from scratch. Where they use a message the documentation
  shows, they name the page.
- What the documentation does not say, the crate does not claim. It is listed
  under "What the documentation leaves open" in `SOURCES.md`.
- Added on 2026-12-23: the tests of `cave-home-devices` compare a home here with
  Home Assistant. HATasmota (MIT) was read for the program that asks it
  (`crates/cave-home-devices/tests/tools`), and for what its releases have
  changed. Some of its comments name places in the firmware; those were not
  opened. Nothing of the library went into this crate, and what it knows and the
  documentation does not say, such as the messages below `tasmota/discovery`, is
  still not used (decision 8).

## Decision

1. **A crate of pure logic.** `cave-home-tasmota` takes topics and payloads
   and returns what is known, what has changed, what to ask next and what to
   send. No network, no async runtime, no clock of its own, and no
   dependency on the broker or the home core; the hub wires them together.

2. **Who a device is: its MAC address.** The household can change the topic,
   the names and the MQTT client identifier of a device, and the fallback
   topic is made of only half of the MAC address. The address itself is in
   the answer to `Status 5`. Until a device has told it, the device has no
   identity and the crate does not call it ready to be shown, so that
   nothing in the home is built on an identity that changes later. A
   different address in the first answer after a device has connected is
   another device; a second address after the first is a second device with
   the same topic. A device says that it is there before it listens, so one
   that is plugged in later can miss that question; it is asked once more
   behind all others.

3. **Its state is what it says, never what it was told.** A command changes
   nothing in the crate; the answer of the device does. Whether it is online
   is what its last will says. Any other message that was not retained shows
   that it is there as well, because the Will of a broken connection can
   arrive after the device is back; only the announcement of a sleep does
   not.

4. **Messages are read by content.** `SetOption4` moves answers to other
   topics and `Status0` puts several into one, so what a JSON message says is
   decided by its keys, not by where it arrives. The name of the topic
   matters for three: `STATE` has all outputs of the device in it, `INFO1`
   has keys that are too general to be read elsewhere, and `SENSOR` is not
   read, because the household can name a sensor `POWER`.

5. **Questions: one at a time, repeated with growing pauses, a limited number
   of times.** A device is asked for what it has not said by itself since it
   connected, the next question goes out when the last one is answered, and
   an unanswered one is repeated after 1, 2, 4, 8 and 16 seconds and given
   up 32 seconds after the sixth attempt. If that was the question for its
   address, the device gets another chance with its next regular report,
   because nothing can be done without it. The numbers are ours. Two facts are
   behind them: MQTT delivers nothing to a device that has not subscribed
   yet, which a device that has just announced itself may not have done, and
   the documentation's FAQ describes devices that cannot be reached for 30
   seconds at a time. What the broker has kept answers no question: a
   household can have it keep the regular reports, and such a report can be
   from before the device was switched off. `Status 0`, which answers
   everything at once, is not used: it makes the device send the names of the
   household's wireless networks and other things the home has no use for.

6. **A light is what the documentation calls one.** Its five light types, one
   to five channels, are the crate's five kinds. A device is a light when it
   reports a light value (`Dimmer`, `CT`, `HSBColor`, `Color`, `White`) among
   its states. A plug that measures energy is not one.

7. **Commands use numbers and the numbered form.** `POWER1` with `1`, `0`
   and `2` instead of `POWER` with `ON`, `OFF` and `TOGGLE`: the documentation
   gives both, the number of an output is unambiguous on every device, and
   versions of the firmware in other languages can have other words.

8. **`tasmota/discovery` is not used.** The documentation names the topic and
   says that it is on by default, but not what is in its messages.

## Alternatives considered

- **`tasmota/discovery` for getting to know a device.** One message instead
  of several questions. Its content is documented nowhere we may read, and
  taking it from another implementation is what the clean-room rule forbids.
  If the project documents it one day, it can replace the questions without a
  change to what the crate offers.
- **The topic as identity until the MAC address is known.** A device could be
  shown a moment earlier. The identity would then change, and with it the
  name, room and automations that the household has tied to it.
- **Asking everything at once.** Faster by a few round trips. A first
  question that is lost because the device has not subscribed yet would be
  lost together with all the others.
- **A time limit instead of a number of attempts.** Equivalent; the number is
  what "not again and again" means and can be tested without a clock.

## Consequences

- A Tasmota device that is set up with the defaults needs only the address of
  the hub and the sign-in. The hub finds it by its first message.
- A device whose `FullTopic` differs from both orders in use has to be told to
  the hub, or set back to the default.
- Two devices with one topic cannot be told apart, by the hub or by anybody
  else. The crate notices it and says so; the household has to give each its
  own.
- Sensors, energy values, blinds, fans and devices behind a Tasmota gateway
  are not covered. `parity.manifest.toml` lists what is missing.
- The list of what the documentation leaves open is a list of questions to
  the Tasmota project, not of things to look up in its source.
