#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Prints what /usr/share/doc/cave-home/copyright says: the licence of
cave-home, those of the projects something in our own crates is from
(third-party/sources.toml), and those of the crates of others that are in the
program. All of them ask for their notices to go with it.

The argument is the target the program is built for.
"""

import json
import subprocess
import sys
from pathlib import Path

import sources

NOTICES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")
# Without a file of its own, a crate has to allow one of these: their texts
# are here already, or they ask for none.
WITHOUT_FILE = ("Apache-2.0", "0BSD", "CC0-1.0", "Unlicense")
# The texts of crates that come without a file, as NAME-VERSION.txt. Another
# version may have another text, so it needs a file of its own.
TEXTS = Path(__file__).resolve().parent / "licences"
RULE = "=" * 78


def output(*command):
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


def from_others(ours):
    """What the list says about the sources of `ours`, crates of cave-home."""
    for source in sources.within(sources.read(), ours):
        print(f"{RULE}\n{source['name']}, {source['upstream']}")
        print(f"Release: {source['release']}")
        print(f"Licence: {source['licence']}")
        print(f"Copyright: {source['copyright']}")
        if "note" in source:
            print(source["note"])
        for what, field in (
            ("Something of it is in", source.get("files", []) + source.get("data", [])),
            ("Its source was read for", source.get("read_for", [])),
        ):
            here = [name for name in field if name.removeprefix("crates/").split("/")[0] in ours]
            if here:
                print(f"{what}:", *here, sep="\n    ")
        print()
        for field in ("text", "notice"):
            if field in source:
                print((sources.ROOT / sources.TEXTS / source[field]).read_text())


def main():
    target = sys.argv[1]
    tree = output(
        "cargo", "tree", "--locked", "--package", "cave-home-binary", "--edges", "normal",
        "--target", target, "--prefix", "none", "--format", "{p}",
    )  # fmt: skip
    used = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
    about = json.loads(
        output("cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target)
    )
    crates = [
        crate
        for crate in about["packages"]
        if crate["source"] and (crate["name"], "v" + crate["version"]) in used
    ]
    if not crates:
        sys.exit("notices.py: found no crates")

    root = Path(about["workspace_root"])
    print("cave-home, https://github.com/LordGnomish/cave-home")
    print("Copyright The cave-home Authors. Licence: Apache-2.0, the text follows.\n")
    print((root / "LICENSE").read_text())

    from_others({name for name, _ in used})

    print(f"{RULE}\nThe standard library of Rust, https://www.rust-lang.org")
    print("Copyright The Rust Project Developers. Licence: MIT OR Apache-2.0\n")
    sysroot = Path(output("rustc", "--print", "sysroot").strip())
    print((sysroot / "share/doc/rust/licenses/MIT.txt").read_text())

    # Many crates carry the very same text: it is printed once.
    printed = {}
    for crate in sorted(crates, key=lambda crate: (crate["name"], crate["version"])):
        folder = Path(crate["manifest_path"]).parent
        files = sorted(
            file
            for file in folder.iterdir()
            if file.is_file() and file.name.upper().startswith(NOTICES)
        )
        text = TEXTS / f"{crate['name']}-{crate['version']}.txt"
        if not files and text.is_file():
            files = [text]
        licence = crate["license"] or f"see {crate['license_file']}"
        if not files and not any(name in licence for name in WITHOUT_FILE):
            sys.exit(f"notices.py: {crate['name']} ({licence}) has no file with its licence")
        print(f"{RULE}\n{crate['name']} {crate['version']}, {crate['repository'] or 'crates.io'}")
        print(f"Licence: {licence}\n")
        for file in files:
            text = file.read_text(errors="replace")
            name = f"{crate['name']} {crate['version']}, {file.name}"
            if text in printed:
                print(f"{file.name}: the same text as that of {printed[text]}")
            else:
                printed[text] = name
                print(f"{file.name}:\n{text}")


if __name__ == "__main__":
    main()
