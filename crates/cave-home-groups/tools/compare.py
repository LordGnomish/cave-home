#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Ask Home Assistant what becomes of the groups in `tests/compared`.

`groups.yaml` there is a list of homes: a configuration with groups, what their
members are at the start, and what they become. This plays them in Home
Assistant 2026.5.2 and writes what each group shows after every step to
`groups.json`, which a test of the crate compares with. CI does not run this.

    python3.14 -m venv ha
    ha/bin/pip install homeassistant==2026.5.2
    ha/bin/python crates/cave-home-groups/tools/compare.py

With `units` as its argument it writes `src/units/table.rs` instead: what the
units of a sensor are worth in one another.
"""

import asyncio
import json
import logging
import pathlib
import sys
import tempfile
from unittest.mock import MagicMock

import yaml

CRATE = pathlib.Path(__file__).resolve().parent.parent
CASES = CRATE / "tests" / "compared"


async def new_home(folder):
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


def shown(value):
    if isinstance(value, set):
        return sorted(value)
    return value.isoformat() if hasattr(value, "isoformat") else str(value)


async def play(case, folder):
    from homeassistant.setup import async_setup_component
    from homeassistant.util.yaml import parse_yaml

    hass = await new_home(folder)
    config = parse_yaml(case["config"])
    members = set(case["members"]) | {s["state"] for s in case.get("steps", []) if "state" in s}
    answers = []

    def show(**more):
        states = {}
        for state in hass.states.async_all():
            if state.entity_id in members:
                continue
            text = json.loads(json.dumps(state.as_dict(), default=shown))
            # Nothing at all is not there in this home.
            attributes = {k: v for k, v in text["attributes"].items() if v is not None}
            states[state.entity_id] = {"state": text["state"], "attributes": attributes}
        answers.append({"states": dict(sorted(states.items())), **more})

    try:
        # The players bring pictures for a page, which nobody opens here.
        hass.config.components |= {"http"}
        hass.http = MagicMock()
        await async_setup_component(hass, "homeassistant", {})
        for name, state in case["members"].items():
            hass.states.async_set(name, state["state"], state.get("attributes", {}))
        # The old form has to be there before those that look at it.
        for name in sorted(config, key=lambda name: name != "group"):
            if not await async_setup_component(hass, name, config):
                return "refused"
        await hass.async_block_till_done()
        if not any(s.entity_id not in members for s in hass.states.async_all()):
            return "refused"
        show()
        for step in case.get("steps", []):
            more = {}
            if "state" in step:
                hass.states.async_set(step["state"], step["is"], step.get("attributes", {}))
            elif "gone" in step:
                hass.states.async_remove(step["gone"])
            else:
                domain, service = step["call"].split(".")
                try:
                    await hass.services.async_call(domain, service, step["data"], blocking=True)
                except Exception:
                    more["error"] = True
            # A group that is in another one is heard a moment later.
            for _ in range(5):
                await hass.async_block_till_done()
                await asyncio.sleep(0)
            show(**more)
        return answers
    finally:
        await hass.async_stop(force=True)


def number(value):
    """A number as it is written in Rust, with `_` after each three digits."""
    text, _, power = repr(value).partition("e")
    whole, _, rest = text.partition(".")
    rest = "_".join(rest[i : i + 3] for i in range(0, len(rest), 3)) or "0"
    return f"{int(whole):_}.{rest}" + (f"e{power}" if power else "")


def units():
    """`src/units/table.rs`"""
    from homeassistant.components.sensor.const import (
        DEVICE_CLASS_UNITS,
        UNIT_CONVERTERS,
    )
    from homeassistant.util.unit_conversion import SpeedConverter, TemperatureConverter

    families = {}
    for device_class, converter in UNIT_CONVERTERS.items():
        families.setdefault(converter, []).append(device_class.value)
    lines = [
        "// SPDX-License-Identifier: Apache-2.0",
        "//! What the units of a sensor are worth in one another, written by",
        "//! `tools/compare.py units` from `util/unit_conversion.py` and",
        "//! `components/sensor/const.py` of Home Assistant 2026.5.2 (Apache-2.0).",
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
    lines += ["];", ""]
    table = CRATE / "src" / "units" / "table.rs"
    table.parent.mkdir(exist_ok=True)
    table.write_text("\n".join(lines))


def main():
    logging.disable(logging.CRITICAL)
    if sys.argv[1:] == ["units"]:
        return units()
    cases, lines = yaml.safe_load((CASES / "groups.yaml").read_text()), []
    for case in cases:
        with tempfile.TemporaryDirectory() as folder:
            answers = asyncio.run(play(case, folder))
        steps = answers
        if answers != "refused":
            dumped = [json.dumps(step, ensure_ascii=False) for step in answers]
            steps = None
        case_text = json.dumps(case, ensure_ascii=False)
        text = '"refused"' if steps else "[\n   " + ",\n   ".join(dumped) + "\n  ]"
        lines.append(f' {{"case": {case_text},\n  "shown": {text}}}')
    (CASES / "groups.json").write_text("[\n" + ",\n".join(lines) + "\n]\n")
    print(len(cases), "homes")


if __name__ == "__main__":
    main()
