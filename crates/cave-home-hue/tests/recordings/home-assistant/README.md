# Recordings from Home Assistant core

| | |
| --- | --- |
| Project | [Home Assistant core](https://github.com/home-assistant/core), release 2026.12.3 |
| Licence | Apache-2.0, in `LICENSE.md` next to this file |
| `devices/v2_resources.json` | from `tests/components/hue/fixtures/`: everything that a Hue bridge knows, as it answers `/clip/v2/resource` |

`scripts/recordings.py` at the top of the repository makes the file from the
source of the release:

```sh
python3 -I scripts/recordings.py hue <core> \
    crates/cave-home-hue/tests/recordings/home-assistant
```

It is the answer of a real bridge to which Home Assistant has added things over
the years. The camera, the sensor group and the services with ids such as
`1a2b3c4d-5e6f-…` look written by hand, and Home Assistant had replaced names and
parts of addresses before.

What was changed here: the hardware addresses, the id of the bridge and the time
zone are ours. Nothing was left out. Home Assistant keeps no snapshots for Hue, so
what it shows is taken from its tests, which `src/home/tests/recorded.rs` names.
