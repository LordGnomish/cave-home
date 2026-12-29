# SPDX-License-Identifier: Apache-2.0
"""What the map to Rattle has to see. Small made-up workspaces, no compiler and no network."""

import contextlib
import importlib.util
import io
import subprocess
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("rattle_map", Path(__file__).resolve().parents[1] / "rattle-map.py")
rattle_map = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rattle_map)

SERDE, EDGE = '[dependencies]\nserde = "1"\n', "use serde::Serialize;\n"


class Map(unittest.TestCase):
    def map_of(self, lane=(), shared="", **crates):
        """A made-up workspace: {crate: {"toml": what it asks for, or a file below src: its text}}."""
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        listed = "".join(f"{one}\n" if one in lane else f"not {one}: is so\n" for one in crates)
        texts = {"Cargo.toml": f'[workspace]\nmembers = ["crates/*"]\n{shared}', "scripts/rattle-lane.txt": listed,
                 "scripts/crate-reach.txt": "# why\nfar: nobody needs it\n", "docs/a": ""}
        for name, files in crates.items():
            texts[f"crates/{name}/Cargo.toml"] = f'[package]\nname = "{name}"\n' + files.pop("toml", "")
            texts |= {f"crates/{name}/src/{file}": text for file, text in files.items()}
        for path, text in texts.items():
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            (self.root / path).write_text(text)
        found = rattle_map.Workspace(self.root)
        self.tied, self.free = ({one.path.stem: what for one, what in part.items()} for part in (found.tied, found.free))
        return found

    def test_a_test_module_in_the_middle_and_one_in_its_own_file_are_not_counted(self):
        tests = "#[cfg(test)]\n#[allow(dead_code)]\nmod tests {\n    fn b() { '}'; \"}\"; } // }\n}\n"
        part = "#[cfg(all(test, unix))]\nuse x::{\n    Y,\n};\n#[cfg(test)]\nconst Z: &str =\n    \"z\";\nfn e() {}\n"
        part += "struct F {\n    #[cfg(test)]\n    g: u8,\n    h: u8,\n}\n#[cfg(any(test, feature = \"i\"))]\nfn i() {}\n"
        part += "#[cfg(test)]\nfn j<T>(t: T)\nwhere\n    T: Copy,\n{\n}\n#[cfg(not(test))]\nfn k() {}\n"
        found = self.map_of(a={"lib.rs": "fn a() {}\n" + tests + "fn c() {}\n#[cfg(test)]\nmod own;\nmod part;\n",
                               "part.rs": part, "own.rs": "mod deep;\n" * 9, "own/deep.rs": "fn d() {}\n"})
        self.assertEqual({file.path.stem: file.lines for file in found.files}, {"lib": 3, "part": 8})

    def test_a_line_behind_a_feature_is_not_rattle(self):
        lib = '#[cfg(feature = "home")]\nmod home;\nmod core;\n#[cfg(not(feature = "home"))]\nfn a() {}\n'
        found = self.map_of(["a"], a={"lib.rs": lib, "core.rs": "fn b() {}\n", "home.rs": "fn c() {}\n" * 5})
        self.assertEqual((found.seen, self.free), ({"a": 4}, {"home": set()}))
        self.assertIn("**36.4 % of our code is Rattle**: 4 of 11 lines.", found.page("0"))

    def test_what_a_crate_needs_itself_and_through_another_one(self):
        ours = '[dependencies]\nb = { path = "../b", features = ["net"] }\n[dev-dependencies]\ntempfile = "3"\n'
        far = '[features]\ndefault = ["home"]\nhome = ["dep:time"]\nnet = ["dep:tokio"]\n[build-dependencies]\ncc = "1"\n'
        far += '[target."cfg(unix)".dependencies]\nring = "0"\n[dependencies]\n'
        far += "".join(f'{one} = {{ version = "1", optional = true }}\n' for one in ("nix", "time", "tokio"))
        found = self.map_of(a={"toml": ours, "lib.rs": "\n"}, b={"toml": far})
        self.assertEqual(found.libraries("a"), {"ring": {"b"}, "time": {"b"}, "tokio": {"b"}})
        self.assertEqual(found.libraries("a", None), {"ring": {"b"}})  # as the lane builds
        self.assertRegex(found.page("0"), r"\| a \|.* - \| b \| 3 \| 1 \|\n\| b \|.* ring, time \| - \| 0 \| 3 \|")

    def test_a_renamed_and_an_inherited_library(self):
        toml = '[dependencies]\nserde.workspace = true\njson.workspace = true\nwire = { package = "tokio" }\n'
        found = self.map_of(shared='[workspace.dependencies]\nserde = "1"\njson = { package = "serde_json" }\n', a={
            "toml": toml, "lib.rs": "mod b;\nmod c;\nmod d;\n", "b.rs": EDGE, "c.rs": "fn c() { json::json!(1) }\n",
            "d.rs": "use wire::net as n;\n"})
        self.assertEqual(self.tied, {"b": {"serde"}, "c": {"serde_json"}, "d": {"tokio"}})
        self.assertEqual(found.libraries("a").keys(), {"serde", "serde_json", "tokio"})

    def test_a_file_is_tied_itself_or_through_a_neighbour(self):
        names = ("free", "user", "next", "net", "macros", "calls", "made", "asks")
        self.map_of(a={
            "toml": SERDE, "lib.rs": "".join(f"mod {one};\n" for one in names) + "pub use net::Line;\npub struct A;\n",
            "net.rs": EDGE + "pub struct Line;\nmod inner;\n", "user.rs": "use crate::{Line as L};\nfn b() {}\n",
            "next.rs": "fn a() { super::user::b() }\n",
            "net/inner.rs": "pub struct Line;\nmod c {\n    use super::Line;\n}\n",
            "macros.rs": EDGE + "macro_rules! line { () => {} }\n", "calls.rs": "fn a() { line!() }\n",
            "made.rs": EDGE + "make! { Thing }\n", "asks.rs": "use crate::made::Thing;\n",
            "free.rs": "//! serde::Serialize\nuse super::A;\nfn a() { \"serde::de\"; /* serde::ser */ std::fs::read(b); }\n",
        })
        self.assertEqual(self.tied, dict.fromkeys(names[1:], {"serde"}))
        self.assertEqual(self.free.keys(), {"free", "inner", "lib"})  # a name that is only handed on ties nobody

    def test_a_derive_and_an_attribute_of_a_procedural_macro(self):
        self.map_of(a={"toml": SERDE, "lib.rs": EDGE + "mod b;\nmod c;\nmod d;\n", "d.rs": "#[serde::main]\nfn a() {}\n",
                       "b.rs": "#[derive(serde::Serialize)]\nstruct A;\n", "c.rs": "use super::*;\n#[derive(Serialize)]\nstruct A;\n"})
        self.assertEqual(self.tied, dict.fromkeys(("lib", "b", "c", "d"), {"serde"}))

    def test_a_name_of_another_crate_is_looked_up_where_it_is_defined(self):
        self.map_of(a={"toml": SERDE + 'b = { path = "../b" }\n', "lib.rs": "mod shape;\nmod frame;\n",
                       "shape.rs": "use b::Shape;\n", "frame.rs": "use b::Frame;\n"},
                    b={"toml": SERDE, "lib.rs": "mod c;\nmod d;\npub use c::Shape;\npub use d::*;\n",
                       "c.rs": "pub struct Shape;\n", "d.rs": EDGE + "pub struct Frame;\n"})
        self.assertEqual(self.tied, {"d": {"serde"}, "frame": {"serde"}})
        self.assertEqual(self.free, {"shape": {"b"}, "c": set()})

    def test_the_second_cut_waits_for_the_first(self):
        def crate(text, needs=""):
            return {"toml": SERDE + needs, "lib.rs": "mod edge;\nmod free;\n", "edge.rs": EDGE, "free.rs": text, "main.rs": "\n"}
        found = self.map_of(a=crate("use b::free::B;\nuse c::free::C;\n" + "\n" * 8, 'b.path = "../b"\nc.path = "../c"\n'),
                            b=crate("struct B;\n"), c=crate("struct C;\n\n\n\n\n"), d=crate("\n" * 4), far=crate("\n" * 12))
        self.assertEqual(found.steps, [("far", 12, 0), ("c", 5, 0), ("b", 1, 10), ("a", 10, 0), ("d", 4, 0)])
        self.assertRegex(found.page("0"), r"\| 1 \| far \| 12 \| 0 \| .* \| no \| serde \|\n\| 2 \| c \| 5 \| 0 \| .* yes")

    def test_what_waits_for_one_library_alone(self):
        found = self.map_of(a={"toml": SERDE + 'tokio = "1"\n', "lib.rs": "mod b;\nmod c;\n", "b.rs": EDGE,
                               "c.rs": EDGE + "use tokio::net;\n"})
        self.assertEqual((found.alone(), found.alone({"serde"})), ({"serde": 1}, {"tokio": 2}))

    def test_an_empty_crate_goes_over_as_it_is(self):
        found = self.map_of(["b"], a={"lib.rs": ""}, b={"lib.rs": "fn a() {}\n"})
        self.assertEqual((found.as_it_is, found.steps), (["a"], []))
        self.assertIn("- `a`, 0 lines: is so\n", found.page("0"))

    def test_the_page_belongs_to_a_commit(self):
        self.map_of(["a"], a={"lib.rs": ""})
        git = ["git", "-C", self.root, "-c", "user.name=a", "-c", "user.email=a@example.com"]
        subprocess.check_call([*git, "init", "-q"])
        for option, lines, commit, wrong in (("--write", 1, True, ""), ("--check", 1, True, ""),
                                             ("--check", 2, False, "no commit"), ("--check", 2, True, "is not the page")):
            (self.root / "crates/a/src/lib.rs").write_text("\n" * lines)
            for words in (["add", "."], ["commit", "-q", "--allow-empty", "-m", "a"]) if commit else ():
                subprocess.check_call([*git, *words])
            with (self.subTest(option, lines=lines, commit=commit), contextlib.redirect_stdout(io.StringIO()),
                  self.assertRaisesRegex(SystemExit, wrong) if wrong else contextlib.nullcontext()):
                rattle_map.main([option], self.root)


if __name__ == "__main__":
    unittest.main()
