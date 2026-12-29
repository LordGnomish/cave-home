# SPDX-License-Identifier: Apache-2.0
"""A day without an image of Debian, and the check of an old archive.

python3 -m unittest discover --start-directory packaging/tests
"""

import os
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
NAME = "debian-14-genericcloud-amd64-daily.qcow2"
AWAY = "exit 22"
OTHERS = "echo 'abc  other.qcow2'"
CHANGED = f'case "$*" in *SHA512SUMS) echo "abc  {NAME}" ;; *) : > "$(dirname "$0")/image" ;; esac'


class Trial(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def test_a_day_without_an_image_is_no_fault_of_a_change(self):
        for curl in (AWAY, OTHERS, CHANGED):
            for name, does in (("curl", curl), ("dpkg-deb", "echo amd64"), ("dpkg", "echo amd64"),
                               ("cargo-nextest", "")):
                (self.folder / name).write_text(f"#!/bin/sh\n{does}\n")
                (self.folder / name).chmod(0o755)
            path = f"{self.folder}:{os.environ['PATH']}"
            for script, files in (("machine.sh", 2), ("tests.sh", 1)):
                ran = subprocess.run(
                    [ROOT / "packaging/trial" / script, *["/dev/null"] * files],
                    env=os.environ | {"PATH": path}, capture_output=True, text=True, check=False)
                self.assertEqual(ran.returncode, 75, script + curl + ran.stderr)
                self.assertIn("NOT TRIED: ", ran.stderr)

    def test_an_archive_without_the_home_is_noticed(self):
        page = (ROOT / "docs/backup.md").read_text(encoding="utf-8")
        check = page.split("## A copy from before these")[1].split("```sh\n")[1].split("```")[0]
        home = self.folder / "home"
        home.mkdir()
        (home / "device-sign-in.txt").touch()
        (self.folder / "link").symlink_to("home")
        for name, is_right in (("home", True), ("link", False)):
            with tarfile.open(self.folder / "cave-home-backup.tar.gz", "w:gz") as archive:
                archive.add(self.folder / name, "cave-home")
            ran = subprocess.run(["bash", "-ec", check], env=os.environ | {"HOME": str(self.folder)},
                                 capture_output=True, check=False)
            self.assertEqual(ran.returncode == 0, is_right, name)


if __name__ == "__main__":
    unittest.main()
