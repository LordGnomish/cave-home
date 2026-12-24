# SPDX-License-Identifier: Apache-2.0
"""Asks Home Assistant with aiohue, in the releases that `parity.manifest.toml`
names, how it shows what is in `cases.json` and what it asks the bridge for. Its
answers go to `answers.json`.

It is not part of the tests of the crate, which read the answers. To ask again:

    uv venv -p 3.14 venv
    uv pip install -p venv/bin/python homeassistant==<release> aiohue==<release>
    venv/bin/python ask.py
"""

import asyncio
import json
import logging
import pathlib
import sys
from unittest.mock import MagicMock

from aiohue import HueBridgeV2
from homeassistant.components.hue import switch
from homeassistant.components.hue.v2 import binary_sensor, group, light, sensor

HERE = pathlib.Path(__file__).parent


def or_error(ask):
    """What `ask` says, or the kind of error it ends with."""
    try:
        return ask()
    except (ZeroDivisionError, OverflowError, ValueError) as error:
        return type(error).__name__


async def bridge_with(resources):
    """A bridge that knows `resources`, and the requests it gets."""
    asked = []
    api = HueBridgeV2("192.0.2.10", "key")

    async def request(method, path, **kwargs):
        if method == "get":
            return resources
        asked.append([path, kwargs.get("json")])
        return []

    api.request = request
    await api.fetch_full_state()

    async def call(task, *args, **kwargs):
        return await task(*args, **kwargs)

    bridge = MagicMock()
    bridge.api = api
    bridge.logger = logging.getLogger("hue")
    bridge.async_request_call = call
    return bridge, asked


def light_shown(entity):
    """The attributes of a light, without what the home says in other places."""
    shown = {**entity.capability_attributes, **entity.state_attributes}
    shown["supported_features"] = int(entity.supported_features)
    return shown


async def lights(cases):
    answers = []
    for case in cases:
        bridge, asked = await bridge_with(case["resources"])
        lamps = bridge.api.lights
        entity = light.HueLight(bridge, lamps, lamps[case["id"]])
        entity.entity_id = "light.lamp"
        answer = {"shown": or_error(lambda: light_shown(entity)), "asked": []}
        for wanted in case["wanted"]:
            asked.clear()
            wanted = dict(wanted)
            if "xy_color" in wanted:
                wanted["xy_color"] = tuple(wanted["xy_color"])
            await entity.async_turn_on(**wanted)
            answer["asked"].append(asked[0][1])
        answers.append(answer)
    return answers


async def groups(cases):
    answers = []
    for case in cases:
        bridge, _ = await bridge_with(case["resources"])
        api = bridge.api
        grouped = api.groups.grouped_light[case["id"]]
        whole = api.groups.grouped_light.get_zone(grouped.id)

        def shown(bridge=bridge, grouped=grouped, whole=whole):
            entity = group.GroupedHueLight(bridge, grouped, whole)
            entity.entity_id = "light.room"
            return light_shown(entity)

        answers.append(or_error(shown))
    return answers


async def sensors(cases):
    """What each sensor says, by the id of its resource."""
    answers = []
    for case in cases:
        bridge, _ = await bridge_with(case["resources"])
        found = {}
        controllers = bridge.api.sensors
        for controller, kind in (
            (controllers.motion, binary_sensor.HueMotionSensor),
            (controllers.camera_motion, binary_sensor.HueMotionSensor),
            (controllers.security_area_motion, binary_sensor.HueMotionAwareSensor),
            (controllers.contact, binary_sensor.HueContactSensor),
            (controllers.tamper, binary_sensor.HueTamperSensor),
        ):
            for resource in controller:
                found[resource.id] = kind(bridge, controller, resource).is_on
        for controller, kind in (
            (controllers.temperature, sensor.HueTemperatureSensor),
            (controllers.light_level, sensor.HueLightLevelSensor),
        ):
            for resource in controller:
                found[resource.id] = kind(bridge, controller, resource).native_value
        answers.append(found)
    return answers


async def switches(cases):
    """Whether each is on, and what it asks for to be on and off."""
    answers = []
    for case in cases:
        bridge, asked = await bridge_with(case["resources"])
        config = bridge.api.config
        found = {}
        for controller, kind in (
            (config.behavior_instance, switch.HueBehaviorInstanceEnabledEntity),
            (
                config.motion_area_configuration,
                switch.HueMotionAreaConfigurationEnabledEntity,
            ),
        ):
            for resource in controller:
                entity = kind(bridge, controller, resource)
                asked.clear()
                await entity.async_turn_on()
                await entity.async_turn_off()
                found[resource.id] = {"is_on": entity.is_on, "asked": list(asked)}
        # Which of them are in the home is decided where they are added.
        added = []
        bridge.reset_jobs = []
        entry = MagicMock(runtime_data=bridge)
        registry = MagicMock()
        registry.async_get_entity_id.return_value = None
        switch.er.async_get = lambda hass: registry
        await switch.async_setup_entry(MagicMock(), entry, lambda new: added.extend(new))
        ids = {entity.resource.id for entity in added}
        answers.append({id: one for id, one in found.items() if id in ids})
    return answers


async def selects(cases):
    from aiohue.v2.scene_activity import SceneActivityTracker
    from homeassistant.components.hue.v2 import select

    answers = []
    for case in cases:
        bridge, asked = await bridge_with(case["resources"])
        api = bridge.api
        tracker = SceneActivityTracker(api.scenes)
        tracker.start()
        found = {}
        for controller in (api.groups.room, api.groups.zone):
            for resource in controller:
                entity = select.HueSceneSelectEntity(
                    bridge, tracker, controller, resource
                )
                asked.clear()
                for option in entity.options:
                    await entity.async_select_option(option)
                found[resource.id] = {
                    "unique_id": entity.unique_id,
                    "options": entity.options,
                    "option": entity.current_option,
                    "asked": list(asked),
                }
        answers.append(found)
    return answers


async def main():
    cases = json.loads((HERE / "cases.json").read_text())
    answers = {}
    for name, ask in (
        ("lights", lights),
        ("groups", groups),
        ("sensors", sensors),
        ("switches", switches),
        ("selects", selects),
    ):
        if len(sys.argv) > 2 and name not in sys.argv[2:]:
            continue
        answers[name] = await ask(cases[name])
    path = sys.argv[1] if len(sys.argv) > 1 else HERE / "answers.json"
    text = json.dumps(answers, indent=1, ensure_ascii=False, sort_keys=True)
    pathlib.Path(path).write_text(text + "\n")


asyncio.run(main())
