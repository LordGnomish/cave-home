#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Checks what is proved about the rules in rattle/, with the proof checker of Rattle.

    check_theorems.py RULES ANTT PROGRAM

RULES is the folder rattle/, ANTT the folder antt/ of github.com/anthropics/rattle, and
PROGRAM the checker built from it (`cargo build --release -p antt`).

It reads the rules (`specs/`) and the sentences about them (`proofs/`). That the program
keeps the rules is for the compiler of Rattle, so the files that speak of the program are
left out here: `Lib.antt`, `Invariants.antt` and `Program.antt` of `proofs/`, and
`specs/Seen.antt`.
"""

import json
import pathlib
import subprocess
import sys
import tempfile

OF_THE_COMPILER = {"Lib", "Invariants", "Program"}
SEEN = "Seen"


def modules(files):
    return "".join(f"pub mod {file.stem}\n" for file in files)


def lay_out(crates, antt, project):
    """The same names as in a crate of Rattle: `Rattle.tries.specs.Keypad`."""
    mounts = {"std": str(antt / "lib"), "native": str(antt / "lib/native")}
    settings = {"name": "Rattle", "mounts": mounts, "native-extensions": ["nat"]}
    (project / "antt-project.json").write_text(json.dumps(settings))
    source = project / "src"
    source.mkdir()
    (source / "Lib.antt").write_text(modules(crates))
    for crate in crates:
        folder = source / crate.name
        folder.mkdir()
        (source / f"{crate.name}.antt").write_text("pub mod specs\npub mod proofs\n")
        lines = (crate / "specs/Lib.antt").read_text().splitlines(keepends=True)
        of_the_program = (f"pub mod {SEEN}", f"pub from {SEEN} use")
        rules = [line for line in lines if not line.startswith(of_the_program)]
        (folder / "specs.antt").write_text("".join(rules))
        proofs = [one for one in sorted((crate / "proofs").glob("*.antt")) if one.stem not in OF_THE_COMPILER]
        (folder / "proofs.antt").write_text(modules(proofs))
        specs = [one for one in sorted((crate / "specs").glob("*.antt")) if one.stem not in ("Lib", SEEN)]
        for kind, files in (("specs", specs), ("proofs", proofs)):
            (folder / kind).mkdir()
            for file in files:
                (folder / kind / file.name).write_text(file.read_text())


def main(arguments):
    if len(arguments) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    rules, antt, program = (pathlib.Path(one).resolve() for one in arguments)
    crates = sorted(one.parent.parent for one in rules.glob("*/specs/Lib.antt"))
    if not crates:
        print(f"{rules} has no rules", file=sys.stderr)
        return 2
    with tempfile.TemporaryDirectory() as folder:
        project = pathlib.Path(folder)
        lay_out(crates, antt, project)
        # Without `--allow-holes` a part that is missing is an error. Nothing is taken from a cache.
        return subprocess.run([program, "check", "--no-cache", "src"], cwd=project, check=False).returncode


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
