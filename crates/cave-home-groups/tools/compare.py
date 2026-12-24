#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Ask Home Assistant what becomes of the groups in `tests/compared`.

`groups.yaml` there is a list of homes: a configuration with groups, what their
members are at the start, what they become, and what somebody asks a group for.
This plays them in the release that `parity.manifest.toml` names, and writes to
`groups.json` what each group shows after every step and what its members are
asked for. What a sensor makes of two hundred lists of numbers goes to
`numbers.json`, and which groups there are, with what settings, to `words.json`.
The tests of the crate compare with that. Groups of calendars are a part of
cave-home-calendar, and so are their cases. CI does not run this.

    python3 crates/cave-home-groups/tools/compare.py

`tools/home_assistant.py` says what it needs. What a home here does otherwise on
purpose stands in the case, below `here` in its step, and the test says when
both do the same again.

It also writes `units/table.rs` of cave-home-hub: what the units of a number are
worth in one another. `cargo fmt` puts that in order.
"""

import importlib
import json
import pathlib
import pkgutil
import random
import sys
from unittest.mock import MagicMock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[3] / "tools"))

import home_assistant
from home_assistant import Clock, new_home, parsed, plain, settle

CRATE, ORIGIN = home_assistant.begin(__file__)
CASES = CRATE / "tests" / "compared"
UNITS = CRATE.parent / "cave-home-hub" / "src" / "units" / "table.rs"
CALENDARS = CRATE.parent / "cave-home-calendar" / "tests" / "compared"


class Case:
    def __init__(self, case):
        self.case, self.answers, self.calls = case, [], []
        steps = case.get("steps", [])
        self.members = set(case["members"]) | {step["state"] for step in steps if "state" in step}

    def show(self, **more):
        states = {}
        for state in self.hass.states.async_all():
            if state.entity_id in self.members:
                continue
            state = plain(state.as_dict())
            # Nothing at all is not there in this home.
            there = {name: value for name, value in state["attributes"].items() if value is not None}
            states[state["entity_id"]] = {"state": state["state"], "attributes": there}
        self.answers.append({"states": dict(sorted(states.items())), **more})

    def asked(self):
        """What each member was asked for, by its id: the service of its kind,
        and what it was told."""
        asked = {}
        # The first one is the call for the group.
        for data in self.calls[1:]:
            data = plain(data)
            # What says nothing is not said here.
            told = {name: value for name, value in data["service_data"].items() if value != {}}
            whom = told.pop("entity_id", [])
            for name in whom if isinstance(whom, list) else [whom]:
                if name in self.members:
                    asked.setdefault(name, []).append([data["service"], told])
        return dict(sorted(asked.items()))

    async def play(self, loop, folder):
        from homeassistant.core import callback
        from homeassistant.setup import async_setup_component

        Clock.now = home_assistant.datetime(2026, 3, 2, 10, tzinfo=home_assistant.UTC)
        self.hass = hass = await new_home(folder)
        try:
            # The players bring pictures for a page, which nobody opens here.
            hass.config.components |= {"http"}
            hass.http = MagicMock()
            hass.bus.async_listen(
                "call_service", callback(lambda event: self.calls.append(dict(event.data)))
            )
            await async_setup_component(hass, "homeassistant", {})
            for name, state in self.case["members"].items():
                # One after the other: a group can be what the last one says.
                Clock.now += home_assistant.timedelta(milliseconds=1)
                hass.states.async_set(name, state["state"], state.get("attributes", {}))
            config = parsed(self.case["config"])
            # The old form has to be there before those that look at it.
            for name in sorted(config, key=lambda name: name != "group"):
                if not await async_setup_component(hass, name, config):
                    return "refused"
            await hass.async_block_till_done()
            await hass.async_start()
            if not any(state.entity_id not in self.members for state in hass.states.async_all()):
                return "refused"
            self.show()
            for step in self.case.get("steps", []):
                await self.step(step)
            return self.answers
        finally:
            await hass.async_stop(force=True)

    async def step(self, step):
        hass, more = self.hass, {}
        Clock.now += home_assistant.timedelta(seconds=1)
        if "state" in step:
            hass.states.async_set(step["state"], step["is"], step.get("attributes", {}))
        elif "gone" in step:
            hass.states.async_remove(step["gone"])
        else:
            self.calls.clear()
            domain, service = step["call"].split(".")
            try:
                await hass.services.async_call(domain, service, step["data"], blocking=True)
            except Exception:
                more["error"] = True
        # A group that is in another one is heard a moment later.
        await settle()
        if "call" in step and (asked := self.asked()):
            more["asked"] = asked
        self.show(**more)


async def calendars(case, loop, folder):
    """What groups of calendars show, and which events they answer with."""
    from homeassistant.components.calendar import CalendarEntity, CalendarEvent
    from homeassistant.exceptions import HomeAssistantError
    from homeassistant.setup import async_setup_component
    from homeassistant.util import dt as dt_util

    def moment(text):
        if "T" in text:
            return dt_util.as_local(dt_util.parse_datetime(text))
        return dt_util.parse_date(text)

    class Fixed(CalendarEntity):
        """A calendar that somebody has read already, or not."""

        _attr_should_poll = False

        def __init__(self, name, events):
            self.entity_id, self._attr_available = f"calendar.{name}", events is not None
            events = [{**event, "start": moment(event["start"]), "end": moment(event["end"])} for event in events or []]
            self.events = [CalendarEvent(**event) for event in events]

        @property
        def event(self):
            ahead = [event for event in self.events if event.end_datetime_local > dt_util.now()]
            return min(ahead, key=lambda event: event.start_datetime_local, default=None)

        async def async_get_events(self, hass, start, end):
            return [
                event
                for event in self.events
                if event.start_datetime_local < end and event.end_datetime_local > start
            ]

    Clock.now = home_assistant.datetime.fromisoformat(case["at"])
    hass = await new_home(folder, case["zone"])
    # The page for calendars is not opened here.
    hass.config.components |= {"http", "frontend"}
    hass.http = MagicMock()
    groups = [{"platform": "group", **group} for group in case["groups"]]
    await async_setup_component(hass, "homeassistant", {})
    await async_setup_component(hass, "calendar", {"calendar": groups})
    members = [Fixed(name, events) for name, events in case["calendars"].items()]
    await hass.data["calendar"].async_add_entities(members)
    await hass.async_block_till_done()
    await hass.async_start()
    ids = {member.entity_id for member in members}
    shown = []

    def show(**more):
        states = [plain(state.as_dict()) for state in hass.states.async_all() if state.entity_id not in ids]
        states = {state["entity_id"]: {name: state[name] for name in ("state", "attributes")} for state in states}
        shown.append({"states": dict(sorted(states.items())), **more})

    show()
    answers = {}
    for state in hass.states.async_all():
        if state.entity_id not in ids:
            data = {**case["asks"], "entity_id": state.entity_id}
            try:
                answer = await hass.services.async_call(
                    "calendar", "get_events", data, blocking=True, return_response=True
                )
                answers[state.entity_id] = plain(answer).get(state.entity_id)
            except HomeAssistantError:
                answers[state.entity_id] = None
    shown[0]["answers"] = dict(sorted(answers.items()))
    for step in case.get("steps", []):
        await loop.pass_time(step["pass"])
        show()
    await hass.async_stop(force=True)
    return shown


async def numbers(_, folder):
    """What the groups of five sensors say, for two hundred times that these say
    something: the states of the sensors, and that of the group of each type."""
    from homeassistant.components.group.sensor import SENSOR_TYPES
    from homeassistant.setup import async_setup_component

    sensors = [f"sensor.s_{number}" for number in range(1, 6)]
    groups = [
        {"platform": "group", "type": kind, "name": kind, "ignore_non_numeric": True, "entities": sensors}
        for kind in SENSOR_TYPES.values()
    ]
    Clock.now = home_assistant.datetime(2026, 3, 2, 10, tzinfo=home_assistant.UTC)
    hass = await new_home(folder)
    await async_setup_component(hass, "homeassistant", {})
    await async_setup_component(hass, "sensor", {"sensor": groups})
    await hass.async_block_till_done()
    await hass.async_start()
    rolls, rounds = random.Random(1), []
    for _ in range(200):
        size, digits = 10.0 ** rolls.randint(-3, 6), rolls.randint(0, 4)
        said = [str(round(rolls.uniform(-size, size), digits)) for _ in sensors]
        for place in range(rolls.randint(0, 4)):
            said[place] = rolls.choice(["unknown", said[place]])
        rolls.shuffle(said)
        for name, state in zip(sensors, said):
            Clock.now += home_assistant.timedelta(seconds=1)
            hass.states.async_set(name, state)
        await settle()
        there = {kind: hass.states.get(f"sensor.{kind}").state for kind in SENSOR_TYPES.values()}
        rounds.append({"said": said, "there": there})
    await hass.async_stop(force=True)
    return rounds


def words():
    """The kinds of groups, each with its settings, and what some of these can be."""
    from homeassistant.components import group
    from homeassistant.components.binary_sensor import BinarySensorDeviceClass
    from homeassistant.components.cover import CoverDeviceClass
    from homeassistant.components.group.sensor import SENSOR_TYPES
    from homeassistant.components.sensor import SensorDeviceClass, SensorStateClass

    found = {}
    for module in pkgutil.iter_modules(group.__path__):
        platform = importlib.import_module(f"{group.__name__}.{module.name}")
        if hasattr(platform, "PLATFORM_SCHEMA"):
            schema = platform.PLATFORM_SCHEMA
            while not isinstance(schema.schema, dict):
                schema = schema.schema
            found[module.name] = {str(name): [] for name in sorted(schema.schema, key=str)}
    found["group"] = {str(name): [] for name in sorted(group.GROUP_SCHEMA.validators[0].schema, key=str)}
    found["sensor"]["type"] = list(SENSOR_TYPES.values())
    for name, setting, can_be in (
        ("binary_sensor", "device_class", BinarySensorDeviceClass),
        ("cover", "device_class", CoverDeviceClass),
        ("sensor", "device_class", SensorDeviceClass),
        ("sensor", "state_class", SensorStateClass),
    ):
        found[name][setting] = sorted(word.value for word in can_be)
    return found


def number(value):
    """A number as it is written in Rust, with `_` after each three digits."""
    text, _, power = repr(value).partition("e")
    whole, _, rest = text.partition(".")
    rest = "_".join(rest[i : i + 3] for i in range(0, len(rest), 3)) or "0"
    return f"{int(whole):_}.{rest}" + (f"e{power}" if power else "")


def units():
    """`units/table.rs`"""
    from homeassistant.components.sensor.const import (
        DEVICE_CLASS_UNITS,
        UNIT_CONVERTERS,
        SensorDeviceClass,
    )
    from homeassistant.util.unit_conversion import SpeedConverter, TemperatureConverter

    families = {}
    for device_class, converter in UNIT_CONVERTERS.items():
        families.setdefault(converter, []).append(device_class.value)
    lines = [
        "// SPDX-License-Identifier: Apache-2.0",
        "// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant",
        "//! What the units of a number are worth in one another, written by",
        "//! `tools/compare.py` of cave-home-groups from `util/unit_conversion.py` and",
        f"//! `components/sensor/const.py` of {ORIGIN}.",
        "",
        "use super::Family;",
        "",
        "/// The kinds of values whose units can be converted.",
        "pub const FAMILIES: &[Family] = &[",
    ]
    for converter, classes in families.items():
        # A temperature has another zero, and Beaufort no straight line.
        if converter is TemperatureConverter:
            continue
        lines += ["    Family {", f"        classes: &{json.dumps(sorted(classes))},", "        units: &["]
        for unit in sorted(converter.VALID_UNITS, key=lambda unit: str(unit or "")):
            if converter is SpeedConverter and unit == "Beaufort":
                continue
            ratio = float(converter._UNIT_CONVERSION[unit])
            inverse = unit in converter._UNIT_INVERSES
            name = json.dumps(str(unit or ""), ensure_ascii=False)
            lines.append(f"            ({name}, {number(ratio)}, {json.dumps(inverse)}),")
        lines += ["        ],", "    },"]
    lines += [
        "];",
        "",
        "/// The units of those that cannot be converted.",
        "pub const OTHERS: &[(&str, &[&str])] = &[",
    ]
    for device_class, known in DEVICE_CLASS_UNITS.items():
        if device_class not in UNIT_CONVERTERS:
            known = json.dumps(sorted(str(unit or "") for unit in known), ensure_ascii=False)
            lines.append(f"    ({json.dumps(device_class.value)}, &{known}),")
    without = sorted(kind.value for kind in SensorDeviceClass if kind not in DEVICE_CLASS_UNITS)
    lines += [
        "];",
        "",
        "/// The kinds that say nothing about a unit.",
        f"pub const WITHOUT_UNITS: &[&str] = &{json.dumps(without)};",
        "",
    ]
    UNITS.parent.mkdir(exist_ok=True)
    UNITS.write_text("\n".join(lines), encoding="utf-8")


def main():
    import yaml

    cases = yaml.safe_load((CASES / "groups.yaml").read_text(encoding="utf-8"))
    cases = {case["name"]: case for case in cases}
    answers = {name: home_assistant.play(Case(case).play) for name, case in cases.items()}
    home_assistant.write(CASES / "groups.json", ORIGIN, answers, cases)
    answers = {"five sensors": home_assistant.play(numbers)}
    home_assistant.write(CASES / "numbers.json", ORIGIN, answers)
    home_assistant.write(CASES / "words.json", ORIGIN, words())
    own = yaml.safe_load((CALENDARS / "groups.yaml").read_text(encoding="utf-8"))
    own = {case["name"]: case for case in own}
    answers = {
        name: home_assistant.play(lambda loop, folder: calendars(case, loop, folder), case["zone"])
        for name, case in own.items()
    }
    home_assistant.write(CALENDARS / "groups.json", ORIGIN, answers, own)
    units()
    print(len(cases), "homes")


if __name__ == "__main__":
    main()
