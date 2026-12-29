# SPDX-License-Identifier: Apache-2.0
"""Tests of scripts/crate-reach.py.

    python3 -I scripts/tests/test_crate_reach.py
"""

import hashlib
import importlib.util
import pathlib
import sys
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parents[1] / "crate-reach.py"
SPEC = importlib.util.spec_from_file_location("crate_reach", SCRIPT)
crate_reach = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = crate_reach
SPEC.loader.exec_module(crate_reach)

REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]
TABLE_PATH = REPO_ROOT / "scripts" / "crate-reach.txt"
REASON = "nobody has decided yet (C8)"


class CrateReach(unittest.TestCase):
    def workspace(self) -> pathlib.Path:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = pathlib.Path(temporary.name)
        (root / "crates").mkdir()
        return root

    def add_crate(
        self,
        root: pathlib.Path,
        directory: str,
        package: str | None = None,
        toml: str = "",
    ) -> None:
        package = package or directory
        manifest = root / "crates" / directory / "Cargo.toml"
        manifest.parent.mkdir(parents=True)
        text = (
            '[package]\nname = "' + package + '"\n'
            'version = "0.0.0"\n'
            'edition = "2024"\n\n'
        )
        if toml.strip():
            text += toml.strip() + "\n"
        manifest.write_text(text, encoding="utf-8")

    def write_table(self, root: pathlib.Path, lines: list[str]) -> pathlib.Path:
        path = root / "scripts" / "crate-reach.txt"
        path.parent.mkdir(parents=True)
        path.write_text("\n".join(lines) + ("\n" if lines else ""), encoding="utf-8")
        return path

    def test_a_dependency_under_target_counts(self):
        root = self.workspace()
        self.add_crate(root, "start")
        self.add_crate(
            root,
            "start",
            toml="""
            [target.'cfg(unix)'.dependencies]
            targeted = { path = "../targeted" }
            """,
        )
        self.add_crate(root, "targeted")
        self.assertEqual(crate_reach.check(root), [])
        scan = crate_reach.scan_workspace(root)
        self.assertEqual(scan.reached, {"start", "targeted"})

    def test_optional_and_build_dependencies_count(self):
        root = self.workspace()
        self.add_crate(
            root,
            "start",
            toml="""
            [dependencies]
            optional-one = { path = "../optional-one", optional = true }

            [build-dependencies]
            built = { path = "../built" }
            """,
        )
        self.add_crate(root, "optional-one")
        self.add_crate(root, "built")
        self.assertEqual(crate_reach.check(root), [])
        scan = crate_reach.scan_workspace(root)
        self.assertEqual(scan.reached, {"start", "optional-one", "built"})

    def test_a_dependency_under_another_name_counts(self):
        root = self.workspace()
        self.add_crate(
            root,
            "start",
            toml="""
            [dependencies]
            holder = { package = "real-name", path = "../holder" }
            """,
        )
        self.add_crate(root, "holder", package="real-name")
        self.assertEqual(crate_reach.check(root), [])
        scan = crate_reach.scan_workspace(root)
        self.assertEqual(scan.reached, {"start", "real-name"})

    def test_a_dev_dependency_does_not_count(self):
        root = self.workspace()
        self.add_crate(
            root,
            "start",
            toml="""
            [dev-dependencies]
            dev-only = { path = "../dev-only" }

            [target.'cfg(unix)'.dev-dependencies]
            dev-only = { path = "../dev-only" }
            """,
        )
        self.add_crate(root, "dev-only")
        self.assertEqual(crate_reach.check(root), [])
        scan = crate_reach.scan_workspace(root)
        self.assertEqual(scan.reached, {"start"})

    def test_two_crates_that_need_each_other_do_not_hang(self):
        root = self.workspace()
        self.add_crate(
            root,
            "start",
            toml='[dependencies]\none = { path = "../one" }\n',
        )
        self.add_crate(
            root,
            "one",
            toml='[dependencies]\ntwo = { path = "../two" }\n',
        )
        self.add_crate(
            root,
            "two",
            toml='[dependencies]\none = { path = "../one" }\n',
        )
        scan = crate_reach.scan_workspace(root)
        self.assertEqual(scan.reached, {"start", "one", "two"})
        self.assertEqual(crate_reach.check(root), [])

    def test_a_crate_used_only_by_an_unreached_crate_is_not_reached(self):
        root = self.workspace()
        self.add_crate(root, "start")
        self.add_crate(
            root,
            "parent",
            toml='[dependencies]\nonly-used = { path = "../only-used" }\n',
        )
        self.add_crate(root, "only-used")
        table = self.write_table(
            root,
            [f"only-used: {REASON}", f"parent: {REASON}"],
        )
        scan = crate_reach.scan_workspace(root)
        self.assertEqual(scan.reached, {"start"})
        self.assertEqual(scan.users["only-used"], {"parent"})
        self.assertEqual(crate_reach.table_errors(scan, table), [])

    def test_a_table_line_without_a_reason_is_red(self):
        root = self.workspace()
        self.add_crate(root, "start")
        self.add_crate(root, "lost")
        table = self.write_table(root, ["lost:"])
        errors = crate_reach.check(root, table)
        self.assertEqual(len(errors), 1)
        self.assertIn("reason", errors[0])
        self.assertIn("lost", errors[0])

    def test_a_table_line_for_a_reached_crate_is_red(self):
        root = self.workspace()
        self.add_crate(root, "start")
        table = self.write_table(root, [f"start: {REASON}"])
        errors = crate_reach.check(root, table)
        self.assertEqual(len(errors), 1)
        self.assertIn("reached", errors[0])
        self.assertIn("start", errors[0])

    def test_a_new_crate_nowhere_in_the_table_is_red(self):
        root = self.workspace()
        self.add_crate(root, "start")
        self.add_crate(root, "new-crate")
        table = self.write_table(root, [])
        errors = crate_reach.check(root, table)
        self.assertEqual(len(errors), 1)
        self.assertIn("missing", errors[0])
        self.assertIn("new-crate", errors[0])

    def test_a_table_line_for_a_crate_that_does_not_exist_is_red(self):
        root = self.workspace()
        self.add_crate(root, "start")
        table = self.write_table(root, [f"ghost: {REASON}"])
        errors = crate_reach.check(root, table)
        self.assertEqual(len(errors), 1)
        self.assertIn("unknown", errors[0])
        self.assertIn("ghost", errors[0])

    def test_a_table_line_that_stands_twice_is_red(self):
        root = self.workspace()
        self.add_crate(root, "start")
        self.add_crate(root, "lost")
        table = self.write_table(root, [f"lost: {REASON}", f"lost: {REASON}"])
        errors = crate_reach.check(root, table)
        self.assertEqual(len(errors), 1)
        self.assertIn("duplicate", errors[0])
        self.assertIn("lost", errors[0])

    def test_an_unreadable_cargo_toml_is_red_and_names_the_file(self):
        root = self.workspace()
        self.add_crate(root, "start")
        manifest = root / "crates" / "bad" / "Cargo.toml"
        manifest.parent.mkdir(parents=True)
        manifest.write_text('[package]\nname = [\n', encoding="utf-8")
        errors = crate_reach.check(root)
        self.assertTrue(
            any("crates/bad/Cargo.toml" in error for error in errors),
            errors,
        )

    def test_table_prints_rust_users_and_reason(self):
        root = self.workspace()
        self.add_crate(root, "start")
        self.add_crate(
            root,
            "parent",
            toml='[dependencies]\nshown = { path = "../shown" }\n',
        )
        self.add_crate(root, "shown")
        source = root / "crates" / "shown" / "src" / "lib.rs"
        source.parent.mkdir(parents=True)
        source.write_text("pub fn shown() {}\n", encoding="utf-8")
        table = self.write_table(
            root,
            [f"parent: parent reason", f"shown: shown reason"],
        )
        scan = crate_reach.scan_workspace(root)
        output = crate_reach.format_table(scan, table)
        self.assertIn("== shown ==", output)
        self.assertIn("Rust under src:", output)
        self.assertIn("pub fn shown() {}", output)
        self.assertIn("Used by:\n- parent", output)
        self.assertIn("Reason:\nshown reason", output)

    def test_base_has_ninety_crates_and_the_expected_hash(self):
        scan = crate_reach.scan_workspace(REPO_ROOT)
        self.assertEqual(scan.errors, [])
        self.assertEqual(len(scan.crates), 90)
        self.assertEqual(len(scan.reached), 56)
        self.assertEqual(len(scan.unreached), 34)

        names = "\n".join(sorted(scan.unreached)) + "\n"
        digest = hashlib.sha256(names.encode("utf-8")).hexdigest()
        self.assertEqual(
            digest,
            "4e36ee45db3fb4626fec0b0d2dfc42a9586547c422968ab731e621978d815706",
        )

        reasons, errors = crate_reach.read_table(TABLE_PATH)
        self.assertEqual(errors, [])
        self.assertEqual(set(reasons), scan.unreached)
        self.assertEqual(set(reasons.values()), {REASON})
        self.assertEqual(crate_reach.check(REPO_ROOT), [])


if __name__ == "__main__":
    unittest.main()
