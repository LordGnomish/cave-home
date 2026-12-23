// SPDX-License-Identifier: Apache-2.0
//! Operators that mean the same as in Python.
//!
//! Home Assistant's templates are Python underneath, where a text and a
//! number have no order: `states('sensor.cellar') > 65` is an error, and a
//! condition that ends in an error is not met. The engine has an order for
//! any two values. A text is greater than every number for it, `none` is
//! less, and a number divided by nothing is infinite. A rule would switch
//! something, and nobody would see why.
//!
//! What its operators do cannot be changed. So before the engine reads a
//! template, a call of a function of ours takes the place of each one that
//! differs: `a < b` is read as `__compare(a, '<', b)`, `a + b` as
//! `__sum(a, '+', b)`, `a / b * c` as `__product(a, '/', b, '*', c)`, and
//! `a ** -b` as `__power(a, '**', __minus(1, b))`. A chain stays one call,
//! however long it is. The functions are in [`super::python`].

use super::pieces::{Block, Token, blocks};

/// `__compare(a, '<', b)`, or more of them: `__compare(1, '<', x, '<', 5)`.
pub(super) const COMPARE: &str = "__compare";

/// `__sum(a, '+', b, '-', c)`.
pub(super) const SUM: &str = "__sum";

/// `__product(a, '/', b, '*', c)`.
pub(super) const PRODUCT: &str = "__product";

/// `__power(a, '**', b)`.
pub(super) const POWER: &str = "__power";

/// `__minus(2, a)` for `--a`: how many signs there are, and the value.
pub(super) const MINUS: &str = "__minus";

/// How many brackets can stand inside one another, those of the calls among
/// them. The engine reads them level by level and stops at 150 itself.
const MAX_BRACKETS: usize = 64;

/// One side of a comparison, in pieces and as it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side<'t> {
    pub tokens: Vec<Token<'t>>,
    pub text: &'t str,
}

/// Two values that a template compares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison<'t> {
    pub left: Side<'t>,
    pub operator: &'static str,
    pub right: Side<'t>,
}

/// A template with calls in the place of its operators.
pub struct Written<'t> {
    pub template: String,
    pub comparisons: Vec<Comparison<'t>>,
}

/// Writes calls in the place of the operators of `template`. `None` if too
/// many brackets stand inside one another.
pub fn write(template: &str) -> Option<Written<'_>> {
    let mut written = String::with_capacity(template.len());
    let mut comparisons = Vec::new();
    let mut copied = 0;
    for block in blocks(template) {
        if block.brackets() > MAX_BRACKETS {
            return None;
        }
        let mut writer = Writer {
            template,
            block: &block,
            comparisons: &mut comparisons,
        };
        if let Some((from, to)) = writer.inside() {
            let (start, end) = (writer.start(from), writer.end(to - 1));
            written.push_str(&template[copied..start]);
            written.push_str(&writer.parts(from, to, Writer::is_between, Writer::comparison));
            copied = end;
        }
    }
    written.push_str(&template[copied..]);
    let is_flat = |block: &Block<'_>| block.brackets() <= MAX_BRACKETS;
    blocks(&written).iter().all(is_flat).then_some(Written {
        template: written,
        comparisons,
    })
}

/// Writes one block. All functions take tokens from one index up to another
/// one, of which there is at least one, and return them as text.
struct Writer<'w, 't> {
    template: &'t str,
    block: &'w Block<'t>,
    comparisons: &'w mut Vec<Comparison<'t>>,
}

impl<'t> Writer<'_, 't> {
    fn token(&self, index: usize) -> Option<Token<'t>> {
        self.block.tokens.get(index).copied()
    }

    fn start(&self, index: usize) -> usize {
        self.block.places[index]
    }

    fn end(&self, index: usize) -> usize {
        self.block.places[index] + self.block.tokens[index].len()
    }

    /// The part of the block with values in it: without the name of a tag,
    /// the names a loop fills, and the `-` that takes spaces away at the end.
    fn inside(&self) -> Option<(usize, usize)> {
        let (mut from, mut to) = (0, self.block.tokens.len());
        if matches!(self.token(to.checked_sub(1)?), Some(Token::Sign('-' | '+'))) {
            to -= 1;
        }
        if self.block.is_tag {
            from = 1;
            if self.token(0) == Some(Token::Name("for")) {
                while from < to && self.token(from) != Some(Token::Name("in")) {
                    from += 1;
                }
                from += 1;
                let is_word = to > from && self.token(to - 1) == Some(Token::Name("recursive"));
                if is_word && self.ends_a_value(to - 2) {
                    to -= 1;
                }
            }
        }
        (from < to).then_some((from, to))
    }

    /// The index behind the token at `index`, or behind the brackets that
    /// open there.
    fn behind(&self, index: usize, to: usize) -> usize {
        let mut open = 0_usize;
        let end = self.block.tokens[index..to].iter().position(|token| {
            match token {
                Token::Sign('(' | '[' | '{') => open += 1,
                Token::Sign(')' | ']' | '}') => open = open.saturating_sub(1),
                _ => {}
            }
            open == 0
        });
        end.map_or(to, |end| index + end + 1)
    }

    /// Whether the tokens at `index` and behind it are the signs `first` and
    /// `second` without a space between them.
    fn is_double(&self, index: usize, first: char, second: char) -> bool {
        self.token(index) == Some(Token::Sign(first))
            && self.token(index + 1) == Some(Token::Sign(second))
            && self.start(index + 1) == self.end(index)
    }

    /// Whether the name at `index` belongs to what stands before it: a field
    /// (`a.in`), a filter or a test (`a is in b`).
    fn belongs(&self, index: usize) -> bool {
        let before = |steps: usize| index.checked_sub(steps).and_then(|i| self.token(i));
        match before(1) {
            Some(Token::Sign('.' | '|') | Token::Name("is")) => true,
            Some(Token::Name("not")) => before(2) == Some(Token::Name("is")),
            _ => false,
        }
    }

    /// Commas, colons, `=`, `if`, `else`, `and`, `or` and `not` stand between
    /// values that have nothing to do with one another.
    fn is_between(&self, index: usize) -> bool {
        match self.block.tokens[index] {
            Token::Sign(',' | ':') => true,
            Token::Sign('=') => {
                let doubles = |first: usize| {
                    ['=', '!', '<', '>']
                        .into_iter()
                        .any(|sign| self.is_double(first, sign, '='))
                };
                !doubles(index) && !index.checked_sub(1).is_some_and(doubles)
            }
            Token::Name("if" | "else" | "and" | "or") => !self.belongs(index),
            Token::Name("not") => {
                !self.belongs(index) && self.token(index + 1) != Some(Token::Name("in"))
            }
            _ => false,
        }
    }

    /// `~` puts two values together as texts, which is the same for both.
    fn is_joining(&self, index: usize) -> bool {
        self.block.tokens[index] == Token::Sign('~')
    }

    /// The `+` or `-` at `index`, if it stands between two values and not in
    /// front of one.
    fn adding(&self, index: usize) -> Option<(&'static str, usize)> {
        let operator = match self.block.tokens[index] {
            Token::Sign('+') => "+",
            Token::Sign('-') => "-",
            _ => return None,
        };
        let before = index.checked_sub(1)?;
        self.ends_a_value(before).then_some((operator, 1))
    }

    /// Whether a value can end with the token at `index`.
    fn ends_a_value(&self, index: usize) -> bool {
        match self.token(index) {
            Some(Token::Name("if" | "else" | "and" | "or" | "not" | "in" | "is")) => {
                self.belongs(index)
            }
            Some(Token::Sign(sign)) => matches!(sign, ')' | ']' | '}'),
            Some(_) => true,
            None => false,
        }
    }

    /// The tokens from `from` to `to` with every part of them that has none
    /// between it and the next written by `write`.
    fn parts(
        &mut self,
        from: usize,
        to: usize,
        is_between: impl Fn(&Self, usize) -> bool,
        write: impl Fn(&mut Self, usize, usize) -> String,
    ) -> String {
        let mut written = String::new();
        let mut copied = self.start(from);
        let (mut part, mut index) = (from, from);
        while index <= to {
            if index < to && !is_between(self, index) {
                index = self.behind(index, to);
                continue;
            }
            if part < index {
                written.push_str(&self.template[copied..self.start(part)]);
                written.push_str(&write(self, part, index));
                copied = self.end(index - 1);
            }
            index += 1;
            part = index;
        }
        written.push_str(&self.template[copied..self.end(to - 1)]);
        written
    }

    /// The comparison that begins at `index`, and how many tokens it has.
    fn comparing(&self, index: usize) -> Option<(&'static str, usize)> {
        for (sign, operator) in [('<', "<="), ('>', ">="), ('=', "=="), ('!', "!=")] {
            if self.is_double(index, sign, '=') {
                return Some((operator, 2));
            }
        }
        match self.block.tokens[index] {
            Token::Sign('<') => Some(("<", 1)),
            Token::Sign('>') => Some((">", 1)),
            Token::Name("in") if !self.belongs(index) => Some(("in", 1)),
            Token::Name("not")
                if !self.belongs(index) && self.token(index + 1) == Some(Token::Name("in")) =>
            {
                Some(("not in", 2))
            }
            _ => None,
        }
    }

    fn comparison(&mut self, from: usize, to: usize) -> String {
        self.chain(from, to, COMPARE, Self::comparing, Self::sum)
    }

    fn sum(&mut self, from: usize, to: usize) -> String {
        self.chain(from, to, SUM, Self::adding, Self::text)
    }

    fn text(&mut self, from: usize, to: usize) -> String {
        self.parts(from, to, Self::is_joining, Self::product)
    }

    /// The sign at `index` that multiplies or divides, and its length.
    fn multiplying(&self, index: usize) -> Option<(&'static str, usize)> {
        if self.is_double(index, '*', '*') {
            // A power belongs to one factor.
            return None;
        }
        let is_power = index > 0 && self.is_double(index - 1, '*', '*');
        match self.block.tokens[index] {
            _ if self.is_double(index, '/', '/') => Some(("//", 2)),
            Token::Sign('/') => Some(("/", 1)),
            Token::Sign('%') => Some(("%", 1)),
            Token::Sign('*') if !is_power => Some(("*", 1)),
            _ => None,
        }
    }

    fn product(&mut self, from: usize, to: usize) -> String {
        self.chain(from, to, PRODUCT, Self::multiplying, Self::power)
    }

    /// The `**` at `index`.
    fn raising(&self, index: usize) -> Option<(&'static str, usize)> {
        self.is_double(index, '*', '*').then_some(("**", 2))
    }

    fn power(&mut self, from: usize, to: usize) -> String {
        self.chain(from, to, POWER, Self::raising, Self::signed)
    }

    /// A value with the signs in front of it. They belong to the value with
    /// its fields and arguments, and not to the filters and tests behind it:
    /// `-a.b|round` is `(-(a.b))|round`. (The engine reads `(-a).b`.)
    fn signed(&mut self, from: usize, to: usize) -> String {
        let is_minus = |index: &usize| self.block.tokens[*index] == Token::Sign('-');
        let signs = (from..to).take_while(is_minus).count();
        let value = from + signs;
        if signs == 0 || value == to {
            return self.operand(from, to);
        }
        let mut behind = self.behind(value, to);
        while behind < to
            && !matches!(
                self.token(behind),
                Some(Token::Sign('|') | Token::Name("is"))
            )
        {
            behind = self.behind(behind, to);
        }
        let inside = self.operand(value, behind);
        let rest = if behind < to {
            format!(" {}", self.operand(behind, to))
        } else {
            String::new()
        };
        format!("{MINUS}({signs}, {inside}){rest}")
    }

    /// The tokens as a call of `function` if there is an operator in them.
    /// `find` finds one, and `write` writes what stands between them.
    fn chain(
        &mut self,
        from: usize,
        to: usize,
        function: &str,
        find: impl Fn(&Self, usize) -> Option<(&'static str, usize)>,
        write: impl Fn(&mut Self, usize, usize) -> String,
    ) -> String {
        let (mut operands, mut operators) = (Vec::new(), Vec::new());
        let (mut part, mut index) = (from, from);
        while index < to {
            if let Some((operator, length)) = find(self, index) {
                operands.push((part, index));
                operators.push(operator);
                index += length;
                part = index;
            } else {
                index = self.behind(index, to);
            }
        }
        operands.push((part, to));
        // Where a value is missing the engine says so.
        if operators.is_empty() || operands.iter().any(|(first, last)| first >= last) {
            return write(self, from, to);
        }
        if function == COMPARE {
            for (pair, operator) in operands.windows(2).zip(&operators) {
                let side = |(first, last): (usize, usize)| Side {
                    tokens: self.block.tokens[first..last].to_vec(),
                    text: &self.template[self.start(first)..self.end(last - 1)],
                };
                let comparison = Comparison {
                    left: side(pair[0]),
                    operator,
                    right: side(pair[1]),
                };
                self.comparisons.push(comparison);
            }
        }
        let mut written = format!("{function}(");
        for (index, (first, last)) in operands.into_iter().enumerate() {
            if index > 0 {
                written.push_str(", '");
                written.push_str(operators[index - 1]);
                written.push_str("', ");
            }
            written.push_str(&write(self, first, last));
        }
        written.push(')');
        written
    }

    /// The tokens as they stand there, with everything in brackets written
    /// anew.
    fn operand(&mut self, from: usize, to: usize) -> String {
        let mut written = String::new();
        let mut copied = self.start(from);
        let mut index = from;
        while index < to {
            let behind = self.behind(index, to);
            let is_closed = matches!(self.block.tokens[behind - 1], Token::Sign(')' | ']' | '}'));
            let last = if is_closed { behind - 1 } else { behind };
            if index + 1 < last {
                written.push_str(&self.template[copied..self.start(index + 1)]);
                written.push_str(&self.parts(index + 1, last, Self::is_between, Self::comparison));
                copied = self.end(last - 1);
            }
            index = behind;
        }
        written.push_str(&self.template[copied..self.end(to - 1)]);
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::collection::vec;
    use proptest::prelude::*;
    use proptest::sample::select;

    /// Pieces of an expression, those that make one more often.
    const PIECES: &[&str] = &[
        "a",
        "b.c",
        "1",
        "2.5",
        "1e-3",
        "'x'",
        "f(a)",
        "[a, b][0]",
        "(a)",
        "a",
        "b",
        "-",
        "- ",
        " + ",
        " - ",
        " * ",
        " / ",
        " // ",
        " % ",
        " ** ",
        " ~ ",
        " < ",
        " <= ",
        "==",
        " != ",
        ">",
        " in ",
        " not in ",
        "not ",
        " and ",
        " or ",
        " if ",
        " else ",
        " is odd",
        " is not odd",
        " is in [a]",
        "|abs",
        "|f(a < b, c=-1)",
        "(",
        ")",
        "[",
        "]",
        "{'a': ",
        "}",
        ", ",
        ".a",
        " ",
    ];

    fn written(template: &str) -> String {
        write(template).map_or_else(|| "too deep".into(), |written| written.template)
    }

    #[test]
    fn a_call_takes_the_place_of_an_operator() {
        for (template, expected) in [
            ("{{ a < 5 }}", "{{ __compare(a, '<', 5) }}"),
            ("{{a<=5}}", "{{__compare(a, '<=', 5)}}"),
            ("{{ 1 < a < 5 }}", "{{ __compare(1, '<', a, '<', 5) }}"),
            ("{{ a == b != c }}", "{{ __compare(a, '==', b, '!=', c) }}"),
            (
                "{{ a in b and c not in d }}",
                "{{ __compare(a, 'in', b) and __compare(c, 'not in', d) }}",
            ),
            (
                "{{ not a > b or c }}",
                "{{ not __compare(a, '>', b) or c }}",
            ),
            ("{{ a / b * 2 }}", "{{ __product(a, '/', b, '*', 2) }}"),
            ("{{ a // b % c }}", "{{ __product(a, '//', b, '%', c) }}"),
            (
                "{{ 1 + a / b - 2 }}",
                "{{ __sum(1, '+', __product(a, '/', b), '-', 2) }}",
            ),
            (
                "{{ a + b > c ~ d * e }}",
                "{{ __compare(__sum(a, '+', b), '>', c ~ __product(d, '*', e)) }}",
            ),
            ("{{ a|f - 1 ~ b }}", "{{ __sum(a|f, '-', 1 ~ b) }}"),
            (
                "{{ f(a < b, c=d > e)|g(h / 2) }}",
                "{{ f(__compare(a, '<', b), c=__compare(d, '>', e))|g(__product(h, '/', 2)) }}",
            ),
            (
                "{{ [a < b, {'c': d >= e}][0] }}",
                "{{ [__compare(a, '<', b), {'c': __compare(d, '>=', e)}][0] }}",
            ),
            (
                "{{ a if b < c else d > e }}",
                "{{ a if __compare(b, '<', c) else __compare(d, '>', e) }}",
            ),
            (
                "{{ a is lt 5 == b }}",
                "{{ __compare(a is lt 5, '==', b) }}",
            ),
            (
                "{%- if a|float(0) > 5 -%}",
                "{%- if __compare(a|float(0), '>', 5) -%}",
            ),
            (
                "{% for a in b if a < 5 recursive %}",
                "{% for a in b if __compare(a, '<', 5) recursive %}",
            ),
            ("{% set a = b < c %}", "{% set a = __compare(b, '<', c) %}"),
            ("{{ 1e-3 / 2.5 }}", "{{ __product(1e-3, '/', 2.5) }}"),
        ] {
            assert_eq!(written(template), expected);
        }
    }

    #[test]
    fn a_sign_belongs_to_the_value_behind_it() {
        for (template, expected) in [
            ("{{ -a }}", "{{ __minus(1, a) }}"),
            ("{{ - - -5 }}", "{{ __minus(3, 5) }}"),
            ("{{ -a.b(c)[0]|abs }}", "{{ __minus(1, a.b(c)[0]) |abs }}"),
            ("{{ -a is odd }}", "{{ __minus(1, a) is odd }}"),
            ("{{ 2 - -a }}", "{{ __sum(2, '-', __minus(1, a)) }}"),
            ("{{ a * -b }}", "{{ __product(a, '*', __minus(1, b)) }}"),
            ("{{ a ** -b }}", "{{ __power(a, '**', __minus(1, b)) }}"),
            (
                "{{ a if -b else -c }}",
                "{{ a if __minus(1, b) else __minus(1, c) }}",
            ),
            ("{{ a in -b }}", "{{ __compare(a, 'in', __minus(1, b)) }}"),
        ] {
            assert_eq!(written(template), expected);
        }
    }

    #[test]
    fn everything_else_stays_as_it_is() {
        for template in [
            "a < b {# {{ a < b }} #} {% raw %}{{ a / b }}{% endraw %}",
            "{{ a is in b }}{{ a is not in [1] }}{{ a.in }}{{ a is not none }}",
            "{{ 'a < b' ~ \"a / b\" }}{{ a ~ c }}",
            "{% for a, b in c.items() %}{% else %}{% endfor %}",
            "{{ a <  }}{{ < a }}{{ a / }}{{ - }}{{ }}{% %}{{ (a }}",
            "{{ a(b=c, d='e')|f[1:2] }}{% set x, y = 1, 2 %}{%- if a -%}",
        ] {
            assert_eq!(written(template), template);
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        /// What the engine can read it can read with calls in it as well.
        #[test]
        fn a_template_that_can_be_read_stays_one(
            pieces in vec(select(PIECES), 0..16),
            around in select(vec![
                ("{{ ", " }}"),
                ("{{-", "-}}"),
                ("{% if ", " %}{% endif %}"),
                ("{% set t = ", " -%}"),
                ("{% for t in ", " %}{% endfor %}"),
                ("{% for t in a if ", " recursive %}{% endfor %}"),
            ]),
        ) {
            let template = format!("{}{}{}", around.0, pieces.concat(), around.1);
            let engine = minijinja::Environment::new();
            // The engine takes `and` for a name where a value has to stand.
            let is_word = |name: &String| {
                matches!(name.as_str(), "if" | "else" | "and" | "or" | "not" | "in" | "is")
            };
            let is_one = engine
                .template_from_str(&template)
                .is_ok_and(|read| !read.undeclared_variables(false).iter().any(is_word));
            if is_one {
                let written = written(&template);
                let read = engine.template_from_str(&written);
                prop_assert!(read.is_ok(), "{template}\n{written}");
            }
        }
    }

    #[test]
    fn brackets_have_an_end() {
        let deep = |n: usize| format!("{{{{ {}1 < 2{} }}}}", "(".repeat(n), ")".repeat(n));
        // The comparison becomes a call with brackets of its own.
        assert!(write(&deep(MAX_BRACKETS - 1)).is_some());
        assert!(write(&deep(MAX_BRACKETS)).is_none());
        assert!(write(&deep(100_000)).is_none());
    }
}
