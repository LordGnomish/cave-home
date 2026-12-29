#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""What is promised, by name, so that nothing goes without a word.

    promises.py CRATE            writes CRATE/promises.txt
    promises.py --check CRATE    writes nothing, and fails if it is another

CRATE is a folder like rattle/tries. The list has what stands in `specs/` and `proofs/`,
and what each function in `src/` promises. For a prover it is no mistake when a sentence
is gone. Here it is one, until the list says so as well.
"""

import difflib
import pathlib
import re
import sys

DECLARED = re.compile(r"^(?:(?:pub|abbrev|data|record) )*([^\s:(){]+)(?: \S+)*? :(?=\s|$)")
OWNER = re.compile(r"^impl(?:<[^>]*>)? (?:([\w:]+)(?:<[^>]*>)? for )?(\w+)")
MARK = re.compile(r"^\s*#\[(total|never_panics)\]")
FUNCTION = re.compile(r"^\s*(?:pub(?:\([^)]*\))? )?(?:(?:const|async|unsafe) )*fn (\w+)")
CLAUSE = re.compile(r"^\s+(ensures|requires|total_if|panics_only_if)\b(?: (\w+))? \{")


def of_the_rules(lines):
    """The names that begin at the start of a line, each once."""
    found = (DECLARED.match(line) for line in lines if not line.startswith(("--", "from ", "use ", "mod ")))
    return list(dict.fromkeys(one.group(1) for one in found if one))


def of_the_program(lines):
    """Each function with its marks and the names of its clauses."""
    owner, marks, said = "", [], []
    for line in lines:
        if line.startswith("}"):
            owner = ""
        elif found := OWNER.match(line):
            owner = "::".join(filter(None, (found.group(2), found.group(1)))) + "::"
        elif found := MARK.match(line):
            marks.append(found.group(1))
        elif found := FUNCTION.match(line):
            said.append([owner + found.group(1), *marks])
            marks = []
        elif found := CLAUSE.match(line):
            said[-1].append(" ".join(filter(None, found.groups())))
    return [f"{name}: {', '.join(what) or 'nothing'}" for name, *what in said]


def listed(crate):
    lines = ["# What is promised here, by name. Written by tools/rattle/promises.py."]
    for kind, ending, read in (("specs", "antt", of_the_rules), ("proofs", "antt", of_the_rules), ("src", "rt", of_the_program)):
        for file in sorted((crate / kind).rglob(f"*.{ending}")):
            names = read(file.read_text(encoding="utf-8").splitlines())
            lines += ["", f"{file.relative_to(crate)}", *(f"    {name}" for name in names)] if names else []
    return "\n".join(lines) + "\n"


def main(arguments):
    check = arguments[:1] == ["--check"]
    folders = arguments[1:] if check else arguments
    if len(folders) != 1 or not pathlib.Path(folders[0], "src").is_dir():
        print(__doc__, file=sys.stderr)
        return 2
    crate = pathlib.Path(folders[0])
    now, file = listed(crate), crate / "promises.txt"
    if not check:
        file.write_text(now, encoding="utf-8")
        return 0
    before = file.read_text(encoding="utf-8") if file.is_file() else ""
    sys.stderr.writelines(difflib.unified_diff(before.splitlines(True), now.splitlines(True), str(file), "what is there"))
    return int(before != now)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
