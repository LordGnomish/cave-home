#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Ask Home Assistant what becomes of the cases in `tests/compared`.

`helpers.yaml` and `scripts.yaml` there are lists of homes: the text of a
configuration, what was worth what before the start, and what happens then.
`scenes.yaml` says what is to be brought into which state, and `values.yaml` what
somebody writes for a number or a time. This plays them in the release that
`parity.manifest.toml` names and writes what it shows after each step to
`<name>.json`, which the tests of the crate compare with. Which settings and
services there are goes to `words.json`. CI does not run this.

    python3 crates/cave-home-helpers/tools/compare.py [name ...]

`tools/home_assistant.py` says what it needs.
"""

import asyncio
import json
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[3] / "tools"))

import home_assistant
from home_assistant import UTC, Clock, datetime, new_home, parsed, plain, settle

CRATE, ORIGIN = home_assistant.begin(__file__)
CASES = CRATE / "tests" / "compared"
START = "2026-03-02T10:00:00+00:00"

# The events that are compared.
OWN_EVENTS = ("timer.", "script_started", "test_event")


def moment(text):
    return datetime.fromisoformat(text).astimezone(UTC)


class Case:
    def __init__(self, case):
        self.case, self.zone = case, case.get("zone", "UTC")
        self.events, self.answers = [], []

    def show(self, **more):
        states = {}
        for state in self.hass.states.async_all():
            state = plain(state.as_dict())
            states[state["entity_id"]] = {name: state[name] for name in ("state", "attributes")}
        self.answers.append({"states": dict(sorted(states.items())), "events": self.events, **more})
        self.events = []

    def hear(self, event):
        if event.event_type.startswith(OWN_EVENTS):
            data = plain(dict(event.data))
            # A number that nobody could know.
            if "run_id" in data:
                data["run_id"] = "one of its own"
            self.events.append([event.event_type, data])

    async def play(self, loop, folder):
        self.loop, self.folder = loop, folder
        Clock.now = moment(self.case.get("at", START))
        home_assistant.remember(folder, self.case.get("before", {}), Clock.now)
        try:
            if not await self.start(self.case["config"]):
                return "refused"
            self.show()
            for step in self.case.get("steps", []):
                await self.step(step)
            return self.answers
        finally:
            await self.stop(force=True)

    async def start(self, text):
        """Whether everything in `text` is in the home then."""
        from homeassistant.core import callback
        from homeassistant.setup import async_setup_component

        config = parsed(text)
        self.hass = hass = await new_home(self.folder, self.zone)
        hass.bus.async_listen("*", callback(lambda event: self.hear(event)))
        await async_setup_component(hass, "homeassistant", {})
        is_right = True
        for name in config:
            is_right &= await async_setup_component(hass, name, config)
        await hass.async_block_till_done()
        if "scene" in config:
            # A scene that is wrong is only left out there.
            is_right &= bool(hass.states.async_entity_ids("scene"))
        await hass.async_start()
        return is_right

    async def stop(self, force=False):
        hass = self.hass
        if force and hass.services.has_service("script", "turn_off"):
            await hass.services.async_call("script", "turn_off", {"entity_id": "all"}, True)
        await hass.async_stop(force=force)
        self.loop.forget()

    async def step(self, step):
        hass, more = self.hass, {}
        if "pass" in step:
            await self.loop.pass_time(step["pass"])
        elif "clock" in step:
            Clock.now = moment(step["clock"])
        elif "state" in step:
            hass.states.async_set(step["state"], step["is"], step.get("attributes", {}))
        elif "restart" in step:
            # The home stands still for so many seconds.
            await self.stop()
            await self.loop.pass_time(step["restart"])
            await self.start(step.get("config", self.case["config"]))
        elif "reload" in step:
            await self.reload(parsed(step["reload"]))
        else:
            more = await self.call(step)
        await settle()
        self.show(**more)

    async def reload(self, config):
        from unittest.mock import patch

        hass = self.hass
        with patch("homeassistant.config.async_hass_config_yaml", return_value=config):
            for name in config:
                if hass.services.has_service(name, "reload"):
                    await hass.services.async_call(name, "reload", blocking=True)

    async def call(self, step):
        services = self.hass.services
        domain, service = step["call"].split(".")
        data = dict(step.get("data", {}))
        if "for" in step:
            data["entity_id"] = step["for"]
        answers = services.supports_response(domain, service).value == "only"
        # Nobody waits here for a script that waits for the clock.
        call = asyncio.ensure_future(
            services.async_call(domain, service, data, blocking=True, return_response=answers)
        )
        await settle()
        try:
            if not call.done():
                return {"waits": True}
            answer = call.result()
            return {"answer": plain(answer)} if answers else {}
        except asyncio.CancelledError:
            # A script that was turned off while the call waited for it.
            return {}
        except Exception:
            # Whatever it is, for whoever has called it is an error.
            return {"error": True}


async def calls_of_scene(case, folder):
    """The services that are called to bring what is `there` into a `scene`."""
    from homeassistant.core import State
    from homeassistant.helpers.state import async_reproduce_state

    hass, calls = await new_home(folder), {}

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


def values(case):
    """What becomes of each value of the `case`."""
    import probatio
    from homeassistant.helpers import config_validation as cv

    def moment(text):
        found = cv.datetime(text)
        offset = found.utcoffset()
        seconds = None if offset is None else offset.total_seconds()
        return [found.replace(tzinfo=None).isoformat(), seconds]

    read = {
        "duration": lambda value: cv.time_period(value).total_seconds(),
        "time": lambda value: cv.time(value).isoformat(),
        "date": lambda value: cv.date(value).isoformat(),
        "moment": moment,
        "yes or no": cv.boolean,
        "number": probatio.Coerce(float),
        "whole number": probatio.Coerce(int),
        "text": cv.string,
        "picture": cv.icon,
    }[case["as"]]

    def become(value):
        try:
            return read(value)
        except (probatio.Invalid, TypeError, ValueError):
            return None

    return [[value, become(value)] for value in case["values"]]


# The parts of a target and what a page adds, which every service takes.
OF_ALL = {"area_id", "device_id", "entity_id", "exclude", "floor_id", "label_id", "metadata"}

# A home that has each kind, as most of them have no settings without that.
KINDS = """
counter: {}
input_boolean: {}
input_button: {}
input_datetime: {}
input_number: {}
input_select: {}
input_text: {}
scene: [{name: Film, entities: {}}]
schedule: {}
script: {a: {sequence: []}}
timer: {}
"""


def parts(schema, seen):
    """The names with values in a `schema`, from the outside on."""
    if id(schema) in seen:
        return
    seen.add(id(schema))
    if isinstance(schema, dict):
        yield schema
        inner = schema.values()
    elif isinstance(schema, (list, tuple)):
        inner = schema
    elif getattr(schema, "__closure__", None):
        inner = [cell.cell_contents for cell in schema.__closure__]
    else:
        inner = [getattr(schema, name) for name in ("schema", "validators") if hasattr(schema, name)]
    for one in inner:
        yield from parts(one, seen)


async def words(_, folder):
    """Each kind with its settings, and its services with what they take."""
    import importlib

    from homeassistant.components.homeassistant import scene
    from homeassistant.components.script import config as script
    from homeassistant.setup import async_setup_component

    hass, found = await new_home(folder), {}
    await async_setup_component(hass, "homeassistant", {})
    config = parsed(KINDS)
    for kind in config:
        await async_setup_component(hass, kind, config)
        if kind == "scene":
            schema = scene.PLATFORM_SCHEMA
        elif kind == "script":
            schema = script.SCRIPT_ENTITY_SCHEMA
        else:
            schema = importlib.import_module(f"homeassistant.components.{kind}").CONFIG_SCHEMA
        # Around the settings are the name of the kind and those of its things.
        is_own = lambda names: "icon" in map(str, names)
        settings = next(filter(is_own, parts(schema, set())))
        services = {}
        for name, service in sorted(hass.services.async_services()[kind].items()):
            takes = next(parts(service.schema, set()), {})
            services[name] = sorted(set(map(str, takes)) - OF_ALL)
        # One with the name of the script, which takes whatever that wants.
        services.pop("a", None)
        found[kind] = {"settings": sorted(map(str, settings)), "services": services}
    await hass.async_stop(force=True)
    return found


def asked(case):
    if "scene" in case:
        return home_assistant.play(lambda _, folder: calls_of_scene(case, folder))
    if "values" in case:
        return values(case)
    return home_assistant.play(Case(case).play, case.get("zone", "UTC"))


def main():
    import yaml

    names = sys.argv[1:] or [path.stem for path in sorted(CASES.glob("*.yaml"))]
    for name in names:
        cases = yaml.safe_load((CASES / f"{name}.yaml").read_text(encoding="utf-8"))
        answers = {case["name"]: asked(case) for case in cases}
        refused = sum(answer == "refused" for answer in answers.values())
        print(f"{name}: {len(answers)} cases, {refused} refused")
        # The scripts are played in a whole home, by a test that reads no YAML.
        own = {case["name"]: case for case in cases} if name == "scripts" else None
        home_assistant.write(CASES / f"{name}.json", ORIGIN, answers, own)
    home_assistant.write(CASES / "words.json", ORIGIN, home_assistant.play(words))


if __name__ == "__main__":
    main()
