# SPDX-License-Identifier: Apache-2.0
"""Tests of scripts/upstream-versions.py.

    python3 -I scripts/tests/test_upstream_versions.py

Each test has a small repository in a folder of its own and reads the table that
the script makes of it. No test needs the network: a server on 127.0.0.1 gives
the answers of all sources, and these are written here.
"""

import contextlib
import datetime
import http.server
import importlib.util
import io
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest import mock

SCRIPT = pathlib.Path(__file__).resolve().parents[1] / "upstream-versions.py"
TODAY = datetime.date(2026, 12, 24)

# What the small repository says about where to ask.
LIST = """
[releases]
"example/lamps"   = { ask = "pypi lamps", also = ["Lamps at Home"] }
"example/heating" = { ask = "pypi heating", also = ["heating"] }

[editions]
"Door phone specification" = { also = ["the documents about door phones"], edition = "2.1", look = "https://example.org/door-phones", looked = 2026-12-01 }
"""


# Nothing is left beside the script.
sys.dont_write_bytecode = True


def load():
    """The script as a module of its own for each test."""
    found = importlib.util.spec_from_file_location("upstream_versions", SCRIPT)
    versions = importlib.util.module_from_spec(found)
    sys.modules[found.name] = versions
    found.loader.exec_module(versions)
    return versions


# ---- the sources ------------------------------------------------------------


class Reply:
    """What the server says to one question."""

    def __init__(self, body, status=200, **headers):
        self.body = body if isinstance(body, str) else json.dumps(body)
        self.status = status
        self.headers = {name.replace("_", "-"): text for name, text in headers.items()}


class Asked(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        server = self.server
        server.asked.append(self.path)
        server.tokens.append(self.headers.get("Authorization"))
        reply = server.replies.get(self.path, Reply("nothing here", 404))
        if isinstance(reply, list):
            reply = reply.pop(0) if len(reply) > 1 else reply[0]
        if reply == "silence":
            server.over.wait()
            return
        if reply == "drops":
            self.send_response(200)
            self.end_headers()
            with contextlib.suppress(OSError):
                while not server.over.wait(0.01):
                    self.wfile.write(b" ")
            return
        body = reply.body.encode()
        self.send_response(reply.status)
        for name, text in reply.headers.items():
            self.send_header(name, text)
        if "Content-Length" not in reply.headers:
            self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


class Sources(http.server.ThreadingHTTPServer):
    """All sources in one server. `replies` has one answer for each path, or a
    list of answers of which each question takes the next one."""

    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Asked)
        self.replies, self.asked, self.tokens = {}, [], []
        self.over = threading.Event()
        self.address = f"http://127.0.0.1:{self.server_port}"

    def __enter__(self):
        threading.Thread(target=self.serve_forever, args=(0.01,), daemon=True).start()
        return self

    def __exit__(self, *_):
        self.over.set()
        self.shutdown()
        self.server_close()


def pypi(**releases):
    """PyPI's answer. Each release has a day, a day and "yanked", or no file."""
    answer = {}
    for name, said in releases.items():
        day, _, yanked = (said or "").partition(" ")
        files = [{"upload_time_iso_8601": f"{day}T18:05:22.123456Z", "yanked": bool(yanked)}]
        answer[name.replace("_", ".").removeprefix("v")] = files if day else []
    return Reply({"info": {"version": "9.9.9"}, "releases": answer})


def index(name, **versions):
    """The lines of a library in the index of crates.io, in the same way. Behind
    the day can also stand the oldest Rust that builds the version."""
    lines = []
    for version, said in versions.items():
        day, *more = said.split()
        lines.append(json.dumps({"name": name, "vers": version.replace("_", ".").removeprefix("v"),
                                 "yanked": "yanked" in more, "pubtime": f"{day}T08:00:00Z",
                                 "rust_version": next((word for word in more if word != "yanked"), None)}))
    return Reply("\n".join(lines) + "\n")


def github(*releases):
    """GitHub's list of releases: the tag, the day, and what else is marked."""
    return Reply([{"tag_name": tag, "published_at": f"{day}T09:30:00Z",
                   "draft": "draft" in marks, "prerelease": "prerelease" in marks,
                   "body": "What has changed: v99.0.0 is not a release of ours."}
                  for tag, day, *marks in releases])


# ---- the repository ---------------------------------------------------------


class Repository:
    """A small repository. Its program uses the crates that are made with
    `program=True`, and it uses none of the others."""

    def __init__(self, folder):
        self.root = pathlib.Path(folder)
        self.uses = []
        self.write("docs/upstream/newest.toml", LIST)
        self.write("Cargo.toml", '[workspace]\nmembers = ["crates/*"]\n')
        self.crate("binary", 'upstream_repo = "none"', program=False)

    def write(self, path, text):
        path = self.root / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def crate(self, name, says=None, program=True, more="", cargo=""):
        """A crate, what its [crate] table says, and further tables."""
        folder = f"crates/cave-home-{name}"
        if says is not None:
            self.write(f"{folder}/parity.manifest.toml",
                       f'[crate]\nname = "cave-home-{name}"\n{says}\n{more}')
        self.write(f"{folder}/Cargo.toml", f'[package]\nname = "cave-home-{name}"\n{cargo}')
        if program and name not in self.uses:
            self.uses.append(name)
        lines = "\n".join(f'cave-home-{use} = {{ path = "../cave-home-{use}" }}' for use in self.uses)
        self.write("crates/cave-home-binary/Cargo.toml",
                   f'[package]\nname = "cave-home-binary"\n[dependencies]\n{lines}\n')


def table(text, heading):
    """The rows below a heading, each as {column: cell}."""
    lines = iter(text.splitlines())
    for line in lines:
        if line.startswith("#") and heading in line:
            break
    rows, columns = [], None
    for line in lines:
        if line.startswith("#"):
            break
        if not line.startswith("|"):
            continue
        cells = [cell.strip().strip("*") for cell in line.replace("\\|", "\0").strip("|").split("|")]
        if columns is None:
            columns = cells
        elif set(line) - set("|-: "):
            rows.append(dict(zip(columns, (cell.replace("\0", "|") for cell in cells), strict=True)))
    return rows


class Case(unittest.TestCase):
    """A test with a repository, the sources, and the script that is pointed at
    them. Two projects have releases, and what is asked for is written down."""

    maxDiff = None

    def setUp(self):
        self.versions = load()
        self.sources = self.enterContext(Sources())
        self.versions.ASK = {name: f"{self.sources.address}/{name}" for name in self.versions.ASK}
        self.versions.PAUSE = 0
        self.enterContext(mock.patch.dict(os.environ, {"no_proxy": "127.0.0.1"}))
        self.home = Repository(self.enterContext(tempfile.TemporaryDirectory()))
        self.sources.replies["/pypi/lamps/json"] = pypi(v1_0_0="2026-01-10", v1_1_0="2026-02-10", v3_0_1="2026-03-10")
        self.sources.replies["/pypi/heating/json"] = pypi(v4_0_0="2026-01-01", v5_2_0="2026-04-01")

    def look(self, today=TODAY, before=None, token="a token"):
        """Runs the script. `red` has its reasons, `rows` the table of projects."""
        self.text, self.red = self.versions.check(
            self.home.root, before=before and before.root, today=today, token=token)
        self.rows = table(self.text, "Other projects")
        self.libraries = table(self.text, "Rust libraries")
        return self.rows

    def row(self, crate, upstream):
        found = [row for row in self.rows
                 if (row["crate"], row["upstream"]) == (f"cave-home-{crate}", upstream)]
        self.assertEqual(len(found), 1, f"{crate}, {upstream}:\n{self.text}")
        return found[0]

    def ours(self):
        """Which crate follows what, without the program itself."""
        return [(row["crate"].removeprefix("cave-home-"), row["upstream"], row["ours"]) for row in self.rows]


# ---- what a manifest says ---------------------------------------------------


class Manifests(Case):
    """Each form in which the manifests name a project and its release."""

    def follows(self, says, more=""):
        self.home.crate("porch", says, more=more)
        self.look()
        return sorted(row[1:] for row in self.ours())

    def test_one_project_and_one_release(self):
        self.assertEqual(self.follows('upstream_repo = "example/lamps"\nupstream_release = "1.0.0"'),
                         [("example/lamps", "1.0.0")])

    def test_a_release_with_a_letter_and_a_remark(self):
        self.assertEqual(self.follows('upstream_repo = "example/lamps (only its dimmers)"\n'
                                      'upstream_release = "v1.0.0 (behavioural reference)"'),
                         [("example/lamps", "v1.0.0")])

    def test_releases_behind_the_names_of_their_projects(self):
        self.assertEqual(self.follows('upstream_repo = "example/heating and example/lamps (MIT)"\n'
                                      'upstream_release = "Lamps at Home 1.0.0 (9769b5dcdbc6) + heating 4.0.0"'),
                         [("example/heating", "4.0.0"), ("example/lamps", "1.0.0")])

    def test_two_lists_in_the_same_order(self):
        for key, mark in (("upstream_version", ", "), ("upstream_release", " + ")):
            with self.subTest(key=key):
                self.assertEqual(self.follows(f'upstream_repo = "example/lamps{mark}example/heating"\n'
                                              f'{key} = "1.0.0{mark}4.0.0"'),
                                 [("example/heating", "4.0.0"), ("example/lamps", "1.0.0")])

    def test_the_release_in_the_text_with_the_projects(self):
        self.assertEqual(self.follows('upstream_repo = "Door phone specification (public) + example/lamps 1.0.0 '
                                      'and example/heating 4.0.0 (Apache-2.0, two of its parts)"'),
                         [("Door phone specification", "2.1"), ("example/heating", "4.0.0"), ("example/lamps", "1.0.0")])

    def test_a_table_for_each_project(self):
        self.assertEqual(self.follows("", more='[[upstream]]\nrepo = "example/lamps"\nrelease = "1.0.0"\n'
                                               '[[upstream]]\nrepo = "example/heating"\nsha = "9769b5dc"\n'),
                         [("example/heating", "names no release"), ("example/lamps", "1.0.0")])

    def test_a_second_crate_in_the_same_manifest(self):
        """One crate has taken in another one, with a table of its own."""
        self.assertEqual(self.follows('upstream_repo = "example/lamps"\nupstream_release = "1.0.0"', more=(
                             '[cellar_crate]\nupstream_repo = "example/heating"\nupstream_tag = "v4.0.0"\n')),
                         [("example/heating", "v4.0.0"), ("example/lamps", "1.0.0")])

    def test_a_release_that_only_the_sources_name(self):
        """Some manifests have the release where they say what was read."""
        self.assertEqual(
            self.follows('upstream_repo = "example/lamps (its dimmers)"\nspec_sources = [\n'
                         '  "Lamps at Home 1.0.0 (MIT), lamps/dimmer.py: how it dims",\n'
                         '  "`heating` 4.0.0, valves: read for the names",\n'
                         '  "example/lamps, the pages about colours; a table of 7.5 kB",\n'
                         '  "RFC 9110 and a library 3.2.1 that nobody follows"]'),
            [("example/heating", "4.0.0"), ("example/lamps", "1.0.0")])

    def test_of_two_releases_of_one_project_the_older_one_counts(self):
        self.follows('upstream_repo = "example/lamps"\nupstream_release = "3.0.1"\n'
                     'spec_sources = ["example/lamps 1.0.0, lamps/dimmer.py"]')
        self.assertEqual(self.row("porch", "example/lamps")["ours"], "1.0.0, also 3.0.1")
        self.assertEqual(len(self.red), 1, self.text)

    def test_none_follows_no_project(self):
        for says in ("none", "none (first-party)", "first-party (rules of our own)"):
            with self.subTest(says=says):
                self.assertEqual(self.follows(f'upstream_repo = "{says}"'), [])
                self.assertIn("cave-home-porch", self.text.split("follow no other project")[1])

    def test_none_that_goes_on_with_what_it_follows(self):
        self.assertEqual(
            self.follows('upstream_repo = "none: the documents about door phones, and example/lamps for how a lamp looks"'),
            [("Door phone specification", "2.1"), ("example/lamps", "names no release")])
        self.assertEqual(self.follows('upstream_repo = "none: example/lamps, and example/doors for its hinges"'),
                         [("example/doors for its hinges", "names no release"), ("example/lamps", "names no release")])
        self.assertEqual(self.follows('upstream_repo = "first-party (the documents about door phones + our rules)"'),
                         [("Door phone specification", "2.1")])

    def test_what_was_not_read_beside_others_is_not_followed(self):
        self.assertEqual(self.follows('upstream_repo = "example/lamps (MIT); example/heating (GPL-3.0) NOT read"\n'
                                      'upstream_release = "1.0.0"'),
                         [("example/lamps", "1.0.0")])
        self.assertEqual(self.follows('upstream_repo = "example/heating (GPL-3.0, source NOT read)"'),
                         [("example/heating", "names no release")])

    def test_words_behind_a_dash_are_a_remark(self):
        self.assertEqual(self.follows('upstream_repo = "example/lamps (a, b + c) — not made yet, see example/heating"'),
                         [("example/lamps", "names no release")])

    def test_a_release_that_cannot_be_read_is_shown(self):
        self.follows('upstream_repo = "example/lamps"\nupstream_release = "the one of June"')
        row = self.row("porch", "example/lamps")
        self.assertEqual((row["ours"], row["newest"]), ("cannot be read: the one of June", "3.0.1"))
        self.assertEqual(self.red, [])

    def test_a_release_behind_its_project_that_cannot_be_read_is_shown(self):
        for says in ('upstream_repo = "example/lamps 2.x (MIT)"', 'upstream_repo = "example/lamps"\nupstream_release = "2.x"'):
            with self.subTest(says=says):
                self.follows(says)
                self.assertEqual(self.row("porch", "example/lamps")["ours"], "cannot be read: 2.x")

    def test_more_releases_than_projects_are_shown(self):
        self.follows('upstream_repo = "example/lamps + example/heating"\nupstream_release = "1.0.0, 2.0.0, 3.0.0"')
        for upstream in ("example/lamps", "example/heating"):
            self.assertEqual(self.row("porch", upstream)["ours"], "cannot be read: 1.0.0, 2.0.0, 3.0.0")

    def test_a_project_that_the_list_does_not_know(self):
        """Nobody would ever ask for its newest release, so the run is red."""
        self.follows('upstream_repo = "example/lamps + example/doors"\nupstream_release = "3.0.1 + doors 0.4.0"')
        row = self.row("porch", "example/doors")
        self.assertEqual((row["ours"], row["newest"]), ("0.4.0", "not asked"))
        self.assertIn("docs/upstream/newest.toml", row["how far behind"])
        self.assertEqual(len(self.red), 1, self.text)

    def test_a_manifest_that_is_not_there_or_not_toml(self):
        self.home.crate("attic", None)
        self.home.crate("cellar", 'upstream_repo = "none"\nupstream_repo = "example/lamps"')
        self.home.crate("shed", None, program=False)
        self.look()
        self.assertEqual(self.row("attic", "-")["how far behind"], "has no parity.manifest.toml")
        self.assertIn("cannot be read", self.row("cellar", "-")["how far behind"])
        self.assertEqual(len(self.red), 2, "a crate that the program does not use is shown, no more")
        self.assertEqual(self.row("shed", "-")["program"], "no")

    def test_a_manifest_that_says_nothing(self):
        self.follows('port_method = "clean-room"')
        self.assertEqual(self.row("porch", "-")["how far behind"], "does not say what it follows")


# ---- which release is the newest --------------------------------------------


class Newest(Case):
    def newest(self, ask, ours="1.0.0", name="example/doors"):
        """The newest release of a project that is asked for in this way."""
        self.home.write("docs/upstream/newest.toml", f'[releases]\n"{name}" = {{ ask = "{ask}" }}\n')
        self.home.crate("porch", f'upstream_repo = "{name}"\nupstream_release = "{ours}"')
        self.look()
        return self.row("porch", name)

    def test_of_pypi_a_prerelease_does_not_count(self):
        self.sources.replies["/pypi/doors/json"] = pypi(
            v1_0_0="2026-01-01", v1_1_0="2026-05-01", v1_2_0b3="2026-06-01", v1_2_0rc1="2026-06-02",
            v1_2_0a1="2026-06-02", v1_2_0_dev4="2026-06-03")
        row = self.newest("pypi doors")
        self.assertEqual((row["newest"], row["behind since"]), ("1.1.0", "2026-05-01"))

    def test_of_pypi_a_yanked_release_and_one_without_files_do_not_count(self):
        self.sources.replies["/pypi/doors/json"] = pypi(
            v1_0_0="2026-01-01", v1_1_0="2026-04-01 yanked", v1_2_0="2026-05-01",
            v1_3_0="2026-06-01 yanked", v1_4_0=None)
        row = self.newest("pypi doors")
        self.assertEqual((row["newest"], row["behind since"]), ("1.2.0", "2026-05-01"))

    def test_releases_are_numbers_and_not_words(self):
        self.sources.replies["/pypi/doors/json"] = pypi(
            v2026_9_4="2026-09-20", v2026_12_0="2026-12-02", v2026_10_1="2026-10-10")
        self.assertEqual(self.newest("pypi doors", ours="2026.9.4")["newest"], "2026.12.0")

    def test_a_release_with_one_number(self):
        self.sources.replies["/pypi/doors/json"] = pypi(v84="2026-01-01", v105="2026-05-01")
        row = self.newest("pypi doors", ours="84")
        self.assertEqual((row["ours"], row["newest"]), ("84", "105"))

    def test_of_crates_io(self):
        """Its index has a line for each version."""
        self.sources.replies["/crates.io/do/or/doors"] = index("doors", **{
            "1.0.0": "2026-01-01", "1.1.0": "2026-05-01", "1.2.0": "2026-06-01 yanked", "2.0.0-beta.1": "2026-07-01"})
        row = self.newest("crates.io doors")
        self.assertEqual((row["newest"], row["behind since"]), ("1.1.0", "2026-05-01"))

    def test_of_github_what_is_marked_does_not_count(self):
        self.sources.replies["/github/example/doors/releases?per_page=100&page=1"] = github(
            ("v1.4.0", "2026-08-01", "draft"), ("v1.3.0", "2026-07-01", "prerelease"),
            ("v1.2.0-rc.1", "2026-06-01"), ("client/v7.0.0", "2026-05-20"), ("nightly", "2026-12-23"),
            ("20261223", "2026-12-23"), ("release-1.1.0", "2026-05-01"), ("v1.0.0", "2026-01-01"))
        row = self.newest("github")
        self.assertEqual((row["newest"], row["behind since"]), ("1.1.0", "2026-05-01"))
        self.assertEqual(set(self.sources.tokens), {"Bearer a token"})

    def test_of_github_the_older_pages_say_since_when(self):
        first = [(f"v3.{number}.0", "2026-08-01") for number in range(100, 0, -1)]
        self.sources.replies["/github/example/doors/releases?per_page=100&page=1"] = github(*first)
        self.sources.replies["/github/example/doors/releases?per_page=100&page=2"] = github(
            ("v2.0.0", "2026-03-01"), ("v1.0.0", "2026-01-01"))
        row = self.newest("github")
        self.assertEqual((row["newest"], row["behind since"]), ("v3.100.0", "2026-03-01"))

    def test_of_github_corrections_of_an_old_line_do_not_end_the_search(self):
        """They come out beside the newer lines, so the first page can have them
        while the first newer release is on the second."""
        first = [(f"v1.0.{number}", "2026-12-20") for number in range(100, 0, -1)]
        self.sources.replies["/github/example/doors/releases?per_page=100&page=1"] = github(*first)
        self.sources.replies["/github/example/doors/releases?per_page=100&page=2"] = github(
            ("v1.1.1", "2026-12-19"), ("v1.1.0", "2026-03-01"), ("v1.0.0", "2026-01-01"))
        self.assertEqual(self.newest("github")["behind since"], "2026-03-01")

    def test_of_github_one_page_is_enough_to_know_the_newest(self):
        """When no crate says which release it follows, since when is no question."""
        self.sources.replies["/github/example/doors/releases?per_page=100&page=1"] = github(
            *[(f"v3.{number}.0", "2026-08-01") for number in range(100, 0, -1)])
        self.home.write("docs/upstream/newest.toml", '[releases]\n"example/doors" = { ask = "github" }\n')
        self.home.crate("porch", 'upstream_repo = "example/doors"')
        self.look()
        self.assertEqual(self.row("porch", "example/doors")["newest"], "v3.100.0")
        self.assertEqual(len(self.sources.asked), 1)

    def test_of_github_the_tags_of_a_project_without_releases(self):
        self.sources.replies["/github/example/doors/releases?per_page=100&page=1"] = github()
        self.sources.replies["/github/example/doors/tags?per_page=100&page=1"] = Reply(
            [{"name": tag, "commit": {"sha": f"c0{number}"}}
             for number, tag in enumerate(["v1.2.0", "v1.10.0", "v1.0.0", "v2.0.0-rc1"])])
        self.sources.replies["/github/example/doors/commits/c00"] = Reply(
            {"commit": {"committer": {"date": "2026-04-04T00:00:00Z"}}})
        row = self.newest("github")
        self.assertEqual((row["newest"], row["behind since"]), ("v1.10.0", "2026-04-04"))

    def test_of_github_the_name_of_the_repository_in_front_of_a_release(self):
        self.sources.replies["/github/example/doors/releases?per_page=100&page=1"] = github(
            ("windows_v7.0.0", "2026-05-20"), ("doors_v1.1.0", "2026-05-01"), ("doors_v1.0.0", "2026-01-01"))
        row = self.newest("github")
        self.assertEqual((row["newest"], row["behind since"]), ("v1.1.0", "2026-05-01"))

    def test_a_repository_that_has_moved(self):
        """The token goes with the question to the same host, and to no other."""
        there = "/github/a-new-place/doors/releases"
        self.sources.replies["/github/example/doors/releases?per_page=100&page=1"] = Reply(
            "moved", 301, Location=self.sources.address + there)
        self.sources.replies[there] = github(("v1.1.0", "2026-05-01"))
        self.assertEqual(self.newest("github")["newest"], "v1.1.0")
        self.assertEqual(self.sources.tokens, ["Bearer a token"] * 2)

        with Sources() as another:
            another.replies["/list"] = github(("v1.2.0", "2026-05-01"))
            self.sources.replies["/github/example/doors/releases?per_page=100&page=1"] = Reply(
                "moved", 302, Location=another.address + "/list")
            self.assertEqual(self.newest("github")["newest"], "v1.2.0")
            self.assertEqual(another.tokens, [None])

    def test_github_is_not_asked_without_a_token(self):
        self.home.write("docs/upstream/newest.toml", '[releases]\n"example/doors" = { ask = "github" }\n')
        self.home.crate("porch", 'upstream_repo = "example/doors"\nupstream_release = "1.0.0"')
        self.look(token=None)
        self.assertEqual(self.sources.asked, [])
        self.assertIn("GITHUB_TOKEN", self.row("porch", "example/doors")["how far behind"])

    def test_of_kubernetes(self):
        """Its own server names the newest release and says when a file was made."""
        self.sources.replies["/kubernetes/stable.txt"] = Reply("v1.38.2\n")
        self.sources.replies["/kubernetes/v1.37.0/bin/linux/amd64/kubectl.sha256"] = Reply(
            "0" * 64, Last_Modified="Wed, 26 Aug 2026 16:28:20 GMT")
        row = self.newest("kubernetes", ours="v1.36.1", name="kubernetes/kubernetes")
        self.assertEqual((row["newest"], row["behind since"], row["how far behind"]),
                         ("v1.38.2", "2026-08-26", "2 releases, 120 days"))

    def test_of_two_crates_the_older_one_says_how_far_back_to_look(self):
        self.sources.replies["/kubernetes/stable.txt"] = Reply("v1.38.0")
        for release, day in (("v1.37.0", "26 Aug"), ("v1.38.0", "16 Dec")):
            self.sources.replies[f"/kubernetes/{release}/bin/linux/amd64/kubectl.sha256"] = Reply(
                "0" * 64, Last_Modified=f"Wed, {day} 2026 16:28:20 GMT")
        self.home.write("docs/upstream/newest.toml", '[releases]\n"example/doors" = { ask = "kubernetes" }\n')
        for crate, release in (("attic", "v1.37.4"), ("porch", "v1.36.1")):
            self.home.crate(crate, f'upstream_repo = "example/doors"\nupstream_release = "{release}"')
        self.look()
        self.assertEqual(self.row("porch", "example/doors")["behind since"], "2026-08-26")

    def test_of_k3s(self):
        """Its channel says which release is the stable one, GitHub since when."""
        self.sources.replies["/k3s"] = Reply({"data": [
            {"name": "latest", "latest": "v1.38.0+k3s1"}, {"name": "stable", "latest": "v1.37.4+k3s1"},
            {"name": "testing", "latest": "v1.39.0-rc1+k3s1"}]})
        self.sources.replies["/github/k3s-io/k3s/releases?per_page=100&page=1"] = github(
            ("v1.38.0+k3s1", "2026-12-20"), ("v1.37.4+k3s1", "2026-12-10"), ("v1.37.4-rc1+k3s1", "2026-12-01"),
            ("v1.37.0+k3s1", "2026-09-10"), ("v1.36.1+k3s1", "2026-05-20"))
        row = self.newest("k3s", ours="v1.36.1+k3s1", name="k3s-io/k3s")
        self.assertEqual((row["newest"], row["behind since"], row["how far behind"]),
                         ("v1.37.4+k3s1", "2026-09-10", "1 release, 105 days"))

    def test_of_k3s_the_stable_one_can_be_the_first_newer_one(self):
        self.sources.replies["/k3s"] = Reply({"data": [{"name": "stable", "latest": "v1.38.0+k3s1"}]})
        self.sources.replies["/github/k3s-io/k3s/releases?per_page=100&page=1"] = github(
            ("v1.38.0+k3s1", "2026-12-20"), ("v1.37.4+k3s1", "2026-12-10"))
        row = self.newest("k3s", ours="v1.37.4+k3s1", name="k3s-io/k3s")
        self.assertEqual((row["newest"], row["behind since"]), ("v1.38.0+k3s1", "2026-12-20"))

    def test_a_day_that_nobody_knows_is_no_reason_to_wait(self):
        self.sources.replies["/k3s"] = Reply({"data": [{"name": "stable", "latest": "v1.37.4+k3s1"}]})
        row = self.newest("k3s", ours="v1.36.1+k3s1", name="k3s-io/k3s")
        self.assertEqual((row["newest"], row["behind since"]), ("v1.37.4+k3s1", "not known"))
        self.assertEqual(len(self.red), 1, self.text)


class Failures(Case):
    """A source that does not answer is told, and never taken for good news."""

    def lamps(self, *replies):
        self.sources.replies["/pypi/lamps/json"] = list(replies)
        self.home.crate("porch", 'upstream_repo = "example/lamps"\nupstream_release = "1.0.0"')
        self.look()
        return self.row("porch", "example/lamps")

    def test_the_third_answer_counts(self):
        row = self.lamps(Reply("busy", 503), Reply("<html>come back later</html>"), pypi(v3_0_1="2026-03-10"))
        self.assertEqual(row["newest"], "3.0.1")
        self.assertEqual(len(self.sources.asked), 3)

    def test_after_three_times_it_is_not_asked(self):
        row = self.lamps(Reply("no such thing", 404))
        self.assertEqual(row["newest"], "not asked")
        self.assertIn("404", row["how far behind"])
        self.assertEqual(len(self.sources.asked), 3)

    def test_answers_that_make_no_sense(self):
        for reply in (Reply("<html>welcome</html>"), Reply("[]"), Reply({"releases": 7}), Reply({"releases": {}}),
                      Reply(""), Reply({"releases": {"1.0.0": [{"yanked": False}]}}),
                      Reply('{"releases": {}}', Content_Length="900")):
            with self.subTest(reply=reply.body):
                self.assertEqual(self.lamps(reply)["newest"], "not asked")

    def test_a_source_that_is_slow(self):
        """It says nothing, or it never comes to an end."""
        self.versions.PATIENCE = 0.2
        for reply in ("silence", "drops"):
            with self.subTest(reply=reply):
                self.sources.asked.clear()
                row = self.lamps(reply)
                self.assertEqual(row["newest"], "not asked")
                self.assertIn("no answer", row["how far behind"])
                self.assertEqual(len(self.sources.asked), 3)

    def test_an_answer_that_is_cut_off(self):
        """What has come looks whole, and the newest release is not in it."""
        self.sources.replies["/crates.io/do/or/doors"] = Reply(
            index("doors", v1_0_0="2026-01-01").body, Content_Length="900")
        self.home.write("docs/upstream/newest.toml", '[releases]\n"example/doors" = { ask = "crates.io doors" }\n')
        self.home.crate("porch", 'upstream_repo = "example/doors 1.0.0"')
        self.look()
        self.assertEqual(self.row("porch", "example/doors")["newest"], "not asked")

    def test_nobody_is_there(self):
        with Sources() as gone:
            address = gone.address
        self.versions.ASK["pypi"] = address
        self.assertEqual(self.lamps(Reply(""))["newest"], "not asked")

    def test_more_than_a_quarter_that_was_not_asked_is_red(self):
        for silent, all_, red in ((1, 4, 0), (2, 8, 0), (2, 7, 1)):
            with self.subTest(silent=silent, all=all_):
                self.home.write("docs/upstream/newest.toml", "[releases]\n" + "\n".join(
                    f'"example/p{number}" = {{ ask = "pypi p{number}" }}' for number in range(all_)))
                for number in range(8):
                    self.home.crate(f"p{number}", 'upstream_repo = "none"' if number >= all_ else (
                        f'upstream_repo = "example/p{number}"\nupstream_release = "1.0.0"'))
                    self.sources.replies[f"/pypi/p{number}/json"] = (
                        Reply("busy", 503) if number < silent else pypi(v1_0_0="2026-01-01"))
                self.look()
                self.assertEqual(len(self.red), red, self.text)
                self.assertIn(f"{silent} of {all_} projects", self.text)


# ---- what is red ------------------------------------------------------------


class Days(Case):
    def setUp(self):
        super().setUp()
        self.home.crate("porch", 'upstream_repo = "example/lamps"\nupstream_release = "1.0.0"')
        self.sources.replies["/pypi/lamps/json"] = pypi(
            v1_0_0="2026-01-10", v1_1_0="2026-12-03", v1_1_1="2026-12-20", v1_2_0="2026-12-22")

    def test_a_newer_release_has_21_days(self):
        """The days begin with the first newer release: a project that has a new
        one each week would never be late otherwise."""
        self.look(TODAY)
        row = self.row("porch", "example/lamps")
        self.assertEqual((row["behind since"], row["how far behind"]),
                         ("2026-12-03", "2 releases, 21 days: late from 2026-12-25"))
        self.assertEqual(self.red, [])

    def test_after_that_it_is_red(self):
        self.look(TODAY + datetime.timedelta(days=1))
        self.assertEqual(self.row("porch", "example/lamps")["how far behind"], "2 releases, 22 days")
        self.assertEqual(len(self.red), 1)
        for word in ("example/lamps", "1.0.0", "1.2.0", "2026-12-03", "porch"):
            self.assertIn(word, self.red[0])

    def test_only_the_first_two_numbers_count(self):
        self.home.crate("porch", 'upstream_repo = "example/lamps"\nupstream_release = "1.2"')
        self.sources.replies["/pypi/lamps/json"] = pypi(v1_2_0="2026-01-10", v1_2_9="2026-02-10")
        self.look()
        self.assertEqual(self.row("porch", "example/lamps")["how far behind"], "corrections only")
        self.assertEqual(self.red, [])

    def test_of_a_project_before_0_1_the_third_number_counts(self):
        """Its first two numbers are zero for ever, and it would never be late."""
        self.home.crate("porch", 'upstream_repo = "example/lamps"\nupstream_release = "v0.0.36"')
        self.sources.replies["/pypi/lamps/json"] = pypi(v0_0_36="2026-05-01", v0_0_37="2026-08-01", v0_0_39="2026-12-13")
        self.look()
        self.assertEqual(self.row("porch", "example/lamps")["how far behind"], "2 releases, 145 days")
        self.assertEqual(len(self.red), 1)

    def test_a_release_that_begins_with_a_day(self):
        """The corrections of `20261028.4` are 20261028.5 and so on."""
        self.sources.replies["/pypi/lamps/json"] = pypi(v20261028_4="2026-10-28", v20261028_8="2026-11-04")
        self.home.crate("porch", 'upstream_repo = "example/lamps"\nupstream_release = "20261028.4"')
        self.look()
        self.assertEqual(self.row("porch", "example/lamps")["how far behind"], "corrections only")
        self.assertEqual(self.red, [])
        self.sources.replies["/pypi/lamps/json"] = pypi(
            v20261028_4="2026-10-28", v20261028_8="2026-11-04", v20261125_4="2026-12-02", v20261125_7="2026-12-18")
        self.look()
        self.assertEqual(self.row("porch", "example/lamps")["how far behind"], "1 release, 22 days")
        self.assertEqual(len(self.red), 1)

    def test_the_newest_release(self):
        self.home.crate("porch", 'upstream_repo = "example/lamps"\nupstream_release = "1.2.0"')
        self.look()
        row = self.row("porch", "example/lamps")
        self.assertEqual((row["behind since"], row["how far behind"]), ("-", "-"))

    def test_a_release_that_does_not_exist_yet(self):
        self.home.crate("porch", 'upstream_repo = "example/lamps"\nupstream_release = "2.1.0"')
        self.look()
        self.assertEqual(self.row("porch", "example/lamps")["how far behind"], "newer than the newest stable release")


class Exceptions(Case):
    def allow(self, more):
        self.home.crate("porch", 'upstream_repo = "example/lamps"\nupstream_release = "1.0.0"')
        self.home.crate("attic", 'upstream_repo = "example/lamps"\nupstream_release = "1.0.0"')
        self.home.write("docs/upstream/newest.toml", f'{LIST}\n[[exception]]\nupstream = "example/lamps"\n{more}\n')
        self.look()

    def test_it_counts_up_to_its_last_day(self):
        self.allow('reason = "Its new dimmers need a new bulb."\nuntil = 2026-12-24')
        self.assertEqual(self.red, [])
        self.assertIn("until 2026-12-24: Its new dimmers need a new bulb.",
                      self.row("porch", "example/lamps")["how far behind"])

    def test_after_that_day_it_does_not_count(self):
        self.allow('reason = "Its new dimmers need a new bulb."\nuntil = 2026-12-23')
        self.assertEqual(len(self.red), 1)
        self.assertIn("exception ended on 2026-12-23", self.row("porch", "example/lamps")["how far behind"])

    def test_it_can_be_for_one_crate(self):
        self.allow('crate = "cave-home-porch"\nreason = "Its new dimmers need a new bulb."\nuntil = 2027-01-31')
        self.assertEqual(len(self.red), 1)
        self.assertIn("attic", self.red[0])
        self.assertNotIn("porch", self.red[0])

    def test_it_needs_a_reason_and_an_end(self):
        for more in ('until = 2027-01-31', 'reason = "Because."', 'reason = " "\nuntil = 2027-01-31',
                     'reason = "Because."\nuntil = "soon"'):
            with self.subTest(more=more), self.assertRaises(self.versions.Unclear):
                self.allow(more)


class Editions(Case):
    """A specification has no releases that can be asked for: a person looks."""

    def doors(self, days):
        self.home.crate("porch", 'upstream_repo = "the documents about door phones"')
        self.look(datetime.date(2026, 12, 1) + datetime.timedelta(days=days))
        return self.row("porch", "Door phone specification")

    def test_somebody_has_looked(self):
        row = self.doors(90)
        self.assertEqual((row["ours"], row["newest"], row["how far behind"]),
                         ("2.1", "see https://example.org/door-phones", "somebody looked 90 days ago"))
        self.assertEqual(self.red, [])

    def test_somebody_has_looked_today(self):
        self.assertEqual(self.doors(0)["how far behind"], "somebody looked today")

    def test_nobody_has_looked_for_more_than_90_days(self):
        self.assertEqual(self.doors(91)["how far behind"], "nobody has looked for 91 days")
        self.assertEqual(len(self.red), 1)

    def test_a_day_that_has_not_come(self):
        with self.assertRaises(self.versions.Unclear):
            self.doors(-2)


class Program(Case):
    """Which crates the program uses is read from what depends on what."""

    def test_a_crate_that_the_program_uses_through_another(self):
        old = 'upstream_repo = "example/lamps"\nupstream_release = "1.0.0"'
        self.home.crate("attic", old, program=False)
        self.home.crate("cellar", old, program=False)
        self.home.crate("shed", old, program=False)
        self.home.crate("garden", old, program=False)
        self.home.crate("porch", 'upstream_repo = "none"', cargo=(
            '[dependencies]\ncave-home-attic = { path = "../cave-home-attic", optional = true }\n'
            '[target."cfg(unix)".dependencies]\ncellar = { package = "cave-home-cellar", path = "../cave-home-cellar" }\n'
            '[dev-dependencies]\ncave-home-shed = { path = "../cave-home-shed" }\n'))
        self.look()
        self.assertEqual({row["crate"].removeprefix("cave-home-"): row["program"] for row in self.rows},
                         {"attic": "yes", "cellar": "yes", "shed": "no", "garden": "no"})
        self.assertEqual(len(self.red), 1)
        self.assertNotIn("shed", self.red[0])
        self.assertNotIn("garden", self.red[0])

    def test_a_crate_that_the_program_does_not_use_is_only_shown(self):
        self.home.crate("shed", 'upstream_repo = "example/lamps"\nupstream_release = "1.0.0"', program=False)
        self.look()
        self.assertEqual(self.row("shed", "example/lamps")["how far behind"], "2 releases, 317 days")
        self.assertEqual(self.red, [])

    def test_a_dependency_that_the_workspace_names(self):
        self.home.write("Cargo.toml", '[workspace.dependencies]\ncave-home-attic = { path = "crates/cave-home-attic" }\n')
        self.home.crate("attic", 'upstream_repo = "example/lamps"\nupstream_release = "1.0.0"', program=False)
        self.home.crate("porch", 'upstream_repo = "none"', cargo='[dependencies]\ncave-home-attic.workspace = true\n')
        self.look()
        self.assertEqual(len(self.red), 1)


class PullRequests(Case):
    """What was old before is told. What a pull request makes older stops it."""

    def setUp(self):
        super().setUp()
        self.main = Repository(self.enterContext(tempfile.TemporaryDirectory()))
        for home in (self.main, self.home):
            home.crate("porch", 'upstream_repo = "example/lamps"\nupstream_release = "1.1.0"')

    def changes(self, says, crate="porch", more=""):
        self.home.crate(crate, says, program=False, more=more)
        self.look(before=self.main)
        return self.red

    def test_an_old_release_from_before(self):
        self.look()
        self.assertEqual(len(self.red), 1, "the daily run is red")
        self.look(before=self.main)
        self.assertEqual(self.red, [])
        self.assertEqual(self.row("porch", "example/lamps")["how far behind"], "1 release, 289 days")

    def test_a_step_forward_that_is_not_the_last_one(self):
        self.sources.replies["/pypi/lamps/json"] = pypi(
            v1_1_0="2026-02-10", v2_0_0="2026-02-20", v3_0_1="2026-03-10")
        self.assertEqual(self.changes('upstream_repo = "example/lamps"\nupstream_release = "2.0.0"'), [])

    def test_a_step_back(self):
        red = self.changes('upstream_repo = "example/lamps"\nupstream_release = "1.0.9"')
        self.assertEqual(len(red), 1)
        for word in ("cave-home-porch", "example/lamps", "1.0.9", "1.1.0"):
            self.assertIn(word, red[0])

    def test_a_release_that_is_taken_away(self):
        self.assertEqual(len(self.changes('upstream_repo = "example/lamps"')), 1)
        self.assertEqual(self.changes('upstream_repo = "none"'), [], "it does not follow the project any more")

    def test_an_edition_is_no_release_that_can_be_taken_away(self):
        for home, says in ((self.main, "Door phone specification v2 (public)"), (self.home, "Door phone specification")):
            home.crate("attic", f'upstream_repo = "{says}"')
        self.look(before=self.main)
        self.assertEqual(self.red, [])

    def test_a_release_that_was_missing_is_added(self):
        self.main.crate("porch", 'upstream_repo = "example/lamps"')
        self.assertEqual(self.changes('upstream_repo = "example/lamps"\nupstream_release = "1.0.0"'), [],
                         "it was old before, and now everybody can see it")

    def test_a_new_crate_that_starts_with_an_old_release(self):
        red = self.changes('upstream_repo = "example/heating"\nupstream_release = "4.0.0"', crate="cellar")
        self.assertEqual(len(red), 1)
        for word in ("cave-home-cellar", "example/heating", "4.0.0", "5.2.0"):
            self.assertIn(word, red[0])

    def test_a_new_crate_that_starts_with_the_newest_release(self):
        self.assertEqual(self.changes('upstream_repo = "example/heating"\nupstream_release = "5.2.0"', crate="cellar"), [])

    def test_a_crate_that_begins_to_follow_an_old_release(self):
        self.assertEqual(len(self.changes('upstream_repo = "example/lamps 1.1.0 + example/heating 4.0.0"')), 1)

    def test_a_manifest_that_can_be_read_again(self):
        """What it says was old before, nobody could see it."""
        self.main.crate("porch", 'upstream_repo = "none"\nupstream_repo = "none"')
        self.assertEqual(self.changes('upstream_repo = "example/lamps"\nupstream_release = "1.0.0"'), [])

    def test_a_project_that_nobody_would_ask_for(self):
        self.assertEqual(len(self.changes('upstream_repo = "example/doors 1.0.0"', crate="cellar")), 1)

    def test_a_manifest_that_can_no_longer_be_read(self):
        self.assertEqual(len(self.changes('upstream_repo = "none"\nupstream_repo = "none"')), 1)

    def test_a_source_that_does_not_answer_is_only_told(self):
        self.sources.replies["/pypi/lamps/json"] = Reply("busy", 503)
        self.look(before=self.main)
        self.assertEqual(self.red, [])
        self.assertIn("1 of 1", self.text)


class Libraries(Case):
    """The second table: what the Cargo.toml files ask for, and crates.io has."""

    def setUp(self):
        super().setUp()
        self.sources.replies["/crates.io/sp/ro/sprocket"] = index(
            "sprocket", v0_12_0="2026-01-01", v0_12_9="2026-12-01", v0_13_0="2026-05-01", v0_14_1="2026-06-01",
            v0_15_0="2026-07-01 yanked", **{"0.16.0-rc.1": "2026-08-01"})
        self.sources.replies["/crates.io/3/c/cog"] = index(
            "cog", v1_0_0="2026-01-01", v1_9_0="2026-02-01", v2_0_0="2026-12-03", v2_1_0="2026-12-20")

    def asks(self, cargo, crate="porch", program=True, home=None):
        (home or self.home).crate(crate, 'upstream_repo = "none"', program=program, cargo=cargo)

    def library(self, name, asked):
        found = [row for row in self.libraries if (row["library"], row["asked for"]) == (name, asked)]
        self.assertEqual(len(found), 1, f"{name} {asked}:\n{self.text}")
        return found[0]

    def test_before_1_0_the_second_number_is_a_step(self):
        """cargo takes 0.12.9 for `0.12` by itself, and no 0.13."""
        self.asks('[dependencies]\nsprocket = "0.12"\n')
        self.look()
        self.assertEqual(self.library("sprocket", "0.12"), {
            "library": "sprocket", "program": "yes", "asked for": "0.12", "newest": "0.14.1",
            "behind since": "2026-05-01", "how far behind": "2 releases, 237 days", "by": "porch"})
        self.assertEqual(len(self.red), 1)
        self.assertIn("sprocket 0.12", self.red[0])

    def test_from_1_0_on_the_first_number_is_a_step(self):
        self.asks('[dependencies]\ncog = "2.0"\n')
        self.look()
        self.assertEqual(self.libraries, [])
        self.assertIn("1 library is asked for in its newest version", self.text)
        self.asks('[dependencies]\ncog = "1"\n')
        self.look()
        self.assertEqual(self.library("cog", "1")["how far behind"], "1 release, 21 days: late from 2026-12-25")
        self.assertEqual(self.red, [])
        self.look(TODAY + datetime.timedelta(days=1))
        self.assertEqual(len(self.red), 1)

    def test_before_0_1_the_third_number_is_a_step(self):
        self.sources.replies["/crates.io/2/ax"] = index("ax", v0_0_3="2026-01-01", v0_0_4="2026-02-01")
        self.asks('[dependencies]\nax = "0.0.3"\n')
        self.look()
        self.assertEqual(self.library("ax", "0.0.3")["newest"], "0.0.4")

    def test_each_form_of_a_dependency(self):
        self.home.write("Cargo.toml", '[workspace.dependencies]\nsprocket = { version = "0.12" }\n')
        self.asks('[dependencies]\nsprocket = { workspace = true, features = ["teeth"] }\n', "attic")
        self.asks('[target."cfg(unix)".dependencies]\nsprocket = "=0.12.3"\n', "cellar")
        self.asks('[dev-dependencies]\nwheel = { package = "sprocket", version = "^0.12.1", optional = true }\n', "garden")
        self.asks('[build-dependencies]\nsprocket = { version = "~0.12" }\n', "shed")
        self.asks('[dev-dependencies]\nsprocket = "0.12"\n[dependencies]\nsprocket = "0.12"\n', "yard")
        self.asks('[dependencies]\ncave-home-shed = { path = "../cave-home-shed", version = "0.1" }\n', "porch")
        self.look()
        self.assertEqual(self.library("sprocket", "0.12, =0.12.3, ^0.12.1, ~0.12")["by"],
                         "attic, cellar, garden (tests), shed (build), yard")
        self.assertEqual(len(self.libraries), 1)

    def test_a_dependency_of_the_workspace_that_no_crate_takes(self):
        self.home.write("Cargo.toml", '[workspace.dependencies]\nsprocket = "0.12"\n')
        self.look()
        self.assertEqual(self.library("sprocket", "0.12")["by"], "the workspace")
        self.assertEqual(self.red, [])

    def test_a_version_that_cannot_be_read_is_shown(self):
        self.asks('[dependencies]\nsprocket = ">=0.12, <0.14"\n')
        self.look()
        self.assertEqual(self.library("sprocket", ">=0.12, &lt;0.14")["how far behind"], "cannot be read")

    def test_two_crates_that_ask_for_different_versions(self):
        self.asks('[dependencies]\nsprocket = "0.14"\n', "attic")
        self.asks('[dependencies]\nsprocket = "0.13.1"\n', "porch")
        self.look()
        self.assertEqual(self.library("sprocket", "0.13.1")["how far behind"], "1 release, 206 days; others ask for 0.14")
        self.assertEqual(self.library("sprocket", "0.14")["how far behind"], "others ask for 0.13.1")
        self.assertEqual(len(self.red), 1)

    def test_a_version_that_wants_a_newer_rust_is_not_taken(self):
        """Without a Cargo.lock cargo takes the newest version that the Rust of
        the workspace can build, and leaves the newer ones without a word."""
        self.home.write("Cargo.toml", '[workspace]\nresolver = "3"\n[workspace.package]\nrust-version = "1.85"\n')
        self.sources.replies["/crates.io/sp/ro/sprocket"] = index(
            "sprocket", v0_14_0="2026-01-01", v0_14_1="2026-02-01 1.85", v0_14_2="2026-03-01 1.88.0", v0_15_0="2026-12-20 1.90")
        self.asks('[dependencies]\nsprocket = "0.14"\ncog = "2"\n')
        self.look()
        self.assertEqual(self.library("sprocket", "0.14")["how far behind"],
                         "1 release, 4 days: late from 2027-01-11; cargo stays at 0.14.1, since 0.14.2 wants Rust 1.88.0")
        self.assertIn("1 library is asked for in its newest version", self.text)
        self.assertEqual(self.red, [])
        self.sources.replies["/crates.io/sp/ro/sprocket"] = index("sprocket", v0_14_0="2026-01-01 1.88", v0_14_1="2026-02-01 1.90")
        self.look()
        self.assertEqual(self.libraries, [], "when none of them can be built, cargo takes the newest one")

    def test_a_crate_that_the_program_does_not_use(self):
        self.asks('[dependencies]\nsprocket = "0.12"\n', "shed", program=False)
        self.look()
        self.assertEqual(self.library("sprocket", "0.12")["program"], "no")
        self.assertEqual(self.red, [])

    def test_an_exception(self):
        self.asks('[dependencies]\nsprocket = "0.12"\n')
        for until, red in (("2026-12-24", 0), ("2026-12-23", 1)):
            with self.subTest(until=until):
                self.home.write("docs/upstream/newest.toml", (
                    f'{LIST}\n[[exception]]\nlibrary = "sprocket"\nreason = "0.13 has no teeth."\nuntil = {until}\n'))
                self.look()
                self.assertEqual(len(self.red), red)
                self.assertIn(until, self.library("sprocket", "0.12")["how far behind"])

    def test_more_than_a_quarter_that_was_not_asked_is_red(self):
        names = ["ab", "abc", "abcd", "Abcde"]
        paths = ["2/ab", "3/a/abc", "ab/cd/abcd", "ab/cd/abcde"]
        for name, path in zip(names, paths, strict=True):
            self.sources.replies[f"/crates.io/{path}"] = index(name, v1_0_0="2026-01-01")
        self.asks("[dependencies]\n" + "".join(f'{name} = "1"\n' for name in names))
        self.look()
        self.assertEqual((self.red, self.libraries), ([], []))
        del self.sources.replies["/crates.io/2/ab"]
        self.look()
        self.assertEqual(self.red, [])
        self.assertIn("404", self.library("ab", "1")["how far behind"])
        del self.sources.replies["/crates.io/3/a/abc"]
        self.look()
        self.assertEqual(len(self.red), 1)
        self.assertIn("2 of 4", self.red[0])

    def test_what_most_crates_ask_for_comes_first(self):
        for crate in ("attic", "cellar", "garden", "porch", "shed", "well", "yard"):
            self.asks('[dependencies]\nsprocket = "0.13"\n', crate)
        self.sources.replies["/crates.io/ge/ar/gear"] = index("gear", v1_0_0="2024-01-01", v2_0_0="2024-06-01")
        self.asks('[dependencies]\ngear = "1"\nsprocket = "0.13"\n', "attic")
        self.look()
        self.assertEqual([row["library"] for row in self.libraries], ["sprocket", "gear"])
        self.assertEqual(self.libraries[0]["by"], "attic, cellar, garden, porch, shed and 2 more")
        self.assertEqual(len(self.red), 1, "all libraries together")

    def test_a_pull_request(self):
        """As with the projects: only what it makes older itself is red."""
        for what, main, change, red in (
            ("old before", 'sprocket = "0.12"', 'sprocket = "0.12"', 0),
            ("a step that is not the last one", 'sprocket = "0.12"', 'sprocket = "0.13"', 0),
            ("a step back", 'sprocket = "0.13"', 'sprocket = "0.12"', 1),
            ("a new library in an old version", "", 'sprocket = "0.12"', 1),
            ("a new library in its newest version", "", 'sprocket = "0.14"', 0),
        ):
            with self.subTest(what=what), tempfile.TemporaryDirectory() as folder:
                before = Repository(folder)
                self.asks(f"[dependencies]\n{main}\n", home=before)
                self.asks(f"[dependencies]\n{change}\n")
                self.look(before=before)
                self.assertEqual(len(self.red), red, self.text)

    def test_a_new_crate_in_a_pull_request(self):
        """It can take the version that the others have. It cannot bring an older
        one."""
        with tempfile.TemporaryDirectory() as folder:
            before = Repository(folder)
            for home in (before, self.home):
                self.asks('[dependencies]\nsprocket = "0.13"\n', home=home)
            self.asks('[dependencies]\nsprocket = "0.13"\n', "attic")
            self.look(before=before)
            self.assertEqual(self.red, [])
            self.asks('[dependencies]\nsprocket = "0.12"\n', "attic")
            self.look(before=before)
            self.assertEqual(len(self.red), 1)
            for word in ("cave-home-attic", "sprocket", "0.12"):
                self.assertIn(word, self.red[0])

            for home in (before, self.home):
                self.asks('[dependencies]\ncog = "2"\n', home=home)
            self.asks('[dependencies]\ncog = "1"\n', "attic")
            self.look(before=before)
            self.assertEqual(len(self.red), 1, "older than on main, though it is not late yet")


# ---- the table --------------------------------------------------------------


class Report(Case):
    def test_what_matters_is_first(self):
        self.home.crate("attic", 'upstream_repo = "example/heating"\nupstream_release = "5.2.0"')
        self.home.crate("cellar", 'upstream_repo = "example/lamps"')
        self.home.crate("garden", 'upstream_repo = "example/lamps"\nupstream_release = "1.0.0"', program=False)
        self.home.crate("porch", 'upstream_repo = "example/heating"\nupstream_release = "4.0.0"')
        self.home.crate("shed", 'upstream_repo = "example/lamps"\nupstream_release = "1.1.0"')
        self.look()
        self.assertEqual([row["crate"].removeprefix("cave-home-") for row in self.rows],
                         ["shed", "porch", "cellar", "attic", "garden"],
                         "late for longest, late, without a release, up to date, not in the program")

    def test_what_most_crates_follow_comes_first(self):
        old = 'upstream_repo = "example/heating"\nupstream_release = "4.0.0"'
        self.home.crate("attic", old)
        self.home.crate("porch", 'upstream_repo = "example/lamps"\nupstream_release = "1.1.0"')
        self.home.crate("shed", old)
        self.look()
        self.assertEqual([row["crate"].removeprefix("cave-home-") for row in self.rows], ["attic", "shed", "porch"])
        self.assertEqual([("heating" in reason, "(attic, shed)" in reason) for reason in self.red],
                         [(True, True), (False, False)])

    def test_who_names_no_release_is_told_whatever_the_source_says(self):
        self.home.crate("attic", 'upstream_repo = "example/heating"')
        self.home.crate("porch", 'upstream_repo = "example/lamps"')
        self.home.crate("shed", 'upstream_repo = "example/lamps"', program=False)
        self.sources.replies["/pypi/lamps/json"] = Reply("busy", 503)
        self.look()
        row = self.row("porch", "example/lamps")
        self.assertEqual((row["ours"], row["newest"]), ("names no release", "not asked"))
        self.assertIn("2 crates of the program name a project without its release: attic, porch.", self.text)
        self.home.crate("attic", 'upstream_repo = "none"')
        self.look()
        self.assertIn("1 crate of the program names a project without its release: porch.", self.text)

    def test_words_from_elsewhere_stay_in_their_cell(self):
        self.home.crate("porch", 'upstream_repo = "example/lamps"\nupstream_release = "a | b\\n::warning::c <b>"')
        self.look()
        self.assertEqual(self.row("porch", "example/lamps")["ours"], "cannot be read: a | b ::warning::c &lt;b>")
        self.assertFalse(any(line.startswith("::") for line in self.text.splitlines()))

    def test_the_command(self):
        """From the command line, isolated from the folder it is in, with the
        same text for the page of the run. Nothing is followed, so nothing is
        asked."""
        page = self.home.root / "page.md"
        page.write_text("What was there before.\n", encoding="utf-8")
        done = subprocess.run(
            [sys.executable, "-I", str(SCRIPT), "--root", str(self.home.root)],
            env={"PATH": os.environ["PATH"], "GITHUB_STEP_SUMMARY": str(page)},
            capture_output=True, text=True, timeout=60, check=False)
        self.assertEqual((done.returncode, done.stderr), (0, ""), done.stdout)
        self.assertIn("follow no other project", done.stdout)
        self.assertEqual(page.read_text(encoding="utf-8"), "What was there before.\n" + done.stdout)

    def test_a_folder_that_is_no_checkout(self):
        with self.assertRaises(self.versions.Unclear):
            self.versions.check(self.home.root, before=self.home.root / "docs", today=TODAY)

    def test_the_exit_code(self):
        self.home.crate("porch", 'upstream_repo = "example/doors 1.0.0"')
        with mock.patch.dict(os.environ), contextlib.redirect_stdout(io.StringIO()):
            os.environ.pop("GITHUB_STEP_SUMMARY", None)
            self.assertEqual(self.versions.main(["--root", str(self.home.root)]), 1)

    def test_a_list_that_is_unclear(self):
        for wrong in ('[releases]\n"example/lamps" = { ask = "somebody lamps" }',
                      '[releases]\n"example/lamps" = { also = ["lamps"] }',
                      '[releases]\n"example/lamps" = { ask = "github", also = ["Doors"] }\n'
                      '"example/doors" = { ask = "github", also = ["doors"] }',
                      '[editions]\n"Door phones" = { edition = "2", looked = 2026-12-01 }',
                      '[[exception]]\nupstream = "example/nobody"\nreason = "Because."\nuntil = 2027-01-01',
                      '[[exception]]\nreason = "Because."\nuntil = 2027-01-01',
                      '[release]\n', "releases = 7", "["):
            with self.subTest(wrong=wrong), self.assertRaises(self.versions.Unclear):
                self.home.write("docs/upstream/newest.toml", wrong)
                self.look()

    def test_the_list_of_this_repository(self):
        """It can be read. Whether it knows every project is for the script to say."""
        known = self.versions.Known(SCRIPT.parents[1] / "docs/upstream/newest.toml", datetime.date.today())
        self.assertIn("home-assistant/core", known.releases)
        self.assertIs(known.releases["home-assistant/frontend"][0], self.versions.github,
                      "on PyPI nothing marks the ones that belong to a beta of Home Assistant")


if __name__ == "__main__":
    unittest.main()
