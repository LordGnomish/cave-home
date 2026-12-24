# Recordings from Home Assistant core

| | |
| --- | --- |
| Project | [Home Assistant core](https://github.com/home-assistant/core), release 2026.12.3 |
| Licence | Apache-2.0, in `LICENSE.md` next to this file |
| `devices/` | from `tests/components/matter/fixtures/nodes/`: everything a device has said about itself, by endpoint, cluster and attribute |
| `shown/` | from `tests/components/matter/snapshots/*.ambr`: the states and attributes that Home Assistant shows for the same recording |

`scripts/recordings.py` at the top of the repository makes both of them from the
source of the release:

```sh
python3 -I scripts/recordings.py matter <core> \
    crates/cave-home-matter/tests/recordings/home-assistant \
    aqara_u200 secuyou_smart_lock
```

| Recording | Device |
| --------- | ------ |
| `aqara_u200` | Aqara Smart Lock U200 |
| `secuyou_smart_lock` | Secuyou Smart Lock |

The other locks in that folder of Home Assistant (`mock_door_lock`,
`mock_door_lock_with_unbolt`, `mock_lock`) are imitated ones and are not here.

What was changed: the serial number and the unique id of each device are ours.
Everything about the network and the homes it was in is left out (names,
addresses, certificates, keys, counters: clusters 31, 42, 48, 49, 51 to 54, 60,
62, 63 and 70), and so is the place it was in, and what Home Assistant shows of
all that. Nothing else was changed.
