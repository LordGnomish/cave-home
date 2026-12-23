# SPDX-License-Identifier: Apache-2.0
"""Asks Home Assistant what templates give, one on each line of a file.

    python answers.py ../rules/answers/templates.txt > ../rules/answers/upstream.txt

Each line of the answer is a value as JSON, or `!` for an error. The home is
the one of `tests/rules/functions.rs`; its clock stands still.
"""

import asyncio
import datetime as dt
import json
import logging
import os
import sys
import tempfile
import time

import time_machine

from upstream import home_of, plain

logging.disable(logging.CRITICAL)
# A time without a zone is that of the computer there, and that of the home
# here: the computer stands in the home.
os.environ["TZ"] = "Europe/Berlin"
time.tzset()
MOMENT = dt.datetime.fromisoformat("2026-01-14T17:00:10+00:00")

STATES = {
    "sensor.cellar": ("71", {"unit_of_measurement": "%", "friendly_name": "Cellar air", "deep": {"a": [1, 2]}}),
    "sensor.attic": ("-3.25", {"unit_of_measurement": "°C", "friendly_name": "Attic"}),
    "sensor.lost": ("unavailable", {}),
    "sensor.bin": ("2026-01-15T05:30:00+00:00", {"device_class": "timestamp"}),
    "light.hall": ("on", {"brightness": 128, "friendly_name": "Hall"}),
    "light.stairs": ("off", {"friendly_name": "Stairs"}),
    "light.porch": ("on", {}),
    "group.lamps": ("on", {"entity_id": ["light.hall", "light.stairs", "light.none"]}),
    "input_text.words": ("red, green,blue", {}),
}


async def places(hass):
    from homeassistant.config_entries import ConfigEntry
    from homeassistant.helpers import area_registry as ar, device_registry as dr, entity_registry as er
    from types import MappingProxyType

    entry = ConfigEntry(version=1, minor_version=1, domain="test", title="t", data={}, options={},
                        source="user", unique_id="1", discovery_keys=MappingProxyType({}),
                        subentries_data=None)
    hass.config_entries._entries[entry.entry_id] = entry
    kitchen = ar.async_get(hass).async_create("Kitchen")
    ar.async_get(hass).async_create("Living room")
    device = dr.async_get(hass).async_get_or_create(
        config_entry_id=entry.entry_id, identifiers={("test", "1")}, name="Lamp", manufacturer="Example", model="M1")
    dr.async_get(hass).async_update_device(device.id, area_id=kitchen.id)
    entities = er.async_get(hass)
    entities.async_get_or_create("light", "test", "1", suggested_object_id="hall", device_id=device.id, config_entry=entry)
    entities.async_get_or_create("light", "test", "2", suggested_object_id="stairs", config_entry=entry)
    entities.async_update_entity("light.stairs", area_id="living_room")


async def main():
    from homeassistant.helpers.template import Template

    with open(sys.argv[1], encoding="utf-8") as file:
        lines = [line.rstrip("\n") for line in file]
    with tempfile.TemporaryDirectory() as folder, time_machine.travel(MOMENT, tick=False):
        hass, _ = await home_of({"zone": "Europe/Berlin"}, folder)
        await places(hass)
        for entity_id, (state, attributes) in STATES.items():
            hass.states.async_set(entity_id, state, attributes)
        variables = {"none": None, "ten": 10, "half": 0.5, "word": "Abc dEf", "words": ["b", "A", "c"],
                     "numbers": [3, 1.5, -2], "block": {"b": 1, "a": {"c": [1, 2]}}, "yes": True}
        for line in lines:
            if not line or line.startswith("#"):
                print(line)
                continue
            try:
                answer = json.dumps(plain(Template(line, hass).async_render(dict(variables))), ensure_ascii=False)
            except Exception:
                answer = "!"
            print(answer)


asyncio.run(main())
