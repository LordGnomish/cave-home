# What is proved

A rule that decides about a door or an alarm can be written so that a machine
checks what it promises, for every case and not only for those that somebody has
tried. That is done here, in [Rattle](https://github.com/anthropics/rattle), a
language that looks like Rust. ADR-050 says why, and how far it goes.

Each folder is one small crate of the home:

| | |
| --- | --- |
| `specs/` | the rule, as a function |
| `proofs/` | sentences about the rule, and why they are true |
| `src/*.rt` | the program, with what each function promises |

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

## What is checked, and what is not yet

- **The sentences about the rules** are checked for each change, by the proof
  checker of Rattle.
- **That the program keeps the rules** is not checked by a machine yet. The
  contracts are written, in `src/*.rt`, and the compiler that proves them is being
  built from its sources. Until then the tests of `cave-home-tries` compare the
  two in many cases.
- **What nobody claims:** how long a comparison takes, and that the clock of the
  computer is right.

## Try it

    git clone https://github.com/anthropics/rattle ../upstream    # about 1.2 GB
    (cd ../upstream/antt && cargo build --release -p antt)
    python3 tools/rattle/check_theorems.py rattle ../upstream/antt \
      ../upstream/antt/target/release/antt

To see that it means something, change a number in `specs/` and run it again.

`tools/rattle/plain_rust.py` makes ordinary Rust out of a `.rt` file. It leaves
the contracts out and changes nothing else.
