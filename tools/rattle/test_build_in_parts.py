# SPDX-License-Identifier: Apache-2.0
"""What build-in-parts.sh does when its time is over, and in the next part."""

import pathlib
import subprocess
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).with_name("build-in-parts.sh")

# Every step of upstream writes its name down. The slow one waits on its first
# run, after it has kept a piece of its work.
STEPS = """
image=build/cargo/x86_64-unknown-linux-musl/release/image
say() { echo "$*" >> build/log; }
build_antt() { mkdir -p build/cargo/release build/cargo/junk; say antt
  echo antt > build/cargo/release/antt; echo big > build/cargo/junk/object; }
generate_sources() { say sources; }
compile_with_antt() { say "first $(cat "$1.work" 2>/dev/null || echo new)"
  [ -e "$1.work" ] || { echo half > "$1.work"; sleep 600; }; echo 1 > "$1"; }
compile_with_prover() { say "whole by $1"; }
build_image() { say image; mkdir -p "$(dirname "$image")"; echo image > "$image"; }
optimize() { say "optimize by $1 for $2 ${3:-}"; }
link() { say "link $2"; cat "$image" > /dev/null; echo "${COMPILER:-same}" > "$2/$3"; }
"""


class InParts(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.home = pathlib.Path(temporary.name)

    def checkout(self, name):
        rattle = self.home / name / "rattle"
        (rattle / "bootstrap/mounts").mkdir(parents=True)
        (rattle / "build").mkdir()
        (rattle / "bootstrap/steps.sh").write_text(STEPS)
        generate = rattle / "bootstrap/mounts/generate.sh"
        generate.write_text("#!/bin/sh\n")
        generate.chmod(0o755)
        return rattle

    def script(self, *arguments):
        done = subprocess.run(
            [SCRIPT, *map(str, arguments)], capture_output=True, text=True
        )
        return done.returncode, done.stdout + done.stderr

    def test_a_later_part_goes_on_and_repeats_nothing(self):
        one = self.checkout("one")
        code, said = self.script("run", one.parent, "0.03")
        self.assertEqual(code, 75, said)
        self.assertEqual(
            (one / "build/log").read_text().splitlines(), ["antt", "sources", "first new"]
        )
        archive = self.home / "state.tar.gz"
        self.assertEqual(self.script("save", one.parent, archive)[0], 0)

        # The next part is on another computer.
        two = self.checkout("two")
        self.assertEqual(self.script("restore", two.parent, archive)[0], 0)
        self.assertFalse((two / "build/cargo/junk").exists())
        code, said = self.script("run", two.parent, "1")
        self.assertEqual(code, 0, said)
        log = (two / "build/log").read_text().splitlines()
        self.assertEqual(log.count("antt"), 1)
        self.assertEqual(log[3], "first half")
        self.assertEqual(log[-2], "optimize by build/stage4/rattle for build/stage5 -O3")
        self.assertTrue((two / "build/rattle").is_file())

        # And one after the end has nothing to do.
        self.assertEqual(self.script("run", two.parent, "1")[0], 0)
        self.assertEqual((two / "build/log").read_text().splitlines(), log)

    def test_a_step_that_fails_is_no_part_that_is_over(self):
        one = self.checkout("one")
        steps = one / "bootstrap/steps.sh"
        steps.write_text(STEPS + "\nbuild_antt() { return 3; }\n")
        self.assertEqual(self.script("run", one.parent, "1")[0], 3)
        self.assertFalse((one / "build/done/antt").exists())

    def test_a_step_that_fails_like_the_end_of_the_time_is_none(self):
        for status in (75, 124, 137):
            one = self.checkout(f"one-{status}")
            steps = one / "bootstrap/steps.sh"
            steps.write_text(STEPS + f"\nbuild_antt() {{ return {status}; }}\n")
            code, said = self.script("run", one.parent, "1")
            self.assertEqual(code, 1, said)
            self.assertNotIn("over", said)

    def test_two_different_compilers_are_none(self):
        one = self.checkout("one")
        (one / "build/stage1").mkdir()
        (one / "build/stage1/bootstrap.work").write_text("half")
        steps = one / "bootstrap/steps.sh"
        steps.write_text(STEPS.replace('"${COMPILER:-same}"', '"$2"'))
        code, said = self.script("run", one.parent, "1")
        self.assertEqual(code, 1, said)
        self.assertFalse((one / "build/rattle").exists())


if __name__ == "__main__":
    unittest.main()
