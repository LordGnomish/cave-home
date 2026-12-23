#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Ask Home Assistant what becomes of the cases in `tests/compared`.

Each `<name>.yaml` there is a list of homes: the text of a configuration, what
was worth what before the start, and what happens then. This plays them in Home
Assistant 2026.5.2 and writes what it shows after each step to `<name>.json`,
which the tests of the crate compare with. CI does not run this.

    python3.14 -m venv ha
    ha/bin/pip install homeassistant==2026.5.2
    ha/bin/python crates/cave-home-helpers/tools/compare.py [name ...]
"""

import asyncio
import datetime as date_and_time
import json
import logging
import os
import pathlib
import sys
import tempfile
import time

import yaml

UTC, timedelta = date_and_time.UTC, date_and_time.timedelta
REAL_DATE, REAL_DATETIME = date_and_time.date, date_and_time.datetime


class Clock:
    """What the computer shows, which the case says."""

    now = REAL_DATETIME(2026, 1, 1, tzinfo=UTC)


class IsReal(type):
    def __instancecheck__(cls, value):
        return isinstance(value, cls.__mro__[1])


class datetime(REAL_DATETIME, metaclass=IsReal):
    @classmethod
    def now(cls, tz=None):
        shown = Clock.now.astimezone(tz)
        return shown if tz else shown.replace(tzinfo=None)

    @classmethod
    def today(cls):
        return cls.now()


class date(REAL_DATE, metaclass=IsReal):
    @classmethod
    def today(cls):
        return datetime.now().date()


# Before Home Assistant is there and takes them.
date_and_time.datetime, date_and_time.date = datetime, date
time.time = lambda: Clock.now.timestamp()

CASES = pathlib.Path(__file__).resolve().parent.parent / "tests" / "compared"
START = "2026-03-02T10:00:00+00:00"

# The events that are compared.
OWN_EVENTS = ("timer.", "script_started", "test_event")


def shown(value):
    return value.isoformat() if hasattr(value, "isoformat") else str(value)


class Loop(asyncio.SelectorEventLoop):
    """An event loop whose time passes when the case says so."""

    passed = 0.0

    def time(self):
        return 1000.0 + self.passed


async def new_home(folder, zone):
    from homeassistant import loader
    from homeassistant.bootstrap import DATA_REGISTRIES_LOADED
    from homeassistant.config_entries import ConfigEntries
    from homeassistant.core import CoreState, HomeAssistant
    from homeassistant.helpers import (
        area_registry,
        category_registry,
        device_registry,
        entity,
        entity_registry,
        floor_registry,
        issue_registry,
        label_registry,
        restore_state,
        translation,
    )

    hass = HomeAssistant(folder)
    await hass.config.async_set_time_zone(zone)
    hass.config.latitude, hass.config.longitude = 0, 0
    hass.config_entries = ConfigEntries(hass, {})
    loader.async_setup(hass)
    entity.async_setup(hass)
    hass.data[loader.DATA_CUSTOM_COMPONENTS] = {}
    device_registry.async_setup(hass)
    for registry in (
        area_registry,
        category_registry,
        device_registry,
        entity_registry,
        floor_registry,
        issue_registry,
        label_registry,
        restore_state,
    ):
        await registry.async_load(hass, load_empty=True)
    if hasattr(translation, "async_setup"):
        translation.async_setup(hass)
    hass.data[DATA_REGISTRIES_LOADED] = None
    hass.set_state(CoreState.running)
    return hass


class Case:
    def __init__(self, case, loop):
        self.case, self.loop = case, loop
        self.now = datetime.fromisoformat(case.get("at", START)).astimezone(UTC)
        self.events, self.answers = [], []

    def set_clock(self, moment):
        self.now = Clock.now = moment

    async def settle(self):
        # Not until all is done: a script may wait for the clock.
        for _ in range(200):
            await asyncio.sleep(0)

    async def pass_time(self, seconds):
        end = self.loop.passed + seconds
        while True:
            due = [h.when() for h in self.loop._scheduled if not h.cancelled()]
            due = min((when - 1000.0 for when in due), default=end)
            step = max(min(due, end), self.loop.passed)
            self.set_clock(self.now + timedelta(seconds=step - self.loop.passed))
            self.loop.passed = step
            await self.settle()
            if due > end:
                break
        self.set_clock(self.now + timedelta(seconds=end - self.loop.passed))
        self.loop.passed = end

    def show(self, **more):
        states = {}
        for state in self.hass.states.async_all():
            text = json.dumps(state.as_dict(), default=shown)
            states[state.entity_id] = {
                name: json.loads(text)[name] for name in ("state", "attributes")
            }
        self.answers.append(
            {"states": dict(sorted(states.items())), "events": self.events, **more}
        )
        self.events = []

    def hear(self, event):
        if event.event_type.startswith(OWN_EVENTS):
            data = json.loads(json.dumps(dict(event.data), default=shown))
            self.events.append([event.event_type, data])

    async def play(self, folder):
        from homeassistant.core import State, callback
        from homeassistant.helpers import restore_state
        from homeassistant.setup import async_setup_component
        from homeassistant.util import dt as dt_util

        case = self.case
        self.set_clock(self.now)
        self.hass = hass = await new_home(folder, case.get("zone", "UTC"))
        try:
            for name, before in case.get("before", {}).items():
                state = State(name, before["state"], before.get("attributes", {}))
                restore_state.async_get(hass).last_states[name] = (
                    restore_state.StoredState(state, None, dt_util.utcnow())
                )
            for name, state in case.get("devices", {}).items():
                hass.states.async_set(name, state["state"], state.get("attributes", {}))
            hass.bus.async_listen("*", callback(lambda e: self.hear(e)))
            config = self.config(case["config"])
            await async_setup_component(hass, "homeassistant", {})
            is_right = True
            for name in config:
                is_right &= await async_setup_component(hass, name, config)
            await hass.async_block_till_done()
            if "scene" in config:
                # A scene that is wrong is only left out there.
                is_right &= bool(hass.states.async_entity_ids("scene"))
            if not is_right:
                return "refused"
            self.show()
            for step in case.get("steps", []):
                await self.step(step)
            return self.answers
        finally:
            if hass.services.has_service("script", "turn_off"):
                everything = {"entity_id": "all"}
                await hass.services.async_call("script", "turn_off", everything, True)
            await hass.async_stop(force=True)

    def config(self, text):
        from homeassistant.util.yaml import parse_yaml

        return parse_yaml(text) or {}

    async def step(self, step):
        import voluptuous
        from homeassistant.exceptions import HomeAssistantError

        hass, more = self.hass, {}
        if "pass" in step:
            await self.pass_time(step["pass"])
        elif "clock" in step:
            self.set_clock(datetime.fromisoformat(step["clock"]).astimezone(UTC))
        elif "state" in step:
            hass.states.async_set(
                step["state"], step["is"], step.get("attributes", {})
            )
        elif "reload" in step:
            from unittest.mock import patch

            config = self.config(step["reload"])
            with patch(
                "homeassistant.config.async_hass_config_yaml", return_value=config
            ):
                for name in config:
                    if hass.services.has_service(name, "reload"):
                        await hass.services.async_call(name, "reload", blocking=True)
        else:
            domain, service = step["call"].split(".")
            data = dict(step.get("data", {}))
            if "for" in step:
                data["entity_id"] = step["for"]
            answers = hass.services.supports_response(domain, service).value == "only"
            # `script.turn_on` of a script that runs already and cannot run once
            # more is answered there when that run ends, so nobody waits here.
            call = asyncio.ensure_future(
                hass.services.async_call(
                    domain, service, data, blocking=True, return_response=answers
                )
            )
            await self.settle()
            try:
                if call.done() and (answer := call.result()) is not None and answers:
                    more["answer"] = json.loads(json.dumps(answer, default=shown))
            except (HomeAssistantError, voluptuous.Invalid, ValueError):
                more["error"] = True
            except asyncio.CancelledError:
                # A script that was turned off while the call waited for it.
                pass
        await self.settle()
        self.show(**more)


async def calls_of_scene(case, folder):
    """The services that are called to bring what is `there` into a `scene`."""
    from homeassistant.core import State
    from homeassistant.helpers.state import async_reproduce_state

    hass, calls = await new_home(folder, "UTC"), {}

    async def note(call):
        data = dict(call.data)
        name = data.pop("entity_id")
        calls.setdefault(name, []).append([call.service, data])

    services = (
        "turn_on turn_off lock unlock open set_value set_options select_option "
        "set_datetime start pause cancel set_cover_position open_cover close_cover "
        "set_cover_tilt_position open_cover_tilt close_cover_tilt set_percentage "
        "set_preset_mode oscillate set_direction set_hvac_mode set_temperature "
        "set_swing_mode set_swing_horizontal_mode set_fan_mode set_humidity"
    ).split()
    for name, there in case["there"].items():
        hass.states.async_set(name, there["state"], there.get("attributes", {}))
        for service in services:
            hass.services.async_register(name.split(".")[0], service, note)
    wanted = []
    for name, info in case["scene"].items():
        info = dict(info) if isinstance(info, dict) else {"state": info}
        state = info.pop("state")
        state = {True: "on", False: "off"}.get(state, state)
        wanted.append(State(name, state, info))
    options = {"transition": case["transition"]} if "transition" in case else {}
    await async_reproduce_state(hass, wanted, reproduce_options=options)
    await hass.async_block_till_done()
    await hass.async_stop(force=True)
    return [{name: calls.get(name, [])} for name in case["scene"]]


def play(case):
    loop = Loop()
    asyncio.set_event_loop(loop)
    # Home Assistant takes the date of today from the computer, which is in the
    # time zone of the home.
    os.environ["TZ"] = case.get("zone", "UTC")
    time.tzset()
    with tempfile.TemporaryDirectory() as folder:
        if "scene" in case:
            return loop.run_until_complete(calls_of_scene(case, folder))
        return loop.run_until_complete(Case(case, loop).play(folder))


def written(answers):
    """One line for each step."""

    def dump(value):
        return json.dumps(value, ensure_ascii=False)

    cases = []
    for name, steps in answers.items():
        if steps != "refused":
            steps = "[\n  " + ",\n  ".join(map(dump, steps)) + "\n ]"
        else:
            steps = dump(steps)
        cases.append(f" {dump(name)}: {steps}")
    return "{\n" + ",\n".join(cases) + "\n}\n"


def main():
    logging.disable(logging.CRITICAL)
    names = sys.argv[1:] or [path.stem for path in sorted(CASES.glob("*.yaml"))]
    for name in names:
        cases = yaml.safe_load((CASES / f"{name}.yaml").read_text())
        answers = {case["name"]: play(case) for case in cases}
        refused = sum(answer == "refused" for answer in answers.values())
        print(f"{name}: {len(answers)} cases, {refused} refused")
        if name == "scripts":
            # The test reads no YAML, so the cases stand next to the answers.
            answers = {
                case["name"]: {"case": case, "shown": answers[case["name"]]}
                for case in cases
            }
            text = json.dumps(answers, ensure_ascii=False)
            text = text.replace('{"states"', '\n  {"states"').replace('{"case"', '\n {"case"')
            (CASES / f"{name}.json").write_text(text + "\n")
            continue
        (CASES / f"{name}.json").write_text(written(answers))


if __name__ == "__main__":
    main()
