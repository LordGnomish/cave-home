#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""What `promises.py` finds, and that nothing goes without a word."""

import pathlib
import subprocess
import sys
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent / "promises.py"
RULES = """\
-- A row : not a name.
from std.List use List
abbrev pub codes_at : ℕ → Row
pub record Row : Type 0 where
    codes : ℕ
"""
SENTENCES = """\
never_more : (row : Row) →
    row.codes ≤ 5
never_more row = grind
goes_on {A : Type 0} (rest : List A) : rest ≡ rest
"""
PROGRAM = """\
impl Row {
    // fn no_name() is one of nobody.
    #[must_use]
    #[total]
    pub const fn new() -> Self
        ensures { result ≡ 0 }
    {
        Self
    }

    #[total]
    fn next(&mut self) -> bool
        ensures answer { result ≡ true }
        ensures state { self.new ≡ 1 }
    {
        true
    }
}

impl<T> core::convert::From<T> for Row {
    #[total]
    fn from(_: T) -> Self { Self }
}

fn plain() {}
"""
LIST = """\
# What is promised here, by name. Written by tools/rattle/promises.py.

specs/Row.antt
    codes_at
    Row

proofs/Row.antt
    never_more
    goes_on

src/row.rt
    Row::new: total, ensures
    Row::next: total, ensures answer, ensures state
    Row::core::convert::From::from: total
    plain: nothing
"""


class Promises(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.crate = pathlib.Path(folder.name)
        for name, text in (("specs/Row.antt", RULES), ("proofs/Row.antt", SENTENCES), ("src/row.rt", PROGRAM)):
            (self.crate / name).parent.mkdir()
            (self.crate / name).write_text(text, encoding="utf-8")

    def run_it(self, *arguments):
        return subprocess.run([sys.executable, SCRIPT, *arguments, self.crate], capture_output=True, text=True, check=False)

    def test_the_list_has_each_name_and_what_each_function_promises(self):
        self.assertEqual(self.run_it("--check").returncode, 1)
        self.assertEqual(self.run_it().returncode, 0)
        self.assertEqual((self.crate / "promises.txt").read_text(encoding="utf-8"), LIST)
        self.assertEqual(self.run_it("--check").returncode, 0)

    def test_nothing_goes_or_comes_without_a_word(self):
        self.run_it()
        for name, before, after, said in (
            ("proofs/Row.antt", "never_more : (row : Row) →\n    row.codes ≤ 5\nnever_more row = grind\n", "", "-    never_more"),
            ("proofs/Row.antt", "never_more : (row", "once_more : (row", "+    once_more"),
            ("src/row.rt", "        ensures state { self.new ≡ 1 }\n", "", "-    Row::next: total, ensures answer, ensures state"),
            ("src/row.rt", "    #[total]\n    fn next", "    fn next", "+    Row::next: ensures answer, ensures state"),
            ("specs/Row.antt", "abbrev pub codes_at : ℕ → Row\n", "", "-    codes_at"),
        ):
            with self.subTest(said):
                text = (self.crate / name).read_text(encoding="utf-8")
                self.assertIn(before, text)
                (self.crate / name).write_text(text.replace(before, after), encoding="utf-8")
                changed = self.run_it("--check")
                (self.crate / name).write_text(text, encoding="utf-8")
                self.assertEqual(changed.returncode, 1)
                self.assertIn(said, changed.stderr)

    def test_a_folder_that_is_none_is_a_mistake(self):
        self.crate = self.crate / "src"
        self.assertEqual(self.run_it("--check").returncode, 2)


if __name__ == "__main__":
    unittest.main()
