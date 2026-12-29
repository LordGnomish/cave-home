#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Makes the Rust that cave-home is built from out of the Rattle that is proved.

    plain_rust.py FROM TO            writes TO/**/*.rs from FROM/**/*.rt, but not lib.rs
    plain_rust.py --check FROM TO    writes nothing, and fails if TO is another

It leaves things out and changes nothing else, so what runs in a home is what has
been proved, but for its layout. What it leaves out:

- clauses: `requires`, `ensures`, `panics_only_if`, `total_if`
- `ghost ..;`, a field `ghost name: { .. },`, and `prove! { .. };`
- `impl Model for .. { .. }`, and the `use` of `Model`
- the marks `#[total]`, `#[never_panics]`, `#![targets(..)]`, and `Drop` in a `derive`

A line that begins with `//~` is for people who read the proof, and is left out too.

What it adds is the name of the tests: if there is a TO/one/tests.rs, TO/one.rs ends with
`#[cfg(test)] mod tests;`.
"""

import pathlib
import re
import shutil
import subprocess
import sys

CLAUSES = {"requires", "ensures", "panics_only_if", "total_if"}
MARKS = {"total", "never_panics", "targets"}
#: Only the text of a proof has these, so none may be left.
SIGNS = set("≡≢×⊎→λℕℤ⊤⊥∷")

TOKEN = re.compile(
    r"""
      (?P<note>//[^\n]*)
    | (?P<space>\s+)
    | (?P<text>b?r(?P<marks>\#*)".*?"(?P=marks) | b?"(?:\\.|[^"\\])*")
    | (?P<letter>b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^'\\\n])')
    | (?P<life>'[A-Za-z_]\w*)
    | (?P<word>[A-Za-z_]\w*!?(?!=)|[A-Za-z_]\w*)
    | (?P<number>\d[\w]*(?:\.\d[\w]*)?)
    | (?P<sign>->|=>|::|\.\.=|\.\.|[-+*/%^&|]?=|==|!=|<=|>=|&&|\|\||.)
    """,
    re.VERBOSE | re.DOTALL,
)
OPENS = {"{": "}", "(": ")", "[": "]"}
TESTS = "\n#[cfg(test)]\nmod tests;\n"


class Refused(Exception):
    """The file has something that this script does not know."""


def tokens_of(text):
    """The pieces of a file as (kind, text, where it begins)."""
    found, at = [], 0
    while at < len(text):
        match = TOKEN.match(text, at)
        kind = match.lastgroup if match.lastgroup != "marks" else "text"
        if text.startswith("/*", at):
            raise Refused(line_of(text, at) + ": a comment is written with //")
        found.append((kind, match.group(), at))
        at = match.end()
    return found


def line_of(text, at):
    return f"line {text.count(chr(10), 0, at) + 1}"


def end_of_proof_text(text, at):
    """Where the brace that opens at `at` is closed. The text in it is of the prover."""
    depth = 0
    pieces = re.compile(r'--[^\n]*|"(?:\\.|[^"\\])*"|[{}]')
    for piece in pieces.finditer(text, at):
        depth += {"{": 1, "}": -1}.get(piece.group(), 0)
        if depth == 0:
            return piece.end()
    raise Refused(line_of(text, at) + ": a brace is not closed")


class Reader:
    """Goes through a file and notes what is left out, as pairs of begin and end."""

    def __init__(self, text):
        self.text = text
        self.left_out = []

    def next_word(self, at):
        """The next piece from `at` on that is no space and no comment."""
        while at < len(self.text):
            match = TOKEN.match(self.text, at)
            if match.lastgroup not in ("space", "note"):
                return match.group(), match.start(), match.end()
            at = match.end()
        return "", at, at

    def expect(self, at, *wanted):
        word, begin, end = self.next_word(at)
        if word not in wanted:
            place = line_of(self.text, begin)
            raise Refused(f"{place}: {' or '.join(wanted)} was expected, not {word!r}")
        return begin, end

    def closed(self, at):
        """Where the bracket of the program that opens at `at` is closed."""
        waiting = []
        for kind, piece, begin in tokens_of(self.text[at:]):
            if kind in ("text", "letter", "note"):
                continue
            if piece in OPENS:
                waiting.append(OPENS[piece])
            elif waiting and piece == waiting[-1]:
                waiting.pop()
                if not waiting:
                    return at + begin + 1
        raise Refused(line_of(self.text, at) + ": a bracket is not closed")

    def leave_out(self, begin, end):
        """Without the whole line where nothing else is on it."""
        before = self.text.rfind("\n", 0, begin) + 1
        after = self.text.find("\n", end)
        after = len(self.text) if after < 0 else after
        if not self.text[before:begin].strip() and not self.text[end:after].strip():
            begin, end = before, min(after + 1, len(self.text))
        self.left_out.append((begin, end))
        return end

    def read(self):
        at = 0
        while at < len(self.text):
            match = TOKEN.match(self.text, at)
            kind, piece = match.lastgroup, match.group()
            if self.text.startswith("/*", at):
                raise Refused(line_of(self.text, at) + ": a comment is written with //")
            if kind == "note" and piece.startswith("//~"):
                at = self.leave_out(at, match.end())
            elif kind == "sign" and piece == "#":
                at = self.attribute(at)
            elif kind != "word":
                at = match.end()
            elif piece in CLAUSES:
                at = self.clause(at, match.end())
            elif piece == "ghost":
                at = self.ghost(at, match.end())
            elif piece == "prove!":
                begin, _ = self.expect(match.end(), "{")
                _, end = self.expect(end_of_proof_text(self.text, begin), ";")
                at = self.leave_out(at, end)
            elif piece == "impl":
                at = self.model(at, match.end())
            elif piece == "use" and re.match(r"use (std|core)::marker::Model;", self.text[at:]):
                at = self.leave_out(at, self.text.index(";", at) + 1)
            else:
                at = match.end()
        return self.left_out

    def clause(self, at, end):
        """`ensures { .. }` or `ensures name { .. }`, before a body or another clause."""
        word, begin, after = self.next_word(end)
        if word != "{":
            begin, _ = self.expect(after, "{")
        end = end_of_proof_text(self.text, begin)
        self.expect(end, "{", *CLAUSES)
        return self.leave_out(at, end)

    def ghost(self, at, end):
        """`ghost { .. };`, `ghost name = { .. };` or the field `ghost name: { .. },`."""
        word, begin, after = self.next_word(end)
        closes = ";"
        if word != "{":
            sign, _, after = self.next_word(after)
            if sign not in (":", "="):
                raise Refused(line_of(self.text, at) + ": this ghost is not known")
            closes = "," if sign == ":" else ";"
            begin, _ = self.expect(after, "{")
        _, end = self.expect(end_of_proof_text(self.text, begin), closes)
        return self.leave_out(at, end)

    def model(self, at, end):
        """An `impl Model for ..` goes. Any other one is read like the rest."""
        body = self.text.index("{", at)
        if not re.match(r"impl\s*(<[^{}]*>)?\s*Model\s+for\s", self.text[at:body]):
            return end
        close = end_of_proof_text(self.text, body)
        inside = Reader(self.text[body + 1:close - 1])
        inside.read()
        if says(inside.without()):
            raise Refused(line_of(self.text, at) + ": a Model has only what is ghost")
        return self.leave_out(at, close)

    def attribute(self, at):
        word, _, end = self.next_word(at + 1)
        if word == "!":
            word, _, end = self.next_word(end)
        if word != "[":
            return at + 1
        close = self.closed(end - 1)
        name, _, after = self.next_word(end)
        if name in MARKS:
            return self.leave_out(at, close)
        if name != "derive":
            return close
        begin, _ = self.expect(after, "(")
        names = [name.strip() for name in self.text[begin + 1:close - 2].split(",")]
        names = [name for name in names if name]
        if "Drop" not in names:
            return close
        if len(names) == 1:
            return self.leave_out(at, close)
        # The comma goes with it: the one after it, or the one before the last name.
        inside = self.text[begin:close]
        drop = re.search(r"\bDrop\s*,\s*|,\s*Drop\b(?!\s*,)", inside)
        self.left_out.append((begin + drop.start(), begin + drop.end()))
        return close

    def without(self):
        kept, at = [], 0
        for begin, end in self.left_out:
            kept.append(self.text[at:begin])
            at = max(at, end)
        kept.append(self.text[at:])
        return "".join(kept)


def plain(text):
    """The Rust of one file of Rattle, before `rustfmt`."""
    reader = Reader(text)
    reader.read()
    rust = reader.without().lstrip("\n")
    for kind, piece, at in tokens_of(rust):
        if kind not in ("note", "text", "letter") and SIGNS & set(piece):
            raise Refused(f"{piece!r} is left, and belongs to a proof: {line_of(rust, at)} of the result")
    return rust


def says(rust):
    """What a file says, without its layout: `rustfmt` moves spaces and last commas."""
    pieces = [piece for kind, piece, _ in tokens_of(rust) if kind not in ("space", "note")]
    return [
        piece
        for piece, after in zip(pieces, pieces[1:] + [""])
        if not (piece == "," and after in ("}", ")", "]"))
    ]


def formatted(rust):
    program = shutil.which("rustfmt")
    if program is None:
        raise Refused("rustfmt is not here")
    done = subprocess.run(
        [program, "--edition", "2024", "--emit", "stdout", "--quiet"],
        input=rust, capture_output=True, text=True, check=False,
    )
    if done.returncode != 0:
        raise Refused("rustfmt does not take it:\n" + done.stderr)
    if says(done.stdout) != says(rust):
        raise Refused("rustfmt has changed more than the layout")
    return done.stdout


def main(arguments):
    check = arguments[:1] == ["--check"]
    folders = arguments[1:] if check else arguments
    if len(folders) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    source, target = map(pathlib.Path, folders)
    # The root lists the modules for the prover. The one for Rust is written by hand.
    sources = sorted(file for file in source.rglob("*.rt") if file != source / "lib.rt")
    if not sources:
        print(f"{source} has no .rt file", file=sys.stderr)
        return 2
    others = 0
    for file in sources:
        name = file.relative_to(source)
        try:
            rust = formatted(plain(file.read_text(encoding="utf-8")))
        except Refused as error:
            print(f"{file}: {error}", file=sys.stderr)
            return 1
        made = (target / name).with_suffix(".rs")
        if (made.with_suffix("") / "tests.rs").is_file():
            rust += TESTS
        if check:
            is_same = made.is_file() and made.read_text(encoding="utf-8") == rust
            if not is_same:
                print(f"{made} is not what {file} gives", file=sys.stderr)
            others += not is_same
        else:
            made.parent.mkdir(parents=True, exist_ok=True)
            made.write_text(rust, encoding="utf-8")
    return 1 if others else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
