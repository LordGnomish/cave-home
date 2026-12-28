# Recordings from Home Assistant core

| | |
| --- | --- |
| Project | [Home Assistant core](https://github.com/home-assistant/core), release 2026.12.3 |
| Licence | Apache-2.0, in `LICENSE.md` next to this file |
| `devices/` | from `tests/components/wled/fixtures/`: what a strip says about itself, its effects and its palettes |
| `shown/` | from `tests/components/wled/snapshots/`: the lights that Home Assistant shows for the same recording, and where it has them, the light for the night (`rgb`, `rgb_single_segment`) and the numbers and palettes (`rgb`) |

`scripts/recordings.py` at the top of the repository makes both of them from the
source of the release:

```sh
python3 -I scripts/recordings.py wled <core> \
    crates/cave-home-lighting-wled/tests/recordings/home-assistant \
    rgb rgb_single_segment rgb_websocket rgbw cct
```

What was changed: Home Assistant had replaced the hardware addresses. Here they
are ours, and so is that of the radio the strip was connected to.

By their values the five are from two strips: `rgb` with WLED 0.14.4 (June 2024) and
`cct` with 0.15.0-b3 (July 2024). The other three are one more recording of the first
strip, which Home Assistant has changed for its tests: the name, the white lights, the
WebSocket, and the version. 0.99.0, 0.99.0b1 and 1.0.0b4 are numbers of those tests,
and `vid` is still that of 0.14.4. Nothing of WLED 16 was recorded.
