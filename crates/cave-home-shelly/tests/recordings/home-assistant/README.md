# Recordings from Home Assistant core

| | |
| --- | --- |
| Project | [Home Assistant core](https://github.com/home-assistant/core), release 2026.12.3 |
| Licence | Apache-2.0, in `LICENSE.md` next to this file |
| `devices/` | from `tests/components/shelly/fixtures/`: what a device says it is (`Shelly.GetDeviceInfo`), how it is set up and how it is |
| `shown/` | from `tests/components/shelly/snapshots/test_devices.ambr`: the states and attributes that Home Assistant shows for the same recording, by the unique id without the address |

`scripts/recordings.py` at the top of the repository makes both of them from the
source of the release:

```sh
python3 -I scripts/recordings.py shelly <core> \
    crates/cave-home-shelly/tests/recordings/home-assistant \
    2pm_gen3 2pm_gen3_cover pro_3em cury_gen4 duo_bulb_gen3 ev_charger_gen4 \
    power_strip_gen4 presence_gen4 pro1cb_gen2 wall_display_xl
```

| Recording | Device |
| --------- | ------ |
| `2pm_gen3`, `2pm_gen3_cover` | Shelly 2PM Gen3, as two relays and as a blind |
| `cury_gen4` | Shelly Cury |
| `duo_bulb_gen3` | Shelly Duo Bulb Gen3 |
| `ev_charger_gen4` | a charging station for cars |
| `power_strip_gen4` | Shelly Power Strip Gen4 |
| `presence_gen4` | Shelly Presence Gen4 |
| `pro1cb_gen2` | Shelly Pro 1 CB |
| `pro_3em` | Shelly Pro 3EM |
| `wall_display_xl` | Shelly Wall Display XL |

What was changed: Home Assistant had replaced most hardware addresses, the name of
each device, and most servers. Here all hardware addresses and serial numbers, the
addresses in the network, the names of the networks, the places on the map and the
time zones are ours. The passwords of the strip and of the Pro 3EM were not recorded;
the one in the tests is ours.
