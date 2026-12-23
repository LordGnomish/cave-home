# Sources of `cave-home-lighting-wled`

This crate is a clean-room implementation (Charter §6.1, ADR-002, ADR-014).
What a strip says and understands is from the public documentation of WLED,
<https://kno.wled.ge>. The firmware, its repository, its issues, its web page
and other implementations of its messages were not opened. The messages in the
tests are our own: they share the names of the fields with the documentation.

If you want to change this crate: work from these pages, add what you take to
the table, and do not look anything up in the firmware. If you have read the
firmware, choose another crate (CONTRIBUTING.md, "The clean-room rule").

## The messages, all pages read on 2026-12-23

| Page | What was taken from it |
|---|---|
| [`interfaces/json-api/`](https://kno.wled.ge/interfaces/json-api/) | The addresses `/json/si`, `/json/eff`, `/json/pal` and `/json/state`. The fields of the state, of a segment and of the device, with their ranges. `v` asks for the state as the answer to a command, `tt` is the transition of one command. A segment whose end is not behind its start is none. Names of effects that a device does not have. The three bits of what a segment can show, and that the others can have any value. White from 0 to 255 or in Kelvin, and that a new value goes in the form of the old one. Commands go one after the other. |
| [`interfaces/websocket/`](https://kno.wled.ge/interfaces/websocket/) | The address `/ws`. The state and the device come when the connection opens and after every change, about once a second at most. `{"v":true}` asks for the state. The other short answers. A device has room for three or eight connections and closes the oldest one. `ws` is -1 for a build without it. |
| [`features/presets/`](https://kno.wled.ge/features/presets/) | The file `/presets.json`, the numbers 1 to 250, the name of a preset that has none. |
| [`features/segments/`](https://kno.wled.ge/features/segments/) | At most 64 segments. |

## The behaviour in the home

Read in Home Assistant, release 2026.5.2 (Apache-2.0), and written anew:

- `homeassistant/components/wled/{light,select,number,coordinator,entity,helpers,const}.py`
  and `translations/{en,de,tr}.json`: which entities a strip has, their unique
  ids and names, when there is a light for the whole strip, how the brightness
  of the only segment is made, which color modes a segment has, the limits of
  the white, when the effects, the palettes and the presets are read again.
- `homeassistant/components/light/__init__.py`,
  `homeassistant/components/select/__init__.py`: attributes, the fields of the
  services.
- `homeassistant/util/color.py`: colors with and without white.

The client library that integration uses (`python-wled`, MIT) was not needed
and not opened.
