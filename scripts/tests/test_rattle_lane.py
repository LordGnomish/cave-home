#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""What has to make the Rattle lane red. Needs neither Rattle nor Bazel nor a network."""

import hashlib
import importlib.util
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "rattle-lane.py"
spec = importlib.util.spec_from_file_location("rattle_lane", SCRIPT)
lane = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lane)

TWO = ["a::tests::one", "a::tests::two"]
GREEN = "noise\nok      a::tests::one\nok      a::tests::two\n2 passed, 0 failed\n"


class Results(unittest.TestCase):
    def test_all_tests_ran(self):
        self.assertEqual(lane.compare("a", TWO, GREEN), 2)

    def test_what_is_red(self):
        for why, log in {
            "it never ran": None,
            "nothing in it": "",
            "it ended early": "ok      a::tests::one\n",
            "one got lost": "ok      a::tests::one\n1 passed, 0 failed\n",
            "one too many": GREEN.replace("2 passed", "3 passed").replace("noise", "ok      a::tests::three"),
            "one has another name, and the number is the same": GREEN.replace("two", "three"),
            "one ran twice, and the number is the same": GREEN.replace("two", "one"),
            "the names do not fit the number": GREEN.replace("2 passed", "3 passed"),
            "one failed": GREEN.replace("ok      a::tests::two", "FAILED  a::tests::two: panicked").replace("2 passed, 0", "1 passed, 1"),
            "one failed, and the number does not say it": GREEN.replace("ok      a::tests::two", "FAILED  a::tests::two: panicked"),
            "two results": GREEN + "2 passed, 0 failed\n",
        }.items():
            with self.subTest(why), self.assertRaises(lane.LaneError):
                lane.compare("a", TWO, log)

    def test_the_names_that_stable_rust_lists(self):
        listed = "tests::two: test\ntests::one: test\n\n2 tests, 0 benchmarks\n"
        self.assertEqual(lane.names_in("a", listed), TWO)
        for text in ("", "tests::one: test\n\n2 tests, 0 benchmarks\n", "tests::one: test\n"):
            with self.subTest(text=text), self.assertRaises(lane.LaneError):
                lane.names_in("a", text)

    def test_the_names_of_the_repository(self):
        lane.same_tests(TWO, list(reversed(TWO)))
        with self.assertRaisesRegex(lane.LaneError, "a::tests::two is gone"):
            lane.same_tests(TWO, TWO[:1])
        with self.assertRaisesRegex(lane.LaneError, "a::tests::new is new"):
            lane.same_tests(TWO, [*TWO, "a::tests::new"])
        with self.assertRaisesRegex(lane.LaneError, "two is gone[^$]*three is new"):
            lane.same_tests(TWO, ["a::tests::one", "a::tests::three"])

    def test_the_list_of_the_repository_itself(self):
        self.assertEqual(lane.read_tests("# why\na::tests::one\na::tests::two\n"), TWO)
        for why, text in {
            "a name stands there twice": "a::tests::one\na::tests::one\na::tests::two\n",
            "not in order, so a second one is not seen": "a::tests::two\na::tests::one\n",
            "empty": "# why\n",
        }.items():
            with self.subTest(why), self.assertRaises(lane.LaneError):
                lane.read_tests(text)


class List(unittest.TestCase):
    def test_comments_and_empty_lines(self):
        self.assertEqual(lane.read_list("# why\n\na\nb\nnot c: needs serde\n"), (["a", "b"], ["c"]))

    def test_empty_and_twice(self):
        for text in ("", "# only a comment\n", "a\na\n", "a\nnot a: it is there already\n", "a\nnot b\n", "a\nnot b:\n"):
            with self.subTest(text=text), self.assertRaises(lane.LaneError):
                lane.read_list(text)

    def test_every_crate_has_a_place(self):
        lane.every_crate(["a"], ["b"], ["b", "a"])
        with self.assertRaisesRegex(lane.LaneError, "c stands nowhere"):
            lane.every_crate(["a"], ["b"], ["a", "b", "c"])
        with self.assertRaisesRegex(lane.LaneError, "b is not in the repository"):
            lane.every_crate(["a"], ["b"], ["a"])

    def test_what_a_crate_needs(self):
        manifest = {"dependencies": {"x": "1", "y": {"version": "1", "optional": True}, "z": {"path": "../z"}}}
        self.assertEqual(lane.needed(manifest), ["x", "z"])
        self.assertEqual(lane.needed({}), [])

    def test_what_a_crate_needs_only_on_linux(self):
        manifest = {"dependencies": {"x": "1"}, "target": {'cfg(target_os = "linux")': {"dependencies": {"nix": "1", "x": "1"}}}}
        self.assertEqual(lane.needed(manifest), ["x", "nix"])

    def test_order(self):
        self.assertEqual(lane.in_order(["a", "b"], {"a": ["b"], "b": []}), ["b", "a"])

    def test_a_crate_from_outside_the_list(self):
        with self.assertRaisesRegex(lane.LaneError, "a needs serde"):
            lane.in_order(["a"], {"a": ["serde"]})

    def test_a_ring(self):
        with self.assertRaises(lane.LaneError):
            lane.in_order(["a", "b"], {"a": ["b"], "b": ["a"]})


class Pins(unittest.TestCase):
    """The tools are the pinned ones, or nothing is compiled."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.checkout = Path(folder.name, "checkout")
        self.rattle = self.checkout / "rattle"
        (self.rattle / "build").mkdir(parents=True)
        (self.rattle / "library").mkdir()
        (self.rattle / "library/lib.rt").write_text("the library\n")
        (self.checkout / ".gitignore").write_text("build/\n")
        self.git("init", "-q")
        self.git("add", ".")
        self.git("-c", "user.name=a", "-c", "user.email=a@example.com", "commit", "-qm", "a")
        (self.rattle / "build/rattle").write_bytes(b"the compiler")
        self.bazel = Path(folder.name, "bazel")
        self.bazel.write_bytes(b"bazel")
        self.rust = Path(folder.name, "rust")
        for name, text in {"bin/rustc": b"starts it", "lib/librustc_driver-1.so": b"is it", f"lib/rustlib/{lane.TARGET}/lib/libstd-1.rlib": b"std"}.items():
            (self.rust / name).parent.mkdir(parents=True, exist_ok=True)
            (self.rust / name).write_bytes(text)
        self.rustc = self.rust / "bin/rustc"
        self.pins = {
            "rattle": self.git("rev-parse", "HEAD").strip(),
            "compiler": hashlib.sha256(b"the compiler").hexdigest(),
            "bazel": hashlib.sha256(b"bazel").hexdigest(),
        }

    def check(self):
        lane.check_pins(self.pins, self.rattle, self.bazel)

    def git(self, *words):
        return subprocess.run(["git", "-C", self.checkout, *words], check=True, capture_output=True, text=True).stdout

    def refused(self, why):
        return self.assertRaisesRegex(lane.LaneError, why)

    def test_the_pinned_ones(self):
        self.check()

    def test_another_compiler(self):
        (self.rattle / "build/rattle").write_bytes(b"another compiler")
        with self.refused("the compiler is not the pinned one"):
            self.check()

    def test_no_compiler(self):
        (self.rattle / "build/rattle").unlink()
        with self.refused("the compiler is not there"):
            self.check()

    def test_another_bazel(self):
        self.bazel.write_bytes(b"another bazel")
        with self.refused("Bazel is not the pinned one"):
            self.check()

    def test_another_commit(self):
        self.git("-c", "user.name=a", "-c", "user.email=a@example.com", "commit", "-qm", "b", "--allow-empty")
        with self.refused("Rattle is not at the pinned commit"):
            self.check()

    def test_a_library_that_somebody_changed(self):
        (self.rattle / "library/lib.rt").write_text("another library\n")
        with self.refused("Rattle was changed"):
            self.check()

    def test_a_file_that_somebody_added(self):
        (self.rattle / "library/new.rt").write_text("one more\n")
        with self.refused("Rattle was changed"):
            self.check()

    def test_a_pin_that_is_missing(self):
        for name in self.pins:
            with self.subTest(name), self.refused(f"no pin for {name}"):
                lane.check_pins({**self.pins, name: ""}, self.rattle, self.bazel)

    def test_every_part_of_rust_counts(self):
        """Stable Rust is not pinned here (rule 6 of the charter). Its digest ties the result to the release."""
        before = lane.sha256_of_rust(self.rustc)
        self.assertEqual(before, lane.sha256_of_rust(self.rustc))
        for name in ("bin/rustc", "lib/librustc_driver-1.so", f"lib/rustlib/{lane.TARGET}/lib/libstd-1.rlib", "lib/one_more.so"):
            part = self.rust / name
            text = part.read_bytes() if part.exists() else None
            part.write_bytes((text or b"") + b"x")
            with self.subTest(name):
                self.assertNotEqual(before, lane.sha256_of_rust(self.rustc))
            part.write_bytes(text) if text else part.unlink()

    def test_a_program_that_only_calls_rust(self):
        """rustup puts such a one into the path. It says nothing about what it starts."""
        proxy = self.rust.parent / "elsewhere/bin/rustc"
        proxy.parent.mkdir(parents=True)
        proxy.write_bytes(b"starts it")
        with self.refused("only starts another Rust"):
            lane.sha256_of_rust(proxy)


class Commit(unittest.TestCase):
    """A green result belongs to a commit, with the lists that stand in it."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        (self.folder / "a").write_text("a\n")
        self.git("init", "-q")
        self.git("add", ".")
        self.git("-c", "user.name=a", "-c", "user.email=a@example.com", "commit", "-qm", "a")

    def git(self, *words):
        return subprocess.run(["git", "-C", self.folder, *words], check=True, capture_output=True, text=True).stdout.strip()

    def test_the_commit(self):
        self.assertEqual(lane.commit_of(self.folder), self.git("rev-parse", "HEAD"))

    def test_what_stands_in_no_commit(self):
        (self.folder / "b").write_text("new\n")
        with self.assertRaisesRegex(lane.LaneError, "in no commit"):
            lane.commit_of(self.folder)
        (self.folder / "b").unlink()
        (self.folder / "a").write_text("changed\n")
        with self.assertRaisesRegex(lane.LaneError, "in no commit"):
            lane.commit_of(self.folder)

    def test_writing_the_list_is_never_green(self):
        with self.assertRaisesRegex(lane.LaneError, "(?s)a::tests::two is gone.*a::tests::new is new.*nothing was checked"):
            lane.write_tests(self.folder / "list", TWO, ["a::tests::new", "a::tests::one"])
        self.assertEqual(lane.read_tests((self.folder / "list").read_text()), ["a::tests::new", "a::tests::one"])


class Repository(unittest.TestCase):
    """What stands in the repository itself. Runs only where the crates are."""

    def setUp(self):
        if not (lane.REPOSITORY / "crates").is_dir():
            self.skipTest("the crates are in cave-home")
        self.folder = lane.REPOSITORY / "scripts"
        self.names, self.others = lane.read_list((self.folder / "rattle-lane.txt").read_text())

    def test_every_crate_has_a_place(self):
        lane.every_crate(self.names, self.others, [path.parent.name for path in lane.REPOSITORY.glob("crates/*/Cargo.toml")])

    def test_every_test_belongs_to_a_crate_of_the_list(self):
        tests = lane.read_tests((self.folder / "rattle-lane.tests").read_text())
        self.assertLessEqual({name.split("::")[0] for name in tests}, {lane.ident(name) for name in self.names})


class BuildFiles(unittest.TestCase):
    def test_no_proof_is_claimed(self):
        text = lane.build_file("cave-a", ["cave-b"], "2024", True)
        self.assertEqual(text.count("proved = False"), 2)
        self.assertIn('"//cave-b:cave_b"', text)

    def test_a_crate_without_tests_is_still_compiled(self):
        text = lane.build_file("cave-a", [], "2024", False)
        self.assertIn("rattle_library(", text)
        self.assertNotIn("rattle_test(name", text)

    def test_the_settings_of_the_machine_do_not_count(self):
        words = lane.bazel_words(Path("/b"), Path("/work"), 2)
        for word in ("--nohome_rc", "--nosystem_rc", "--lockfile_mode=error", "--nocache_test_results"):
            self.assertIn(word, words)


if __name__ == "__main__":
    unittest.main()
