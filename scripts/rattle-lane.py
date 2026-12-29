#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Compiles the crates of rattle-lane.txt with Rattle, as they are, and runs their tests.

The crates stay plain Rust. This writes a Bazel workspace outside the repository, so
the repository itself has no file of Bazel. It is red when
  - a tool is not the pinned one (rattle-lane.toml),
  - a crate does not compile, or a test fails,
  - a crate stands neither among those of the lane nor among the others,
  - Rattle, stable Rust and rattle-lane.tests do not name the very same tests,
  - something in the repository stands in no commit, because then the result belongs to nothing.

No proof is checked here (`proved = False`): green means "compiles and behaves the
same in its tests", not "verified".

usage: rattle-lane.py --rattle DIR --bazel FILE --rustc FILE --work DIR [--jobs N] [--write-tests]
  --rattle       the folder `rattle` of a checkout of anthropics/rattle, with build/rattle in it
  --rustc        stable Rust, the one that builds the release: the program itself, not the one of rustup
  --work         a folder that does not exist yet
  --write-tests  writes rattle-lane.tests anew, says which tests came and went, and checks nothing. It is
                 never green, so no check can use it to make itself green.
"""

import argparse
import hashlib
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

REPOSITORY = Path(__file__).resolve().parent.parent
TARGET = "x86_64-unknown-linux-gnu"  # the only one that Rattle knows
RESULT = re.compile(r"^(\d+) passed, (\d+) failed$", re.MULTILINE)
RAN = re.compile(r"^(ok|FAILED) +([\w:]*\w)", re.MULTILINE)
LISTED = re.compile(r"^(\d+) tests?, \d+ benchmarks?$", re.MULTILINE)
NAMED = re.compile(r"^(\S+): test$", re.MULTILINE)


class LaneError(Exception):
    """Something that makes the lane red."""


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def sha256_of_rust(rustc):
    """One number for all of stable Rust: the program, what it loads, and the library that it links.

    It follows the newest stable and is not pinned (rule 6 of the charter). The job of the release builds
    with the Rust of this number, or the result of the lane says nothing about it.
    """
    home = rustc.resolve().parent.parent
    if not list(home.glob("lib/librustc_driver-*.so")):
        raise LaneError("this program only starts another Rust, it is not the one that compiles")
    files = {rustc.resolve(), *home.glob("lib/*.so*"), *home.glob(f"lib/rustlib/{TARGET}/lib/*")}
    lines = sorted(f"{path.relative_to(home)} {sha256(path)}\n" for path in files if path.is_file())
    return hashlib.sha256("".join(lines).encode()).hexdigest()


def git(folder, *words):
    return subprocess.run(["git", "-C", folder, *words], check=True, capture_output=True, text=True).stdout.strip()


def commit_of(folder):
    """The commit that a green result belongs to."""
    if git(folder, "status", "--porcelain", "--untracked-files=all"):
        raise LaneError("something in the repository stands in no commit, so a result would belong to nothing")
    return git(folder, "rev-parse", "HEAD")


def check_pins(pins, rattle, bazel):
    """The tools are the pinned ones, and nobody changed the library that everything is built on."""
    for name in ("rattle", "compiler", "bazel"):
        if not pins.get(name):
            raise LaneError(f"there is no pin for {name}")
    compiler = rattle / "build/rattle"
    if not compiler.is_file():
        raise LaneError("the compiler is not there")
    if sha256(compiler) != pins["compiler"]:
        raise LaneError("the compiler is not the pinned one")
    if sha256(bazel) != pins["bazel"]:
        raise LaneError("Bazel is not the pinned one")
    if git(rattle, "rev-parse", "HEAD") != pins["rattle"]:
        raise LaneError("Rattle is not at the pinned commit")
    if git(rattle, "status", "--porcelain", "--untracked-files=all"):
        raise LaneError("Rattle was changed after the checkout")


def read_list(text):
    """The crates of the lane, and those that cannot be in it yet, each of them with the reason."""
    names, others = [], []
    for line in filter(None, map(str.strip, text.splitlines())):
        if line.startswith("#"):
            continue
        if line.startswith("not "):
            name, _, reason = line.removeprefix("not ").partition(":")
            if not reason.strip():
                raise LaneError(f"nobody says why {name} is not in the lane")
            others.append(name.strip())
        else:
            names.append(line)
    if not names:
        raise LaneError("the list of crates is empty")
    if len({*names, *others}) != len(names) + len(others):
        raise LaneError("a crate stands in the list twice")
    return names, others


def every_crate(names, others, found):
    """No crate leaves the lane without a sound."""
    if missing := sorted({*found} - {*names, *others}):
        raise LaneError(f"{', '.join(missing)} stands nowhere in rattle-lane.txt")
    if gone := sorted({*names, *others} - {*found}):
        raise LaneError(f"{', '.join(gone)} is not in the repository")


def needed(manifest):
    """The crates that this one needs without any feature, on any system."""
    found = {}
    for part in (manifest, *manifest.get("target", {}).values()):
        for name, value in part.get("dependencies", {}).items():
            if not (isinstance(value, dict) and value.get("optional", False)):
                found[name] = True
    return list(found)


def in_order(names, needs):
    """Each crate after those that it needs. All of them have to stand in the list."""
    done, order = set(), []

    def visit(name, above):
        if name in done:
            return
        if name in above:
            raise LaneError(f"{name} needs itself")
        for other in needs[name]:
            if other not in needs:
                raise LaneError(f"{name} needs {other}, and that does not stand in the list")
            visit(other, above | {name})
        done.add(name)
        order.append(name)

    for name in names:
        visit(name, frozenset())
    return order


def ident(name):
    return name.replace("-", "_")


def build_file(name, needs, edition, has_tests):
    deps = ['"@rattle//library/std"'] + [f'"//{other}:{ident(other)}"' for other in needs]
    text = (
        'load("@rattle//bazel:rules.bzl", "rattle_library", "rattle_test")\n'
        f'rattle_library(name = "{ident(name)}", root = "src/lib.rs", srcs = glob(["src/**"]), '
        f'crate_edition = "{edition}", proved = False, deps = [{", ".join(deps)}], '
        'visibility = ["//visibility:public"])\n'
    )
    if has_tests:
        text += f'rattle_test(name = "test", crate = ":{ident(name)}", size = "small", proved = False)\n'
    return text


def bazel_words(bazel, work, jobs):
    """Nothing that the machine or its owner has set changes what is built."""
    return [
        str(bazel.resolve()), "--batch", "--nohome_rc", "--nosystem_rc", f"--output_base={(work / 'bazel').resolve()}",
        "test", f"--jobs={jobs}", "--lockfile_mode=error", "--nocache_test_results", "--incompatible_strict_action_env",
        "--keep_going", "--test_output=errors", "--noshow_progress", "//...",
    ]


def names_in(name, listed):
    """The tests that stable Rust finds, in the words of Rattle."""
    found = sorted(f"{ident(name)}::{test}" for test in NAMED.findall(listed))
    count = LISTED.findall(listed)
    if len(count) != 1 or int(count[0]) != len(found) or len({*found}) != len(found):
        raise LaneError(f"{name}: stable Rust does not say clearly which tests there are")
    return found


def read_tests(text):
    names = [line for line in text.splitlines() if line and not line.startswith("#")]
    if not names or names != sorted({*names}):
        raise LaneError("rattle-lane.tests is empty, not in order, or has a name twice")
    return names


def came_and_went(written, found):
    return [f"{name} is gone" for name in sorted({*written} - {*found})] + [
        f"{name} is new" for name in sorted({*found} - {*written})
    ]


def same_tests(written, found):
    """The repository names every test. So one that goes away, or changes its name, is seen in the review."""
    if wrong := came_and_went(written, found):
        raise LaneError("rattle-lane.tests is not right, see --write-tests:\n" + "\n".join(wrong))


def write_tests(path, written, found):
    path.write_text("# Written by rattle-lane.py --write-tests.\n" + "".join(f"{name}\n" for name in found))
    changes = "\n".join(came_and_went(written, found)) or "it was right before"
    raise LaneError(f"rattle-lane.tests is written:\n{changes}\nCommit it. In this run nothing was checked")


def compare(name, expected, log):
    """Exactly these tests ran, each of them once, and all of them passed. Everything else is red."""
    log = log or ""
    found = RESULT.findall(log)
    if len(found) != 1:
        raise LaneError(f"{name}: no result of its tests")
    ran = RAN.findall(log)
    if failed := [test for word, test in ran if word == "FAILED"] or int(found[0][1]):
        raise LaneError(f"{name}: failed on Rattle: {failed}")
    if sorted(test for _, test in ran) != sorted(expected) or int(found[0][0]) != len(expected):
        other = sorted({*expected} ^ {test for _, test in ran})
        raise LaneError(f"{name}: Rattle did not run the {len(expected)} tests that stable Rust finds: {other}")
    return len(expected)


def tests_of_rust(rustc, name, needs, edition, folder, out):
    """The tests that stable Rust finds in the same file, without any feature."""
    links = [part for other in needs for part in ("--extern", f"{ident(other)}={out}/lib{ident(other)}.rlib")]
    common = [str(rustc), f"--edition={edition}", "--crate-name", ident(name), "-Awarnings", "-L", str(out), *links]
    root = str(folder / "src/lib.rs")
    subprocess.run([*common, "--crate-type=rlib", "-o", f"{out}/lib{ident(name)}.rlib", root], check=True)
    subprocess.run([*common, "--test", "-o", f"{out}/{ident(name)}.tests", root], check=True)
    listed = subprocess.run([f"{out}/{ident(name)}.tests", "--list"], check=True, capture_output=True, text=True)
    return names_in(name, listed.stdout)


def main(argv):
    parser = argparse.ArgumentParser()
    for name in ("--rattle", "--bazel", "--rustc", "--work"):
        parser.add_argument(name, type=Path, required=True)
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--write-tests", action="store_true")
    options = parser.parse_args(argv)
    if options.work.exists():
        raise LaneError("the folder for the work exists already")

    here = REPOSITORY / "scripts"
    commit = None if options.write_tests else commit_of(REPOSITORY)
    pins = tomllib.loads((here / "rattle-lane.toml").read_text())
    check_pins(pins, options.rattle, options.bazel)
    rust = sha256_of_rust(options.rustc)

    workspace = tomllib.loads((REPOSITORY / "Cargo.toml").read_text())["workspace"]["package"]
    names, others = read_list((here / "rattle-lane.txt").read_text())
    every_crate(names, others, [path.parent.name for path in REPOSITORY.glob("crates/*/Cargo.toml")])
    needs = {}
    for name in names:
        needs[name] = needed(tomllib.loads((REPOSITORY / "crates" / name / "Cargo.toml").read_text()))
    order = in_order(names, needs)

    home, out = options.work / "home", options.work / "rust"
    out.mkdir(parents=True)
    home.mkdir()
    expected = {}
    for name in order:
        shutil.copytree(REPOSITORY / "crates" / name / "src", home / name / "src")
        expected[name] = tests_of_rust(options.rustc, name, needs[name], workspace["edition"], home / name, out)
        (home / name / "BUILD.bazel").write_text(
            build_file(name, needs[name], workspace["edition"], bool(expected[name]))
        )
    found, known = sorted(test for tests in expected.values() for test in tests), here / "rattle-lane.tests"
    if options.write_tests:
        write_tests(known, known.read_text().splitlines()[1:] if known.exists() else [], found)
    same_tests(read_tests(known.read_text()), found)

    shutil.copy(here / "rattle-lane.lock", home / "MODULE.bazel.lock")
    (home / "MODULE.bazel").write_text(
        'module(name = "cave_home_on_rattle")\nbazel_dep(name = "rattle")\n'
        f'local_path_override(module_name = "rattle", path = "{options.rattle.resolve()}")\n'
    )
    run = subprocess.run(bazel_words(options.bazel, options.work, options.jobs), cwd=home, check=False)

    red, total = [], 0
    for name in names:
        if not expected[name]:
            continue
        log = home / "bazel-testlogs" / name / "test/test.log"
        try:
            total += compare(name, expected[name], log.read_text(errors="replace") if log.exists() else None)
        except LaneError as error:
            red.append(str(error))
    if run.returncode and not red:
        red.append(f"Bazel ended with {run.returncode}")
    if red:
        raise LaneError("\n".join(red))
    # Not only the file that was handed over, also the one that Bazel has run.
    if sha256(home / "bazel-bin/external/rattle+/rattle") != pins["compiler"]:
        raise LaneError("Bazel has run another compiler")
    print(
        f"{commit}: {len(names)} crates compile with Rattle, and the {total} tests of rattle-lane.tests "
        f"({sha256(known)}) pass there, the same as with stable Rust {rust}. No proof was checked."
    )


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (LaneError, subprocess.CalledProcessError) as error:
        print(f"red: {error}", file=sys.stderr)
        raise SystemExit(1) from None
