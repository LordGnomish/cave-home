#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""How much of our code is Rattle, and in which order the rest can go over (ADR-051).

    python3 -I scripts/rattle-map.py            the number and a summary
    python3 -I scripts/rattle-map.py --write    writes docs/rattle-map.md
    python3 -I scripts/rattle-map.py --check    is the page the one for this commit?

A line is a line of an `.rs` file below `src` that a build without tests reads, an empty
one and a comment too. So items behind `#[cfg(test)]` are not counted, wherever they stand
in a file, nor the files that only such an item brings in. A line is Rattle when the lane
compiles it: its crate stands in rattle-lane.txt, and the line needs no feature, because
the lane has none on.

Where a cut would go is an estimate from the text. A file is tied when it names a library
of others, or needs something from a file of ours that is tied. The others are free.
"""

import argparse
import functools
import re
import subprocess
import sys
import tomllib
from collections import Counter, defaultdict
from pathlib import Path

REPOSITORY = Path(__file__).resolve().parent.parent
PAGE = "docs/rattle-map.md"
COUNTED = ("Cargo.toml", "crates", "scripts/rattle-lane.txt", "scripts/crate-reach.txt")
OTHER_NAMES = {"rustls-webpki": "webpki", "md-5": "md5"}  # the code calls them otherwise than Cargo.toml
CUTS, LIBRARIES = 15, 8  # so many stand on the page itself
OURS, LANE = 1, 0  # what `holds` takes a feature for when we count all of our lines, and in the lane

NOT_CODE = re.compile(
    r"""//[^\n]*|/\*(?:[^*/]|\*(?!/)|/(?!\*)|/\*(?:[^*]|\*(?!/))*\*/)*\*/|\b[bc]?r(?P<fence>\#*)".*?"(?P=fence)"""
    r"""|"(?:\\.|[^"\\])*"|'(?:\\(?:u\{\w+\}|x\w\w|.)|[^\\'\n])'|\br\#(?=\w)""",
    re.DOTALL,
)
CFG = re.compile(r"#(!?)\[\s*cfg\s*\(((?:[^()]|\((?:[^()]|\([^()]*\))*\))*)\)\s*\]")
SEEN = r"(?:pub(?:\s*\([^)]*\))?\s+)?"
ITEM = re.compile(rf"\s*(?:#\[.*\]\s*)*{SEEN}(?:(?:const|async|unsafe|extern)\s+)*(?:fn|struct|enum|trait|impl)\b")
DEFINES = re.compile(r"\b(?:fn|struct|enum|trait|type|static|mod(?=\s+\w+\s*\{)|const(?!\s+fn\b))\s+(\w+)")
USE = re.compile(rf"({SEEN})\buse\s+([^;]+);")
PATH = re.compile(r"(?<![\w:.])((?:\w+\s*::\s*)+\w+)")
LETTER = re.compile(r"[^\n]")


def end_of_item(code, at):
    """Where the item ends that begins here: the first line that closes its brackets and ends in `}`, `;` or `,`."""
    ends, depth = ("}", ";") if ITEM.match(code, at) else ("}", ";", ","), 0
    for line in re.compile(r".+\n?").finditer(code, at):
        depth += sum(map(line.group().count, "([{")) - sum(map(line.group().count, ")]}"))
        if depth <= 0 and line.group().rstrip().endswith(ends):
            return line.end()
    return len(code)


def holds(said, feature):
    """What a cfg says without tests, when each feature says this: 0 is no, 1 is perhaps, 2 is yes."""
    said, known = re.sub(r'\s|=\s*"[^"]*"', "", said), {"test": 0, "feature": feature}
    said = re.sub(r"\b(?!(?:all|any|not)\()[a-z]\w*", lambda one: str(known.get(one.group(), 1)), said)
    while found := re.search(r"(all|any|not)\(([\d,]*)\)", said):
        parts = [int(one) for one in found.group(2).split(",") if one]
        value = {"all": min, "any": max, "not": lambda one: 2 - one[0]}[found.group(1)](parts)
        said = said.replace(found.group(), str(value))
    return int(said)


@functools.cache
def read(path, feature):
    """What a build reads of a file: its code without comments and strings, and how many lines that is."""
    text, at = path.read_text(encoding="utf-8"), 0
    code, lines = NOT_CODE.sub(lambda one: LETTER.sub(" ", one.group()), text), len(text.splitlines())
    while found := CFG.search(code, at):
        at = found.end()
        if holds(text[found.start(2) : found.end(2)], feature):
            continue
        if found.group(1):
            return "", 0
        begin, at = code.rfind("\n", 0, found.start()) + 1, end_of_item(code, at)
        lines -= code.count("\n", begin, at)
        code = code[:begin] + LETTER.sub(" ", code[begin:at]) + code[at:]
    return code, lines


def walk(root, feature):
    """What the compiler reads when it begins at this file: {file: (the file above it, its name there)}."""
    found, waiting = {root: (None, "")}, [root]
    while waiting:
        path = waiting.pop()
        below = path.parent if path.name == "mod.rs" or path == root else path.with_suffix("")
        for name in re.findall(r"\bmod\s+(\w+)\s*;", read(path, feature)[0]):
            for one in (below / f"{name}.rs", below / name / "mod.rs"):
                if one.is_file() and one not in found:
                    found[one] = path, name
                    waiting.append(one)
    return found


def flat(tree):
    """`a::{b as c, d::*}` as single paths, each with the name that it gets here."""
    while found := re.search(r"((?:\w+\s*::\s*)*)\{([^{}]*)\}", tree):
        parts = [found.group(1) + one.strip() for one in found.group(2).split(",") if one.strip()]
        tree = tree.replace(found.group(), ",".join(parts))
    for one in filter(None, map(str.strip, tree.split(","))):
        path, _, alias = re.sub(r"\s+as\s+", "=", one).partition("=")
        path = tuple(part.strip() for part in path.split("::") if part.strip())
        path = path[:-1] if path[-1] == "self" and len(path) > 1 else path
        yield path, alias or path[-1]


class File:
    """One file: how long it is, what it defines, and what it names."""

    def __init__(self, crate, path):
        self.crate, self.path, self.above, self.children, self.lane = crate, path, None, {}, 0
        code, self.lines = read(path, OURS)
        for found in re.finditer(r"\bmod\s+\w+\s*\{", code):  # in a module that stands here `super` is this file
            end = end_of_item(code, found.start())
            code = code[: found.end()] + re.sub(r"\bsuper\b", " self", code[found.end() : end]) + code[end:]
        rest = USE.sub(" ", code)
        self.words, self.defines = set(re.findall(r"\w+", rest)), set(DEFINES.findall(rest))
        self.macros = set(re.findall(r"\bmacro_rules\s*!\s*(\w+)", rest))
        self.paths = {tuple(re.split(r"\s*::\s*", one)) for one in PATH.findall(rest)}
        self.uses, self.globs = {}, []
        for public, tree in USE.findall(code):
            for path, name in flat(tree):
                if name == "*":
                    self.globs.append(path[:-1])
                    continue
                self.uses.setdefault(name, path)
                self.paths |= set() if public and name not in self.words else {path}  # handed on: no tie


class Crate:
    """One crate: what its Cargo.toml asks for, and its files."""

    def __init__(self, folder, shared):
        data = tomllib.loads((folder / "Cargo.toml").read_text(encoding="utf-8"))
        self.name, self.features = data["package"]["name"], data.get("features", {})
        self.normal, self.apart, self.called = {}, set(), {}
        for part in (data, *data.get("target", {}).values()):
            for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
                for alias, how in part.get(kind, {}).items():
                    how = how if isinstance(how, dict) else {}
                    base = shared.get(alias) if how.get("workspace") else None
                    how = {**(base if isinstance(base, dict) else {}), **how}
                    package = how.get("package", alias)
                    self.apart.add(package)
                    if kind == "dependencies":
                        self.normal[alias] = package, how
                        self.called[OTHER_NAMES.get(alias, alias).replace("-", "_")] = package
        source = folder / "src"
        roots = (*sorted(source.glob("bin/*.rs")), source / "main.rs", source / "lib.rs")
        walks = [walk(root, OURS) for root in roots if root.is_file()]
        self.files = {one: File(self, one) for found in walks for one in found}
        for path, (above, name) in (one for found in walks for one in found.items()):
            if above:
                self.files[path].above = self.files[above]
                self.files[above].children[name] = self.files[path]
        self.root = self.files.get(source / "lib.rs")


def listed(path):
    """A list of crates: {what stands before the colon: what stands behind it}."""
    lines = [line.partition(":") for line in path.read_text(encoding="utf-8").splitlines() if line[:1] not in ("", "#")]
    return {name.strip(): why.strip() for name, _, why in lines}


class Workspace:
    """All crates, how their files need each other, and the order that follows."""

    def __init__(self, root):
        read.cache_clear()
        table = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
        folders = sorted({one for member in table["members"] for one in root.glob(member)})
        self.crates = {one.name: one for one in (Crate(folder, table.get("dependencies", {})) for folder in folders)}
        lane, self.unreached = listed(root / "scripts/rattle-lane.txt"), listed(root / "scripts/crate-reach.txt")
        self.why = {name.removeprefix("not "): why for name, why in lane.items() if name.startswith("not ")}
        self.lane = [name for name in lane if not name.startswith("not ")]
        self.as_it_is = [name for name in self.why if self.crates[name].root and not self.libraries(name, None)]
        for crate in map(self.crates.get, [*self.lane, *self.as_it_is]):
            for path in walk(crate.root.path, LANE):
                crate.files[path].lane = read(path, LANE)[1]
        self.files = [file for crate in self.crates.values() for file in crate.files.values()]
        self.seen = {name: sum(one.lane for one in crate.files.values()) for name, crate in self.crates.items()}
        self.own, self.needs, self.tied = {}, {}, {}
        fronts = {file for file in self.files if not file.above and file is not file.crate.root}  # where programs start
        for file in self.files:
            self.own[file], self.needs[file] = self.names(file)
        reach = {file: self.reach(file) for file in self.files if file.lines and not file.lane}
        for file, needed in reach.items():
            if libraries := set().union(*(self.own[one] for one in needed)):
                self.tied[file] = libraries
                while file := file.above:  # what only brings in a tied file stays in front of it
                    fronts |= set() if file.defines else {file}
        free = [file for file in reach if file not in self.tied and file not in fronts]
        self.free = {file: {one.crate.name for one in reach[file]} - {file.crate.name} for file in free}
        self.steps = self.order()

    @functools.cache
    def libraries(self, name, wanted=frozenset(["default"])):
        """What a crate needs of others: {library: the crates of ours that bring it}. With these features on,
        and None is a build like the one of the lane, where no crate has any."""
        crate, on, waiting, found = self.crates[name], set(), list(wanted or ()), defaultdict(set)
        while waiting:
            if (one := waiting.pop()) not in on:
                on.add(one)
                waiting += crate.features.get(one, [])
        on = {one.removeprefix("dep:").split("/")[0] for one in on if "?/" not in one}
        for alias, (package, how) in crate.normal.items():
            if how.get("optional") and alias not in on:
                continue
            there = frozenset([*how.get("features", ()), *(["default"] if how.get("default-features", True) else ())])
            ours = package in self.crates
            for library in self.libraries(package, None if wanted is None else there) if ours else [package]:
                found[library].add(package if ours else name)
        return found

    def find(self, module, path, first=True, probe=False, seen=frozenset()):
        """Where a path leads from this module: a library, the file of ours that defines the thing, or None for
        the standard library and for a module itself. What a module does not show, a macro has written there:
        then it is that file, but not for a `probe`, which asks whether the name is there."""
        if not path:
            return None
        name, rest, child = path[0], path[1:], module.children.get(path[0])
        if name in ("self", "super", "crate"):
            while name == "crate" and module.above:
                module = module.above
            return self.find((module.above or module) if name == "super" else module, rest, False, probe, seen)
        if (module, name) not in seen:
            seen |= {(module, name)}
            if child and rest:
                return self.find(child, rest, False, probe, seen)
            if name in module.defines:
                return module
            if name in module.uses:
                return self.find(module, module.uses[name] + rest, True, False, seen)
            if child:
                return None
            for glob in module.globs:
                if found := self.find(module, glob + path, True, True, seen):
                    return found
        if first and name in module.crate.called:
            package = module.crate.called[name]
            return self.find(self.crates[package].root, rest, False, probe, seen) if package in self.crates else package
        return None if first or probe else module

    def names(self, file):
        """The libraries that a file names itself, and the files of ours that it needs."""
        found = {self.find(file, path) for path in file.paths}
        for word in file.words - file.defines - file.uses.keys() if file.globs else ():
            found |= {self.find(file, (*glob, word), probe=True) for glob in file.globs}
        found |= {one for one in file.crate.files.values() if one.macros & file.words}
        libraries = {one for one in found if isinstance(one, str)}
        return libraries, found - libraries - {file, None}

    def reach(self, file):
        """This file and all that it needs, also through others, but not what the lane compiles already."""
        found, waiting = {file}, [file]
        while waiting:
            new = {one for one in self.needs[waiting.pop()] if not one.lane} - found
            found |= new
            waiting += new
        return found

    def order(self):
        """The cuts, best first: [(crate, its free lines, free lines elsewhere that waited for it alone)].
        A crate is cut once, and after those that its free files need."""
        own, needs, done, steps = Counter(), defaultdict(set), set(), []
        for file, others in self.free.items():
            own[file.crate.name] += file.lines
            needs[file.crate.name] |= others
        while left := own.keys() - done:
            waiting = Counter()
            for file, others in self.free.items():  # what waits for one crate alone stands under its name
                waiting[" and ".join(others - done)] += file.lines
            best = max(sorted(one for one in left if needs[one] <= done), key=lambda one: own[one] + waiting[one])
            steps.append((best, own[best], waiting[best]))
            done.add(best)
        return steps

    def alone(self, have=frozenset()):
        """How many tied lines wait for one more library alone, when we have these: {library: lines}."""
        found = Counter()
        for file, libraries in self.tied.items():
            found.update(dict.fromkeys(libraries - have if len(libraries - have) == 1 else (), file.lines))
        return found

    def page(self, commit):
        def short(*names):
            return ", ".join(sorted(name.removeprefix("cave-home-") for name in names)) or "-"

        def share(lines):
            return f"{100 * lines / max(total, 1):.1f} %"

        total, moved = sum(file.lines for file in self.files), sum(own for _, own, _ in self.steps)
        over, whole = (sum(map(self.seen.get, names)) for names in (self.lane, self.as_it_is))
        rest = total - over - whole - moved
        parts = (("(a) over: the lane compiles it", self.lane, over),
                 ("(b) no library of others, not in the lane yet", self.as_it_is, whole),
                 ("(c) the cuts: files that can move word for word", self.steps, moved),
                 ("(d) the edge: tied to libraries of others", {one.crate for one in self.tied}, rest))
        step, reached = dict.fromkeys(self.as_it_is, "as it is"), dict.fromkeys(self.crates, "yes")
        reached.update(dict.fromkeys(self.unreached, "no"))
        cuts, crates, libraries, after, alone, have = [], [], [], over + whole, self.alone(), set()
        for number, (name, own, elsewhere) in enumerate(self.steps, 1):
            after, step[name] = after + own, f"{step.get(name, '')} {number}".strip()
            behind = set().union(*(self.own[file] for file in self.tied if file.crate.name == name))
            cuts.append((number, short(name), own, elsewhere, share(after), reached[name], short(*behind)))
        while len(have) < LIBRARIES and (more := self.alone(have)):
            best = max(sorted(more), key=more.get)
            libraries.append((f"`{best}`", alone[best], more[best]))
            have.add(best)
        for name, crate in self.crates.items():
            needs, lane = self.libraries(name), self.seen[name] if name in self.lane else 0
            lines = sum(file.lines for file in crate.files.values())
            free = self.seen[name] - lane + sum(file.lines for file in self.free if file.crate is crate)
            itself, through = {one for one, by in needs.items() if name in by}, set().union(*needs.values()) - {name}
            crates.append((
                short(name), lines, lane, free, lines - lane - free, step.get(name, "-"), reached[name], short(*itself),
                short(*through), len(needs) - len(itself), len(crate.apart - self.crates.keys() - needs.keys()),
            ))
        return TEXT.format(
            commit=commit, share=share(over), over=over, total=total, lane=len(self.lane),
            parts=table("|Crates|Lines|Share", [(what, len(who), n, share(n)) for what, who, n in parts]),
            hidden=sum(file.lines for file in self.files if file.crate.name in self.lane) - over,
            whole="".join(f"- `{short(one)}`, {self.seen[one]:,} lines: {self.why[one]}\n" for one in self.as_it_is),
            cuts=table("|Crate|Lines|Elsewhere|Rattle then|In the program|Stays in the edge", cuts[:CUTS]),
            others=len(cuts[CUTS:]), rest=sum(own for _, own, _ in self.steps[CUTS:]),
            edge=", ".join(f"`{row[0]}` {row[4]:,}" for row in sorted(crates, key=lambda row: -row[4])[:6]),
            libraries=table("Library|Lines that wait for it alone|More lines, after those above", libraries),
            crates=table("Crate|Lines|Over|Free|Edge|Step|In the program|Libraries|Through|More|Apart", crates),
        )


def table(titles, rows):
    lines = [titles.split("|"), ["---"] * len(titles.split("|")), *rows]
    lines = [" | ".join(f"{one:,}" if isinstance(one, int) else one for one in line) for line in lines]
    return "".join(f"| {line} |\n" for line in lines)


TEXT = """<!-- Written by scripts/rattle-map.py --write. Do not change it by hand. -->
# The map to Rattle

**{share} of our code is Rattle**: {over:,} of {total:,} lines.

{parts}
Counted at commit `{commit}`. [ADR-051](adr/ADR-051-everything-goes-over.md)
says what counts as Rattle. The order is a proposal until its review has answered. No crate is written here with its
`cave-home-`.

**(a) What is over.** {lane} crates. They have {hidden:,} more lines behind a feature. The lane builds without
features, so those lines do not count. They stand under (c) and (d).

**(b) What goes over as it is.** Built like that, these crates need no library of others. The lane says why it cannot
take them yet:

{whole}
**(c) The cuts, best first.** A cut moves the free files of a crate into a core that the lane compiles. Each one is
chosen after those above it are done. "Elsewhere" are free lines of other crates that waited for this cut alone, and
need one of their own. A crate that is not in the program is not the most urgent one.

{cuts}
{others} smaller cuts bring {rest:,} more lines, see the last table.

**(d) The edge, last.** What is tied to libraries of others becomes thin. Most of it stands in {edge}.

## What would bring many over at once

So many lines come over when Rattle gets one of these libraries, or we do without it:

{libraries}
## What this page cannot see

- It is an estimate from the text. No compiler has been asked about a line that is not over.
- A file is the smallest part. One derive ties a whole file, and a cut through a file can bring more.
- An `impl` in another file than its type. Both have to move together, or the `impl` changes.
- What a macro of ours names when it is used, build scripts, and what `include!` takes in.

## All crates

"Free" lines can move, in the step beside them. "Libraries" are those of others in a build with the default features,
"through" the crates of ours that bring "more" of them. "Apart" is how many others only tests, a build script or a
feature that is off need.

{crates}"""


def main(arguments, root=REPOSITORY):
    parser = argparse.ArgumentParser(description="How much of our code is Rattle.")
    either = parser.add_mutually_exclusive_group()
    either.add_argument("--write", action="store_true", help=f"write {PAGE}")
    either.add_argument("--check", action="store_true", help=f"is {PAGE} the page for this commit?")
    options, page = parser.parse_args(arguments), root / PAGE
    git = functools.partial(subprocess.check_output, cwd=root, text=True)
    if (options.write or options.check) and git(["git", "status", "--porcelain", "--", *COUNTED]):
        raise SystemExit("something that is counted stands in no commit, and the page has to name one")
    # The page names the newest commit that changed what is counted.
    text = Workspace(root).page(git(["git", "log", "-1", "--format=%H", "--", *COUNTED]).strip())
    print(text[text.index("**") : text.index("Counted")])
    if options.write:
        page.write_text(text, encoding="utf-8")
    elif options.check and (not page.is_file() or page.read_text(encoding="utf-8") != text):
        raise SystemExit(f"{PAGE} is not the page for this commit, see --write")


if __name__ == "__main__":
    main(sys.argv[1:])
