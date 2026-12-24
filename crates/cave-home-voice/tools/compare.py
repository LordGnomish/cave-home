#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Ask Home Assistant what it makes of the sentences in `tests/compared`.

It says each sentence of `said.json` in the home of `home.json`, whose names are
in the language of the sentence, to the conversation of Home Assistant
2026.12.3, and writes what is called or found then to `answers.json`. Every
sentence is said in the same home: the services only note that they are called.
CI does not run this.

    python3.14 -m venv ha
    ha/bin/pip install homeassistant==2026.12.3 hassil==3.13.1 \
        home-assistant-intents==2026.12.1 gazetteer-matcher==1.1.0
    ha/bin/python crates/cave-home-voice/tools/compare.py

The sentences of Home Assistant and its answers in words are the work of
others (CC BY 4.0). None of them is in what is written here.
"""

import asyncio
import importlib.util
import json
import pathlib
import tempfile

CASES = pathlib.Path(__file__).resolve().parent.parent / "tests" / "compared"
SERVICES = {
    "light": ("turn_on", "turn_off"),
    "switch": ("turn_on", "turn_off"),
    "fan": ("turn_on", "turn_off", "set_percentage"),
    "climate": ("turn_on", "turn_off", "set_temperature"),
    "lock": ("lock", "unlock", "open"),
    "cover": ("open_cover", "close_cover", "stop_cover", "set_cover_position"),
}


def its_intents(domain):
    """The part of `domain` that offers its intents, if it has one."""
    name = f"homeassistant.components.{domain}.intent"
    return importlib.import_module(name) if importlib.util.find_spec(name) else None


async def new_home(folder, language, case, note):
    from homeassistant import loader
    from homeassistant.auth import auth_manager_from_config
    from homeassistant.components.homeassistant.exposed_entities import (
        async_expose_entity,
    )
    from homeassistant.config_entries import ConfigEntries
    from homeassistant.core import HomeAssistant
    from homeassistant.helpers import (
        area_registry,
        category_registry,
        condition,
        device_registry,
        entity,
        entity_registry,
        floor_registry,
        frame,
        issue_registry,
        label_registry,
        restore_state,
        template,
        translation,
        trigger,
    )
    from homeassistant.setup import async_setup_component

    hass = HomeAssistant(folder)
    hass.config.language = language
    hass.config.skip_pip = True
    loader.async_setup(hass)
    hass.config_entries = ConfigEntries(hass, {})
    await hass.config_entries.async_initialize()
    entity.async_setup(hass)
    frame.async_setup(hass)
    template.async_setup(hass)
    translation.async_setup(hass)
    device_registry.async_setup(hass)
    for registry in (
        area_registry,
        category_registry,
        device_registry,
        entity_registry,
        floor_registry,
        issue_registry,
        label_registry,
    ):
        await registry.async_load(hass)
    await restore_state.async_load(hass)
    await condition.async_setup(hass)
    await trigger.async_setup(hass)
    # The part for the network is one that the others need. It does not begin to
    # listen, because this home is never started.
    hass.auth = await auth_manager_from_config(hass, [], [])
    for name in ("homeassistant", "intent", "conversation"):
        assert await async_setup_component(hass, name, {}), name
    areas, entities = area_registry.async_get(hass), entity_registry.async_get(hass)
    ids = {}
    for room in case["rooms"]:
        name, *others = room[language]
        ids[room["id"]] = areas.async_create(name, aliases=set(others)).id
    for thing in case["things"]:
        domain, name = thing["id"].split(".")
        entities.async_get_or_create(
            domain,
            "test",
            name,
            suggested_object_id=name,
            original_name=thing[language],
            original_device_class=thing["attributes"].get("device_class"),
            supported_features=thing["attributes"].get("supported_features", 0),
        )
        entities.async_update_entity(thing["id"], area_id=ids[thing["room"]])
        looks = {"friendly_name": thing[language], **thing["attributes"]}
        hass.states.async_set(thing["id"], thing["state"], looks)
        async_expose_entity(hass, "conversation", thing["id"], True)
    for domain in {thing["id"].split(".")[0] for thing in case["things"]}:
        if intents := its_intents(domain):
            await intents.async_setup_intents(hass)
    for domain, services in SERVICES.items():
        for service in services:
            hass.services.async_register(domain, service, note)
    await hass.async_block_till_done()
    return hass


async def ask(language, sentences, case):
    from homeassistant.components import conversation
    from homeassistant.core import Context

    calls, answers = [], {}

    async def note(call):
        data = dict(call.data)
        things = data.pop("entity_id", [])
        things = [things] if isinstance(things, str) else sorted(things)
        calls.append([f"{call.domain}.{call.service}", things, data])

    with tempfile.TemporaryDirectory() as folder:
        hass = await new_home(folder, language, case, note)
        for said in sentences:
            calls.clear()
            result = await conversation.async_converse(
                hass, said, None, Context(), language=language
            )
            await hass.async_block_till_done()
            response = result.response
            answer = {"is": response.response_type.value}
            if response.error_code:
                answer["error"] = response.error_code.value
            if calls:
                merged = {}
                for service, things, data in calls:
                    key = json.dumps([service, data], sort_keys=True)
                    merged.setdefault(key, []).extend(things)
                answer["calls"] = [
                    [json.loads(key)[0], sorted(things), json.loads(key)[1]]
                    for key, things in sorted(merged.items())
                ]
            if response.response_type.value == "query_answer":
                answer["so"] = sorted(s.entity_id for s in response.matched_states)
                answer["not"] = sorted(s.entity_id for s in response.unmatched_states)
            answers[said] = answer
        await hass.async_stop(force=True)
    return answers


def main():
    case = json.loads((CASES / "home.json").read_text())
    said = json.loads((CASES / "said.json").read_text())
    parts = []
    for language, sentences in said.items():
        answers = asyncio.run(ask(language, sentences, case))
        lines = (
            f"  {json.dumps(k, ensure_ascii=False)}: {json.dumps(v, ensure_ascii=False)}"
            for k, v in answers.items()
        )
        parts.append(f' "{language}": {{\n' + ",\n".join(lines) + "\n }")
    (CASES / "answers.json").write_text("{\n" + ",\n".join(parts) + "\n}\n")


if __name__ == "__main__":
    main()
