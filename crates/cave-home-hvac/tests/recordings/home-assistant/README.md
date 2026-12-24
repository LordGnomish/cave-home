# Recordings from Home Assistant core

| | |
| --- | --- |
| Project | [Home Assistant core](https://github.com/home-assistant/core), release 2026.12.3 |
| Licence | Apache-2.0, in `LICENSE.md` next to this file |
| `devices/` | from `tests/components/vicare/fixtures/`: all features of a heat pump, as the service of the maker answers |
| `shown/` | from `tests/components/vicare/snapshots/test_sensor.ambr`: the sensors that Home Assistant shows for the same recording |

`scripts/recordings.py` at the top of the repository makes both of them from the
source of the release:

```sh
python3 -I scripts/recordings.py vicare <core> \
    crates/cave-home-hvac/tests/recordings/home-assistant \
    Vitocal250A Vitocal222G_Vitovent300W
```

What was changed: Home Assistant had replaced the serial numbers. Here the
address, the time, the version and the numbers of the device and its gateway,
which are the same in each feature, are left out, and each feature is one line.
