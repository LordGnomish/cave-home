# Sources of the adapter for Nuki

What `src/home` and its tests were made from. Facts were taken from these, and no
sentence, example or test. The answers of real devices are facts as well.

| Source | What for |
|---|---|
| Nuki, [MQTT API 1.6](https://developer.nuki.io/t/about-the-mqtt-category/14233) (13 February 2026), PDF | topics, states, actions, triggers, `lockActionEvent`, `commandResponse`, last will, the ten seconds for a command |
| Nuki, [Bridge HTTP API 1.13.3](https://developer.nuki.io/t/bridge-http-api/26) (24 October 2024), PDF | endpoints, signature, status codes, callbacks, one request at a time, what costs battery |
| Nuki, [Smart Lock API 2.3.1](https://developer.nuki.io/t/bluetooth-api/27) (29 May 2026) and Opener API 1.1.0 (7 August 2020), PDF | section 6: the error codes that `commandResponse` gives |
| Nuki forum, [topic 39340](https://developer.nuki.io/t/39340) | trigger 171 stands for Matter as well as for HomeKit |
| Nuki forum, topics [28227](https://developer.nuki.io/t/28227) and [20806](https://developer.nuki.io/t/20806) | a lock that connects again says that it is there and little else; a command for what is so already is answered and changes no state |
| Nuki forum, [topic 41440](https://developer.nuki.io/t/41440) | bridges with the firmware 2.18.0 write control characters into `/callback/list` |
| Home Assistant (Apache-2.0), the release in `parity.manifest.toml`: `homeassistant/components/{nuki,lock,event}` and `mqtt/lock.py` | entities, classes, names, attributes, services, `nuki_event` |
| Nuki forum, posts [28227/6 and /7](https://developer.nuki.io/t/28227/6), [12842/12](https://developer.nuki.io/t/12842/12), [12244/1](https://developer.nuki.io/t/12244/1), [1739/1](https://developer.nuki.io/t/1739/1), [41440/1](https://developer.nuki.io/t/41440/1), [7694/1](https://developer.nuki.io/t/7694/1), [7646/1](https://developer.nuki.io/t/7646/1), [29916/1](https://developer.nuki.io/t/29916/1) | what real devices have said: the traces in `tests/home/traces.rs`, with every number, name, address and time replaced |

Not opened, in no version: `pynuki` (GPL-3.0), which the integration of Home
Assistant uses, and every other library for Nuki.

Read out of the documentation and not tried with a device:

- A fob is told from the clock of the lock by the number of its owner. The table
  of the triggers has only the clock for 3, and the example of a fob has 3 too.
- The last number of a `lockActionEvent` says 2 for a finger at the keypad.
- An Opener with a connection of its own. The documentation has the numbers for
  it, and Nuki has no such device yet.
