#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Refuses a repository whose release can switch overflow-checks off."""

import os
import re
import sys
import tomllib
from pathlib import Path

OFF = re.compile(r"overflow-checks\s*=\s*(?:off|false|no|0)\b", re.I)


def walk(node, where):
    if isinstance(node, dict):
        if node.get("overflow-checks") is False:
            raise SystemExit(f"{where} switches overflow-checks off")
        for key, value in node.items():
            if "rustflags" in str(key):
                text = " ".join(value) if isinstance(value, list) else str(value)
                if OFF.search(text.replace("\x1f", " ")):
                    raise SystemExit(f"{where} switches overflow-checks off")
            walk(value, where)
    elif isinstance(node, list):
        for value in node:
            walk(value, where)


def check(repository, environment):
    root = Path(repository)
    manifest = tomllib.loads((root / "Cargo.toml").read_text())
    if manifest.get("profile", {}).get("release", {}).get("overflow-checks") is not True:
        raise SystemExit("Cargo.toml does not set overflow-checks = true for the release")
    paths = [
        root / "Cargo.toml",
        root / ".cargo/config.toml",
        root / ".cargo/config",
        *(root / "crates").glob("*/Cargo.toml"),
    ]
    for path in paths:
        if path.is_file():
            walk(tomllib.loads(path.read_text()), str(path))
    env = environment.get("CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS", "")
    if env.lower() in ("false", "0", "off", "no"):
        raise SystemExit("the environment switches overflow-checks off")
    for name in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"):
        if OFF.search(environment.get(name, "").replace("\x1f", " ")):
            raise SystemExit(f"{name} switches overflow-checks off")


def main(argv):
    if len(argv) != 1:
        raise SystemExit("usage: overflow-checks.py REPOSITORY")
    check(Path(argv[0]), os.environ)


if __name__ == "__main__":
    main(sys.argv[1:])
