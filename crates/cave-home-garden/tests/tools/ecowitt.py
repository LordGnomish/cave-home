# SPDX-License-Identifier: Apache-2.0
"""Asks Home Assistant what becomes of the messages of an Ecowitt station.

    pip install homeassistant==2026.12.3 aioecowitt==2026.6.0
    curl -LO https://files.pythonhosted.org/packages/e2/25/\
5ccd1e8ee8c3abcb051e8b2bf8b83a00bf80e0ea4dd9146b6323de9a6ab9/aioecowitt-2026.6.0.tar.gz
    tar xzf aioecowitt-2026.6.0.tar.gz
    python3 tests/tools/ecowitt.py aioecowitt-2026.6.0/tests/test_calc.py \
        > tests/ecowitt/answers.json

Home Assistant itself runs, with its component `ecowitt` and without a network, in a
home that counts in metric units. Each message goes to it the way its webhook gives it,
and every entity that is there afterwards is written down with its state.

The first three messages are those that the maintainers of `aioecowitt` (Apache-2.0)
have recorded. The package has them only as what its tests expect of them, so what the
library adds is taken out again, and numbers may have lost a zero at their end. The
`PASSKEY` of each is another one here. The others are made up, with a fixed row of
random numbers: together they have every field that the library knows.
"""

import ast
import asyncio
import json
import logging
import pathlib
import random
import sys
import tempfile
from datetime import timedelta

from aioecowitt import EcoWittListener
from aioecowitt.sensor import SENSOR_MAP, EcoWittSensorTypes as Type
from homeassistant import loader
from homeassistant.bootstrap import async_load_base_functionality
from homeassistant.components.ecowitt import binary_sensor, sensor
from homeassistant.config_entries import ConfigEntries, ConfigEntry
from homeassistant.core import HomeAssistant
from homeassistant.helpers import device_registry, entity_registry
from homeassistant.helpers.entity_platform import EntityPlatform
from homeassistant.util.unit_system import METRIC_SYSTEM

# What the library works out, in the order of `calc.py`: it never comes from a station.
METRIC = {
    Type.TEMPERATURE_C, Type.RAIN_COUNT_MM, Type.RAIN_RATE_MM, Type.SPEED_KPH,
    Type.PRESSURE_HPA, Type.LUX, Type.LIGHTNING_DISTANCE_MILES,
}
WORKED_OUT = {key for key, one in SENSOR_MAP.items() if one.stype in METRIC} | {
    key for key in SENSOR_MAP if key.startswith(("dewpoint", "windchill", "tempfeels"))
}


NONE = SENSOR_MAP["runtime"]


def recorded(path):
    """The messages in the tests of the library."""
    for function in ast.parse(pathlib.Path(path).read_text()).body:
        if not isinstance(function, ast.FunctionDef):
            continue
        compare = next(n.test for n in function.body if isinstance(n, ast.Assert))
        values = ast.literal_eval(compare.comparators[0])
        yield {
            # The library has made percent of the bars of a battery.
            key: str(value // 20 if SENSOR_MAP.get(key, NONE).stype == Type.BATTERY_PERCENTAGE
                     else value)
            for key, value in values.items() if key not in WORKED_OUT and key != "PASSKEY"
        }


def made_up(row, keys):
    """A message with `keys`, as a station could send it."""
    message = {"stationtype": "GW2000A_V3.1.2", "model": "GW2000A", "freq": "868M"}
    numbers = {
        Type.PRESSURE_INHG: lambda: f"{row.uniform(25, 31):.3f}",
        Type.VPD_INHG: lambda: f"{row.uniform(0, 2):.3f}",
        Type.RAIN_COUNT_INCHES: lambda: f"{row.choice([0, row.uniform(0, 40)]):.3f}",
        Type.RAIN_RATE_INCHES: lambda: f"{row.choice([0, row.uniform(0, 4)]):.3f}",
        Type.HUMIDITY: lambda: str(row.randint(1, 100)),
        Type.DEGREE: lambda: str(row.randint(0, 359)),
        Type.SPEED_MPH: lambda: f"{row.choice([0, row.uniform(0, 80)]):.2f}",
        Type.TEMPERATURE_F: lambda: f"{row.uniform(-30, 120):.2f}",
        Type.WATT_METERS_SQUARED: lambda: f"{row.uniform(0, 1200):.2f}",
        Type.UV_INDEX: lambda: str(row.randint(0, 12)),
        Type.TIMESTAMP: lambda: str(row.randint(1_700_000_000, 1_800_000_000)),
        Type.LEAK: lambda: str(row.randint(0, 1)),
        Type.BATTERY_BINARY: lambda: str(row.randint(0, 1)),
        Type.RAIN_STATE: lambda: str(row.randint(0, 1)),
        Type.BATTERY_PERCENTAGE: lambda: str(row.randint(0, 5)),
        Type.BATTERY_VOLTAGE: lambda: f"{row.uniform(1, 3.3):.2f}",
        Type.VOLTAGE: lambda: f"{row.uniform(0, 5.5):.1f}",
    }
    for kind in (Type.PM1, Type.PM4, Type.PM10, Type.PM25):
        numbers[kind] = lambda: f"{row.uniform(0, 200):.1f}"
    for key in keys:
        number = numbers.get(SENSOR_MAP[key].stype, lambda: str(row.randint(0, 100)))
        message[key] = number()
    return message


def messages(path):
    yield from recorded(path)
    row = random.Random(1)
    keys = [key for key in SENSOR_MAP if key not in WORKED_OUT]
    # All of them, but one of two with the same name: the second gets another entity id.
    yield made_up(row, [key for key in keys if not key.startswith("soil_ec")])
    yield made_up(row, [key for key in keys if key.startswith("soil_ec")])
    # Those of the weather, in all kinds of weather.
    weather = ["tempf", "humidity", "windspeedmph", "tempinf", "humidityin", "temp1f", "humidity1"]
    for number in range(150):
        message = made_up(row, weather)
        # Every other one is where one formula ends and the next one begins.
        if number % 2:
            message["tempf"] = row.choice(["49.99", "50.00", "50.01", "79.99", "80.00", "80.01"])
            message["windspeedmph"] = row.choice(["0.00", "2.50", "2.99", "3.00", "3.01", "9.00"])
        yield message


async def answer(message, number):
    """What Home Assistant has after `message`."""
    with tempfile.TemporaryDirectory() as folder:
        hass = HomeAssistant(folder)
        hass.config.units = METRIC_SYSTEM
        loader.async_setup(hass)
        hass.config_entries = ConfigEntries(hass, {})
        await async_load_base_functionality(hass)
        entry = ConfigEntry(
            data={}, discovery_keys={}, domain="ecowitt", minor_version=1, options={},
            source="user", subentries_data=None, title="Ecowitt", unique_id=None, version=1,
        )
        hass.config_entries._entries[entry.entry_id] = entry
        entry.runtime_data = listener = EcoWittListener()
        for domain, part in (("sensor", sensor), ("binary_sensor", binary_sensor)):
            platform = EntityPlatform(
                hass=hass, logger=logging.getLogger(domain), domain=domain, platform=part,
                platform_name="ecowitt", scan_interval=timedelta(seconds=30),
                entity_namespace=None,
            )
            await platform.async_setup_entry(entry)
        key = f"{0x5E005300 + number:032X}"
        message = {"PASSKEY": key, **message}
        listener.process_data(message)
        await hass.async_block_till_done()
        entities, off = {}, []
        for one in entity_registry.async_get(hass).entities.values():
            unique_id = one.unique_id.removeprefix(f"{key}-")
            state = hass.states.get(one.entity_id)
            if state is None:
                off.append(unique_id)
                continue
            entities[unique_id] = {
                "entity_id": one.entity_id,
                "name": one.original_name,
                "state": state.state,
                "attributes": {
                    name: value for name, value in json.loads(state_as_json(state)).items()
                    if name != "friendly_name"
                },
            }
        devices = device_registry.async_get(hass).devices
        device = {
            name: getattr(next(iter(devices)), name)
            for name in ("name", "model", "manufacturer", "sw_version")
        }
        await hass.async_stop(force=True)
    return {"message": message, "device": device, "entities": entities, "off": off}


def state_as_json(state):
    return json.dumps(dict(state.attributes), default=str)


async def main():
    lines = []
    for number, message in enumerate(messages(sys.argv[1])):
        one = await answer(message, number)
        # What they look like does not change: for the weather the states are enough.
        if number >= 5:
            one = {
                "message": one["message"],
                "states": {key: it["state"] for key, it in one["entities"].items()},
            }
        lines.append(json.dumps(one, ensure_ascii=False))
    print("[" + ",\n".join(lines) + "]")


asyncio.run(main())
