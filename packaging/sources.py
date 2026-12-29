#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""What in cave-home is from others: third-party/sources.toml, and its check.

    packaging/sources.py          says what is wrong, and fails then
    packaging/sources.py --write  puts the missing lines into our files

`notices.py` prints the list into the package. The check also looks at the
licence of every crate that cargo knows of, so also of those for tests and for
other systems.
"""

import json
import re
import subprocess
import sys
import tomllib
from fnmatch import fnmatchcase
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TEXTS = "packaging/third-party"
NEEDED = ("name", "upstream", "release", "licence", "copyright")
OTHER = ("text", "notice", "note", "files", "data", "read_for", "cited_as")
# How a file says that it is a port. A line with a `not` in it says the opposite.
PORT = re.compile(
    r"^\s*//[/!]? (?!.*\bnot\b)(?:.*(?:[Hh]and-port|[Ll]ine-by-line port) of "
    r"|.*\b[Pp]orted from |(?:.* [—–] p|P)ort of (?:[a-z]+ )?`|Source: [\w-]+/[\w-]+@)",
    re.MULTILINE,
)
LINE = re.compile(r"^(?://|#) (Portions of .+: copyright .+)$", re.MULTILINE)


def is_allowed(licence, allowed):
    """Whether one may choose from the SPDX expression only what is allowed."""
    words = re.findall(r"[()/]|[^\s()/]+", licence or "")

    def either():
        good = both()
        while words and words[0] in ("OR", "/"):
            words.pop(0)
            # Both sides are read, whatever the first one says.
            good = both() or good
        return good

    def both():
        good = one()
        while words and words[0] == "AND":
            words.pop(0)
            good = one() and good
        return good

    def one():
        word = words.pop(0)
        if word == "(":
            good = either()
            if words.pop(0) != ")":
                raise ValueError(licence)
            return good
        if words and words[0] == "WITH":
            # An exception allows more than the licence, never less.
            del words[:2]
        return word in allowed

    try:
        return either() and not words
    except (IndexError, ValueError):
        return False


def line_of(source):
    """What stands at the head of a file with something of `source` in it."""
    return f"Portions of {source['name']} ({source['licence']}): copyright {source['copyright']}"


def read():
    with (ROOT / TEXTS / "sources.toml").open("rb") as file:
        return tomllib.load(file)


def tracked():
    """The files of the repository."""
    listed = subprocess.run(
        ["git", "ls-files", "-z", "crates"], cwd=ROOT, check=True, capture_output=True, text=True
    ).stdout
    return [name for name in listed.split("\0") if name and (ROOT / name).is_file()]


def matching(pattern, files):
    return [name for name in files if fnmatchcase(name, pattern)]


def within(about, crates):
    """The sources of which something is in one of `crates`."""
    return [
        source
        for source in about["source"]
        if any(crate in crates for crate in source.get("read_for", []))
        or any(
            path.split("/")[1] in crates
            for path in source.get("files", []) + source.get("data", [])
        )
    ]


def mistakes(about, root, files):
    """What is wrong with the list, or with `files` of the folder `root`."""
    wrong = []
    names = set()
    lines = {}
    crates = {name.split("/")[1] for name in files}
    for source in about["source"]:
        name = source.get("name", "a source without a name")
        if name in names:
            wrong.append(f"{name}: is there twice")
            continue
        names.add(name)
        missing = [field for field in NEEDED if not source.get(field)]
        unknown = [field for field in source if field not in NEEDED + OTHER]
        if missing or unknown:
            wrong.append(f"{name}: without {missing}, and nobody knows {unknown}")
            continue
        if not is_allowed(source["licence"], about["allowed"]):
            wrong.append(f"{name}: {source['licence']} is no licence we allow")
        for field in ("text", "notice"):
            if field in source and not (root / TEXTS / source[field]).is_file():
                wrong.append(f"{name}: {TEXTS}/{source[field]} is missing")
        if "text" not in source and not is_allowed(source["licence"], ["Apache-2.0"]):
            wrong.append(f"{name}: the text of {source['licence']} is not named")
        wrong += [
            f"{name}: there is no crate {crate}"
            for crate in source.get("read_for", [])
            if crate not in crates
        ]
    if wrong:
        # Our files are held against a list that is right in itself.
        return wrong
    for source in about["source"]:
        name = source["name"]
        for pattern in source.get("files", []) + source.get("data", []):
            found = matching(pattern, files)
            if not found:
                wrong.append(f"{name}: there is no file {pattern}")
            if pattern in source.get("files", []):
                for file in found:
                    lines.setdefault(file, []).append(line_of(source))
    cited = [
        (re.compile(source["cited_as"]), source)
        for source in about["source"]
        if "cited_as" in source
    ]
    for file in files:
        if not file.endswith((".rs", ".proto")):
            continue
        text = (root / file).read_text(encoding="utf-8")
        crate, _, path = file.removeprefix("crates/").partition("/")
        wrong += [
            f"{file}: names a file of {source['name']}, which is not listed for {crate}"
            for pattern, source in cited
            if path.startswith("src/") and pattern.search(text)
            if not within({"source": [source]}, [crate])
        ]
        there = LINE.findall(text)
        wanted = lines.get(file, [])
        wrong += [f"{file}: without the line `{line}`" for line in wanted if line not in there]
        wrong += [f"{file}: is not listed for `{line}`" for line in there if line not in wanted]
        if not wanted and not there and "/tests/" not in file and PORT.search(text):
            wrong.append(f"{file}: says that it is a port, and is on no list")
    return wrong


def write(about):
    """Put the lines behind the first one of each file, that of our licence."""
    files = tracked()
    for source in about["source"]:
        for pattern in source.get("files", []):
            for file in matching(pattern, files):
                text = (ROOT / file).read_text(encoding="utf-8")
                line = f"// {line_of(source)}\n"
                if line in text:
                    continue
                first = "// SPDX-License-Identifier: Apache-2.0\n"
                rest = text.removeprefix(first)
                (ROOT / file).write_text(first + line + rest, encoding="utf-8")


def libraries(allowed):
    """The crates of others that have no licence we allow."""
    # Without `--filter-platform`, those for all systems are in it.
    about = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--locked", "--format-version", "1"],
            cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True,
        ).stdout
    )  # fmt: skip
    return [
        f"{crate['name']} {crate['version']}: {crate['license']} is no licence we allow"
        for crate in about["packages"]
        if crate["source"] and not is_allowed(crate["license"], allowed)
    ]


def main():
    about = read()
    if sys.argv[1:] == ["--write"]:
        write(about)
    elif sys.argv[1:]:
        sys.exit(__doc__)
    wrong = mistakes(about, ROOT, tracked()) + libraries(about["allowed"])
    for line in wrong:
        print(f"sources.py: {line}", file=sys.stderr)
    sys.exit(1 if wrong else 0)


if __name__ == "__main__":
    main()
