# Rattle

[Rattle](https://github.com/anthropics/rattle) is a language that looks like
Rust, in which a function says what it needs and what it promises, and the
compiler proves that it keeps the promise. ADR-050 says what cave-home does
with it, and what not yet.

Its compiler comes from release v0.2.0 of
[rattle-tools/rattle-toolchain](https://github.com/rattle-tools/rattle-toolchain),
and `scripts/rattle-lane.toml` has the checksum. It is the same, byte for byte, as the
one that `.github/workflows/rattle-toolchain.yml` has built here from the sources on
28 December 2026, in less than four hours. That workflow is for a new commit of Rattle
and is started by hand. A runner ends a job after six hours, so where that is not
enough `build-in-parts.sh` goes on where the part before has stopped. The compiler
builds itself twice at the end, and both have to be the same.

It runs only on x86-64 Linux. Nothing of it goes into a package of cave-home.

    python3 tools/rattle/test_build_in_parts.py
