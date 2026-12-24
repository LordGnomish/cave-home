#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Ask Home Assistant about the sun, about zones and about who is where.

- `sun.json`: a day of `sun.sun` in each of the places below. Each state that it
  writes is a list: the seconds since the day has begun in Greenwich, whether it
  is above the horizon, its elevation and its azimuth, whether it is on its way
  up, and what comes next if that is new.
- `people.json`: what becomes of a person with up to four devices, for 300 people
  that chance has made.
- `homes.json`: the homes of `homes.yaml`, in which devices move and come into
  the network: what they, their people and the zones show after each step, and
  which rules with `trigger: zone` have started.

It asks the release that `parity.manifest.toml` names. The tests of the crate
compare with that. CI does not run this.

    python3 crates/cave-home-presence/tools/compare.py

`tools/home_assistant.py` says what it needs. What a home here does otherwise on
purpose stands in `homes.yaml`, below `here` in its step, or in the test that
compares (`tests/home/compared.rs`).
"""

import pathlib
import random
import sys
from unittest.mock import MagicMock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[3] / "tools"))

import home_assistant
from home_assistant import UTC, Clock, datetime, new_home, plain, settle, timedelta

CRATE, ORIGIN = home_assistant.begin(__file__)
CASES = CRATE / "tests" / "compared"

# The latitude, the longitude, the height in metres, the zone and the day.
DAYS = {
    "Istanbul in June": (41.01, 28.98, 40, "Europe/Istanbul", "2026-06-01"),
    "Istanbul in December": (41.01, 28.98, 40, "Europe/Istanbul", "2026-12-21"),
    "Quito, high up at the equator": (-0.18, -78.47, 2850, "America/Guayaquil", "2027-03-20"),
    "Ushuaia in its summer": (-54.8, -68.3, 10, "America/Argentina/Ushuaia", "2026-12-21"),
    "Apia, where the day begins": (-13.83, -171.77, 5, "Pacific/Apia", "2026-09-23"),
    "Tromsø before a summer without a sunset": (69.65, 18.96, 10, "Europe/Oslo", "2027-05-17"),
    "Tromsø in the dark of winter": (69.65, 18.96, 10, "Europe/Oslo", "2026-12-21"),
    "Longyearbyen when it is day all night": (78.22, 15.65, 10, "Arctic/Longyearbyen", "2027-06-21"),
    "Longyearbyen when it is night all day": (78.22, 15.65, 10, "Arctic/Longyearbyen", "2027-01-05"),
}


async def day_of_the_sun(day, loop, folder):
    from homeassistant.components.sun.entity import Sun
    from homeassistant.core import callback
    from homeassistant.helpers.entity_component import EntityComponent

    latitude, longitude, height, zone, date = day
    hass = await new_home(folder, zone, (latitude, longitude))
    hass.config.elevation = height
    begin = datetime.fromisoformat(f"{date}T00:00:00+00:00")
    Clock.now = begin
    written, known = [], {}

    @callback
    def write(event):
        state = event.data.get("new_state")
        if state is None or state.entity_id != "sun.sun":
            return
        said = dict(state.attributes)
        # What comes next is written when it is another moment.
        ahead = {name: said[name] for name in sorted(said) if name.startswith("next_")}
        new = {name: moment for name, moment in ahead.items() if known.get(name) != moment}
        known.update(new)
        line = [
            round((Clock.now - begin).total_seconds(), 6),
            state.state == "above_horizon",
            said["elevation"],
            said["azimuth"],
            said["rising"],
        ]
        written.append([*line, new] if new else line)

    hass.bus.async_listen("state_changed", write)
    component = EntityComponent(None, "sun", hass)
    await component.async_add_entities([Sun(hass)])
    await loop.pass_time(24 * 3600)
    await hass.async_stop(force=True)
    return written


async def people(_, folder):
    """Devices with chance states, and the person that has them."""
    from homeassistant.helpers.entity_component import EntityComponent
    from homeassistant.components.person.entity import Person

    rolls, answers = random.Random(1), []
    hass = await new_home(folder, place=(1.0, 2.0))
    hass.states.async_set("zone.home", "0", {"latitude": 1.0, "longitude": 2.0, "radius": 100})
    component = EntityComponent(None, "person", hass)
    begin = datetime(2026, 3, 2, 10, tzinfo=UTC)
    for number in range(300):
        devices = []
        for index in range(rolls.randint(1, 4)):
            state = rolls.choice(["home", "home", "not_home", "not_home", "Work", "unknown", "unavailable"])
            kind = rolls.choice(["connection", "position", "position", "old router", "old gps"])
            attributes = {}
            if kind in ("connection", "position"):
                attributes["tracking_type"] = kind
                there = {"home": ["zone.home", "zone.town"], "Work": ["zone.work"]}
                attributes["in_zones"] = there.get(state, [])
            attributes["source_type"] = "gps" if kind in ("position", "old gps") else "router"
            if attributes["source_type"] == "gps" and state != "unavailable":
                attributes |= {"latitude": 10.0 + index, "longitude": 20.0 + index, "gps_accuracy": index}
            devices.append({"state": state, "attributes": attributes, "minute": rolls.randint(0, 6)})
        ids = [f"device_tracker.d{index}" for index in range(len(devices))]
        for name, device in sorted(zip(ids, devices), key=lambda pair: pair[1]["minute"]):
            Clock.now = begin + timedelta(days=number, minutes=device["minute"])
            hass.states.async_set(name, device["state"], device["attributes"], force_update=True)
        config = {"id": f"p{number}", "name": f"P {number}", "device_trackers": ids}
        await component.async_add_entities([Person.from_yaml(config)])
        await hass.async_start() if number == 0 else await hass.async_block_till_done()
        state = plain(hass.states.get(f"person.p_{number}").as_dict())
        names = ("source", "latitude", "longitude", "gps_accuracy", "in_zones")
        there = {name: state["attributes"][name] for name in names if name in state["attributes"]}
        answers.append({"devices": devices, "there": {"state": state["state"], **there}})
        for name in ids:
            hass.states.async_remove(name)
        await settle()
    await hass.async_stop(force=True)
    return answers


async def home(case, loop, folder):
    from homeassistant.components.device_tracker import BaseScannerEntity, TrackerEntity
    from homeassistant.core import callback
    from homeassistant.setup import async_setup_component

    class Phone(TrackerEntity):
        _attr_should_poll = False

        def __init__(self, name):
            self.entity_id = f"device_tracker.{name}"

    class InNetwork(BaseScannerEntity):
        _attr_should_poll = False
        _attr_source_type = "router"
        is_there = None

        def __init__(self, name):
            self.entity_id = f"device_tracker.{name}"

        @property
        def is_connected(self):
            return self.is_there

    Clock.now = datetime(2026, 3, 2, 10, tzinfo=UTC)
    latitude, longitude = case.get("place", (0, 0))
    hass = await new_home(folder, place=(latitude, longitude))
    # People have pictures, for a page that nobody opens here.
    hass.config.components |= {"http", "image_upload"}
    hass.http = MagicMock()
    passed, shown = [], []
    hass.bus.async_listen("passed", callback(lambda event: passed.append(event.data["how"])))
    await async_setup_component(hass, "homeassistant", {})
    await async_setup_component(hass, "zone", {"zone": case.get("zones", [])})
    owned = [f"device_tracker.{name}" for name in case["devices"]]
    persons = [
        {"id": name, "name": name, "device_trackers": [f"device_tracker.{device}" for device in devices]}
        for name, devices in case["people"].items()
    ]
    await async_setup_component(hass, "device_tracker", {})
    await async_setup_component(hass, "person", {"person": persons})
    kinds = {"phone": Phone, "network": InNetwork, "router": InNetwork}
    devices = {name: kinds[kind](name) for name, kind in case["devices"].items()}
    await hass.data["device_tracker"].async_add_entities(list(devices.values()))
    zones = [state.entity_id for state in hass.states.async_all("zone")]
    movers = owned + [f"person.{name}" for name in case["people"]]
    rules = [
        {
            "triggers": {"trigger": "zone", "entity_id": movers, "zone": zone, "event": event},
            "actions": [
                {
                    "event": "passed",
                    "event_data": {"how": f"{{{{ trigger.entity_id }}}} {event} {zone}"},
                }
            ],
            "mode": "parallel",
            "max": 50,
        }
        for zone in zones
        for event in ("enter", "leave")
    ]
    await async_setup_component(hass, "automation", {"automation": rules})
    await hass.async_block_till_done()
    await hass.async_start()

    def show():
        states = {}
        for state in hass.states.async_all(("zone", "person", "device_tracker")):
            state = plain(state.as_dict())
            states[state["entity_id"]] = {name: state[name] for name in ("state", "attributes")}
        shown.append({"states": dict(sorted(states.items())), "passed": sorted(passed)})
        passed.clear()

    show()
    for step in case["steps"]:
        device = devices[step["who"]]
        Clock.now += timedelta(seconds=10)
        device._attr_available = step.get("answers", True)
        if "at" in step:
            device._attr_latitude, device._attr_longitude, device._attr_location_accuracy = step["at"]
        elif "network" in step:
            device.is_there = step["network"]
        device.async_write_ha_state()
        await hass.async_block_till_done()
        await settle()
        show()
    await hass.async_stop(force=True)
    return shown


def main():
    import yaml

    play = home_assistant.play
    days = {
        name: play(lambda loop, folder: day_of_the_sun(day, loop, folder), day[3])
        for name, day in DAYS.items()
    }
    places = {name: dict(zip(("latitude", "longitude", "height", "zone", "date"), day)) for name, day in DAYS.items()}
    home_assistant.write(CASES / "sun.json", ORIGIN, days, places)
    home_assistant.write(CASES / "people.json", ORIGIN, {"people": play(people)})
    cases = yaml.safe_load((CASES / "homes.yaml").read_text(encoding="utf-8"))
    cases = {case["name"]: case for case in cases}
    homes = {name: play(lambda loop, folder: home(case, loop, folder)) for name, case in cases.items()}
    home_assistant.write(CASES / "homes.json", ORIGIN, homes, cases)
    print(len(days), "days,", len(homes), "homes")


if __name__ == "__main__":
    main()
