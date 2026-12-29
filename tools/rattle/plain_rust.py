#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Makes the Rust that cave-home is built from out of the Rattle that is proved.

    plain_rust.py FROM TO            writes TO/**/*.rs from FROM/**/*.rt, but not lib.rs
    plain_rust.py --check FROM TO    writes nothing, and fails if TO is another, or has more

It leaves things out and changes nothing else, so what runs in a home is what has
been proved, but for its layout. What it leaves out:

- clauses: `ensures`, and `requires` on a private function
- `ghost ..;`, a field `ghost name: { .. },`, and `prove! { .. };`
- `impl Model for .. { .. }`, and the `use` of `Model`
- the marks `#[total]`, `#[never_panics]`, `#![targets(..)]`, and `Drop` in a `derive`

A line that begins with `//~` is for people who read the proof, and is left out too.

Rust that nobody has proved calls what comes out, and knows of no condition. So a promise
that holds only under one is refused:

- a promise of a function that is not `#[total]`, for it holds only if the function ends;
- `total_if` and `panics_only_if`;
- `requires` on a function that others can call;
- a promise about a type that whoever calls it brings, as `T` or `impl Ord`;
- the rule of a type (`ghost even: { .. },`) if others can make one that breaks it.

What it adds is the name of the tests: if there is a TO/one/tests.rs, TO/one.rs ends with
`#[cfg(test)] mod tests;`.
"""

import pathlib
import re
import shutil
import subprocess
import sys

CLAUSES = {"requires", "ensures", "panics_only_if", "total_if"}
CONDITIONS = {"panics_only_if", "total_if"}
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
MODULE = re.compile(r"pub mod (\w+);")
#: The root of the Rust crate is written by hand, so it may only name what is there.
NAMES = re.compile(r"#!\[[^\]]*\]|pub mod \w+;|pub use [^;]+;")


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


def brings_a_type(header):
    """Whether whoever uses this `fn` or `impl` brings a type: `<T>`, `impl Ord`, `dyn Ord`."""
    pieces = [(kind, piece) for kind, piece, _ in tokens_of(header) if kind not in ("space", "note")]
    if any(piece in ("impl", "dyn") for _, piece in pieces[1:]):
        return True
    depth, begins = 0, False
    for (_, before), (kind, piece) in zip(pieces, pieces[1:]):
        if piece == "<":
            depth, begins = depth + 1, depth == 0
        elif piece == ">":
            depth -= 1
            if depth == 0:
                return False
        elif depth == 0 and piece in ("(", "{"):
            return False
        elif depth == 1 and (begins or before == ",") and kind == "word" and piece != "const":
            return True
        else:
            begins = False
    return False


class Block:
    """What stands between two braces, and what was open around it."""

    def __init__(self, kind="", brings=False, function=None, depth=0):
        self.kind, self.brings, self.function, self.depth = kind, brings, function, depth
        self.rule = self.is_open = False


class Reader:
    """Goes through a file and notes what is left out, as pairs of begin and end."""

    def __init__(self, text):
        self.text = text
        self.left_out = []
        self.blocks = [Block()]
        self.depth = 0  # of round and square brackets
        self.function = None  # name, total, others can call it, they bring a type
        self.next_item(0)

    def next_item(self, at):
        self.item, self.words, self.marks = at, [], set()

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
            elif kind == "sign":
                self.bracket(piece, at)
                at = match.end()
            elif kind != "word":
                at = match.end()
            elif piece in CLAUSES:
                self.promise(piece, at)
                at = self.clause(at, match.end())
            elif piece == "ghost":
                at = self.ghost(at, match.end())
            elif piece == "prove!":
                begin, _ = self.expect(match.end(), "{")
                _, end = self.expect(end_of_proof_text(self.text, begin), ";")
                at = self.leave_out(at, end)
            elif piece == "impl":
                self.words.append(piece)
                at = self.model(at, match.end())
            elif piece == "use" and re.match(r"use (std|core)::marker::Model;", self.text[at:]):
                at = self.leave_out(at, self.text.index(";", at) + 1)
                self.next_item(at)
            else:
                self.word(piece, at)
                at = match.end()
        return self.left_out

    def word(self, piece, at):
        self.words.append(piece)
        if piece == "pub" and self.blocks[-1].kind == "struct":
            self.blocks[-1].is_open = True
        name, _, _ = self.next_word(at + len(piece))
        if piece != "fn" or name == "(":
            return
        around = self.blocks[-1]
        others = "pub" in self.words or around.kind == "trait"
        self.function = name, "total" in self.marks, others, around.brings or brings_a_type(self.header(at))

    def header(self, at):
        """The text from `at` to the first clause or brace."""
        end = re.compile(rf"\{{|\b(?:{'|'.join(sorted(CLAUSES))})\b").search(self.text, at)
        return self.text[at:end.start() if end else len(self.text)]

    def bracket(self, piece, at):
        """Keeps in mind between which braces the text is."""
        if piece in ("(", "["):
            self.depth += 1
        elif piece in (")", "]"):
            self.depth -= 1
        elif piece == "{":
            head = self.text[self.item:at]
            kind = next((word for word in ("trait", "struct", "enum", "union") if word in self.words), "")
            is_impl = self.words[:1] == ["impl"] or self.words[:2] == ["unsafe", "impl"]
            if self.function or self.depth:
                kind = ""
            elif is_impl and re.search(r"\bfor\s+(?!<)", head):
                kind = "trait"
            brings = not self.function and is_impl and brings_a_type(head[head.index("impl"):])
            waits = self.function if self.depth else None
            self.blocks.append(Block(kind, brings, waits, self.depth))
            self.depth, self.function = 0, None
        elif piece == "}":
            closed = self.blocks.pop()
            if closed.rule and (closed.is_open or closed.kind != "struct"):
                raise Refused(line_of(self.text, closed.rule) + ": others can make one that breaks this rule")
            self.depth, self.function = closed.depth, closed.function
        if piece in ("{", "}", ";") and not self.depth:
            if piece == ";":
                self.function = None
            self.next_item(at + 1)

    def promise(self, word, at):
        """What Rust that nobody has proved cannot know, stands in no promise."""
        place = line_of(self.text, at)
        if self.function is None:
            raise Refused(f"{place}: a closure promises something, and nobody checks how it ends")
        name, is_total, others, brings = self.function
        if word in CONDITIONS:
            raise Refused(f"{place}: `{word}` is a condition, and Rust does not know it")
        if word == "requires" and others:
            raise Refused(f"{place}: `{name}` asks something of whoever calls it, and others can")
        if not is_total:
            raise Refused(f"{place}: `{name}` promises something, and nothing says that it ends: #[total]")
        if others and brings:
            raise Refused(f"{place}: `{name}` promises something about a type that others bring")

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
            if sign == ":":
                self.blocks[-1].rule = at
            begin, _ = self.expect(after, "{")
        _, end = self.expect(end_of_proof_text(self.text, begin), closes)
        if closes == ";":
            self.next_item(end)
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
        self.next_item(close)
        return self.leave_out(at, close)

    def attribute(self, at):
        word, _, end = self.next_word(at + 1)
        if word == "!":
            word, _, end = self.next_word(end)
        if word != "[":
            return at + 1
        close = self.closed(end - 1)
        name, _, after = self.next_word(end)
        self.marks.add(name)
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


def by_hand(source, target, made):
    """What is in `target` and is made of nothing in `source`. Its tests may be there."""
    for file in sorted(target.rglob("*.rs")):
        if file not in made and file.name != "tests.rs" and file != target / "lib.rs":
            yield f"{file} is made of nothing that is proved"
    here, there = (
        "".join(piece for kind, piece, _ in tokens_of(file.read_text(encoding="utf-8")) if kind != "note")
        if file.is_file() else "" for file in (target / "lib.rs", source / "lib.rt")
    )
    if NAMES.sub("", here).strip():
        yield f"{target / 'lib.rs'} has more than names"
    if here and sorted(MODULE.findall(here)) != sorted(MODULE.findall(there)):
        yield f"{target / 'lib.rs'} names other modules than {source / 'lib.rt'}"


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
    others, all_made = 0, set()
    for file in sources:
        name = file.relative_to(source)
        try:
            rust = formatted(plain(file.read_text(encoding="utf-8")))
        except Refused as error:
            print(f"{file}: {error}", file=sys.stderr)
            return 1
        made = (target / name).with_suffix(".rs")
        all_made.add(made)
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
    more = list(by_hand(source, target, all_made)) if check else []
    for line in more:
        print(line, file=sys.stderr)
    return 1 if others or more else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
