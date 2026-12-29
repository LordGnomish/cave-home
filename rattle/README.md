# What is proved

A rule that decides about a door or an alarm can be written so that a machine
checks what it promises, for every case and not only for those that somebody has
tried. That is done here, in [Rattle](https://github.com/anthropics/rattle), a
language that looks like Rust. ADR-050 says why, and how far it goes.

`tries/` is one small crate of the home, and more will follow:

| | |
| --- | --- |
| `specs/` | the rules, as functions |
| `proofs/` | sentences about the rules, and why they are true. Also why the program keeps the rules, where the compiler does not see it by itself |
| `src/*.rt` | the program, with what each function promises |

`whole/` is a program that calls each function of it once, because some of what
Rattle checks it checks for a whole program only.

## What is said about `cave-home-tries`

| Sentence | Where it is proved |
| --- | --- |
| A lock that does not say whether a code was wrong takes five, and then one a minute: no more than 65 in any hour, whatever it has had before. | `InARow.antt`, `in_an_hour` |
| From the wrong code that is one too many until the pause is over a keypad says "closed" to every code, the right one included, and for how much longer. | `Keypad.antt`, `closed_for_the_pause` |
| As long as nobody gets in, a door compares no more than 5 codes in less than five minutes, and no more than 1,445 in a day. | `in_less_than_five_minutes`, `in_a_day` |
| When the pause is over the right code is right, whatever was typed meanwhile. | `right_after_the_pause` |
| Whoever types the right code while the keypad is open gets in, and nobody else does. | `gets_in`, `nobody_in` |
| What is no code of four to twelve digits is no try, and changes nothing. | `no_try` |
| Two codes are the same only if the same digits were typed. | `Codes.antt`, `only_the_same_digits` |
| Each pause before something is tried again is twice as long as the one before, or the longest one if that is shorter. | `Pauses.antt`, `twice_as_long` |

In exactly five minutes it can be ten codes: five when they begin and five when
they end (`ten_in_five_minutes`).

## What is checked for each change

1. **The sentences above hold for the rules**, for any number of tries at any time.
   The proof checker of Rattle does that in seconds.
2. **The program keeps the rules.** The compiler of Rattle proves of each function
   that decides something that its answer is the one of the rule in every case, that
   it always ends, and that it never stops with an error.
3. **The program is what runs in a home.** `crates/cave-home-tries/src` is made of
   `tries/src` by `tools/rattle/plain_rust.py`, which leaves the contracts out and
   changes nothing else. If a file there is another one, or made of nothing that
   is proved, CI is red. `lib.rs` is written by hand, so it may only name what is
   there.
4. **Nothing that is promised goes without a word.** For a prover it is no mistake
   when a sentence is gone. So `tries/promises.txt` lists all of them by name, and
   what each function promises. If one goes, CI is red until the list says so too.

So a change begins in `tries/src`:

    python3 tools/rattle/plain_rust.py rattle/tries/src crates/cave-home-tries/src
    python3 tools/rattle/promises.py rattle/tries

The Rust that calls these functions is not proved, and knows nothing of a condition. So
the script refuses each promise that holds only under one: a function that promises
something and is not `#[total]`, `total_if`, `panics_only_if`, `requires` on a function
that others can call, a promise about a type that the caller brings, and a rule of a
type that others can break.

## What is not claimed

- How long a comparison takes, that the clock of the computer is right, and that
  its memory is enough.
- That whoever asks these rules does what they say. The tests of the door, the
  alarm and the page are there for that.
- That the compiler of Rust makes the right program of the right text, and that
  the proof checker of Rattle has no mistake. Upstream calls it a research preview
  and names [what has to be trusted](https://github.com/anthropics/rattle/blob/main/rattle/docs/THREAT_MODEL.md).
  So the tests of the Rust stay.

## Try it

The sentences about the rules, on any computer with Rust, from the root of the
repository:

    git clone https://github.com/anthropics/rattle upstream    # about 1.2 GB
    (cd upstream/antt && cargo build --release -p antt)
    python3 tools/rattle/check_theorems.py rattle upstream/antt \
      upstream/antt/target/release/antt

The program, on x86-64 Linux with [Bazelisk](https://github.com/bazelbuild/bazelisk)
and the compiler from the release that the lane takes too. `scripts/rattle-lane.toml`
has its checksum, that of Bazel, and the commit of Rattle:

    curl -L https://github.com/rattle-tools/rattle-toolchain/releases/download/v0.2.0/rattle-0.2.0-linux-x86_64.tar.gz \
      | tar xz -C upstream/rattle --strip-components=2 rattle-0.2.0-linux-x86_64/rattle/build/rattle
    sha256sum upstream/rattle/build/rattle
    cd rattle && bazelisk build //... && bazel-bin/whole/whole

The first time the library of Rattle is proved as well, which takes about twenty
minutes. After that a change takes seconds. What Bazel loads has to be what
`MODULE.bazel.lock` says, which is the lock of the lane. Whoever needs something else
writes it anew with `bazelisk mod deps --lockfile_mode=update`.

To see that it means something, change a number in `specs/`, or a line in `src/`,
and run it again.
