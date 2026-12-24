# Recordings from Home Assistant core

| | |
| --- | --- |
| Project | [Home Assistant core](https://github.com/home-assistant/core), release 2026.12.3 |
| Licence | Apache-2.0, in `LICENSE.md` next to this file |
| `devices/` | from `tests/components/wled/fixtures/`: what a strip says about itself, its effects and its palettes |
| `shown/` | from `tests/components/wled/snapshots/test_light.ambr`: the lights that Home Assistant shows for the same recording |

`scripts/recordings.py` at the top of the repository makes both of them from the
source of the release:

```sh
python3 -I scripts/recordings.py wled <core> \
    crates/cave-home-lighting-wled/tests/recordings/home-assistant \
    rgb rgb_single_segment rgb_websocket rgbw cct
```

What was changed: Home Assistant had replaced the hardware addresses. Here they
are ours, and so is that of the radio the strip was connected to.
