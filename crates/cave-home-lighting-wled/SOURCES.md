# Sources of `cave-home-lighting-wled`

This crate is a clean-room implementation (Charter §6.1, ADR-002, ADR-014).
What a strip says and understands is from the public documentation of WLED,
<https://kno.wled.ge>. The firmware, its repository, its issues and its web page
were not opened. Of other implementations of its messages only the client library
that Home Assistant uses was read (`python-wled`, MIT), for the facts in the
second table. The messages in the tests are our own: they share the names of the
fields with the documentation. Only those in `tests/recordings` are what strips have
said. They are from the tests of Home Assistant (Apache-2.0), and the README there
says which.

Which releases were read stands in one place, `upstream_release` in
`parity.manifest.toml`.

If you want to change this crate: work from these pages, add what you take to
the table, and do not look anything up in the firmware. If you have read the
firmware, choose another crate (CONTRIBUTING.md, "The clean-room rule").

## The messages, all pages read on 2026-12-23

| Page | What was taken from it |
|---|---|
| [`interfaces/json-api/`](https://kno.wled.ge/interfaces/json-api/) | The addresses `/json/si`, `/json/eff`, `/json/pal`, `/json/state` and `/json/cfg`. The fields of the state, of a segment, of the night light and of the device, with their ranges. `v` asks for the state as the answer to a command, `tt` is the transition of one command, in 16 bits of milliseconds. A segment whose end is not behind its start is none. A color can be a text of six digits. Names of effects that a device does not have. The numbers of the palettes that somebody has made and of those of add-ons, before 16.0.0 and since; `cpalmax`, `umpalcount` and `umpalnames` are there since 16.0.0. The three bits of what a segment can show, that the others can have any value, and that the list `seglc` has a place for every number. White from 0 to 255 or in Kelvin, and that a new value goes in the form of the old one. Commands go one after the other. |
| [`interfaces/websocket/`](https://kno.wled.ge/interfaces/websocket/) | The address `/ws`. The state and the device come when the connection opens and after every change, about once a second at most. `{"v":true}` asks for the state. The other short answers, and that a device with error 3 has no memory at the moment and is to be asked again. A device has room for three or eight connections and closes the oldest one. `ws` is -1 for a build without it. |
| [`features/presets/`](https://kno.wled.ge/features/presets/) | The file `/presets.json`, the numbers 1 to 250, the name of a preset that has none. What is saved can be a part of a look or a command, also one that does something else the second time. |
| [`features/segments/`](https://kno.wled.ge/features/segments/) | At most 64 segments. |

## The client library (MIT)

Read in [`python-wled`](https://github.com/frenck/python-wled), `src/wled/`, and
written anew:

| File | What was taken from it |
|---|---|
| `models.py` | Small devices without palettes answer `null`. A color that is a text can have a `#` before it and two more digits for the white, another one is an object, and the rest is no color. "RSVD" can be a part of the name of an effect that is not there. Palettes that somebody has made are called "Custom 1", "Custom 2" and so on, those of an add-on without a name "Usermod 1". A segment says itself what it can show since 16.0.0; before, the list `seglc` has an entry for each segment that there is. A playlist has a list of presets, and one number there is none. What stands in the configuration about the lights (`hw.led`: `cr`, `cb` and `ins` with `start`, `len` and `type`), which types have a warm and a cold white next to their colors, and that nobody knows where on a matrix a segment is. |
| `utils.py` | How a device makes a warm and a cold white of one value, and which value comes closest to two of them. |
| `wled.py` | A question goes out up to three times when the connection is lost. The lists are asked for again when a device has started again, which `uptime` tells to about two seconds, and the configuration also when its lights can show something else. A device that had no memory for what it wanted to say over the WebSocket is asked for it once. |

Two of these facts are in no page above, and the comments of the library say that
WLED 16.0 has them like that: which types of lights have both kinds of white, and
how a device mixes the two. They were taken from the library and nowhere else.

## The licences

Looked up on 2026-12-24. The pages above are MIT
([`wled/WLED-Docs`](https://github.com/wled/WLED-Docs)), and so is the library. The
firmware was MIT up to 0.15.0-b6 and is EUPL-1.2 since 0.15.0-b7: nothing of it may
be read for this crate, whichever release it is. The strips in `tests/recordings` had
0.14.4 and 0.15.0-b3.

## The behaviour in the home

Read in Home Assistant (Apache-2.0), and written anew:

- `homeassistant/components/wled/{light,select,number,switch,coordinator,entity,helpers,const}.py`
  and `translations/{en,de,tr}.json` as they are in the package: which entities a
  strip has, their unique ids, names and attributes, when there is a light for the
  whole strip, how the brightness of the only segment is made, which color modes a
  segment has and which one it shows, the limits of the white and what goes out
  for one, when the effects, the palettes and the presets are read again.
- `homeassistant/components/{light,number}/entity.py`: the attributes, and what
  a color looks like in the state in each form.
- `homeassistant/helpers/{entity,group}.py`: `group_entities`, the entities of
  which one is made.
- `homeassistant/helpers/target.py`: a call for a room or a device leaves out what
  is a setting (`EntityCategory.CONFIG`), the night light for example.
- `homeassistant/components/wled/services.yaml` of the last release in which
  there were `wled.effect` and its fields; the manifest has its number.

The arithmetic of colors is that of `cave-home-hub`. The entities of that release
were also run, with the client library, over a grid of strips: what they show and
what they send for a command was compared with what this crate does. Where the two
differ on purpose stands in the manifest.
