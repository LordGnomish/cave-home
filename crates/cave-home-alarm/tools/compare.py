#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Ask Home Assistant what becomes of an alarm.

This makes the cases of `tests/compared/alarms.json`: settings of an alarm, and
what somebody does with it at which moment. Each is played with the platform
`manual` of Home Assistant itself, whose clock is turned here, and the answers are
written next to the cases. The tests of the crate play the same. CI does not run
this.

    python3.14 -m venv ha
    ha/bin/pip install homeassistant==2026.12.3
    ha/bin/python crates/cave-home-alarm/tools/compare.py

The cases leave out what is different on purpose. The documentation of
`src/home/mod.rs` has the list, and `tests/home/differs.rs` the tests.
"""

import asyncio
import datetime as dt
import json
import pathlib
import random
import types

from homeassistant.components.alarm_control_panel import (
    AlarmControlPanelEntityFeature as Feature,
)
from homeassistant.components.manual import alarm_control_panel as manual
from homeassistant.const import __version__
from homeassistant.exceptions import HomeAssistantError

FILE = pathlib.Path(__file__).resolve().parent.parent / "tests" / "compared" / "alarms.json"
START = dt.datetime(2026, 12, 24, 10, 0, 0, tzinfo=dt.UTC)

ARMED = {
    "armed_away": Feature.ARM_AWAY,
    "armed_home": Feature.ARM_HOME,
    "armed_night": Feature.ARM_NIGHT,
    "armed_vacation": Feature.ARM_VACATION,
    "armed_custom_bypass": Feature.ARM_CUSTOM_BYPASS,
}
SERVICE = {
    "armed_away": "arm_away",
    "armed_home": "arm_home",
    "armed_night": "arm_night",
    "armed_vacation": "arm_vacation",
    "armed_custom_bypass": "arm_custom_bypass",
}


class Clock:
    now = START


manual.dt_util = types.SimpleNamespace(utcnow=lambda: Clock.now)


class Played:
    """One alarm, and what the home has heard of it."""

    def __init__(self, config):
        config = manual.PLATFORM_SCHEMA({"platform": "manual"} | config)
        self.told, self.events, self.due = [], [], []
        manual.async_track_point_in_time = lambda _, action, when: self.due.append(when)
        bus = types.SimpleNamespace(async_fire=lambda kind, data: self.events.append([kind, data]))
        added = []
        hass = types.SimpleNamespace(bus=bus)
        asyncio.run(manual.async_setup_platform(hass, config, added.extend))
        self.alarm = added[0]
        self.alarm.hass = hass
        self.alarm.entity_id = "alarm_control_panel.house"
        self.alarm.async_write_ha_state = lambda: self.told.append(self.shown())
        self.has_sounded_out = False

    def shown(self):
        alarm = self.alarm
        attributes = dict(alarm.state_attributes) | dict(alarm.extra_state_attributes)
        attributes["supported_features"] = int(alarm.supported_features)
        return [
            str(alarm.state),
            {str(name): plain(value) for name, value in sorted(attributes.items())},
        ]

    def wait(self, seconds):
        """Let time pass, and have the alarm look at the clock when it wants to."""
        end = Clock.now + dt.timedelta(seconds=seconds)
        for when in sorted(self.due):
            if Clock.now <= when <= end:
                # Home Assistant is always a little late.
                Clock.now = when + dt.timedelta(microseconds=100)
                self.alarm.async_scheduled_update(when)
        self.due = [when for when in self.due if when > end]
        Clock.now = end

    def ask(self, service, code):
        ask = getattr(self.alarm, f"async_handle_alarm_{service}", None)
        ask = ask or getattr(self.alarm, f"async_alarm_{service}")
        try:
            asyncio.run(ask(code))
        except HomeAssistantError:
            return False
        return True


def plain(value):
    return value if value is None or isinstance(value, (bool, int)) else str(value)


def settings(chance):
    config = {"name": "House"}
    if chance.random() < 0.8:
        config["code"] = chance.choice(["2580", "0815", "tulip"])
    if "code" not in config or chance.random() < 0.4:
        config["code_arm_required"] = False
    if chance.random() < 0.3:
        config["arming_states"] = chance.sample(sorted(ARMED), chance.randint(1, 4))
    if chance.random() < 0.3:
        config["disarm_after_trigger"] = True

    def times(names):
        for name in names:
            if chance.random() < 0.5:
                # An alarm that sounds is louder than an arming time is long, so
                # that it is not armed twice.
                seconds = chance.choice([0, 60, 120, 240] if name == "trigger_time" else [0, 5, 20, 45])
                yield name, seconds

    three = ["delay_time", "trigger_time", "arming_time"]
    config |= times(three)
    for state in ["disarmed", *ARMED]:
        if chance.random() < 0.4:
            config[state] = dict(times(three[:2] if state == "disarmed" else three))
    return config


def play(chance):
    config = settings(chance)
    Clock.now = START
    alarm = Played(config)
    ways = [way for way in ARMED if way in config.get("arming_states", ARMED)]
    steps, wrong = [], 0
    for _ in range(chance.randint(6, 14)):
        state = alarm.alarm.state
        code = config.get("code")
        typed = chance.choice([code, code, code, "9999", None])
        if wrong == 5:
            # The next one would have to wait.
            typed = code
        kind = chance.choice(["wait", "wait", "arm", "arm", "disarm", "trigger"])
        if alarm.has_sounded_out and kind in ("arm", "trigger"):
            kind = "disarm"
        if kind == "wait":
            # Never in the same moment as something else.
            step = ["wait", chance.randint(0, 130) + chance.randint(1, 99) / 100]
            alarm.wait(step[1])
        elif kind == "arm":
            if state in ("pending", "triggered"):
                continue
            way = chance.choice(ways)
            if state == "arming":
                way = alarm.alarm._state
            step = [SERVICE[way], typed, alarm.ask(SERVICE[way], typed)]
        elif kind == "disarm":
            step = ["disarm", typed, alarm.ask("disarm", typed)]
            if step[2]:
                alarm.has_sounded_out = False
        else:
            if state == "triggered":
                # That is an error there.
                continue
            if state == "arming" and not alarm.alarm._trigger_time_by_state[alarm.alarm._state]:
                continue
            step = ["trigger", None, alarm.ask("trigger", None)]
        wrong = wrong + len(alarm.events) if step[-1] is False else wrong
        if typed == code and step[-1] is True and kind != "trigger":
            wrong = 0
        steps.append({"step": step, "told": alarm.told[:], "events": alarm.events[:]})
        alarm.told.clear()
        alarm.events.clear()
        if config.get("disarm_after_trigger") and alarm.alarm._state == "triggered":
            alarm.has_sounded_out |= alarm.alarm.state == "disarmed"
    return {"config": config, "steps": steps}


def main():
    chance = random.Random(20261224)
    cases = [play(chance) for _ in range(150)]
    what = {"home_assistant": __version__, "cases": cases}
    FILE.write_text(json.dumps(what, separators=(",", ":")) + "\n")
    states = [told[0] for case in cases for step in case["steps"] for told in step["told"]]
    print({state: states.count(state) for state in sorted(set(states))})


main()
