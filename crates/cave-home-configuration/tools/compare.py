#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Ask Home Assistant what it makes of the files of a home.

- `files.json`: for each home of `files.yaml` the sections that Home Assistant has
  when it has read the files as at a start, with everything they include and with
  the packages in their places. A home of which it reads nothing is `refused`,
  and `complains` has the packages that it has logged an error about.
- `lists.json`: the sections that it puts together as lists when packages have
  them as well, as far as their integrations need nothing from elsewhere. All
  others are blocks.

It asks the release that `parity.manifest.toml` names. The tests of the crate
compare with that. CI does not run this.

    python3 crates/cave-home-configuration/tools/compare.py

`tools/home_assistant.py` says what it needs. What a home here does otherwise on
purpose stands in `files.yaml`, below `here`.
"""

import importlib.metadata
import os
import pathlib
import re
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[3] / "tools"))

import home_assistant
from home_assistant import new_home, plain, play

CRATE, ORIGIN = home_assistant.begin(__file__)
# It reads the files for Home Assistant.
ORIGIN += f", annotatedyaml {importlib.metadata.version('annotatedyaml')} (Apache-2.0)"
CASES = CRATE / "tests" / "compared"

# Cargo sets it for the tests as well.
os.environ["CARGO_PKG_NAME"] = CRATE.name


class Complaints:
    """The log of `config.py`: which packages it says something about."""

    def __init__(self):
        self.packages = []

    def error(self, text, *more):
        said = text % more
        about = re.match(r"Setup of package '(.*?)'|(Invalid package configuration)", said)
        name = about and (about[1] or "all")
        if name and name not in self.packages:
            self.packages.append(name)

    def __getattr__(self, _):
        return lambda *more, **named: None


async def settings(case, folder):
    from homeassistant import config
    from homeassistant.exceptions import HomeAssistantError

    for name, text in case["files"].items():
        file = pathlib.Path(folder) / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text, encoding="utf-8")
    hass = await new_home(folder)
    config._LOGGER = Complaints()
    try:
        read = await config.async_hass_config_yaml(hass)
    except HomeAssistantError:
        await hass.async_stop(force=True)
        return {"refused": True}
    read.get("homeassistant", {}).pop("packages", None)
    answer = {"settings": plain(read)}
    if config._LOGGER.packages:
        answer["complains"] = config._LOGGER.packages
    await hass.async_stop(force=True)
    return answer


async def lists(folder):
    """How `merge_packages_config` puts a section together goes by its integration."""
    import homeassistant
    from homeassistant import config, loader

    hass = await new_home(folder)
    components = pathlib.Path(homeassistant.__file__).parent / "components"
    names = []
    for path in sorted(components.iterdir()):
        if not (path / "manifest.json").exists():
            continue
        try:
            integration = await loader.async_get_integration(hass, path.name)
            component = await integration.async_get_component()
        except ImportError:
            # It needs a package that is not here.
            continue
        try:
            platform = await integration.async_get_platform("config")
        except ImportError:
            platform = None
        is_list = getattr(platform, "PACKAGE_MERGE_HINT", None) == "list"
        is_list = is_list or hasattr(component, "PLATFORM_SCHEMA")
        if not is_list and hasattr(component, "CONFIG_SCHEMA"):
            is_list = config._identify_config_schema(component) == "list"
        if is_list:
            names.append(path.name)
    await hass.async_stop(force=True)
    return names


def main():
    import yaml

    cases = yaml.safe_load((CASES / "files.yaml").read_text(encoding="utf-8"))
    cases = {case["name"]: case for case in cases}
    answers = {name: play(lambda _, folder: settings(case, folder)) for name, case in cases.items()}
    home_assistant.write(CASES / "files.json", ORIGIN, answers, cases)
    names = play(lambda _, folder: lists(folder))
    home_assistant.write(CASES / "lists.json", ORIGIN, {"lists": names})
    print(len(cases), "homes,", len(names), "lists")


if __name__ == "__main__":
    main()
