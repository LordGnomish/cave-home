# SPDX-License-Identifier: Apache-2.0
"""Asks Home Assistant what becomes of the answers of an AirGradient monitor.

    pip install homeassistant==2026.12.3 airgradient==0.11.0
    python3 tests/tools/ask_home_assistant.py > tests/airgradient/answers.json

Home Assistant itself runs, with its component `airgradient` and without a network, in
a home that counts in metric units. The answers are made up, with a fixed row of random
numbers: half of them have the form of the older interface of the monitors, and half
that of the newer one. The library reads them, and every entity for a measurement that
is there afterwards is written down with its state. What Home Assistant leaves switched
off is named as such.
"""

import asyncio
import json
import logging
import random
import sys
import tempfile
from datetime import timedelta

from airgradient import ApiVersion, Config
from airgradient.parsers import parse_measures_json
from homeassistant import loader
from homeassistant.bootstrap import async_load_base_functionality
from homeassistant.components.airgradient import sensor
from homeassistant.components.airgradient.coordinator import AirGradientCoordinator
from homeassistant.config_entries import ConfigEntries, ConfigEntry
from homeassistant.core import HomeAssistant
from homeassistant.helpers import device_registry, entity_registry
from homeassistant.helpers.entity_platform import EntityPlatform
from homeassistant.util.unit_system import METRIC_SYSTEM

MEASURED = {one.key for one in sensor.MEASUREMENT_SENSOR_TYPES}
SERIAL = "02005e005301"


def older(row):
    said = {
        "wifi": row.randint(-90, -30), "serialno": SERIAL, "rco2": row.randint(400, 3000),
        "pm01": row.randint(0, 80), "pm02": row.randint(0, 120), "pm10": row.randint(0, 150),
        "pm003Count": row.randint(0, 9000), "atmp": round(row.uniform(-20, 45), 2),
        "rhum": round(row.uniform(5, 100), 2), "tvocIndex": row.randint(1, 500),
        "tvocRaw": row.randint(20000, 40000), "noxIndex": row.randint(1, 500),
        "noxRaw": row.randint(10000, 20000), "boot": row.randint(0, 99),
        "firmware": "3.1.4", "model": row.choice(["I-9PSL", "O-1PST", "DIY-PRO-I-4.2"]),
    }
    if row.random() < 0.5:
        said |= {
            "atmpCompensated": round(row.uniform(-20, 45), 2),
            "rhumCompensated": round(row.uniform(5, 100), 2),
            "pm02Compensated": round(row.uniform(0, 120), 2),
        }
    return said


def newer(row):
    return {
        "serialNumber": SERIAL, "model": row.choice(["P-1PSG", "I-9PSL-DE", "X-1"]),
        "firmware": "4.0.0", "boot": 3, "wifiRssi": -50, "co2": row.randint(400, 3000),
        "pm01": round(row.uniform(0, 80), 1), "pm25": round(row.uniform(0, 120), 1),
        "pm10": round(row.uniform(0, 150), 1), "pm003Count": row.randint(0, 9000),
        "temperature": round(row.uniform(-20, 45), 1), "humidity": round(row.uniform(5, 100), 1),
        "tvocIndex": row.randint(1, 500), "noxIndex": row.randint(1, 500),
        "battPercent": row.randint(0, 100), "battVolt": 3.9,
    }


def answers():
    row = random.Random(1)
    for number in range(40):
        version = ApiVersion.V1 if number % 2 else ApiVersion.LEGACY
        said = newer(row) if number % 2 else older(row)
        # A monitor leaves out what it has no sensor for, or says that it is nothing.
        needed = {"serialno", "serialNumber", "model", "firmware", "boot"}
        for name in [name for name in said if name not in needed]:
            if number > 3 and row.random() < 0.25:
                if row.random() < 0.5:
                    del said[name]
                else:
                    said[name] = None
        yield version, said


async def answer(version, said):
    with tempfile.TemporaryDirectory() as folder:
        hass = HomeAssistant(folder)
        hass.config.units = METRIC_SYSTEM
        loader.async_setup(hass)
        hass.config_entries = ConfigEntries(hass, {})
        await async_load_base_functionality(hass)
        entry = ConfigEntry(
            data={}, discovery_keys={}, domain="airgradient", minor_version=2, options={},
            source="user", subentries_data=None, title="AirGradient", unique_id=SERIAL, version=1,
        )
        hass.config_entries._entries[entry.entry_id] = entry
        measures = parse_measures_json(json.dumps(said), api_version=version)

        class Client:
            host = "192.0.2.50"
            api_version = version

            async def get_current_measures(self):
                return measures

            async def get_config(self):
                return Config()

        entry.runtime_data = coordinator = AirGradientCoordinator(hass, entry, Client())
        coordinator._current_version = measures.firmware_version
        await coordinator.async_refresh()
        platform = EntityPlatform(
            hass=hass, logger=logging.getLogger("sensor"), domain="sensor", platform=sensor,
            platform_name="airgradient", scan_interval=timedelta(seconds=30),
            entity_namespace=None,
        )
        await platform.async_setup_entry(entry)
        await hass.async_block_till_done()
        entities, off = {}, []
        for one in entity_registry.async_get(hass).entities.values():
            key = one.unique_id.removeprefix(f"{SERIAL}-")
            if key not in MEASURED:
                continue
            state = hass.states.get(one.entity_id)
            if state is None:
                off.append(key)
                continue
            attributes = json.loads(json.dumps(dict(state.attributes), default=str))
            entities[key] = {
                "name": attributes.pop("friendly_name"), "state": state.state,
                "attributes": attributes,
            }
        device = next(iter(device_registry.async_get(hass).devices))
        device = {name: getattr(device, name) for name in ("model", "manufacturer", "sw_version")}
        await hass.async_stop(force=True)
    return {
        "is_newer": version is ApiVersion.V1, "said": said, "device": device,
        "entities": entities, "off": sorted(off),
    }


async def main():
    lines = [json.dumps(await answer(*one), ensure_ascii=False) for one in answers()]
    print("[" + ",\n".join(lines) + "]")


if __name__ == "__main__":
    asyncio.run(main())
    sys.exit(0)
