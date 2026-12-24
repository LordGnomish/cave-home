#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Ask Home Assistant what it takes in the section `homeassistant`.

`tests/compared/home.yaml` has the fields, each with things that somebody may
write behind it. `home.json` gets what Home Assistant makes of each of them, or
that it refuses it, and the languages that it knows, by the release that
cave-home-configuration follows: the settings of a home are one thing. A test in
`src/configuration/home.rs` compares with that. CI does not run this.

    python3 crates/cave-home-binary/tools/compare.py

`tools/home_assistant.py` says what it needs.
"""

import pathlib
import sys

HERE = pathlib.Path(__file__).resolve()
sys.path.insert(0, str(HERE.parents[3] / "tools"))

import home_assistant
from home_assistant import plain

_, ORIGIN = home_assistant.begin(HERE.parents[2] / "cave-home-configuration" / "tools" / "compare.py")
CASES = HERE.parents[1] / "tests" / "compared"

# The rest of the place.
BOTH = {"latitude": {"longitude": 16.37}, "longitude": {"latitude": 48.21}}


def main():
    import probatio
    import yaml
    from homeassistant.core_config import CORE_CONFIG_SCHEMA
    from homeassistant.generated.languages import LANGUAGES

    fields = yaml.safe_load((CASES / "home.yaml").read_text(encoding="utf-8"))
    answers = {}
    for name, values in fields.items():
        answers[name] = []
        for value in values:
            try:
                settings = CORE_CONFIG_SCHEMA({name: value, **BOTH.get(name, {})})
            except probatio.Invalid:
                answers[name].append({"written": value, "refused": True})
            else:
                answers[name].append({"written": value, "is": plain(settings.get(name))})
    answers["languages"] = sorted(LANGUAGES)
    home_assistant.write(CASES / "home.json", ORIGIN, answers)
    print(len(fields), "fields")


if __name__ == "__main__":
    main()
