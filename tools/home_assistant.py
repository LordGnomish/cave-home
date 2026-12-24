#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Home Assistant itself, for the programs that ask it what it does.

A crate that behaves as Home Assistant does has cases of its own, a program
`tools/compare.py` that plays them in Home Assistant and writes its answers next
to them, and a test that compares a home here with these answers. Which release
is asked stands in the `parity.manifest.toml` of the crate and nowhere else. To
follow a new one, write it there, and

    python3 tools/home_assistant.py

runs all of these programs, or those of the crates that are named behind it. The
tests that fail then are the work. `uv` (https://docs.astral.sh/uv) fetches the
release and a Python for it from PyPI; without `uv` it is

    python3.14 -m venv ha
    ha/bin/pip install homeassistant==RELEASE
    ha/bin/python tools/home_assistant.py

CI does not run this, and nothing of Home Assistant (Apache-2.0) is kept here.
What follows is what these programs share.
"""

import asyncio
import datetime as date_and_time
import importlib.metadata
import json
import logging
import math
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time
import tomllib

CRATES = pathlib.Path(__file__).resolve().parent.parent / "crates"

# The Python that `uv` fetches for it.
PYTHON = "3.14"

UTC, timedelta = date_and_time.UTC, date_and_time.timedelta
REAL_DATE, REAL_DATETIME = date_and_time.date, date_and_time.datetime


def followed(crate):
    """The release of Home Assistant that the crate in the folder `crate` follows."""
    manifest = tomllib.loads((crate / "parity.manifest.toml").read_text(encoding="utf-8"))
    said = manifest["crate"]["upstream_release"]
    return re.search(r"(?:home-assistant/core |^)([\d.]+)", said)[1]


def begin(program, *more):
    """The crate that `program` belongs to, and where the answers are from, once
    the release that it follows runs here with the packages `more`. Until then
    the program begins again in an environment that has them."""
    crate = pathlib.Path(program).resolve().parent.parent
    release = followed(crate)
    try:
        there = importlib.metadata.version("homeassistant")
    except importlib.metadata.PackageNotFoundError:
        there = None
    # A set of Python has the same order each time then.
    if there == release and os.environ.get("PYTHONHASHSEED") == "0":
        logging.disable(logging.CRITICAL)
        begin_clock()
        return crate, f"Home Assistant {release} (Apache-2.0)"
    os.environ["PYTHONHASHSEED"] = "0"
    python = [sys.executable]
    if there != release:
        python = ["uv", "run", "--no-project", "--python", PYTHON]
        for package in (f"homeassistant=={release}", *more):
            python += ["--with", package]
        python.append("python")
    sys.stdout.flush()
    os.execvp(python[0], [*python, *sys.argv])


# ---- the clock --------------------------------------------------------------


class Clock:
    """What the computer shows, which a case says."""

    now = REAL_DATETIME(2026, 1, 1, tzinfo=UTC)


class IsReal(type):
    def __instancecheck__(cls, value):
        return isinstance(value, cls.__mro__[1])


class datetime(REAL_DATETIME, metaclass=IsReal):
    @classmethod
    def now(cls, tz=None):
        shown = Clock.now.astimezone(tz)
        return shown if tz else shown.replace(tzinfo=None)

    @classmethod
    def today(cls):
        return cls.now()


class date(REAL_DATE, metaclass=IsReal):
    @classmethod
    def today(cls):
        return datetime.now().date()


def begin_clock():
    """Before Home Assistant is there and takes the real one."""
    date_and_time.datetime, date_and_time.date = datetime, date
    time.time = lambda: Clock.now.timestamp()


class Loop(asyncio.SelectorEventLoop):
    """An event loop whose time passes when a case says so."""

    passed = 0.0

    def time(self):
        return 1000.0 + self.passed

    async def pass_time(self, seconds):
        """Let `seconds` pass, and everything happen that is due meanwhile."""
        end = self.passed + seconds
        while True:
            due = [handle.when() for handle in self._scheduled if not handle.cancelled()]
            due = min((when - 1000.0 for when in due), default=math.inf)
            step = max(min(due, end), self.passed)
            Clock.now += timedelta(seconds=step - self.passed)
            self.passed = step
            await settle()
            if due > end:
                return

    def forget(self):
        """What a home that has stopped still waits for ends with its program,
        and here the next one runs in the same."""
        for handle in self._scheduled:
            handle.cancel()


async def settle():
    """Until nothing more happens by itself. Not until all is done, as
    `async_block_till_done` has it: a script may wait for the clock."""
    for _ in range(200):
        await asyncio.sleep(0)


# ---- a home -----------------------------------------------------------------


async def new_home(folder, zone="UTC", place=(0, 0)):
    """A home in `folder` with nothing in it, as far as Home Assistant comes
    before it looks at its settings. What was there before is in the folder.
    `hass.async_start()` ends the start."""
    from homeassistant import bootstrap, loader
    from homeassistant.config_entries import ConfigEntries
    from homeassistant.core import HomeAssistant

    hass = HomeAssistant(str(folder))
    await hass.config.async_set_time_zone(zone)
    hass.config.latitude, hass.config.longitude = place
    # What a case needs has to be there already.
    hass.config.skip_pip = True
    hass.config_entries = ConfigEntries(hass, {})
    loader.async_setup(hass)
    hass.data[loader.DATA_CUSTOM_COMPONENTS] = {}
    await bootstrap.async_load_base_functionality(hass)
    return hass


def remember(folder, before, at):
    """Write down what was worth what `before`, as Home Assistant does it at its
    stop: `{"light.hall": {"state": "on", "attributes": {}}}`."""
    kept = [
        {
            "state": {"entity_id": name, "state": is_["state"], "attributes": is_.get("attributes", {})},
            "extra_data": is_.get("more"),
            "last_seen": at.isoformat(),
        }
        for name, is_ in before.items()
    ]
    file = pathlib.Path(folder) / ".storage" / "core.restore_state"
    file.parent.mkdir(exist_ok=True)
    file.write_text(json.dumps({"version": 1, "minor_version": 1, "key": file.name, "data": kept}))


def parsed(text):
    """The settings in `text`, a `configuration.yaml`."""
    from homeassistant.util.yaml import parse_yaml

    return parse_yaml(text) or {}


def play(what, zone="UTC"):
    """Runs `what(loop, folder)` in an event loop and a folder of its own, on a
    computer in the time zone `zone`."""
    os.environ["TZ"] = zone
    time.tzset()
    loop = Loop()
    asyncio.set_event_loop(loop)
    with tempfile.TemporaryDirectory() as folder:
        try:
            return loop.run_until_complete(what(loop, folder))
        finally:
            # Somebody may still write a file into the folder.
            loop.run_until_complete(loop.shutdown_default_executor())
            loop.close()


# ---- the answers ------------------------------------------------------------


def shown(value):
    """What JSON does not know, as a text."""
    if isinstance(value, set | frozenset):
        return sorted(value)
    return value.isoformat() if hasattr(value, "isoformat") else str(value)


def plain(value):
    """`value` as it is read from JSON."""
    return json.loads(json.dumps(value, default=shown))


def line(value):
    return json.dumps(value, ensure_ascii=False, default=shown)


def write(file, origin, answers, cases=None):
    """Writes the `answers` to `file`, by the names of the cases, with a line for
    each step and with where they are `from`. `cases` go with them for a test
    that reads no YAML."""
    parts = []
    for name, steps in answers.items():
        if isinstance(steps, list):
            steps = "[\n  " + ",\n  ".join(map(line, steps)) + "\n ]"
        else:
            steps = line(steps)
        if cases is not None:
            steps = f'{{"case": {line(cases[name])},\n "shown": {steps}}}'
        parts.append(f" {line(name)}: {steps}")
    text = "{\n" + f'"from": {line(origin)},\n"cases": {{\n' + ",\n".join(parts) + "\n}}\n"
    file.write_text(text, encoding="utf-8")


def main():
    names = sys.argv[1:] or sorted(path.parent.parent.name for path in CRATES.glob("*/tools/compare.py"))
    for name in names:
        print(name, flush=True)
        program = CRATES / name / "tools" / "compare.py"
        subprocess.run([sys.executable, str(program)], check=True)


if __name__ == "__main__":
    main()
