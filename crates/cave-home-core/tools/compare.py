#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Ask Home Assistant what it makes of names.

`tests/compared/names.yaml` has names that people give to rooms and things.
`names.json` gets

- `ids`: what each of them is in an id;
- `letters`: what a letter or sign of many alphabets is there between `a` and `b`,
  and behind it all of those that are the same;
- `small`: the letters that are others when their size does not matter, each with
  what it is then: two rooms cannot have names that are the same so;
- `rooms`: after each step which rooms there are, by their ids, or that it is an
  error.

It asks the release that `parity.manifest.toml` names. The tests of the crate
compare with that. CI does not run this.

    python3 crates/cave-home-core/tools/compare.py

`tools/home_assistant.py` says what it needs.
"""

import pathlib
import sys
import unicodedata

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[3] / "tools"))

import home_assistant
from home_assistant import new_home, play

CRATE, ORIGIN = home_assistant.begin(__file__)
CASES = CRATE / "tests" / "compared"

# Latin and marks, Greek, Cyrillic, Armenian, Hebrew, Arabic and Persian, from Hindi
# to Lao, Georgian, Khmer, more Latin, more Greek, signs and currencies, letters
# that are signs and numbers, arrows and circles, ornaments, Japanese, five Chinese
# ones that others read in another way, and wide letters.
RANGES = [
    (0x00A1, 0x024F), (0x0300, 0x036F), (0x0370, 0x03FF), (0x0400, 0x052F),
    (0x0531, 0x0587), (0x0591, 0x05F4), (0x060C, 0x06FF), (0x0900, 0x0EFF),
    (0x10A0, 0x10FF), (0x1780, 0x17FF), (0x1E00, 0x1EFF), (0x1F00, 0x1FFF),
    (0x2010, 0x2044), (0x20A0, 0x20BF), (0x2100, 0x214F), (0x2150, 0x218B),
    (0x2190, 0x27BF), (0x3001, 0x30FF), (0x4E48, 0x4E48), (0x4EC0, 0x4EC0),
    (0x4EF7, 0x4EF7), (0x65C5, 0x65C5), (0x672F, 0x672F), (0xFF01, 0xFF5E),
]


def letters():
    for first, last in RANGES:
        for code in range(first, last + 1):
            if unicodedata.category(chr(code)) not in ("Cn", "Cc", "Cf"):
                yield chr(code)


async def course(steps, folder):
    from homeassistant.helpers import area_registry

    hass = await new_home(folder)
    rooms = area_registry.async_get(hass)
    shown = []
    for step in steps:
        try:
            if "add" in step:
                rooms.async_create(step["add"])
            elif "rename" in step:
                rooms.async_update(step["rename"], name=step["to"])
            else:
                rooms.async_delete(step["remove"])
        except (ValueError, KeyError):
            shown.append("error")
        else:
            shown.append({room.id: room.name for room in rooms.async_list_areas()})
    await hass.async_stop(force=True)
    return shown


def main():
    import yaml
    from homeassistant.helpers.normalized_name_base_registry import normalize_name
    from homeassistant.util import slugify

    cases = yaml.safe_load((CASES / "names.yaml").read_text(encoding="utf-8"))
    rooms = {case["name"]: case["steps"] for case in cases["rooms"]}
    courses = {name: play(lambda _, folder: course(steps, folder)) for name, steps in rooms.items()}
    small = {letter: normalize_name(letter) for letter in letters()}
    the_same = {}
    for letter in letters():
        the_same.setdefault(slugify(f"a{letter}b"), []).append(letter)
    answers = {
        "ids": {name: slugify(name) for name in cases["names"]},
        "letters": {name: "".join(all_of_them) for name, all_of_them in the_same.items()},
        "small": {letter: other for letter, other in small.items() if letter != other},
        "rooms": {name: {"steps": rooms[name], "shown": courses[name]} for name in rooms},
    }
    home_assistant.write(CASES / "names.json", ORIGIN, answers)
    print(len(answers["ids"]), "names,", len(small), "letters,", len(rooms), "courses")


if __name__ == "__main__":
    main()
