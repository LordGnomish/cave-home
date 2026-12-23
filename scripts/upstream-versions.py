#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Which releases of other projects cave-home follows, and which are old.

    python3 -I scripts/upstream-versions.py
    python3 -I scripts/upstream-versions.py --before ../main

Every project that cave-home follows stays at its current stable release (Charter
§7). What a crate follows is read from its parity.manifest.toml. Where the newest
release of a project is asked for stands in docs/upstream/newest.toml.

The exit code is 1 when a crate that `cave-home run` uses follows a release that
is older in its first two numbers than the newest stable one, and newer ones have
been out for more than 21 days. It is 1 as well for what would be overlooked
otherwise: a manifest that cannot be read, a project that newest.toml does not
know, a specification that nobody has looked at for more than 90 days, and more
than a quarter of the projects that could not be asked for.

`--before` is for a pull request and names a checkout of main without it. What
was old there is told and no more. The exit code is 1 for what the pull request
makes older itself, and for what it starts with an old release.

GitHub is asked only with a GITHUB_TOKEN. Python is all that is needed.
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


def numbers(release, form=ANY):
    """`v1.36.1` is (1, 36, 1), and what is no release of this form is None."""
    found = form.fullmatch(release or "")
    return (*map(int, found[1].split(".")), 0, 0, 0)[:max(4, found[1].count(".") + 1)] if found else None


def line(release):
    """The first two numbers. What is behind them are corrections, but not before
    0.1: there the first two never change."""
    return release[:3] if release[:2] == (0, 0) else release[:2]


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
            told(table, "an exception", {"upstream": str, "reason": str, "until": datetime.date}, {"crate": str})
            for table in says.get("exception", [])]
        for table in self.exceptions:
            if table["upstream"] not in self.releases:
                raise Unclear(f"{LIST}: an exception is for {table['upstream']}, which is not in the list")

        words = "|".join(re.escape(word) for word in sorted(self.names, key=len, reverse=True)) or "(?!)"
        self.name = re.compile(rf"(?<![\w@./-])({words})(?![\w@/-])", re.IGNORECASE)
        self.pair = re.compile(self.name.pattern + r"[`'\"]?(?:\s*\([^()]*\))?(?:,?\s+(?:release|version|tag))?"
                               rf"\s+({WRITTEN})", re.IGNORECASE)

    def exception(self, claim):
        """The exception for a project in a crate, also one that has ended."""
        return max((table for table in self.exceptions if table["upstream"] == claim.upstream
                    and table.get("crate", claim.crate) == claim.crate),
                   key=lambda table: table["until"], default=None)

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

    named_in = list(tables(manifest))
    if not named_in:
        return [Claim(crate, "-", unread=True, trouble="does not say what it follows")]
    for repository, release in named_in:
        named, alone, odd = [], [], False
        for project, is_known, behind in known.projects(written(repository)):
            named.append(about(project or behind, not is_known))
            if project and behind and numbers(behind):
                named[-1].releases.append(behind)
        for project, is_known, behind in known.projects(written(release)):
            if not behind or not numbers(behind):
                odd = True
            elif not project:
                alone.append(behind)
            else:
                # `doors 0.4.0` can be about `example/doors`.
                short = [claim for claim in named if claim.unknown
                         and claim.upstream.casefold().split("/")[-1] == project.casefold()]
                (short or [about(project, not is_known)])[0].releases.append(behind)
        # Releases alone are those of the projects that have none, in their order.
        takers = [claim for claim in named if claim.upstream not in known.editions]
        takers = [claim for claim in takers if not claim.releases] or takers
        if len(alone) == len(takers) and not odd:
            for claim, behind in zip(takers, alone, strict=True):
                claim.releases.append(behind)
        elif alone or odd:
            for claim in takers or [about("-")]:
                claim.trouble = f"cannot be read: {written(release)}"
    head = manifest.get("crate")
    for source in head.get("spec_sources", []) if isinstance(head, dict) else []:
        for project, release in known.pairs(written(source)):
            about(project).releases.append(release)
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


# ---- what the program uses --------------------------------------------------


def cargo(path):
    try:
        return tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as wrong:
        raise Unclear(f"{path}: {wrong}") from wrong


def dependencies(says):
    """What a Cargo.toml depends on: the kind, the name and what is said of it."""
    for place in (says, *says.get("target", {}).values()):
        for kind in ("dependencies", "build-dependencies", "dev-dependencies"):
            for name, said in place.get(kind, {}).items():
                yield kind, name, said if isinstance(said, dict) else {"version": said}


def program(root):
    """The crates that the program is made of: those that cave-home-binary
    depends on, and those that these depend on. An optional one counts. Whether it
    is in the program is for cargo to say, and one row too many does no harm."""
    shared = cargo(root / "Cargo.toml").get("workspace", {}).get("dependencies", {})
    used, open_ = set(), [root / "crates" / PROGRAM]
    while open_:
        folder = open_.pop()
        if folder.name in used:
            continue
        used.add(folder.name)
        for kind, name, said in dependencies(cargo(folder / "Cargo.toml")):
            beside = folder
            if said.get("workspace") and isinstance(shared.get(name), dict):
                beside, said = root, shared[name]
            if "path" in said and kind != "dev-dependencies":
                open_.append((beside / said["path"]).resolve())
    return used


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
        versions = [json.loads(version) for version in body.splitlines()]
        return stable((version["vers"], day(version["pubtime"]) if version.get("pubtime") else None)
                      for version in versions if not version["yanked"])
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
            return [release for release in github(package, ours, token) if release.numbers < newest.numbers] + [newest]
    return [newest]


def tag(name):
    """`release-1.24.2` is the release 1.24.2, and `client/v7.0.0` is none."""
    found = re.fullmatch(r"(?:release[-_/]?)?(v?\d+\.\d\S*)", name, re.IGNORECASE)
    return found and found[1]


def github(repository, ours, token):
    """The releases of a repository, and its tags when it makes no releases."""
    if not token:
        raise Unasked("GitHub is asked only with a GITHUB_TOKEN")

    def listed(what, read, enough):
        found = []
        for page in range(1, PAGES + 1):
            length, more = ask(f"{ASK['github']}/{repository}/{what}?per_page=100&page={page}", read, token)
            found += more
            if length < 100 or enough(more):
                break
        return sorted(found, key=lambda release: release.numbers)

    def releases(body, _):
        every = json.loads(body)
        return len(every), stable((tag(each["tag_name"]), day(each["published_at"])) for each in every
                                  if not each["draft"] and not each["prerelease"])

    def tags(body, _):
        every = json.loads(body)
        return len(every), stable((tag(each["name"]), each["commit"]["sha"]) for each in every)

    # The latest releases are on the first page. The one that is followed is
    # farther back, and since when there are newer ones stands before it.
    found = listed("releases", releases, lambda more: any(not ours or line(each.numbers) <= line(ours) for each in more))
    if not found:
        # Tags have no day. The first one that is newer gets that of its commit.
        found = listed("tags", tags, lambda _: False)
        first = next((each for each in found if ours and line(each.numbers) > line(ours)), None)
        since = first and ask(f"{ASK['github']}/{repository}/commits/{first.day}",
                              lambda body, _: day(json.loads(body)["commit"]["committer"]["date"]), token)
        found = [each._replace(day=since if each is first else None) for each in found]
    return found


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
    claim: Claim
    used: bool
    state: int = FINE
    newest: str = "-"
    since: str = "-"
    days: int = 0
    far: str = "-"

    def red(self):
        return self.used and self.state <= HOLE

    def group(self):
        return self.used, self.state, self.claim.upstream


def count(number, what):
    return f"{number} {what}" if number == 1 else f"{number} {what}s"


def far(found, ours, known, exception, line_of=line):
    """How far behind a release is: what a row is about, since when, for how
    many days, and that in words."""
    newer = [release for release in found if line_of(release.numbers) > line_of(ours)]
    if not newer:
        newest = found[-1].numbers
        if ours > newest:
            return SILENT, "-", 0, "newer than the newest stable release"
        return FINE, "-", 0, "corrections only" if ours < newest else "-"
    since = min((release.day for release in newer if release.day), default=None)
    days = (known.today - since).days if since else 0
    words = count(len({line_of(release.numbers) for release in newer}), "release")
    words += f", {count(days, 'day')}" if since else ""
    # A day that nobody knows is no reason to wait.
    if since and days <= DAYS:
        return SOON, str(since), days, f"{words}: late from {since + datetime.timedelta(days=DAYS + 1)}"
    if exception and exception["until"] >= known.today:
        return EXCUSED, str(since or "not known"), days, (
            f"{words}; allowed until {exception['until']}: {exception['reason']}")
    if exception:
        words += f"; its exception ended on {exception['until']}"
    return LATE, str(since or "not known"), days, words


def judge(claim, used, known, answers):
    row = Row(claim, used)
    if claim.unread:
        row.state, row.far = HOLE, claim.trouble
    elif edition := known.editions.get(claim.upstream):
        row.days, row.newest = (known.today - edition["looked"]).days, f"see {edition['look']}"
        row.far = "somebody looked today" if row.days < 1 else f"somebody looked {count(row.days, 'day')} ago"
        if row.days > LOOK_AGAIN:
            row.state, row.far = LOOK, f"nobody has looked for {row.days} days"
    elif claim.unknown:
        row.state, row.newest, row.far = HOLE, "not asked", f"not in {LIST}"
    else:
        found, oldest = answers.get(claim.upstream, Unasked("not known")), claim.oldest()
        if isinstance(found, Unasked):
            row.state, row.newest, row.far = UNASKED if oldest else SILENT, "not asked", str(found)
        elif oldest:
            row.newest = found[-1].name
            row.state, row.since, row.days, row.far = far(found, oldest, known, known.exception(claim))
        else:
            row.state, row.newest, row.far = SILENT, found[-1].name, "not known"
    return row


def in_order(rows):
    """What matters is first: the program, what is late, what most crates follow,
    and what has been late for longest."""
    groups = {}
    for row in rows:
        groups.setdefault(row.group(), []).append(row.days)
    return sorted(rows, key=lambda row: (
        not row.used, row.state, -len(groups[row.group()]), -max(groups[row.group()]), row.claim.upstream,
        -row.days, row.claim.crate))


def ours(claim, known):
    edition = known.editions.get(claim.upstream)
    return edition["edition"] if edition else "-" if claim.unread else claim.ours()


def short(names):
    return ", ".join(sorted(name.removeprefix("cave-home-") for name in names))


def hole(claim):
    """Why nobody would notice that this is old."""
    if claim.unknown:
        return f"{claim.upstream} is not in {LIST}, so nobody asks for its newest release"
    return claim.trouble


def late(rows, known):
    """Why the daily run is red: each project once, with the crates."""
    reasons = {}
    for row in filter(Row.red, rows):
        claim = row.claim
        if row.state == LATE:
            since = "nobody knows since when" if row.since == "not known" else f"the first newer one is from {row.since}"
            words = f"{claim.upstream} {ours(claim, known)}: the newest release is {row.newest}, {since}"
        elif row.state == LOOK:
            words = f"{claim.upstream}, {ours(claim, known)}: {row.far} whether there is a newer edition"
        else:
            words = hole(claim)
        reasons.setdefault(words, []).append(claim.crate)
    return [f"{words} ({short(names)})" for words, names in reasons.items()]


def older(rows, before):
    """Why a pull request is stopped: what it makes older than it was, and what
    it starts with an old release."""
    was = {(claim.crate, claim.upstream): claim for claim in before}
    for row in rows:
        claim = row.claim
        old = was.get((claim.crate, claim.upstream)) or was.get((claim.crate, "-"))
        if old is None and row.state == LATE:
            yield f"{claim.crate} starts with an old release: {claim.upstream} {claim.ours()}, and the newest is {row.newest}"
        elif old is None and row.state == HOLE:
            yield f"{claim.crate}: {hole(claim)}"
        elif old and old.oldest() and not claim.oldest():
            yield f"{claim.crate} no longer says which release of {claim.upstream} it follows. It was {old.ours()}"
        elif old and old.oldest() and claim.oldest() < old.oldest():
            yield f"{claim.crate} goes back to an older release: {claim.upstream} {claim.ours()}. It was {old.ours()}"


# ---- the text ---------------------------------------------------------------


def cell(text):
    """Words from a manifest or a source, for one cell of a table."""
    return " ".join(str(text).split()).replace("|", "\\|").replace("<", "&lt;")


def table(columns, rows):
    """A table for a page that can be read in a log too."""
    rows = [columns, *([cell(text) for text in row] for row in rows)]
    wide = [max(len(row[at]) for row in rows) for at in range(len(columns) - 1)]
    lines = ["| " + " | ".join([*(text.ljust(width) for text, width in zip(row, wide)), row[-1]]) + " |" for row in rows]
    return [lines[0], "|" + "|".join("-" * (width + 2) for width in wide) + "| --- |", *lines[1:]]


def check(root, before=None, today=None, token=None):
    """The text about a checkout, and the reasons why the run is red."""
    known = Known(root / LIST, today)
    said, used = claims(root, known), program(root)
    questions = {}
    for claim in said:
        if claim.upstream in known.releases:
            source, package = known.releases[claim.upstream]
            oldest = questions.get(claim.upstream, (None,) * 3)[2]
            questions[claim.upstream] = source, package, min(filter(None, (oldest, claim.oldest())), default=None)
    answers = ask_all(questions, token)
    rows = in_order([judge(claim, claim.crate in used, known, answers) for claim in said])

    unasked = sum(isinstance(answer, Unasked) for answer in answers.values())
    unasked = f"{unasked} of {len(answers)} projects could not be asked for their newest release" if unasked else ""
    if before:
        red = list(older(rows, claims(before, known)))
        verdict = "This pull request makes nothing older. What was old before stands below."
    else:
        red = late(rows, known)
        verdict = "The program follows no release that is late."
        if 4 * sum(isinstance(answer, Unasked) for answer in answers.values()) > len(answers):
            red.append(unasked)
    lines = [f"## What cave-home follows, {today}", ""]
    if red:
        lines += ["**This is red.** What to do about it stands in CONTRIBUTING.md, \"Always-latest mandate\".", "",
                  *(f"- {cell(reason)}" for reason in red)]
    else:
        lines += [verdict]
    lines += ["", "### Other projects", "", *table(
        ["crate", "program", "upstream", "ours", "newest", "behind since", "how far behind"],
        ([row.claim.crate, "yes" if row.used else "no", row.claim.upstream, ours(row.claim, known), row.newest,
          row.since, row.far] for row in rows))]
    silent = {row.claim.crate for row in rows if row.used and row.state == SILENT and not row.claim.oldest()}
    free = {folder.name for folder in crates(root)} - {claim.crate for claim in said}
    lines += ["", f"{count(len(silent), 'crate')} of the program do not say which release they follow: {short(silent)}."] if silent else []
    lines += ["", f"{unasked}."] if unasked else []
    lines += ["", f"These follow no other project: {', '.join(sorted(free))}."] if free else []
    return "\n".join(lines) + "\n", red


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
