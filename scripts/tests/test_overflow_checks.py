#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Overflow-checks decisions in a small repository."""

import importlib.util
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "overflow-checks.py"
spec = importlib.util.spec_from_file_location("overflow_checks", SCRIPT)
overflow = importlib.util.module_from_spec(spec)
spec.loader.exec_module(overflow)


class OverflowChecks(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.environment = {}
        self.write("Cargo.toml", "[profile.release]\noverflow-checks = true\n")

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return path

    def red(self, sentence):
        with self.assertRaises(SystemExit) as caught:
            overflow.check(self.root, self.environment)
        self.assertEqual(str(caught.exception), sentence)

    def test_a_green_repository(self):
        self.write("crates/one/Cargo.toml", "[profile.release]\noverflow-checks = true\n")
        self.write(".cargo/config.toml", '[build]\nrustflags = ["-C", "overflow-checks=yes"]\n')
        self.environment["CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS"] = "true"
        overflow.check(self.root, self.environment)

    def test_the_release_profile_must_switch_checks_on(self):
        self.write("Cargo.toml", "[profile.release]\noverflow-checks = false\n")
        self.red("Cargo.toml does not set overflow-checks = true for the release")

    def test_overflow_checks_off_for_everything(self):
        path = self.write(
            ".cargo/config.toml", "[profile.dev]\noverflow-checks = false\n"
        )
        self.red(f"{path} switches overflow-checks off")

    def test_overflow_checks_off_for_one_package(self):
        path = self.write(
            "crates/one/Cargo.toml", "[profile.release]\noverflow-checks = false\n"
        )
        self.red(f"{path} switches overflow-checks off")

    def test_overflow_checks_off_for_build_override(self):
        path = self.write(
            "Cargo.toml",
            "[profile.release]\noverflow-checks = true\n"
            "[profile.release.build-override]\noverflow-checks = false\n",
        )
        self.red(f"{path} switches overflow-checks off")

    def test_rustflags_switch_overflow_checks_off(self):
        self.environment["RUSTFLAGS"] = "-C overflow-checks = OFF"
        self.red("RUSTFLAGS switches overflow-checks off")

    def test_encoded_rustflags_switch_overflow_checks_off(self):
        self.environment["CARGO_ENCODED_RUSTFLAGS"] = "-C\x1foverflow-checks=false"
        self.red("CARGO_ENCODED_RUSTFLAGS switches overflow-checks off")

    def test_the_environment_switches_overflow_checks_off(self):
        for value in ("false", "0", "OFF", "no"):
            with self.subTest(value=value):
                self.environment["CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS"] = value
                self.red("the environment switches overflow-checks off")

    def test_the_settings_of_cargo_switch_overflow_checks_off(self):
        path = self.write(
            ".cargo/config", '[build]\nrustflags = ["-C", "overflow-checks=no"]\n'
        )
        self.red(f"{path} switches overflow-checks off")


if __name__ == "__main__":
    unittest.main()
