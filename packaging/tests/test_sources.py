# SPDX-License-Identifier: Apache-2.0
"""What the list of other people's work has to say, and what is refused.

python3 -m unittest discover --start-directory packaging/tests
"""

import contextlib
import io
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import notices
import sources

ALLOWED = ["Apache-2.0", "MIT", "Unicode-3.0"]


class Licences(unittest.TestCase):
    def test_what_is_on_the_list_is_allowed(self):
        for licence in (
            "MIT",
            "MIT OR Apache-2.0",
            "MIT/Apache-2.0",
            "Apache-2.0 / MIT",
            "Apache-2.0 OR GPL-2.0-only",
            "MIT OR Apache-2.0 OR LGPL-2.1-or-later",
            "(MIT OR Apache-2.0) AND Unicode-3.0",
            "Apache-2.0 WITH LLVM-exception",
            "GPL-3.0-only OR (MIT AND Apache-2.0)",
        ):
            self.assertTrue(sources.is_allowed(licence, ALLOWED), licence)

    def test_everything_else_is_refused(self):
        for licence in (
            None,
            "",
            "GPL-3.0-only",
            "EPL-2.0",
            "MIT AND GPL-3.0-only",
            "MIT AND (GPL-3.0-only OR AGPL-3.0-only)",
            "GPL-2.0-only WITH Classpath-exception-2.0",
            "MIT OR",
            "MIT Apache-2.0",
            "(MIT",
            "mit-like",
        ):
            self.assertFalse(sources.is_allowed(licence, ALLOWED), licence)


class TheList(unittest.TestCase):
    """A small repository with one file of ours that has a table of another."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.entry = {
            "name": "lamps",
            "upstream": "https://example.com/lamps",
            "release": "1.2",
            "licence": "MIT",
            "copyright": "2020 A. Person",
            "text": "lamps.txt",
            "files": ["crates/light/src/table.rs"],
        }
        self.write("packaging/third-party/lamps.txt", "Copyright (c) 2020 A. Person\n\nPermission …")
        self.write("crates/light/src/table.rs", self.line() + "\nconst A: u8 = 1;\n")
        self.write("crates/light/src/lib.rs", "mod table;\n")

    def line(self):
        return "// " + sources.line_of(self.entry)

    def write(self, path, text):
        path = self.root / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def wrong(self):
        files = sorted(
            path.relative_to(self.root).as_posix()
            for path in (self.root / "crates").rglob("*")
            if path.is_file()
        )
        about = {"allowed": ALLOWED, "source": [self.entry]}
        return sources.mistakes(about, self.root, files)

    def assert_wrong(self, *words):
        wrong = self.wrong()
        self.assertEqual(len(wrong), 1, wrong)
        for word in words:
            self.assertIn(word, wrong[0])

    def test_a_list_that_is_right(self):
        self.assertEqual(self.wrong(), [])

    def test_a_field_is_missing(self):
        del self.entry["release"]
        self.assert_wrong("lamps", "release")

    def test_a_field_that_nobody_knows(self):
        self.entry["license"] = "MIT"
        self.assert_wrong("lamps", "license")

    def test_a_licence_that_is_not_allowed(self):
        self.entry["licence"] = "GPL-3.0-only"
        self.write("crates/light/src/table.rs", self.line())
        self.assert_wrong("lamps", "GPL-3.0-only")

    def test_the_text_of_the_licence_is_missing(self):
        (self.root / "packaging/third-party/lamps.txt").unlink()
        self.assert_wrong("lamps", "lamps.txt")

    def test_no_text_is_named_and_it_is_not_that_of_cave_home(self):
        del self.entry["text"]
        self.assert_wrong("lamps", "MIT")

    def test_that_of_cave_home_is_there_already(self):
        del self.entry["text"]
        self.entry["licence"] = "Apache-2.0"
        self.write("crates/light/src/table.rs", self.line())
        self.assertEqual(self.wrong(), [])

    def test_a_file_that_is_gone(self):
        self.entry["files"].append("crates/light/src/gone.rs")
        self.assert_wrong("lamps", "gone.rs")

    def test_a_file_without_the_line(self):
        self.write("crates/light/src/table.rs", "const A: u8 = 1;\n")
        self.assert_wrong("table.rs", self.line()[3:])

    def test_the_line_in_a_file_that_is_not_listed(self):
        self.write("crates/light/src/lib.rs", self.line() + "\nmod table;\n")
        self.assert_wrong("lib.rs", "lamps")

    def test_a_file_that_says_it_is_a_port_and_is_not_listed(self):
        for words in (
            "//! Hand-port of `pkg/light.go`.",
            "//! Port of `light.py`.",
            "//! Line-by-line port of a program.",
            "// Source: example/lamps@1.2 light.py",
            "//! Ported from `light.py`.",
            "//! A lamp — port of `pkg/light.go`.",
        ):
            self.write("crates/light/src/lib.rs", words + "\n")
            self.assert_wrong("lib.rs", "is on no list")

    def test_a_port_of_the_network_is_none(self):
        for words in ("The usual port of a lamp.", "This is not a line-by-line port of a program."):
            self.write("crates/light/src/lib.rs", f"//! {words}\n")
            self.assertEqual(self.wrong(), [], words)

    def test_a_file_that_has_no_room_for_the_line(self):
        self.write("crates/light/src/zones.txt", "a=b\n")
        self.entry["data"] = ["crates/light/src/zones.txt"]
        self.assertEqual(self.wrong(), [])

    def test_a_crate_that_was_written_after_reading(self):
        self.entry["read_for"] = ["light"]
        self.assertEqual(self.wrong(), [])
        self.entry["read_for"] = ["dark"]
        self.assert_wrong("lamps", "dark")

    def test_a_crate_that_names_a_file_of_a_source_and_is_not_listed(self):
        self.entry["cited_as"] = r"lamps/\w+\.py"
        self.write("crates/dark/src/lib.rs", "//! What is off (`lamps/off.py`).\n")
        self.assert_wrong("crates/dark/src/lib.rs", "lamps", "not listed for dark")
        self.entry["read_for"] = ["dark"]
        self.assertEqual(self.wrong(), [])

    def test_two_of_the_same_name(self):
        about = {"allowed": ALLOWED, "source": [self.entry, self.entry]}
        wrong = sources.mistakes(about, self.root, ["crates/light/src/table.rs"])
        self.assertEqual(len(wrong), 1, wrong)

    def test_what_goes_into_the_package(self):
        self.entry["read_for"] = ["switch"]
        about = {"allowed": ALLOWED, "source": [self.entry]}
        for crates, there in ((["light"], 1), (["switch", "x"], 1), (["x"], 0), ([], 0)):
            self.assertEqual(len(sources.within(about, crates)), there, crates)


class TheRealOne(unittest.TestCase):
    def test_the_package_has_the_notices(self):
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            notices.from_others({"cave-home-knx", "cave-home-calendar", "cave-home-matter"})
        printed = printed.getvalue()
        for words in (
            "xknx, https://github.com/XKNX/xknx",
            "crates/cave-home-knx/src/value/table.rs",
            "The above copyright notice and this permission notice shall be included",
            "UNICODE LICENSE V3",
            "The Matter SDK is an open source implementation",
        ):
            self.assertIn(words, printed)
        for words in ("aioesphomeapi", "cave-home-hue"):
            self.assertNotIn(words, printed)

    def test_it_is_right(self):
        self.assertEqual(sources.mistakes(sources.read(), sources.ROOT, sources.tracked()), [])


if __name__ == "__main__":
    unittest.main()
