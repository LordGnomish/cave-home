# SPDX-License-Identifier: Apache-2.0
"""What Home Assistant makes of random settings and random histories.

It writes `home_assistant.json` next to it, which the tests compare with what
this crate makes of the same. It runs the code of Home Assistant itself, in the
release that `parity.manifest.toml` names, and stops with another one:

    uv venv --python 3.14 /tmp/ask
    uv pip install --python /tmp/ask/bin/python \
        homeassistant==2026.12.3 sqlalchemy psutil-home-assistant fnv-hash-fast numpy
    /tmp/ask/bin/python tests/data/ask_home_assistant.py

With the name of a file it writes that instead, whatever its release is: so two
releases can be compared.

The histories, the ids and the settings are made up here; the dice are the same
in every run.
"""

import datetime as dt
import json
import random
import re
import sys
from pathlib import Path
from unittest import mock

from homeassistant.components.recorder import statistics
from homeassistant.components.sensor import recorder as sensor
from homeassistant.const import __version__
from homeassistant.core import State
from homeassistant.helpers.entityfilter import generate_filter

HERE = Path(__file__).resolve().parent
FIVE_MINUTES = 300
WINDOWS = 6
START = dt.datetime(2026, 1, 5, tzinfo=dt.UTC)
ID = "sensor.one"

KINDS = ["light", "sensor", "lock"]
IDS = ["light.a", "light.hall", "sensor.a", "sensor.a_1", "sensor.b_1", "lock.c"]
GLOBS = ["*", "*.a*", "sensor.*_1", "l*", "*.?", "*[!a]", "lock.c", "nothing*"]

# What a device could say, whether it is a number or not.
TEXTS = ["5", "-5", "+5", "5.", ".5", "05", "1e3", "1E-2", "nan", "inf", "-inf",
         "", " 5", "1,5", "0x10", "on", "unknown", "-0", "5 kWh", "1e400"]


def choices(dice, from_what, most):
    """Some of them, often none."""
    count = max(0, dice.randint(-most, most))
    return dice.sample(from_what, min(count, len(from_what)))


def filters(dice):
    """Who is recorded, for lists that name something twice as well."""
    cases = []
    for _ in range(600):
        include = [choices(dice, KINDS, 2), choices(dice, IDS, 2), choices(dice, GLOBS, 2)]
        exclude = [choices(dice, KINDS, 2), choices(dice, IDS, 2), choices(dice, GLOBS, 2)]
        wanted = generate_filter(
            include[0], include[1], exclude[0], exclude[1], include[2], exclude[2]
        )
        cases.append([include, exclude, [bool(wanted(one)) for one in IDS]])
    return cases


def number(dice, kind, last):
    if kind == "measurement_angle":
        return dice.randint(0, 3599) / 10
    if kind == "measurement":
        return dice.randint(-200, 400) / 10
    # A meter goes on, a little back, far back, or below 0.
    step = dice.choice([1, 1, 1, 2, 5, 30, -0.2, -0.1, -last * 0.5, -last, -last - 3])
    return round(last + step, 1)


def history(dice, kind):
    """Seconds since the start, what was said, and `last_reset` if the meter
    says it."""
    says_reset = kind in ("total", "total_increasing") and dice.random() < 0.6
    seconds, last, reset, states = -60, 100.0, 0, []
    while seconds < WINDOWS * FIVE_MINUTES:
        # Home Assistant goes on with the last number when there is none, and
        # this crate does not: that is not compared.
        if states and dice.random() < 0.15 and kind.startswith("total"):
            text = dice.choice(["unavailable", "unknown"])
        else:
            if says_reset and dice.random() < 0.2:
                reset += 1
            last = number(dice, kind, last)
            text = str(last)
        states.append([seconds, text, f"2026-01-0{1 + reset % 9}" if says_reset else None])
        seconds += dice.randint(1, 200)
    return states


def compiled(kind, states):
    """The statistics of each five minutes."""

    def state(at, text, reset):
        when = START + dt.timedelta(seconds=at)
        about = {"state_class": kind, **({"last_reset": reset} if reset else {})}
        return State(ID, text, about, when, when, when)

    all_states = [state(*one) for one in states]
    results, last = [], {}
    for place in range(WINDOWS):
        begin = START + dt.timedelta(seconds=place * FIVE_MINUTES)
        end = begin + dt.timedelta(seconds=FIVE_MINUTES)
        before = [one for one in all_states if one.last_updated <= begin][-1:]
        within = [one for one in all_states if begin < one.last_updated < end]
        hass = mock.Mock(data={})
        with (
            mock.patch.object(sensor, "_get_sensor_states", return_value=all_states[-1:]),
            mock.patch.object(
                sensor.history,
                "get_full_significant_states_with_session",
                return_value={ID: before + within},
            ),
            mock.patch.object(sensor, "get_instance"),
            mock.patch.object(sensor, "entity_sources", return_value={}),
            mock.patch.object(sensor, "_suggest_report_issue", return_value=""),
            mock.patch.object(sensor.statistics, "get_metadata_with_session", return_value={}),
            mock.patch.object(
                sensor.statistics,
                "get_latest_short_term_statistics_with_session",
                return_value=last,
            ),
        ):
            answer = sensor.compile_statistics(hass, None, begin, end, {})
        stat = answer.platform_stats[0]["stat"] if answer.platform_stats else {}
        if "sum" in stat:
            reset = stat.get("last_reset")
            reset = reset.timestamp() if reset else None
            last = {ID: [{"sum": stat["sum"], "state": stat["state"], "last_reset": reset}]}
        names = ["mean", "min", "max", "mean_weight", "sum"]
        results.append([stat.get(name) for name in names])
    return results


def is_number(text):
    fake = State(ID, "0", {})
    fake.state = text
    return bool(sensor._entity_history_to_float_and_state([fake]))


def main():
    manifest = (HERE / "../../parity.manifest.toml").read_text()
    release = re.search(r"home-assistant/core (\S+)", manifest)[1]
    if release != __version__ and len(sys.argv) == 1:
        sys.exit(f"this is {__version__}, and the manifest names {release}")
    dice = random.Random(2026)
    kinds = ["measurement", "measurement_angle", "total", "total_increasing"]
    histories = []
    for turn in range(240):
        kind = kinds[turn % len(kinds)]
        states = history(dice, kind)
        histories.append([kind, states, compiled(kind, states)])
    asked = {
        "release": __version__,
        "ids": IDS,
        "filters": filters(dice),
        "histories": histories,
        "numbers": [[text, is_number(text)] for text in TEXTS],
    }
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE / "home_assistant.json"
    rows = ",\n".join(f"{json.dumps(key)}: {json.dumps(value)}" for key, value in asked.items())
    out.write_text("{\n" + rows + "\n}\n")


main()
