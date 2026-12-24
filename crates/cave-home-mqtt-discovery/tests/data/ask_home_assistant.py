# SPDX-License-Identifier: Apache-2.0
"""Asks Home Assistant, in the release that `parity.manifest.toml` names, what
it makes of the announcements in `announcements.json` and of the templates in
`templates.json`, and writes its answers to `home_assistant.json` and back to
`templates.json`. What it makes of five hundred colors goes to `colors.json`, and
which of two versions is newer to `versions.json`. `triggers.json` gets which
messages set off a rule that waits for the trigger.

It is not part of the tests of the crate, which read the answers. To ask again,
with RELEASE for the release:

    uv venv -p 3.14 venv
    uv pip install -p venv/bin/python homeassistant==RELEASE paho-mqtt==2.1.0 \\
        janus mutagen aiohasupervisor==0.11.0 habluetooth==7.2.1 \\
        bluetooth-auto-recovery==1.6.4 bluetooth-adapters==2.4.0 \\
        hassil==3.13.1 ha-ffmpeg==3.2.2 home-assistant-intents==2026.12.1 \\
        infrared-protocols==10.9.0 PyTurboJPEG==1.8.3 numpy==2.3.2 \\
        pytest pytest-asyncio pytest-aiohttp \\
        pytest-cov pytest-freezer pytest-socket pytest-timeout \\
        pytest-unordered pytest-xdist respx requests-mock syrupy
    uv pip install -p venv/bin/python --no-deps \\
        pytest-homeassistant-custom-component==0.13.375
    python3 make_table.py
    venv/bin/python ask_home_assistant.py

The helper for pytest is made for one release of Home Assistant and can be a
little older than the one that is asked. What it needs besides is done here
before it starts.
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
import re

import pytest
from awesomeversion.exceptions import AwesomeVersionCompareException
from homeassistant.components.mqtt.models import (
    DATA_MQTT,
    MqttValueTemplate,
    MqttValueTemplateException,
    PayloadSentinel,
)
from homeassistant.components.update.entity import _version_is_newer
from homeassistant.exceptions import TemplateError
from homeassistant.helpers import device_registry as dr
from homeassistant.helpers import entity_registry as er
from homeassistant.helpers.template import Template
from homeassistant.setup import async_setup_component
from homeassistant.util import color
from homeassistant.util import dt as dt_util
from pytest_homeassistant_custom_component.common import (
    async_fire_mqtt_message,
    async_fire_time_changed,
)

HERE = pathlib.Path(__file__).parent
CASES = json.loads((HERE / "announcements.json").read_text())
ANSWERS = [None] * len(CASES)


def write(name, answers):
    """One line for each case."""
    lines = ",\n".join(json.dumps(answer, ensure_ascii=False) for answer in answers)
    (HERE / name).write_text(f"[\n{lines}\n]\n")


def state(text):
    """The moment of a press or an event is when the question was asked."""
    now = dt_util.utcnow().strftime("%Y-%m-%dT%H")
    is_now = re.fullmatch(re.escape(now) + r":\d\d:\d\d\.\d+\+00:00", text)
    return "NOW" if is_now else text


def device(hass, entity_id):
    """The device in the registry, `None` if there is none."""
    entity = er.async_get(hass).async_get(entity_id)
    if entity is None or entity.device_id is None:
        return None
    devices = dr.async_get(hass)
    known = devices.async_get(entity.device_id)
    # A device in another one says only who it is and what it is called.
    parent = devices.async_get(getattr(known, "parent_device_id", None) or "")
    names = "name manufacturer model hw_version sw_version serial_number".split()
    return {
        "identifiers": sorted(name for _, name in known.identifiers),
        "connections": sorted(list(pair) for pair in getattr(known, "connections", [])),
        "area": dr.async_get_effective_area_id(hass, known) is not None,
        "within": parent and sorted(name for _, name in parent.identifiers),
    } | {name: getattr(known, name, None) for name in names}


def snapshot(hass, mqtt, before):
    entities = []
    for entity in sorted(hass.states.async_all(), key=lambda entity: entity.entity_id):
        if entity.entity_id in before:
            continue
        attributes = json.loads(json.dumps(dict(entity.attributes), default=str))
        name = attributes.pop("friendly_name", None)
        entities.append(
            {
                "id": entity.entity_id,
                "name": name,
                "state": state(entity.state),
                "attributes": attributes,
                "device": device(hass, entity.entity_id),
            }
        )
    calls = [call for call in mqtt.async_publish.mock_calls if call.args]
    told = [[call.args[0], str(call.args[1]), *call.args[2:4]] for call in calls]
    for message, call in zip(told, calls):
        # For how many seconds it counts, if it does not count for ever.
        seconds = call.kwargs.get("message_expiry_interval")
        if seconds is not None:
            message.append(seconds)
    mqtt.async_publish.reset_mock()
    return {"entities": entities, "told": told}


@pytest.mark.parametrize("number", range(len(CASES)))
async def test_announcement(hass, mqtt_mock, number, freezer):
    await async_setup_component(hass, "homeassistant", {})
    case = CASES[number]
    topic = case.get("topic") or f"homeassistant/{case['component']}/thing/config"
    payload = case["payload"] if "payload" in case else json.dumps(case["config"])
    before = {entity.entity_id for entity in hass.states.async_all()}
    mqtt_mock.async_publish.reset_mock()
    async_fire_mqtt_message(hass, topic, payload)
    await hass.async_block_till_done()
    answers = [snapshot(hass, mqtt_mock, before)]
    for step in case["steps"]:
        error = None
        try:
            if "say" in step:
                topic, payload, kept = step["say"]
                async_fire_mqtt_message(hass, topic, payload, 0, kept)
            elif "call" in step:
                domain, service = step["call"][0].split(".")
                await hass.services.async_call(
                    domain, service, step["call"][1], blocking=True
                )
            else:
                freezer.tick(datetime.timedelta(seconds=step["wait"]))
                async_fire_time_changed(hass, dt_util.utcnow())
        except Exception as raised:  # noqa: BLE001
            error = type(raised).__name__
        await hass.async_block_till_done()
        answer = snapshot(hass, mqtt_mock, before)
        if error:
            answer["error"] = error
        answers.append(answer)
    ANSWERS[number] = answers
    if number + 1 == len(CASES):
        write("home_assistant.json", ANSWERS)


async def test_templates(hass):
    asked = json.loads((HERE / "templates.json").read_text())
    for entry in asked:
        answers = []
        for arguments in ((), (PayloadSentinel.DEFAULT,)):
            try:
                template = Template(entry["template"], hass)
                template.ensure_valid()
                read = MqttValueTemplate(template).async_render_with_possible_json_value
                text = read(entry["payload"], *arguments)
                nothing = text is PayloadSentinel.DEFAULT
                answers.append({"nothing": True} if nothing else {"text": text})
            except MqttValueTemplateException as raised:
                answers.append({"error": type(raised.__cause__).__name__})
            except TemplateError:
                answers.append({"invalid": True})
            except Exception as raised:  # noqa: BLE001
                answers.append({"error": type(raised).__name__})
        entry["plain"] = answers[0]
        entry.pop("optional", None)
        if answers[1] != answers[0]:
            entry["optional"] = answers[1]
    write("templates.json", asked)


def test_colors():
    rolls = random.Random(1)
    channel = lambda: rolls.choice((0, 255, rolls.randint(0, 255)))
    asked = []
    for _ in range(500):
        rgb = [channel() for _ in range(3)]
        hs = [round(rolls.uniform(0, 360), 3), round(rolls.uniform(0, 100), 3)]
        xy = [round(rolls.uniform(0.15, 0.6), 4), round(rolls.uniform(0.06, 0.4), 4)]
        rgbw = [channel() for _ in range(4)]
        rgbww = [channel() for _ in range(5)]
        kelvin = rolls.randint(1000, 12000)
        asked.append(
            {
                "rgb": rgb,
                "rgb_to_hs": color.color_RGB_to_hs(*rgb),
                "rgb_to_xy": color.color_RGB_to_xy(*rgb),
                "hs": hs,
                "hs_to_rgb": color.color_hs_to_RGB(*hs),
                "xy": xy,
                "xy_to_rgb": color.color_xy_to_RGB(*xy),
                "rgbw": rgbw,
                "rgbw_to_rgb": color.color_rgbw_to_rgb(*rgbw),
                "rgbww": rgbww,
                "rgbww_to_rgb": color.color_rgbww_to_rgb(*rgbww, 2000, 6535),
                "kelvin": kelvin,
                "temperature_to_hs": color.color_temperature_to_hs(kelvin),
            }
        )
    lines = ",\n".join(json.dumps(entry) for entry in asked)
    (HERE / "colors.json").write_text(f"[\n{lines}\n]\n")


VERSIONS = """0 1 2 9 10 007 1.0 1.0.0 1.1 1.2 1.10 1.2.3 1.2.4 1.2.10 1.2.3.4 v1.2.3 V1.3 v.1.2 1.2.3.
1.2.3-1 1.2.3-2 1.2.3-10 1.2.3-alpha 1.2.3-alpha.1 1.2.3-alpha1 1.2.3-beta.2 1.2.3-beta.10
1.2.3-beta2 1.2.3-rc.1 1.2.3-rc1 1.2.3-dev 1.2.3-dev.5 1.2.3-rc1-dev2 1.2.3-rc1-dev10 1.2.3-rc1-x
1.2.3-rc1-dev2-3 1.2.3-foo 1.2.3-foo.2 1.2.3-1.2 1.2.3+build 1.2.3-beta.2+build 1.2.3b1 1.2.3b2
1.2.3rc1 1.2.3a1 1.2.3.dev1 1.2.3.dev20240101 1.2b1 1.2rc3 1.2.3.post1 1.2.3c1 1!1.2.3 2023.1 2024.1.0
2024.1.0b3 2024.1.0.dev1 2024.12.1 24.1 24.1.1 24.10.05 2024.1.b1 20231204 20240101 0x10 0x0F 0x1f
0xzz latest dev stable beta alpha abc a1b2c3d 1.x 1..2 1_2 1.2.3_4 01.02.03 1.2.3-01 1.2-3 -1 .5 v
1.2.3-Beta.1 1.0.0-SNAPSHOT 99999999999999999999 1.99999999999999999999 1.2.3-rc.1.2
16 31 1.2.3-rc1-1.5 1.2.3-rc1-1.7 1.2.3-rc1-2x 1.2.3-rc1-a1b9 1.2.3-rc1-dev 1.2.3-rc1-dev-1.7 1.2.3-rc1-beta1""".split()


def test_versions():
    """For each version what it is next to all of them: newer, not newer, or
    nobody can tell."""

    def compared(latest, installed):
        if latest == installed:
            return "."
        try:
            return "+" if _version_is_newer(latest, installed) else "."
        except AwesomeVersionCompareException:
            return "?"

    row = lambda latest: "".join(compared(latest, installed) for installed in VERSIONS)
    write("versions.json", [[latest, row(latest)] for latest in VERSIONS])


TRIGGERS = json.loads((HERE / "triggers.json").read_text())


@pytest.mark.parametrize("number", range(len(TRIGGERS)))
async def test_trigger(hass, mqtt_mock, number):
    case = TRIGGERS[number]
    topic = "homeassistant/device_automation/thing/config"
    async_fire_mqtt_message(hass, topic, json.dumps(case["config"]))
    await hass.async_block_till_done()
    triggers = list(hass.data[DATA_MQTT].device_triggers.values())
    heard, removals = [], []
    case["is_there"] = bool(triggers)
    for trigger in triggers:
        info = {"trigger_data": {}, "variables": {}}
        try:
            removals.append(await trigger.add_trigger(lambda *_: heard.append(1), info))
        except Exception:  # noqa: BLE001
            case["is_there"] = False
    case["answers"] = []
    for says in case["says"] if case["is_there"] else []:
        heard.clear()
        async_fire_mqtt_message(hass, case["topic"], says)
        await hass.async_block_till_done()
        case["answers"].append(bool(heard))
    for remove in removals:
        remove()
    # It stops listening a moment later.
    async_fire_time_changed(hass, dt_util.utcnow() + datetime.timedelta(seconds=9))
    await hass.async_block_till_done()
    if number == len(TRIGGERS) - 1:
        write("triggers.json", TRIGGERS)
