#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Which releases of other projects cave-home follows, and which are old.

    python3 -I scripts/upstream-versions.py
    python3 -I scripts/upstream-versions.py --before ../main

Every project that cave-home follows stays at its current stable release (Charter
§7). What a crate follows is read from its parity.manifest.toml. Where the newest
release of a project is asked for stands in docs/upstream/newest.toml. A second
table is about the Rust libraries that the Cargo.toml files ask for.

The exit code is 1 when a crate that `cave-home run` uses follows a release that
is older in its first two numbers than the newest stable one, and newer ones have
been out for more than 21 days. For a library that is a version which cargo does
not take by itself. It is 1 as well for what would be overlooked otherwise: a
manifest that cannot be read, a project that newest.toml does not know, a
specification that nobody has looked at for more than 90 days, and more than a
quarter of the projects, or of the libraries, that could not be asked for.

`--before` is for a pull request and names a checkout of main without it. What
was old there is told and no more. The exit code is 1 for what the pull request
makes older itself, and for what it starts with an old release.

GitHub is asked only with a GITHUB_TOKEN. An exit code of 2 means that a file of
this repository is not clear. Python is all that is needed.
"""

import argparse
import concurrent.futures
import contextlib
import dataclasses
import datetime
import email.utils
import http.client
import json
import os
import pathlib
import re
import sys
import time
import tomllib
import typing
import urllib.error
import urllib.parse
import urllib.request

LIST = "docs/upstream/newest.toml"
PROGRAM = "cave-home-binary"

# So many days a newer release may be out, and a specification may go unread.
DAYS, LOOK_AGAIN = 21, 90

# Where the sources are.
ASK = {
    "pypi": "https://pypi.org/pypi",
    "crates.io": "https://index.crates.io",
    "kubernetes": "https://dl.k8s.io/release",
    "k3s": "https://update.k3s.io/v1-release/channels",
    "github": "https://api.github.com/repos",
}
# How often a source is asked, the seconds in between, and those it has for an
# answer; the most bytes of an answer, and the most pages of a list.
TRIES, PAUSE, PATIENCE = 3, 2.0, 15.0
LONGEST, PAGES = 1 << 26, 10


class Unclear(Exception):
    """A file of this repository does not say clearly what it wants."""


class Unasked(Exception):
    """A source did not say which release is the newest, and why."""


# ---- releases ---------------------------------------------------------------

# A stable release: numbers, and behind them at most `.post1` or `+k3s1`.
STABLE = re.compile(r"v?(\d+(?:\.\d+)*)(?:\.post\d+)?(?:\+[\w.]+)?", re.IGNORECASE)
# What a crate follows could be a prerelease: `2026.12.0b3`, `1.2.0-rc.1`.
ANY = re.compile(r"v?(\d+(?:\.\d+)*)(?:[-_.]?(?:alpha|beta|preview|pre|post|dev|rc|a|b|c)[-_.]?[\d.]*)*"
                 r"(?:\+[\w.]+)?", re.IGNORECASE)
# What looks like a release in a text. `3/8/2` and `2026-12-24` do not.
WRITTEN = r"v?\d+(?:\.\d+)*(?:[-+_.]?[a-z][\w.+-]*)?(?![\w/-])"


class Release(typing.NamedTuple):
    numbers: tuple
    name: str
    day: datetime.date | None  # when it came out, if anybody knows
    rust: str | None = None  # of a library: the oldest Rust that builds it


def numbers(release, form=ANY):
    """`v1.36.1` is (1, 36, 1), and what is no release of this form is None."""
    found = form.fullmatch(release or "")
    return (*map(int, found[1].split(".")), 0, 0, 0)[:max(4, found[1].count(".") + 1)] if found else None


def line(release):
    """The first two numbers. What is behind them are corrections, but not before
    0.1: there the first two never change. A release like `20261125.7` begins with
    a whole day, and its corrections are the second number already."""
    if release[0] > 19000000:
        return release[:1]
    return release[:3] if release[:2] == (0, 0) else release[:2]


def step(version):
    """What cargo takes by itself for a version of a library: all with the same
    first number, before 1.0 with the same second, before 0.1 with the same third."""
    first = next((at for at, number in enumerate(version[:3]) if number), 2)
    return version[:first + 1] + (0,) * (2 - first)


def stable(releases):
    """The stable ones of (name, day), the newest one last."""
    return sorted((Release(numbers(name, STABLE), name, day) for name, day in releases if numbers(name, STABLE)),
                  key=lambda release: release.numbers)


# ---- docs/upstream/newest.toml ----------------------------------------------


def told(table, where, must, may):
    """A table with each field that it must have, and no others than it may."""
    if not isinstance(table, dict):
        raise Unclear(f"{LIST}: {where} is no table")
    if missing := must.keys() - table.keys():
        raise Unclear(f"{LIST}: {where} does not say `{min(missing)}`")
    for field, value in table.items():
        kind = {**must, **may}.get(field)
        if type(value) is not kind or value == "" or isinstance(value, str) and value.isspace():
            raise Unclear(f"{LIST}: `{field}` of {where} is not clear")
    return table


# Between two projects in a text, and what is left over in front of the next.
BETWEEN = re.compile(r"\s*[,;]|\s+(?:\+|&|and)\s")
SPARE = re.compile(r"(?:[\s\0,;+&]|and\b)*")
NOBODY = re.compile(r"(?:none|first-party|n/a)\b\s*(:?)", re.IGNORECASE)


def without_remarks(text):
    """The text up to a dash, with a \\0 for each sign that is in brackets."""
    depth, signs = 0, []
    for sign in text:
        depth += sign == "("
        signs.append("\0" if depth else sign)
        depth -= sign == ")" and depth > 0
    return re.split(r"\s[—–]\s", "".join(signs), maxsplit=1)[0]


class Known:
    """The projects of newest.toml, by the names that the manifests give them."""

    def __init__(self, path, today):
        self.today, self.names = today, {}
        try:
            says = tomllib.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError) as wrong:
            raise Unclear(f"{LIST}: {wrong}") from wrong
        told(says, "the file", {}, {"releases": dict, "editions": dict, "exception": list})

        self.releases, self.editions = {}, {}
        for name, table in says.get("releases", {}).items():
            source, _, package = told(table, name, {"ask": str}, {"also": list})["ask"].partition(" ")
            if source not in SOURCES or bool(package) != (source in ("pypi", "crates.io")):
                raise Unclear(f"{LIST}: `ask` of {name} names no source")
            self.releases[name] = SOURCES[source], package or name
        for name, table in says.get("editions", {}).items():
            told(table, name, {"edition": str, "look": str, "looked": datetime.date}, {"also": list})
            if table["looked"] > today + datetime.timedelta(days=1):
                raise Unclear(f"{LIST}: `looked` of {name} is a day that has not come")
            self.editions[name] = table
        for name, table in (*says.get("releases", {}).items(), *says.get("editions", {}).items()):
            for word in (name, *map(str, table.get("also", []))):
                if self.names.setdefault(word.casefold(), name) != name:
                    raise Unclear(f"{LIST}: {word} stands for two projects")

        self.exceptions = [
            told(table, "an exception", {"reason": str, "until": datetime.date},
                 {"upstream": str, "crate": str} if "library" not in table else {"library": str})
            for table in says.get("exception", [])]
        for table in self.exceptions:
            if "library" not in table and table.get("upstream") not in self.releases:
                raise Unclear(f"{LIST}: an exception is for {table.get('upstream')}, which is not in the list")

        words = "|".join(re.escape(word) for word in sorted(self.names, key=len, reverse=True)) or "(?!)"
        self.name = re.compile(rf"(?<![\w@./-])({words})(?![\w@/-])", re.IGNORECASE)
        self.pair = re.compile(self.name.pattern + r"[`'\"]?(?:\s*\([^()]*\))?(?:,?\s+(?:release|version|tag))?"
                               rf"\s+({WRITTEN})", re.IGNORECASE)

    def exception(self, crate=None, **what):
        """The exception for `upstream=` in a crate, or for `library=`, also one
        that has ended."""
        return max((table for table in self.exceptions if table.items() >= what.items()
                    and table.get("crate", crate) == crate), key=lambda table: table["until"], default=None)

    def pairs(self, text):
        """The projects in a text that have a release directly behind them."""
        return [(self.names[found[1].casefold()], found[2])
                for found in self.pair.finditer(text) if numbers(found[2])]

    def projects(self, text):
        """What a text names, in its order: the project, whether it is in the
        list, and the release behind it. A release alone has no project.

        Projects are parted by a comma, a semicolon, a plus or `and`. What is in
        brackets, behind a dash, or behind a project of the list is a remark."""
        text = " ".join(text.split())
        flat = without_remarks(text)
        nobody = NOBODY.match(flat)
        if nobody and not nobody[1]:
            return [(self.names[found[1].casefold()], True, None) for found in self.name.finditer(text)]
        named, at = [], nobody.end() if nobody else 0
        while (at := SPARE.match(flat, at).end()) < len(flat):
            known = self.name.match(flat, at)
            end = BETWEEN.search(flat, known.end() if known else at)
            until = end.start() if end else len(flat)
            words = " ".join(flat[at:until].replace("\0", " ").split())
            if known:
                release = self.pair.match(text, at)
                part = self.names[known[1].casefold()], True, release and release[2]
            else:
                behind = re.fullmatch(rf"(?:(.+?)\s+)?({WRITTEN})", words, re.IGNORECASE)
                part = (behind[1], False, behind[2]) if behind else (words, False, None)
            named.append((part, "not read" in text[at:until].casefold()))
            at = until
        # `…; example/doors (GPL-3.0) NOT read` says what it has kept away from.
        # One that stands alone is followed by way of its documentation.
        if any(not unread for _, unread in named):
            named = [(part, unread) for part, unread in named if not unread]
        return [part for part, _ in named]


# ---- what the crates follow -------------------------------------------------


@dataclasses.dataclass
class Claim:
    """What the manifest of a crate says about one project."""

    crate: str
    upstream: str
    unknown: bool = False  # the project is not in newest.toml
    unread: bool = False  # nobody can say what the crate follows
    releases: list = dataclasses.field(default_factory=list)
    trouble: str = ""

    def oldest(self):
        """The release that counts: the oldest that the manifest names."""
        return min(map(numbers, self.releases), default=None)

    def ours(self):
        named = {numbers(release): release for release in reversed(self.releases)}
        said = ", also ".join(named[release] for release in sorted(named))
        return "; ".join(filter(None, (said, self.trouble))) or "names no release"


def written(value):
    return " + ".join(map(str, value)) if isinstance(value, list) else str(value or "")


def tables(manifest):
    """Where a manifest names a project, and its release if there is one: in the
    table [crate] or that of a crate it has taken in, and in each [[upstream]]."""
    for table in manifest.values():
        if isinstance(table, dict) and "upstream_repo" in table:
            yield table["upstream_repo"], next(
                (table[key] for key in ("upstream_release", "upstream_version", "upstream_tag") if key in table), None)
    listed = manifest.get("upstream", [])
    for table in listed if isinstance(listed, list) else [listed]:
        if isinstance(table, dict):
            yield table.get("repo"), table.get("release")


def follows(crate, manifest, known):
    """What a manifest says, project by project. The release can stand in a field
    of its own, behind the name of the project, or in the list of what was read."""
    claims = {}

    def about(project, unknown=False):
        return claims.setdefault(project, Claim(crate, project, unknown))

    def say(claim, release):
        # Which edition of a specification is followed stands in newest.toml.
        if claim.upstream not in known.editions:
            claim.releases.append(release)

    named_in = [(repository, release) for repository, release in tables(manifest) if written(repository).strip()]
    if not named_in:
        return [Claim(crate, "-", unread=True, trouble="does not say what it follows")]
    for repository, release in named_in:
        named, alone, odd = [], [], False
        for project, is_known, behind in known.projects(written(repository)):
            named.append(about(project or behind, not is_known))
            if project and behind:
                if numbers(behind):
                    say(named[-1], behind)
                else:
                    named[-1].trouble = f"cannot be read: {behind}"
        for project, is_known, behind in known.projects(written(release)):
            if not behind or not numbers(behind):
                odd = True
            elif not project:
                alone.append(behind)
            else:
                # `doors 0.4.0` can be about `example/doors`.
                named_in_full = [claim for claim in named if claim.unknown
                                 and claim.upstream.casefold().split("/")[-1] == project.casefold()]
                say((named_in_full or [about(project, not is_known)])[0], behind)
        # Releases alone are those of the projects that have none, in their order.
        takers = [claim for claim in named if claim.upstream not in known.editions]
        takers = [claim for claim in takers if not claim.releases] or takers
        if len(alone) == len(takers) and not odd:
            for claim, behind in zip(takers, alone, strict=True):
                say(claim, behind)
        elif alone or odd:
            for claim in takers or [about("-")]:
                claim.trouble = f"cannot be read: {written(release)}"
    head = manifest.get("crate")
    for source in head.get("spec_sources", []) if isinstance(head, dict) else []:
        for project, release in known.pairs(written(source)):
            say(about(project), release)
    return list(claims.values())


def crates(root):
    if found := sorted(folder for folder in (root / "crates").glob("*") if (folder / "Cargo.toml").is_file()):
        return found
    raise Unclear(f"{root} has no crates")


def claims(root, known):
    """What each crate says about each project that it follows."""
    found = []
    for folder in crates(root):
        try:
            manifest = tomllib.loads((folder / "parity.manifest.toml").read_text(encoding="utf-8"))
        except FileNotFoundError:
            found.append(Claim(folder.name, "-", unread=True, trouble="has no parity.manifest.toml"))
        except ValueError as wrong:
            found.append(Claim(folder.name, "-", unread=True, trouble=f"parity.manifest.toml cannot be read: {wrong}"))
        else:
            found += follows(folder.name, manifest, known)
    return found


# ---- what the crates are made with ------------------------------------------

# The kinds of dependencies, and how a table marks them.
KINDS = {"dependencies": "", "build-dependencies": " (build)", "dev-dependencies": " (tests)"}
# What a Cargo.toml asks for: a version, and one sign in front of it at most.
ASKED = re.compile(r"[\^=~]?\s*(\d+(?:\.\d+){0,2})")


def cargo(folder):
    try:
        return tomllib.loads((folder / "Cargo.toml").read_text(encoding="utf-8"))
    except (OSError, ValueError) as wrong:
        raise Unclear(f"{folder / 'Cargo.toml'}: {wrong}") from wrong


def dependencies(root):
    """What each crate depends on, and what the workspace names for them. This is
    (crate, kind, name, version, folder), with a folder for a crate of our own."""
    def entries(place, kind):
        for name, said in place.get(kind, {}).items():
            yield name, said if isinstance(said, dict) else {"version": said}

    def one(crate, kind, name, said, beside):
        return (crate, kind, said.get("package", name), said.get("version", "no version"),
                (beside / said["path"]).resolve() if "path" in said else None)

    shared = dict(entries(cargo(root).get("workspace", {}), "dependencies"))
    for name, said in shared.items():
        yield one(None, "dependencies", name, said, root)
    for folder in crates(root):
        says = cargo(folder)
        for place in (says, *says.get("target", {}).values()):
            for kind in KINDS:
                for name, said in entries(place, kind):
                    if said.get("workspace"):
                        yield one(folder.name, kind, name, shared.get(name, {}), root)
                    else:
                        yield one(folder.name, kind, name, said, folder)


def program(depends):
    """The crates that the program is made of: those that cave-home-binary
    depends on, and those that these depend on. An optional one counts. Whether it
    is in the program is for cargo to say, and one row too many does no harm."""
    used, open_ = set(), [PROGRAM]
    while open_:
        crate = open_.pop()
        if crate not in used:
            used.add(crate)
            open_ += [folder.name for one, kind, _, _, folder in depends
                      if one == crate and folder and kind != "dev-dependencies"]
    return used


@dataclasses.dataclass
class Wish:
    """A version of a Rust library that some crates ask for. Those between which
    cargo chooses by itself are one."""

    library: str
    numbers: tuple | None  # of one of them: the step is the same
    asked: set = dataclasses.field(default_factory=set)
    crates: dict = dataclasses.field(default_factory=dict)  # and the kind of dependency

    def ours(self):
        return ", ".join(sorted(self.asked))

    def by(self):
        names = [short([name]) + KINDS[kind] for name, kind in sorted(self.crates.items())]
        if len(names) > 6:
            names = [", ".join(names[:5]) + f" and {len(names) - 5} more"]
        return ", ".join(names) or "the workspace"


def wishes(depends):
    """The Rust libraries that the Cargo.toml files ask for."""
    found = {}
    for crate, kind, library, version, folder in depends:
        if folder:
            continue
        asks = ASKED.fullmatch(version)
        asks = numbers(asks[1]) if asks else None
        wish = found.setdefault((library, step(asks) if asks else version), Wish(library, asks))
        wish.asked.add(version)
        if crate:
            wish.crates[crate] = min(kind, wish.crates.get(crate, kind), key=list(KINDS).index)
    return list(found.values())


# ---- the sources ------------------------------------------------------------


class SameHost(urllib.request.HTTPRedirectHandler):
    """A repository that has moved is asked at its new place with the token. No
    other host gets it."""

    def redirect_request(self, request, *more):
        following = super().redirect_request(request, *more)
        token = request.get_header("Authorization")
        if following and token and (urllib.parse.urlsplit(following.full_url)[:2]
                                    == urllib.parse.urlsplit(request.full_url)[:2]):
            following.add_unredirected_header("Authorization", token)
        return following


def fetch(address, token):
    """The answer of a source as text, and its headers."""
    request = urllib.request.Request(address, headers={"User-Agent": "upstream-versions"})
    if token:
        request.add_unredirected_header("Authorization", f"Bearer {token}")
    until, parts, length = time.monotonic() + PATIENCE, [], 0
    with urllib.request.build_opener(SameHost).open(request, timeout=PATIENCE) as answer:
        while part := answer.read1(1 << 16):
            parts.append(part)
            length += len(part)
            if time.monotonic() > until:
                raise TimeoutError
            if length > LONGEST:
                raise ValueError("too long")
        if length != int(answer.headers.get("Content-Length", length)):
            raise ValueError("cut off")
        return b"".join(parts).decode(), answer.headers


def ask(address, read, token=None):
    """What `read` makes of the answer of a source. It has three tries."""
    for turn in range(1, TRIES + 1):
        try:
            return read(*fetch(address, token))
        except urllib.error.HTTPError as error:
            error.close()
            why = f"{error.code} {error.reason}"
        except (ValueError, LookupError, TypeError, AttributeError):
            why = "an answer that makes no sense"
        except (OSError, http.client.HTTPException) as error:
            reason = getattr(error, "reason", error)
            why = f"no answer in {PATIENCE:g} seconds" if isinstance(reason, TimeoutError) else str(reason)
        if turn < TRIES:
            time.sleep(PAUSE * turn)
    raise Unasked(f"{urllib.parse.urlsplit(address).hostname}: {why}")


def day(text):
    return datetime.date.fromisoformat(text[:10])


def pypi(package, _ours, _token):
    def read(body, _):
        return stable((name, day(min(file["upload_time_iso_8601"] for file in files)))
                      for name, every in json.loads(body)["releases"].items()
                      if (files := [file for file in every if not file["yanked"]]))
    return ask(f"{ASK['pypi']}/{package}/json", read)


def crates_io(package, _ours, _token):
    """The index that cargo reads: a line for each version."""
    name = package.lower()
    place = {1: "1", 2: "2", 3: f"3/{name[:1]}"}.get(len(name), f"{name[:2]}/{name[2:4]}")

    def read(body, _):
        versions = {version["vers"]: version for version in map(json.loads, body.splitlines()) if not version["yanked"]}
        found = stable((name, day(version["pubtime"]) if version.get("pubtime") else None)
                       for name, version in versions.items())
        return [release._replace(rust=versions[release.name].get("rust_version")) for release in found]
    return ask(f"{ASK['crates.io']}/{place}/{name}", read)


def kubernetes(_package, ours, _token):
    """Its server names the newest release. Each line of releases begins with a
    `.0`, and the server says from which day a file of that is."""
    found = ask(f"{ASK['kubernetes']}/stable.txt", lambda body, _: [stable([(body.strip(), None)])[0]])
    major, last = line(found[0].numbers)
    if ours and line(ours) < (major, last):
        first = ours[1] + 1 if ours[0] == major else 0
        since = None
        with contextlib.suppress(Unasked):
            since = ask(f"{ASK['kubernetes']}/v{major}.{first}.0/bin/linux/amd64/kubectl.sha256",
                        lambda _, headers: email.utils.parsedate_to_datetime(headers["Last-Modified"]).date())
        lines = [(f"v{major}.{minor}.0", since if minor == first else None) for minor in range(first, last + 1)]
        found = stable(lines) + found
    return found


def k3s(package, ours, token):
    """Its channel says which release is the stable one. That is weeks after it
    came out, and GitHub knows the day."""
    def read(body, _):
        channels = {channel["name"]: channel.get("latest") for channel in json.loads(body)["data"]}
        return stable([(channels["stable"], None)])[0]
    newest = ask(ASK["k3s"], read)
    if ours and line(ours) < line(newest.numbers):
        with contextlib.suppress(Unasked):
            return [release for release in github(package, ours, token) if release.numbers <= newest.numbers] + [newest]
    return [newest]


def tag(name, repository):
    """`release-1.24.2` is the release 1.24.2, `doors_v1.24.2` is one of
    example/doors, and `client/v7.0.0` is none."""
    own = re.escape(repository.partition("/")[2])
    found = re.fullmatch(rf"(?:(?:release|{own})[-_/]?)?(v?\d+\.\d\S*)", name, re.IGNORECASE)
    return found and found[1]


def github(repository, ours, token):
    """The releases of a repository, and its tags when it makes no releases."""
    if not token:
        raise Unasked("GitHub is asked only with a GITHUB_TOKEN")

    def pages(what, read):
        """All pages: corrections of an old line come out beside the newer ones,
        so none of them says that the rest is older. When nobody knows which
        release is followed, the newest one is enough."""
        found = []
        for page in range(1, PAGES + 1):
            length, more = ask(f"{ASK['github']}/{repository}/{what}?per_page=100&page={page}", read, token)
            found += more
            if length < 100 or found and not ours:
                break
        return sorted(found, key=lambda release: release.numbers)

    def releases(body, _):
        every = json.loads(body)
        return len(every), stable((tag(each["tag_name"], repository), day(each["published_at"])) for each in every
                                  if not each["draft"] and not each["prerelease"])

    def tags(body, _):
        every = json.loads(body)
        return len(every), stable((tag(each["name"], repository), each["commit"]["sha"]) for each in every)

    if found := pages("releases", releases):
        return found
    # A tag has no day. The first one that is newer gets the day of its commit.
    found = pages("tags", tags)
    first = next((each for each in found if ours and line(each.numbers) > line(ours)), None)
    since = first and ask(f"{ASK['github']}/{repository}/commits/{first.day}",
                          lambda body, _: day(json.loads(body)["commit"]["committer"]["date"]), token)
    return [each._replace(day=since if each is first else None) for each in found]


SOURCES = {"pypi": pypi, "crates.io": crates_io, "kubernetes": kubernetes, "k3s": k3s, "github": github}


def ask_all(questions, token):
    """The stable releases of each of {name: (source, package, ours)}, or why
    nobody knows them."""
    def one(question):
        source, package, ours = question
        try:
            if found := source(package, ours, token):
                return found
            return Unasked("it has no stable release")
        except Unasked as why:
            return why
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        return dict(zip(questions, pool.map(one, questions.values()), strict=True))


# ---- what is old ------------------------------------------------------------

# What a row is about, in the order in which it matters. The first three are red
# when the program uses the crate.
LATE, LOOK, HOLE, SILENT, UNASKED, EXCUSED, SOON, FINE = range(8)


@dataclasses.dataclass
class Row:
    of: typing.Any  # a Claim or a Wish
    used: bool
    state: int = FINE
    newest: str = "-"
    since: str = "-"
    days: int = 0
    far: str = "-"

    def red(self):
        return self.used and self.state <= HOLE


def count(number, one, more=None):
    """`1 day` and `2 days`, or with words of their own for more than one."""
    return f"{number} {one if number == 1 else more or one + 's'}"


def short(names):
    return ", ".join(sorted(name.removeprefix("cave-home-") for name in names))


def compare(row, found, ours, exception, today, line_of):
    """Fills a row in: how far a release is behind the newest one."""
    if isinstance(found, Unasked):
        row.state, row.newest, row.far = UNASKED if ours else SILENT, "not asked", str(found)
        return
    row.newest = found[-1].name
    if not ours:
        row.state, row.far = SILENT, "not known"
        return
    newer = [release for release in found if line_of(release.numbers) > line_of(ours)]
    if not newer:
        if ours > found[-1].numbers:
            row.state, row.far = SILENT, "newer than the newest stable release"
        elif ours < found[-1].numbers:
            row.far = "corrections only"
        return
    # The days begin with the first newer release. With the newest one, a project
    # that has a new one each week would never be late.
    since = min((release.day for release in newer if release.day), default=None)
    row.since = str(since or "not known")
    row.far = count(len({line_of(release.numbers) for release in newer}), "release")
    if since:
        row.days = (today - since).days
        row.far += f", {count(row.days, 'day')}"
    # A day that nobody knows is no reason to wait.
    row.state = LATE
    if since and row.days <= DAYS:
        row.state = SOON
        row.far += f": late from {since + datetime.timedelta(days=DAYS + 1)}"
    elif exception and exception["until"] >= today:
        row.state = EXCUSED
        row.far += f"; allowed until {exception['until']}: {exception['reason']}"
    elif exception:
        row.far += f"; its exception ended on {exception['until']}"


def judge(claim, used, known, answers):
    row = Row(claim, used)
    if claim.unread:
        row.state, row.far = HOLE, claim.trouble
    elif claim.unknown:
        row.state, row.newest, row.far = HOLE, "not asked", f"not in {LIST}"
    elif edition := known.editions.get(claim.upstream):
        row.days, row.newest = (known.today - edition["looked"]).days, f"see {edition['look']}"
        row.far = "somebody looked today" if row.days < 1 else f"somebody looked {count(row.days, 'day')} ago"
        if row.days > LOOK_AGAIN:
            row.state, row.far = LOOK, f"nobody has looked for {row.days} days"
    elif claim.upstream in known.releases:
        compare(row, answers[claim.upstream], claim.oldest(),
                known.exception(claim.crate, upstream=claim.upstream), known.today, line)
    else:
        row.state, row.far = SILENT, "not known"
    return row


def held_back(wish, found, rust):
    """What cargo leaves without a word when it chooses for a wish: it takes the
    newest version that the Rust of the workspace builds, if there is one."""
    fit = [release for release in found if step(release.numbers) == step(wish.numbers)]
    built = [release for release in fit if (numbers(release.rust) or ()) <= rust]
    if built and built[-1] != fit[-1]:
        return f"cargo stays at {built[-1].name}, since {fit[-1].name} wants Rust {fit[-1].rust}"
    return None


def judge_library(wish, used, known, found, others, rust):
    row = Row(wish, used)
    compare(row, found, wish.numbers, known.exception(library=wish.library), known.today, step)
    notes = [row.far]
    if not wish.numbers:
        notes = ["cannot be read"]
    elif row.state == FINE:
        notes = []  # cargo takes corrections by itself, if it can build them
    if rust and wish.numbers and not isinstance(found, Unasked):
        notes.append(held_back(wish, found, rust))
    if others:
        notes.append(f"others ask for {', '.join(sorted(other.ours() for other in others))}")
    row.far = "; ".join(filter(None, notes)) or "-"
    return row


def in_order(rows):
    """What matters is first: the program, what is late, what most crates follow,
    and what has been late for longest."""
    groups = {}
    for row in rows:
        groups.setdefault((row.used, row.state, row.of.upstream), []).append(row.days)

    def order(row):
        group = groups[row.used, row.state, row.of.upstream]
        return not row.used, row.state, -len(group), -max(group), row.of.upstream, -row.days, row.of.crate
    return sorted(rows, key=order)


def ours(claim, known):
    edition = known.editions.get(claim.upstream)
    return edition["edition"] if edition else "-" if claim.unread else claim.ours()


def hole(claim):
    """Why nobody would notice that this is old."""
    if claim.unknown:
        return f"{claim.upstream} is not in {LIST}, so nobody asks for its newest release"
    return claim.trouble


def late(rows, libraries, known):
    """Why the daily run is red: each project once, with the crates, and all
    libraries together."""
    reasons = {}
    for row in filter(Row.red, rows):
        claim = row.of
        if row.state == LATE:
            since = f"the first newer one is from {row.since}".replace("from not known", "from a day that is not known")
            words = f"{claim.upstream} {ours(claim, known)}: the newest release is {row.newest}, {since}"
        elif row.state == LOOK:
            words = f"{claim.upstream}, {ours(claim, known)}: {row.far} whether there is a newer edition"
        else:
            words = hole(claim)
        reasons.setdefault(words, []).append(claim.crate)
    yield from (f"{words} ({short(names)})" for words, names in reasons.items())
    if old := [f"{row.of.library} {row.of.ours()} ({row.newest})" for row in filter(Row.red, libraries)]:
        old_ones = count(len(old), "Rust library", "Rust libraries")
        yield f"{old_ones} with a newer version, in brackets: {', '.join(old)}"


def older(rows, before):
    """Why a pull request is stopped: what it makes older than it was, and what
    it starts with an old release."""
    was = {(claim.crate, claim.upstream): claim for claim in before}
    for row in rows:
        claim = row.of
        project = f"{claim.upstream} {claim.ours()}"
        old = was.get((claim.crate, claim.upstream)) or was.get((claim.crate, "-"))
        if old is None and row.state == LATE:
            yield f"{claim.crate} starts with an old release: {project}, and the newest is {row.newest}"
        elif old is None and row.state == HOLE:
            yield f"{claim.crate}: {hole(claim)}"
        elif old and old.oldest() and not claim.oldest():
            yield f"{claim.crate} no longer says which release of {claim.upstream} it follows. It was {old.ours()}"
        elif old and old.oldest() and claim.oldest() < old.oldest():
            yield f"{claim.crate} goes back to an older release: {project}. It was {old.ours()}"


def older_libraries(rows, before):
    """The same for libraries. A crate can begin with the version that others ask
    for already: two versions of one library in the program are no better."""
    for row in rows:
        wish = row.of
        library = f"{wish.library} {wish.ours()}"
        there = [other for other in before if other.library == wish.library and other.numbers and wish.numbers]
        newer = [other for other in there if step(other.numbers) > step(wish.numbers)]
        shared = any(step(other.numbers) == step(wish.numbers) for other in there)
        for crate in sorted(wish.crates):
            own = [other for other in there if crate in other.crates]
            if own and all(other in newer for other in own):
                yield f"{crate} goes back to an older version: {library}. It was {own[0].ours()}"
            elif not own and not shared and (newer or row.state == LATE):
                yield f"{crate} starts with an old version: {library}, and the newest is {row.newest}"


# ---- the text ---------------------------------------------------------------


def cell(text):
    """Words from a manifest or a source, for one cell of a table."""
    return " ".join(str(text).split()).replace("|", "\\|").replace("<", "&lt;")


def table(columns, rows):
    """A table for a page that can be read in a log too."""
    rows = [columns, *([cell(text) for text in row] for row in rows)]
    wide = [max(len(row[at]) for row in rows) for at in range(len(columns) - 1)]
    lines = ["| " + " | ".join([*map(str.ljust, row, wide), row[-1]]) + " |" for row in rows]
    lines.insert(1, "|" + "|".join("-" * (width + 2) for width in wide) + "| --- |")
    return "\n".join(lines)


def about_projects(rows, known, every_crate):
    """The first table, and below it the crates that say nothing."""
    yield "### Other projects"
    yield table(["crate", "program", "upstream", "ours", "newest", "behind since", "how far behind"], (
        [row.of.crate, "yes" if row.used else "no", row.of.upstream, ours(row.of, known), row.newest, row.since,
         row.far] for row in rows))
    if quiet := {row.of.crate for row in rows if row.used and row.state == SILENT and not row.of.oldest()}:
        who = count(len(quiet), "crate of the program names", "crates of the program name")
        yield f"{who} a project without its release: {short(quiet)}."
    if free := every_crate - {row.of.crate for row in rows}:
        yield f"These follow no other project: {', '.join(sorted(free))}."


def about_libraries(rows):
    """The second table. A library that is up to date and the same everywhere is
    only counted."""
    shown = [row for row in rows if row.state != FINE or row.far != "-"]
    if rows:
        yield "### Rust libraries"
    if shown:
        yield table(["library", "program", "asked for", "newest", "behind since", "how far behind", "by"], (
            [row.of.library, "yes" if row.used else "no", row.of.ours(), row.newest, row.since, row.far, row.of.by()]
            for row in shown))
    if fine := {row.of.library for row in rows} - {row.of.library for row in shown}:
        yield count(len(fine), "library is asked for in its newest version",
                    "libraries are asked for in their newest version") + "."


def unasked(answers, what):
    """How many did not answer, in words, and whether that is too many."""
    failed = sum(isinstance(answer, Unasked) for answer in answers)
    words = f"{failed} of {len(answers)} {what} could not be asked for their newest release"
    return words if failed else "", 4 * failed > len(answers)


def check(root, before=None, today=None, token=None):
    """The text about a checkout, and the reasons why the run is red."""
    known, depends = Known(root / LIST, today), list(dependencies(root))
    rust = numbers(cargo(root).get("workspace", {}).get("package", {}).get("rust-version"))
    said, wanted, used = claims(root, known), wishes(depends), program(depends)

    # Each project is asked for once, as far back as the oldest release of it.
    followed = {claim.upstream: [] for claim in said if claim.upstream in known.releases}
    for claim in said:
        if claim.releases and claim.upstream in followed:
            followed[claim.upstream].append(claim.oldest())
    questions = {project: (*known.releases[project], min(oldest, default=None)) for project, oldest in followed.items()}
    questions |= {("library", wish.library): (crates_io, wish.library, None) for wish in wanted}
    answers = ask_all(questions, token)

    rows = in_order([judge(claim, claim.crate in used, known, answers) for claim in said])
    libraries = [judge_library(wish, bool(wish.crates.keys() & used), known, answers["library", wish.library],
                               [other for other in wanted if other.library == wish.library and other is not wish], rust)
                 for wish in wanted]
    libraries.sort(key=lambda row: (not row.used, row.state, -len(row.of.crates.keys() & used), -row.days,
                                    row.of.library, row.of.ours()))
    silent = [unasked([answers[project] for project in followed], "projects"),
              unasked([answers[question] for question in questions if question not in followed], "libraries")]
    if before:
        red = [*older(rows, claims(before, known)), *older_libraries(libraries, wishes(dependencies(before)))]
        verdict = "This pull request makes nothing older. What was old before stands below."
    else:
        red = [*late(rows, libraries, known), *(words for words, many in silent if many)]
        verdict = "The program follows no release that is late."

    if red:
        verdict = ("**This is red.** What to do about it stands in CONTRIBUTING.md, \"Always-latest mandate\".\n\n"
                   + "\n".join(f"- {cell(reason)}" for reason in red))
    text = [f"## What cave-home follows, {today}", verdict,
            *(f"{words}." for words, _ in silent if words and words not in red),
            *about_projects(rows, known, {folder.name for folder in crates(root)}), *about_libraries(libraries)]
    return "\n\n".join(text) + "\n", red


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", type=pathlib.Path, default=pathlib.Path(__file__).resolve().parents[1],
                        help="the checkout that this is about")
    parser.add_argument("--before", type=pathlib.Path, help="main without the pull request that is checked out")
    options = parser.parse_args(arguments)
    try:
        text, red = check(options.root, options.before, datetime.datetime.now(datetime.UTC).date(),
                          os.environ.get("GITHUB_TOKEN"))
    except Unclear as wrong:
        print(wrong, file=sys.stderr)
        return 2
    sys.stdout.write(text)
    if page := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(page, "a", encoding="utf-8") as summary:
            summary.write(text)
    return 1 if red else 0


if __name__ == "__main__":
    sys.exit(main())
