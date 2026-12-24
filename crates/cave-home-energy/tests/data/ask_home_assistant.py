# SPDX-License-Identifier: Apache-2.0
"""Asks Home Assistant, in the release that `parity.manifest.toml` names, what
the meters of a made-up house have counted, hour by hour and day by day, and its
page for energy where that has come from. The states of the house and the answers
go to `energy.json`.

Both are Home Assistant's own code: the statistics of its recorder in Python, and
of its page (home-assistant-frontend, Apache-2.0) the functions that add the
sources up and share them out, taken out of the file as it is delivered and run
by Node.js. Nothing of that file is kept here.

It is not part of the tests of the crate, which read the answers. To ask again,
with RELEASE for the release:

    uv venv -p 3.14 venv
    uv pip install -p venv/bin/python homeassistant==RELEASE \\
        home-assistant-frontend==20261125.7 sqlalchemy fnv-hash-fast psutil-home-assistant \\
        paho-mqtt==2.1.0 numpy==2.3.2 pytest pytest-asyncio pytest-aiohttp \\
        pytest-cov pytest-freezer pytest-socket pytest-timeout \\
        pytest-unordered pytest-xdist respx requests-mock syrupy
    uv pip install -p venv/bin/python --no-deps \\
        pytest-homeassistant-custom-component==0.13.375
    venv/bin/python ask_home_assistant.py
"""

if __name__ == "__main__":
    import sys

    # Home Assistant wants to be first.
    import homeassistant.components.logger as logger
    import pytest
    from homeassistant.components.logger import helpers

    # The helper for pytest looks for it in the old place.
    logger._clear_logger_overwrites = helpers._clear_logger_overwrites
    options = ["-q", "-p", "no:cacheprovider", "--asyncio-mode=auto"]
    sys.exit(pytest.main([*options, __file__, *sys.argv[1:]]))

import datetime
import json
import pathlib
import random
import subprocess
from zoneinfo import ZoneInfo

import hass_frontend
import pytest
from homeassistant.components.recorder import get_instance
from homeassistant.components.recorder.statistics import statistics_during_period
from homeassistant.setup import async_setup_component
from pytest_homeassistant_custom_component.components.recorder.common import (
    async_wait_recording_done,
    do_adhoc_statistics,
)

HERE = pathlib.Path(__file__).parent
ZONE = ZoneInfo("Europe/Berlin")
UTC = datetime.UTC
FIVE_MINUTES = datetime.timedelta(minutes=5)

# The sensor, its unit, its class and how many decimals it has.
METERS = {
    "sensor.grid_in": ("kWh", "total_increasing", 2),
    "sensor.grid_out": ("Wh", "total_increasing", 0),
    "sensor.roof_south": ("kWh", "total_increasing", 3),
    "sensor.roof_north": ("MWh", "total_increasing", 5),
    "sensor.battery_out": ("kWh", "total", 2),
    "sensor.battery_in": ("kWh", "total_increasing", 2),
}
IN_KWH = {"Wh": 0.001, "kWh": 1.0, "MWh": 1000.0}
PREFERENCES = {
    "energy_sources": [
        {
            "type": "grid",
            "stat_energy_from": "sensor.grid_in",
            "stat_energy_to": "sensor.grid_out",
        },
        {"type": "solar", "stat_energy_from": "sensor.roof_south"},
        {"type": "solar", "stat_energy_from": "sensor.roof_north"},
        {
            "type": "battery",
            "stat_energy_from": "sensor.battery_out",
            "stat_energy_to": "sensor.battery_in",
        },
    ],
    "device_consumption": [],
}


def house(first, days):
    """What the meters say, from the day `first` on: the time, the meter, and the
    state. A day with 23 and one with 25 hours have as many hours of a house."""
    dice = random.Random(first)
    start = datetime.datetime.fromisoformat(first).replace(tzinfo=ZONE)
    end = (start.replace(tzinfo=None) + datetime.timedelta(days=days)).replace(
        tzinfo=ZONE
    )
    counted = {meter: dice.uniform(100, 6000) for meter in METERS}
    counted["sensor.roof_south"] = 0.0
    charge, states = 4.0, []
    now, day = start.astimezone(UTC), None
    replaced = start.astimezone(UTC) + datetime.timedelta(hours=37, minutes=20)
    step = datetime.timedelta(minutes=10)
    while now < end.astimezone(UTC):
        local = now.astimezone(ZONE)
        if day not in (None, local.date()):
            # This inverter counts each day from 0.
            counted["sensor.roof_south"] = 0.0
        day = local.date()
        if replaced and now >= replaced:
            # Somebody from the company for the grid has brought a new meter.
            counted["sensor.grid_in"], replaced = 0.0, None
        height = max(0.0, 1 - ((local.hour + local.minute / 60 - 13) / 6) ** 2)
        south, north = height * dice.uniform(0, 1.0), height * dice.uniform(0, 0.4)
        takes = dice.choice([0.03, 0.06, 0.1, 0.5]) + dice.uniform(0, 0.05)
        over = south + north - takes
        into = min(max(over, 0.0), 0.5, 10 - charge)
        out = min(max(-over, 0.0), 0.4, charge)
        if dice.random() < 0.05:
            # The battery is made ready from the grid, or sells what it has.
            into, out = into + 0.2, out
        if dice.random() < 0.05:
            out += min(charge, 0.3)
        charge += into - out
        from_grid = takes - south - north + into - out
        for meter, amount in {
            "sensor.grid_in": max(from_grid, 0.0),
            "sensor.grid_out": max(-from_grid, 0.0),
            "sensor.roof_south": south,
            "sensor.roof_north": north,
            "sensor.battery_out": out,
            "sensor.battery_in": into,
        }.items():
            counted[meter] += amount
            unit, _, decimals = METERS[meter]
            says = counted[meter] / IN_KWH[unit]
            if dice.random() < 0.01:
                # It is a little less for once.
                says = max(0.0, says - 2 * 10**-decimals)
            state = f"{says:.{decimals}f}"
            if dice.random() < 0.02:
                state = "unavailable"
            at = now + datetime.timedelta(milliseconds=dice.randrange(590_000))
            states.append((at, meter, state))
        now += step
    states.sort()
    return start, end, states


SHARE = r"""
const { readdirSync, readFileSync } = require("fs");
const [folder, name] = process.argv.slice(1);
const asked = JSON.parse(readFileSync(0, "utf8"));
// The one file that shares the energy out. Its short names are those of this
// release.
const files = readdirSync(folder).filter((file) => file.endsWith(".js"));
const texts = files.map((file) => readFileSync(`${folder}/${file}`, "utf8"));
const text = texts.find((text) => text.includes("xt=(0,p.A)(t=>({summedData:Wt(t)"));
const between = (from, to) => {
  const start = text.indexOf(from);
  return text.slice(start, text.indexOf(to, start));
};
const code = [
  between('P=["grid_to_battery"', ",F=t=>"),
  between("H=t=>{if(!$(t))", ",J=t=>"),
  between("Wt=(t,e)=>", ",Ot="),
  between("zt=t=>", ",Nt="),
].join(",");
const [sum, share] = new Function(`const ${code}; return [Wt, zt];`)();
const answers = asked.map(({ prefs, stats }) => {
  const summed = sum({ prefs, stats });
  return { summed, shared: share(summed) };
});
console.log(JSON.stringify(answers));
"""


def share(asked):
    """What the page of Home Assistant makes of the statistics in `asked`."""
    folder = pathlib.Path(hass_frontend.where()) / "frontend_latest"
    node = ["node", "-e", SHARE, str(folder)]
    done = subprocess.run(
        node, input=json.dumps(asked), capture_output=True, text=True, check=True
    )
    return json.loads(done.stdout)


CASES = []


# The first day, how many there are, and what is asked for: the first day of it, how
# many, and how long a part of it is. That is an hour for one day and a day for more
# (`getSuggestedPeriod`, `data/energy.ts`).
@pytest.mark.parametrize(
    ("first", "days", "asked"),
    [
        ("2026-03-26", 5, [(1, 1, "hour"), (3, 1, "hour"), (0, 5, "day")]),
        ("2026-10-23", 4, [(1, 1, "hour"), (2, 1, "hour"), (0, 4, "day")]),
    ],
)
async def test_ask(recorder_mock, hass, freezer, first, days, asked):
    await hass.config.async_set_time_zone("Europe/Berlin")
    start, end, states = house(first, days)
    freezer.move_to(start)
    assert await async_setup_component(hass, "sensor", {})
    for at, meter, state in states:
        freezer.move_to(at)
        unit, counts, _ = METERS[meter]
        attributes = {
            "device_class": "energy",
            "state_class": counts,
            "unit_of_measurement": unit,
        }
        hass.states.async_set(meter, state, attributes)
    freezer.move_to(end)
    await async_wait_recording_done(hass)
    window = start.astimezone(UTC)
    while window < end.astimezone(UTC):
        do_adhoc_statistics(hass, start=window)
        window += FIVE_MINUTES
    await async_wait_recording_done(hass)
    answers = []
    for later, count, period in asked:
        day = [
            (start.replace(tzinfo=None) + datetime.timedelta(days=many)).replace(
                tzinfo=ZONE
            )
            for many in (later, later + count)
        ]
        stats = await get_instance(hass).async_add_executor_job(
            statistics_during_period,
            hass,
            day[0].astimezone(UTC),
            day[1].astimezone(UTC),
            set(METERS),
            period,
            {"energy": "kWh"},
            {"change"},
        )
        for rows in stats.values():
            for row in rows:
                row["start"], row["end"] = (
                    round(row["start"] * 1000),
                    round(row["end"] * 1000),
                )
        [answer] = share([{"prefs": PREFERENCES, "stats": stats}])
        answers.append(
            {
                "from": round(day[0].timestamp() * 1000),
                "to": round(day[1].timestamp() * 1000),
                "period": period,
                "sums": answer["summed"],
                "shares": answer["shared"],
            }
        )
    CASES.append(
        {
            "zone": "Europe/Berlin",
            "meters": {meter: list(about[:2]) for meter, about in METERS.items()},
            "states": [
                [round(at.timestamp() * 1000), meter, state]
                for at, meter, state in states
            ],
            "asked": answers,
        }
    )


SHARES = []


def test_share():
    """Every way in which the energy of an hour can come and go."""
    dice = random.Random(1)
    names = ["from_grid", "to_grid", "solar", "to_battery", "from_battery"]
    amounts = [0, 0, 0.5, 1, 2, 3, 7.25, -0.1]
    asked = []
    for _ in range(300):
        flows = {name: dice.choice(amounts) for name in names}
        ids = dict(zip(names, METERS, strict=False))
        prefs = {
            "energy_sources": [
                {
                    "type": "grid",
                    "stat_energy_from": ids["from_grid"],
                    "stat_energy_to": ids["to_grid"],
                },
                {"type": "solar", "stat_energy_from": ids["solar"]},
                {
                    "type": "battery",
                    "stat_energy_from": ids["from_battery"],
                    "stat_energy_to": ids["to_battery"],
                },
            ]
        }
        stats = {
            ids[name]: [{"start": 1, "change": flow}] for name, flow in flows.items()
        }
        asked.append(({"prefs": prefs, "stats": stats}, flows))
    for (_, flows), answer in zip(
        asked, share([question for question, _ in asked]), strict=True
    ):
        total = answer["shared"]["total"]
        parts = ("used_total", "used_solar", "used_battery", "used_grid")
        SHARES.append([list(flows.values()), [total[part] for part in parts]])


def test_write():
    assert len(CASES) == 2
    lines = [json.dumps(case, separators=(",", ":")) for case in CASES]
    text = '{"cases":[\n' + ",\n".join(lines) + '\n],"shares":'
    text += json.dumps(SHARES, separators=(",", ":")) + "}\n"
    (HERE / "energy.json").write_text(text)
