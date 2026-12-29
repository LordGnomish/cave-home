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
| 1 | The key of the home, or a command, goes to something that is not the bridge that was paired | the maker of the bridge has signed the certificate, it is valid today, and the number in it is the number of the paired bridge; or it is a certificate that this home has accepted for this bridge before | only the last six digits of the number are compared |
| 2 | A command goes to a bridge that may be gone | the bridge has answered or said something in the last 100 seconds, on the connection of now | an answer from before the connection was lost counts |
| 3 | A lamp changes long after somebody asked for it | it was asked for in the last 60 seconds | a command from a time that lies ahead counts as new |
| 4 | Something at the bridge is changed that no command of the home is about: its settings, its rooms, its pairing | it is one of these, and the bridge has named its target in its last full answer: a lamp, a room or a zone, a scene, a device that blinks to be found, a sensor or an area on or off, an automation of the bridge on, off, started or stopped | a target that the bridge has not named gets a yes |
| 5 | A lamp is asked for a value that it does not have | brightness, white, colour, speed and time are inside of what the bridge says for this target, or of what every Hue lamp has if it says nothing | the coldest and the warmest white change places |
| 6 | The bridge gets more than it can pass on to the lamps | 100 milliseconds have gone by since the last command for a lamp, and a second since the last one for a room or a scene | a command that went is not remembered, so the next one goes at once |

What is missing, old or not valid counts as no: no certificate, no number in
it, a time that lies ahead, a bridge that has not said yet what it has, a
number that is none.

And a no that nobody hears must not happen either. The answer is **go**,
**wait** so many milliseconds, or **no** with one of the reasons above, and the
person reads what is the matter, as today.

## What has to stay possible

A decision that always says no would keep all of the above. So this is proved
too:

- If everything in the third column is so, the answer is go.
- After an update the bridge may have a new certificate from its maker. Then
  the lamps go on, and nobody has to pair it again. Today somebody has to.
- After a power cut a home may not know what time it is. The certificate that
  it has accepted before is enough then. Whether a certificate is valid today
  is asked only of one that it sees for the first time.

## Where the program asks

- **Who it is:** `verify_server_cert` in `crates/cave-home-hue/src/tls.rs`,
  which `rustls` calls in the handshake, before the first byte of a question.
  `rustls` checks the signatures and the chain; the decision only hears what
  it has found. We write no cryptography.
- **Each command:** `Link::send` in `crates/cave-home-hue/src/home/link.rs`,
  before every attempt, also the second one and the one after a pause. The
  running home has no other place that writes to a bridge.
- **Pairing** is a command of its own, `cave-home hue pair`, and asks only the
  first decision. There is no number to compare with yet, so the number in the
  certificate has to be the one that the bridge says of itself.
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
- That a command arrives once. If the bridge has closed the connection, it is
  sent once more, as today.
- The order between a lamp and its room. They wait in two lines, so a command
  for a lamp can pass an older one for its room. That is so today as well, and
  it would be a decision of its own.
- Who may ask. That is decided before, by the sign-in and the rules.

## What comes with it

One small crate with two files of rules, first the bridge and then the command,
each in a pull request of its own with at most 600 lines written by hand. All
tests of `cave-home-hue` stay as they are, also
`another_device_at_the_address_gets_no_key`,
`a_bridge_that_does_not_answer_keeps_nobody_waiting_for_ever` and
`the_bridge_gets_no_more_at_once_than_it_can_take`.
