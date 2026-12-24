# SPDX-License-Identifier: Apache-2.0
"""Runs courses of events in Home Assistant and says which actions its rules call.

    python upstream.py ../rules/courses > /dev/null

Each file `name.txt` in the folder has several courses, and the answers go to
`name.json` next to it. `read` below says what the lines mean; the Rust test
`tests/rules/courses.rs` reads the same files.

It wants an environment with `homeassistant==2026.12.3`, `time-machine` and what
the components ask for (see README.md). Time does not pass by itself: the loop
puts its clock forward whenever nothing is left to do.
"""

import asyncio
import datetime as dt
import json
import logging
import os
import pathlib
import selectors
import sys
import tempfile
import time

import time_machine

logging.disable(logging.CRITICAL)


class Turned(asyncio.SelectorEventLoop):
    """A loop that never waits: the time it would wait passes at once."""

    def __init__(self, start):
        self.passed = 0.0
        self.start = start
        self.until = 0.0
        self.travel = time_machine.travel(start, tick=False)
        self.hands = self.travel.start()
        super().__init__(Instant(self))

    def time(self):
        return 1000.0 + self.passed

    def run_in_executor(self, executor, func, *args):
        """Does it at once: the clock must not run ahead of another thread."""
        done = self.create_future()
        try:
            done.set_result(func(*args))
        except Exception as error:
            done.set_exception(error)
        return done

    def turn(self, seconds):
        self.passed += seconds
        self.hands.move_to(self.start + dt.timedelta(seconds=self.passed))


class Instant(selectors.DefaultSelector):
    """Looks whether something is there, and turns the clock instead of waiting."""

    def __init__(self, loop):
        super().__init__()
        self.loop = loop

    def select(self, timeout=None):
        found = super().select(0)
        if found or timeout == 0:
            return found
        if timeout is not None and timeout > 0:
            self.loop.turn(timeout)
        return found


def plain(value):
    """A value of Python as JSON has it."""
    if isinstance(value, dict):
        return {str(key): plain(item) for key, item in value.items()}
    if isinstance(value, (list, tuple, set)):
        return [plain(item) for item in value]
    if value is None or isinstance(value, (bool, int, float, str)):
        return value
    return str(value)


async def home_of(course, folder):
    from homeassistant import loader
    from homeassistant.config_entries import ConfigEntries
    from homeassistant.core import CoreState, HomeAssistant
    from homeassistant.helpers import (
        area_registry, category_registry, condition, device_registry, entity, entity_registry,
        floor_registry, frame, issue_registry, label_registry, restore_state, template, translation,
        trigger,
    )
    from homeassistant.setup import async_setup_component

    hass = HomeAssistant(folder)
    hass.config.skip_pip = True
    hass.config_entries = ConfigEntries(hass, {})
    await hass.config.async_set_time_zone(course.get("zone", "UTC"))
    if "place" in course:
        latitude, longitude = map(float, course["place"].split())
        hass.config.latitude, hass.config.longitude = latitude, longitude
    loader.async_setup(hass)
    entity.async_setup(hass)
    translation.async_setup(hass)
    frame.async_setup(hass)
    template.async_setup(hass)
    device_registry.async_setup(hass)
    # Together, because they wait for one another.
    await asyncio.gather(hass.config_entries.async_initialize(), *(registry.async_load(hass) for registry in (
        area_registry, category_registry, device_registry, entity_registry, floor_registry,
        issue_registry, label_registry, restore_state,
    )))
    # Triggers and conditions such as `light.turned_on` have to be asked for.
    from homeassistant.components.labs.const import LABS_DATA
    from homeassistant.components.labs.models import LabsData, LabsStoreData
    wanted = {("automation", "new_triggers_conditions")}
    hass.data[LABS_DATA] = LabsData(store=None, data=LabsStoreData(preview_feature_status=wanted))
    await trigger.async_setup(hass)
    await condition.async_setup(hass)
    if course.get("begins") != "stopped":
        hass.set_state(CoreState.running)
    return hass, async_setup_component


async def run(course, folder):
    from homeassistant.core import SupportsResponse, callback

    loop = asyncio.get_running_loop()
    hass, setup = await home_of(course, folder)
    calls = []

    answers = course.get("answers", {})
    for name in course.get("actions", []):
        domain, service = name.split(".")
        answer = answers.get(name)

        async def handle(call, answer=answer):
            if answer == "error":
                from homeassistant.exceptions import HomeAssistantError
                raise HomeAssistantError("it does not work")
            return answer

        kind = SupportsResponse.OPTIONAL if isinstance(answer, dict) else SupportsResponse.NONE
        hass.services.async_register(domain, service, handle, supports_response=kind)

    def set_state(entity_id, state):
        if state is None:
            hass.states.async_remove(entity_id)
        elif isinstance(state, dict):
            hass.states.async_set(entity_id, state["state"], state.get("attributes", {}))
        else:
            hass.states.async_set(entity_id, state)

    for entity_id, state in course.get("states", {}).items():
        set_state(entity_id, state)
    from homeassistant.util.yaml import parse_yaml
    begun, has_stopped = [None], False

    @callback
    def called(event):
        if event.data["domain"] in ("automation", "homeassistant", "persistent_notification") \
                and event.data["domain"] + "." + event.data["service"] not in course.get("actions", []):
            return
        moment = 0.0 if begun[0] is None else round(loop.passed - begun[0], 3)
        name = event.data["domain"] + "." + event.data["service"]
        calls.append([moment, name, plain(event.data["service_data"])])

    hass.bus.async_listen("call_service", called)
    done = await setup(hass, "automation", {"automation": parse_yaml(course["rules"])})
    if not done:
        return "refused"
    refused = [s.entity_id for s in hass.states.async_all("automation") if s.state == "unavailable"]
    if refused:
        return "refused"
    # Everything the setup has started comes to its end, and the clock is put
    # back to the moment at which the course begins.
    for _ in range(20):
        await asyncio.sleep(0)
    begun[0] = loop.passed
    for step in course["course"]:
        if step.get("after"):
            await asyncio.sleep(step["after"])
        if "set" in step:
            for entity_id, state in step["set"].items():
                set_state(entity_id, state)
        if "event" in step:
            hass.bus.async_fire(step["event"], step.get("data", {}))
        if "call" in step:
            await hass.services.async_call(*step["call"].split("."), step.get("data", {}))
        if "start" in step:
            await hass.async_start()
        if "stop" in step:
            has_stopped = True
            await hass.async_stop(force=True)
        for _ in range(60):
            await asyncio.sleep(0)
    if not has_stopped:
        await hass.async_stop(force=True)
    return calls


def read(text):
    """The courses of a file."""
    courses = []
    for block in text.split("\n=== ")[1:]:
        head, rest = block.split("\n--- rules\n")
        rules, steps = rest.split("\n--- course\n")
        lines = head.split("\n")
        course = {"name": lines[0], "rules": rules, "states": {}, "actions": [], "answers": {}, "course": []}
        for line in lines[1:]:
            word, _, value = line.partition(" ")
            if word == "state":
                entity_id, state = value.split(" ", 1)
                course["states"][entity_id] = state_in(state)
            elif word == "actions":
                course["actions"] += value.split()
            elif word == "answer":
                name, answer = value.split(" ", 1)
                course["actions"].append(name)
                course["answers"][name] = json.loads(answer)
            elif word:
                course[word] = value
        for line in steps.strip().split("\n"):
            words = line.split(" ", 3)
            step = {"after": float(words[0].lstrip("+"))}
            if len(words) > 1 and words[1] == "set":
                step["set"] = {words[2]: state_in(words[3])}
            elif len(words) > 1 and words[1] == "remove":
                step["set"] = {words[2]: None}
            elif len(words) > 1:
                step[words[1]] = words[2] if len(words) > 2 else None
                step["data"] = json.loads(words[3]) if len(words) > 3 else {}
            course["course"].append(step)
        courses.append(course)
    return courses


def state_in(text):
    """`on` or `on {"brightness": 3}`"""
    state, bracket, attributes = text.partition(" {")
    return {"state": state, "attributes": json.loads(bracket[1:] + attributes) if bracket else {}}


def live_in(zone):
    """A time without a zone is that of the computer there, and that of the home
    here: the computer stands in the home."""
    import tzdata
    os.environ["TZDIR"] = str(pathlib.Path(tzdata.__file__).parent / "zoneinfo")
    os.environ["TZ"] = zone
    time.tzset()


def one(course):
    start = dt.datetime.fromisoformat(course.get("start", "2026-01-14T12:00:00+00:00"))
    # A trigger by the clock fires up to half a second late there, by chance.
    from homeassistant.helpers import event
    event.RANDOM_MICROSECOND_MIN = event.RANDOM_MICROSECOND_MAX = 0
    loop = Turned(start)
    # Behind the turning of the clock, which can set the zone to UTC.
    live_in(course.get("zone", "UTC"))
    asyncio.set_event_loop(loop)
    try:
        with tempfile.TemporaryDirectory() as folder:
            return loop.run_until_complete(run(course, folder))
    finally:
        loop.travel.stop()


def main():
    folder, wanted = pathlib.Path(sys.argv[1]), sys.argv[2:]
    for path in sorted(folder.glob("*.txt")):
        found = {}
        for course in read("\n" + path.read_text(encoding="utf-8")):
            if not wanted or course["name"] in wanted:
                try:
                    found[course["name"]] = one(course)
                except Exception as error:  # what it says is the finding
                    found[course["name"]] = f"{type(error).__name__}: {error}"
                print(course["name"], json.dumps(found[course["name"]], ensure_ascii=False))
        if not wanted:
            lines = [f" {json.dumps(name, ensure_ascii=False)}: {json.dumps(calls, ensure_ascii=False)}"
                     for name, calls in found.items()]
            path.with_suffix(".json").write_text("{\n" + ",\n".join(lines) + "\n}\n", encoding="utf-8")


if __name__ == "__main__":
    main()
