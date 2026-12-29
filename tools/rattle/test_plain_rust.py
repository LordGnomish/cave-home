#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""What `plain_rust.py` leaves out, and that it changes nothing else."""

import pathlib
import subprocess
import sys
import tempfile
import textwrap
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from plain_rust import Refused, formatted, plain  # noqa: E402

SCRIPT = pathlib.Path(__file__).resolve().parent / "plain_rust.py"


class LeavesOut(unittest.TestCase):
    def gives(self, rattle, rust):
        self.assertEqual(formatted(plain(textwrap.dedent(rattle))), rust)

    def test_the_clauses_of_a_function(self):
        self.gives(
            """
            /// The larger one.
            #[must_use]
            #[total]
            pub const fn larger(x: u8, y: u8) -> u8
                ensures { result ≡ specs.larger x y }
                ensures by_hand { x ≤ result × (y ≤ result → { ⊤ }) }
            {
                if x < y { y } else { x }
            }

            #[total]
            fn half(x: u8) -> u8
                requires { x % 2 ≡ 0 }
                ensures { result + result ≡ x }
            {
                x / 2
            }
            """,
            "/// The larger one.\n"
            "#[must_use]\n"
            "pub const fn larger(x: u8, y: u8) -> u8 {\n"
            "    if x < y { y } else { x }\n"
            "}\n"
            "\n"
            "fn half(x: u8) -> u8 {\n"
            "    x / 2\n"
            "}\n",
        )

    def test_a_clause_of_several_lines_with_braces_and_remarks_in_it(self):
        self.gives(
            """
            #[total]
            fn one() -> u8
                ensures {
                    -- not the end: }
                    elim result [ 1 ↦ record { a = "}"; } | _ ↦ ⊥ ]
                }
            { 1 }
            """,
            "fn one() -> u8 {\n    1\n}\n",
        )

    def test_a_function_without_a_result_and_a_condition_on_types(self):
        self.gives(
            """
            #[total]
            fn put<T>(place: &mut T, it: T)
            where
                T: Copy,
                ensures { place.new ≡ it }
            {
                *place = it;
            }
            """,
            "fn put<T>(place: &mut T, it: T)\nwhere\n    T: Copy,\n{\n    *place = it;\n}\n",
        )

    def test_what_is_ghost(self):
        self.gives(
            """
            use std::marker::Model;

            ghost { from std.List use map };

            #[derive(Debug, Clone, Drop)]
            pub struct Even {
                /// It is even.
                n: u8,
                ghost even: { n % 2 ≡ 0 },
            }

            impl Model for Even {
                ghost Value = { ℕ };
                // As a number.
                ghost Even = { λ n. n };
            }

            #[derive(Drop)]
            struct Other(u8);

            #[derive(Drop, Clone)]
            struct Third(u8);

            fn both(a: u8, b: u8) -> u8 {
                let (left, right) = (a / 2, b / 2);
                prove! { left + right < 256 };
                left + right
            }
            """,
            "#[derive(Debug, Clone)]\n"
            "pub struct Even {\n"
            "    /// It is even.\n"
            "    n: u8,\n"
            "}\n"
            "\n"
            "struct Other(u8);\n"
            "\n"
            "#[derive(Clone)]\n"
            "struct Third(u8);\n"
            "\n"
            "fn both(a: u8, b: u8) -> u8 {\n"
            "    let (left, right) = (a / 2, b / 2);\n"
            "    left + right\n"
            "}\n",
        )

    def test_marks_of_the_crate_and_lines_for_whoever_reads_the_proof(self):
        self.gives(
            """
            //! What decides.
            #![targets("x86_64-linux")]
            #![total]
            #![forbid(unsafe_code)]

            //~ The names are those of specs/Lib.antt.
            #[never_panics]
            fn nothing() {}
            """,
            "//! What decides.\n#![forbid(unsafe_code)]\n\nfn nothing() {}\n",
        )


class LeavesAlone(unittest.TestCase):
    def test_a_file_of_plain_rust(self):
        rust = (
            "impl<'a> Iterator for Words<'a> {\n"
            "    type Item = &'a str;\n"
            "\n"
            "    /// `ensures { this }` stays.\n"
            "    fn next(&mut self) -> Option<Self::Item> {\n"
            "        self.0.trim(b'\\'', '{', '\\u{7b}');\n"
            '        let text = "ghost { ≡ } \\" #[total]";\n'
            '        let raw = r#"prove! { "x" };"#;\n'
            "        self.0.find(|word| *word != text && *word != raw)\n"
            "    }\n"
            "}\n"
        )
        self.assertEqual(formatted(plain(rust)), rust)

    def test_an_impl_that_is_no_model(self):
        rust = "impl Default for Model {\n    fn default() -> Self {\n        Self\n    }\n}\n"
        self.assertEqual(formatted(plain(rust)), rust)


class Refuses(unittest.TestCase):
    def refuses(self, rattle, why):
        with self.assertRaisesRegex(Refused, why):
            formatted(plain(rattle))

    def test_what_it_does_not_know(self):
        self.refuses("#[total]\nfn a() ensures { ⊤ };", "was expected")
        self.refuses("#[total]\nfn a() ensures { ⊤ {}", "a brace is not closed")
        self.refuses("fn a() {\n    ghost x + 1;\n}", "line 2: this ghost is not known")
        self.refuses("impl Model for A { fn a() {} }", "a Model has only what is ghost")
        self.refuses("fn a() { let x = 1; /* here */ }", "a comment is written with //")
        self.refuses("fn a() -> bool { b ≡ true }", "is left, and belongs to a proof")
        self.refuses("fn a( {}", "rustfmt does not take it")

    def test_a_promise_that_holds_only_under_a_condition(self):
        """Rust that nobody has proved calls what comes out, and knows of no condition."""
        no_end = "`a` promises something, and nothing says that it ends"
        self.refuses("pub fn a() -> u8 ensures { ⊤ } { 1 }", "line 1: " + no_end)
        self.refuses("#[never_panics]\nfn a() -> u8 ensures { ⊤ } { 1 }", "line 2: " + no_end)
        self.refuses("#[total]\nfn b() {}\nfn a(x: [u8; 2]) ensures { ⊤ } {}", "line 3: " + no_end)
        self.refuses("fn a() total_if { ⊤ } {}", "`total_if` is a condition")
        self.refuses("#[total]\nfn a() panics_only_if { ⊥ } {}", "`panics_only_if` is a condition")
        self.refuses("fn b() { let c = |x: u8| ensures { ⊤ } { x }; }", "a closure promises something")

    def test_a_condition_for_somebody_who_does_not_know_it(self):
        asks = "`a` asks something of whoever calls it, and others can"
        for others in (
            "#[total]\npub fn a(x: u8) requires { x < 9 } {}",
            "#[total]\npub(crate) const fn a(x: u8) requires { x < 9 } {}",
            "trait B {\n    #[total]\n    fn a(&self) requires { ⊤ };\n}",
            "impl<'a> B for C<'a> {\n    #[total]\n    fn a(&self) requires { ⊤ } {}\n}",
        ):
            self.refuses(others, asks)
        own = "impl C {\n    #[total]\n    fn a(x: u8) requires { x < 9 } {}\n}\n"
        self.assertEqual(formatted(plain(own)), "impl C {\n    fn a(x: u8) {}\n}\n")

    def test_a_promise_about_a_type_that_somebody_else_brings(self):
        brings = "`a` promises something about a type that others bring"
        for others in (
            "#[total]\npub fn a<T: Ord>(x: T) ensures { ⊤ } {}",
            "#[total]\npub fn a(x: impl Ord) ensures { ⊤ } {}",
            "#[total]\npub fn a(x: &dyn Ord) ensures { ⊤ } {}",
            "impl<'a, T> C<'a, T> {\n    #[total]\n    pub fn a(&self) ensures { ⊤ } {}\n}",
        ):
            self.refuses(others, brings)
        own = "impl<'a> C<'a> {\n    #[total]\n    pub fn a<const N: usize>(x: [u8; N]) ensures { ⊤ } {}\n}\n"
        self.assertEqual(
            formatted(plain(own)), "impl<'a> C<'a> {\n    pub fn a<const N: usize>(x: [u8; N]) {}\n}\n"
        )

    def test_what_was_left_out_does_not_count_for_what_follows(self):
        after = "impl A {\n    #[total]\n    pub fn a(&self) ensures { ⊤ } {}\n}\n"
        for ghost in (
            "impl<'a> Model for A<'a> {\n    ghost Value = { ℕ };\n}\n",
            "use core::marker::Model;\n",
            "ghost { from Rattle.a.specs use a };\n",
        ):
            self.assertEqual(formatted(plain(ghost + after)), "impl A {\n    pub fn a(&self) {}\n}\n")

    def test_a_rule_of_a_type_that_others_can_break(self):
        breaks = "others can make one that breaks this rule"
        self.refuses("pub struct A { pub n: u8, ghost even: { n % 2 ≡ 0 }, }", breaks)
        self.refuses("pub struct A { ghost even: { n % 2 ≡ 0 }, m: u8, pub n: u8 }", breaks)
        self.refuses("pub enum A { B { n: u8, ghost even: { n % 2 ≡ 0 }, }, C }", breaks)

    def test_a_word_of_a_clause_is_no_name(self):
        self.refuses("fn a() { let ensures = 1; }", "a closure promises something|was expected")


class Program(unittest.TestCase):
    def run_it(self, *arguments):
        return subprocess.run(
            [sys.executable, "-I", str(SCRIPT), *map(str, arguments)],
            capture_output=True, text=True, check=False,
        )

    def test_it_writes_the_files_and_says_when_they_are_others(self):
        with tempfile.TemporaryDirectory() as folder:
            source, target = pathlib.Path(folder, "rattle"), pathlib.Path(folder, "src")
            (source / "deep").mkdir(parents=True)
            (source / "deep" / "one.rt").write_text("#[total]\nfn one() {}\n")
            (source / "two.rt").write_text("mod three;\n")
            (source / "lib.rt").write_text("mod deep;\n")
            missing = self.run_it("--check", source, target)
            self.assertEqual(missing.returncode, 1)
            self.assertIn("one.rs is not what", missing.stderr)
            self.assertFalse(target.exists())

            self.assertEqual(self.run_it(source, target).returncode, 0)
            self.assertEqual((target / "deep" / "one.rs").read_text(), "fn one() {}\n")
            self.assertEqual(self.run_it("--check", source, target).returncode, 0)

            # The root of the Rust crate has its own list of modules.
            self.assertFalse((target / "lib.rs").exists())

            (target / "two.rs").write_text("mod three; // by hand\n")
            changed = self.run_it("--check", source, target)
            self.assertEqual(changed.returncode, 1)
            self.assertIn("two.rs is not what", changed.stderr)

    def test_the_tests_of_a_file_are_named_in_it(self):
        with tempfile.TemporaryDirectory() as folder:
            source, target = pathlib.Path(folder, "rattle"), pathlib.Path(folder, "src")
            source.mkdir()
            (source / "one.rt").write_text("#[total]\nfn one() {}\n")
            (source / "two.rt").write_text("fn two() {}\n")
            (target / "one").mkdir(parents=True)
            (target / "one" / "tests.rs").write_text("use super::one;\n")

            self.assertEqual(self.run_it(source, target).returncode, 0)
            self.assertEqual((target / "one.rs").read_text(), "fn one() {}\n\n#[cfg(test)]\nmod tests;\n")
            self.assertEqual((target / "two.rs").read_text(), "fn two() {}\n")
            self.assertEqual(self.run_it("--check", source, target).returncode, 0)

    def test_what_is_made_of_nothing_is_no_part_of_it(self):
        with tempfile.TemporaryDirectory() as folder:
            source, target = pathlib.Path(folder, "rattle"), pathlib.Path(folder, "src")
            source.mkdir()
            (source / "one.rt").write_text("#[total]\nfn one() {}\n")
            (source / "lib.rt").write_text("extern crate std as core;\n\npub mod one;\n")
            root = "//! Words.\n#![no_std]\n\npub mod one;\n\npub use one::one;\n"
            (target / "one").mkdir(parents=True)
            (target / "one" / "tests.rs").write_text("use super::one;\n")
            (target / "lib.rs").write_text(root)
            self.assertEqual(self.run_it(source, target).returncode, 0)
            self.assertEqual(self.run_it("--check", source, target).returncode, 0)

            for name, text, said in (
                ("two.rs", "pub fn two() {}\n", "two.rs is made of nothing that is proved"),
                ("one/deep.rs", "fn deep() {}\n", "deep.rs is made of nothing that is proved"),
                ("lib.rs", root + "pub fn by_hand() {}\n", "lib.rs has more than names"),
                ("lib.rs", root + 'include!("more.txt");\n', "lib.rs has more than names"),
                ("lib.rs", root.replace("pub mod", '#[path = "two.rs"]\npub mod'), "lib.rs has more than names"),
                ("lib.rs", root.replace("pub mod one;\n", ""), "lib.rs names other modules"),
            ):
                with self.subTest(name, text=text):
                    (target / name).write_text(text)
                    more = self.run_it("--check", source, target)
                    self.assertEqual(more.returncode, 1)
                    self.assertIn(said, more.stderr)
                (target / "lib.rs").write_text(root)
                for one in ("two.rs", "one/deep.rs"):
                    (target / one).unlink(missing_ok=True)

    def test_a_folder_without_rattle_is_a_mistake(self):
        with tempfile.TemporaryDirectory() as folder:
            self.assertEqual(self.run_it("--check", folder, folder).returncode, 2)
        self.assertEqual(self.run_it().returncode, 2)


if __name__ == "__main__":
    unittest.main()
