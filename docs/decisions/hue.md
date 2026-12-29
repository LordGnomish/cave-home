# Hue: what must never happen

**Proposed**, 2026-12-30, for the architect to say yes or no. Nothing of it is
built. It is the page before the code, as [ADR-050](../adr/ADR-050-rattle-in-steps.md)
goes on: a small decision in Rattle, proved, which the running program asks
before it writes to a Hue bridge.

It is two decisions. The first is asked when a connection begins: **is this the
bridge of this home?** The second is asked right before each command: **may it
go now?**

## Never

| | What must never happen | Yes only if | A mistake that the proof has to refuse |
|---|---|---|---|
| 1 | The key of the home, or a command, goes to something that is not the bridge that was paired | the maker of the bridge has signed the certificate, it is valid today, and the number in it is the number of the paired bridge; or it is the certificate that a person has taken over by pressing the button of the bridge when it was paired | only the last six digits of the number are compared |
| 2 | A command goes to a bridge that may be gone | the bridge has answered or said something in the last 100 seconds, on the connection of now | an answer from before the connection was lost counts |
| 3 | A lamp changes long after somebody asked for it | it was asked for in the last 60 seconds | a command from a time that lies ahead counts as new |
| 4 | Something at the bridge is changed that no command of the home is about: its settings, its rooms, its pairing | it is one of these, and the bridge has named its target in its last full answer: a lamp, a room or a zone, a scene, a device that blinks to be found, a sensor or an area on or off, an automation of the bridge on, off, started or stopped | a target that the bridge has not named gets a yes |
| 5 | A lamp is asked for a value that it does not have | the bridge says that the target has it, and brightness, white, colour, speed and time are inside of the range. For white, a bridge that gives no range or 0 gets 153 to 500 mirek, as Home Assistant does | the coldest and the warmest white change places |
| 6 | The bridge gets more than it can pass on to the lamps | 100 milliseconds have gone by since the last attempt for a lamp, and a second since the last one for a room or a scene. A second attempt counts like a first one | an attempt that failed is not remembered, so the next one goes at once |
| 7 | Something starts twice | a second attempt is for a command that says how something shall be: on, off, so bright, this colour, a scene that stands still. It is never for one that starts something: an automation, a device that blinks, an effect, a scene whose colours move | the start of an automation is tried again |

What is missing, old or not valid counts as no: no certificate, no number in
it, a time that lies ahead, a bridge that has not said yet what it has, a
number that is none.

A yes is for one attempt. It holds the command itself, so nothing else can go
with it, and it is used up with it. After a pause, on a new connection, at a
new address of the bridge and after a new list from it the program asks again.
If nobody knows whether an attempt has arrived, the home says so and asks the
bridge how things are.

And a no that nobody hears must not happen either. The answer is **go**,
**wait** so many milliseconds, or **no** with one of the reasons above, and the
person reads what is the matter, as today.

## What has to stay possible

A decision that always says no would keep all of the above. So this is proved
too:

- If everything in the third column is so, the answer is go.
- After an update the bridge may have a new certificate from its maker. Then
  the lamps go on, and nobody has to pair it again. Today somebody has to. The
  one before it does not count any more.
- After a power cut a home may not know what time it is: its clock stands
  before the day on which the program was built. Only then the certificate that
  it has accepted last is enough as it is. As soon as the home knows the time,
  one that has run out is refused.

## Where the program asks

- **Who it is:** `verify_server_cert` in `crates/cave-home-hue/src/tls.rs`,
  which `rustls` calls in the handshake, before the first byte of a question.
  Today it compares the certificate with the one that it remembers, and looks
  at nothing that stands in it. The check of the signature of the maker comes
  with this. The library that `rustls` has for it does that, and the decision
  only hears what it has found. We write no cryptography.
- **Each command:** `Link::send` in `crates/cave-home-hue/src/home/link.rs`,
  before every attempt, also the second one and the one after a pause. The
  running home has no other place that writes to a bridge.
- **Pairing** is a command of its own, `cave-home hue pair`, and asks only the
  first decision. There is no number to compare with yet, so the number in the
  certificate has to be the one that the bridge says of itself, and a person
  has to press its button. The key of the home has to come over the connection
  that has this very certificate. If the maker has not signed it, that is less
  than a proof, and the person reads that. The home writes down which of the two
  it was: signed by the maker, or taken over by a person.
- The function that writes takes the yes as a value that only the decision can
  make. So a new place that writes without asking does not compile. The
  functions of `v1` and of the controllers of `v2` that write are not called
  by the program today. They go through the same door.

## What a home notices

- A bridge that got a new certificate from its maker goes on without a word.
- A command that would have waited longer than a minute is not carried out, and
  the person or the rule hears that. Today it waits as long as it takes. A home
  that switches twenty rooms one by one needs twenty seconds for it.
- Nothing else. The home asks a quiet bridge after 90 seconds, and an answer
  takes ten at most, so the 100 seconds are over only if nobody asks any more.

## What is not promised

- That a lamp has done it. It may be off at the wall, or out of reach.
- The order between a lamp and its room. They wait in two lines, so a command
  for a lamp can pass an older one for its room. That is so today as well. It
  is a decision of its own, and it comes before a real home goes by this.
- That nobody else writes to the bridge: its own app, a switch on the wall.
- Who may ask. That is decided before, by the sign-in and the rules.

## What comes with it

One small crate with two files of rules, first the bridge and then the command,
each in a pull request of its own with at most 600 lines written by hand. All
tests of `cave-home-hue` stay as they are, also
`another_device_at_the_address_gets_no_key`,
`a_bridge_that_does_not_answer_keeps_nobody_waiting_for_ever` and
`the_bridge_gets_no_more_at_once_than_it_can_take`.
