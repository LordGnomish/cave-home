# Rattle

[Rattle](https://github.com/anthropics/rattle) is a language that looks like
Rust, in which a function says what it needs and what it promises, and the
compiler proves that it keeps the promise. ADR-050 says what cave-home does
with it, and what not yet.

There is no release of its compiler. `.github/workflows/rattle-toolchain.yml`
builds it from the sources of one commit, on runners of GitHub, and keeps it as
an artifact of the run (`rattle-x86_64-linux`, 90 days). The first build took
less than four hours. A runner ends a job after six, so where that is not enough
`build-in-parts.sh` goes on where the part before has stopped. The compiler
builds itself twice at the end, and both have to be the same, byte for byte.

It runs only on x86-64 Linux. Nothing of it goes into a package of cave-home.

    python3 tools/rattle/test_build_in_parts.py
