# Recordings from Home Assistant core

| | |
| --- | --- |
| Project | [Home Assistant core](https://github.com/home-assistant/core), release 2026.12.3 |
| Licence | Apache-2.0, in `LICENSE.md` next to this file |
| `telegrams.json` | from `tests/components/knx/fixtures/telegrams_history.json`: ten telegrams of a bus, each with its type and with what Home Assistant has made of it |

`scripts/recordings.py` at the top of the repository makes the file from the
source of the release:

```sh
python3 -I scripts/recordings.py knx <core> \
    crates/cave-home-knx/tests/recordings/home-assistant
```

What was changed: the addresses, the names and the times are left out.
