// SPDX-License-Identifier: Apache-2.0
//! The pieces of a template between `{{` and `}}` or `{%` and `%}`.
//!
//! Blocks and names are split as in `cave-home-automation`
//! (`src/rules/template.rs`); a piece here also knows its place in the text.

use std::ops::Range;

/// What a piece is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Name,
    /// A text in quotes.
    Text,
    /// A number, with its point and its exponent.
    Number,
    /// One character that is none of these.
    Sign(char),
}

/// A piece of a template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token<'t> {
    pub kind: Kind,
    pub text: &'t str,
    /// Where it stands in the template, in bytes.
    pub place: Range<usize>,
    /// How many brackets are open around it. A bracket stands outside itself.
    pub depth: usize,
}

impl Token<'_> {
    pub fn is(&self, sign: char) -> bool {
        self.kind == Kind::Sign(sign)
    }

    pub fn is_name(&self, name: &str) -> bool {
        self.kind == Kind::Name && self.text == name
    }

    pub const fn opens(&self) -> bool {
        matches!(self.kind, Kind::Sign('(' | '[' | '{'))
    }

    pub const fn closes(&self) -> bool {
        matches!(self.kind, Kind::Sign(')' | ']' | '}'))
    }
}

/// A block of a template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block<'t> {
    /// `{% … %}` and not `{{ … }}`.
    pub is_tag: bool,
    pub tokens: Vec<Token<'t>>,
}

/// The blocks of `template`. Remarks, the text between the blocks and what
/// stands in `raw` are left out.
pub fn blocks(template: &str) -> Vec<Block<'_>> {
    let mut blocks = Vec::new();
    let mut place = 0;
    while let Some(found) = template[place..].find('{') {
        place += found + 1;
        let rest = &template[place..];
        let (is_tag, end) = if rest.starts_with('#') {
            place += rest[1..].find("#}").map_or(rest.len(), |end| end + 3);
            continue;
        } else if rest.starts_with('{') {
            (false, "}}")
        } else if rest.starts_with('%') {
            if let Some(raw) = after_tag(&rest[1..], "raw") {
                place = template.len() - after_raw(raw).len();
                continue;
            }
            (true, "%}")
        } else {
            continue;
        };
        place += 1;
        // `{{-` is only about spaces.
        if template[place..].starts_with(['-', '+']) {
            place += 1;
        }
        let (tokens, after) = block(template, place, end);
        place = after;
        blocks.push(Block { is_tag, tokens });
    }
    blocks
}

/// What comes behind the tag `text` begins in the middle of, if it is `name`
/// and nothing else.
fn after_tag<'t>(text: &'t str, name: &str) -> Option<&'t str> {
    let without_sign = |text: &'t str| text.strip_prefix(['-', '+']).unwrap_or(text);
    let rest = without_sign(text).trim_start().strip_prefix(name)?;
    without_sign(rest.trim_start()).strip_prefix("%}")
}

/// What comes behind the `endraw` in `text`.
fn after_raw(text: &str) -> &str {
    let mut rest = text;
    while let Some((_, inside)) = rest.split_once("{%") {
        if let Some(after) = after_tag(inside, "endraw") {
            return after;
        }
        rest = inside;
    }
    ""
}

/// The tokens from `start` up to `end`, and the place behind it. A block ends
/// only where as many brackets have closed as have opened.
fn block<'t>(template: &'t str, start: usize, end: &str) -> (Vec<Token<'t>>, usize) {
    let mut tokens = Vec::new();
    let mut place = start;
    let mut depth = 0_usize;
    loop {
        let rest = template[place..].trim_start();
        place = template.len() - rest.len();
        let Some(first) = rest.chars().next() else {
            return (tokens, place);
        };
        if depth == 0 && rest.starts_with(end) {
            // The sign before the end, `-%}`, is only about spaces.
            if tokens
                .last()
                .is_some_and(|last: &Token<'_>| last.is('-') || last.is('+'))
            {
                tokens.pop();
            }
            return (tokens, place + end.len());
        }
        let is_letter = |c: char| c.is_alphanumeric() || c == '_';
        let (kind, length) = match first {
            '"' | '\'' => (Kind::Text, quoted(rest, first)),
            '0'..='9' => (Kind::Number, number(rest)),
            c if is_letter(c) => (Kind::Name, word(rest, is_letter)),
            c => (Kind::Sign(c), c.len_utf8()),
        };
        if matches!(first, ')' | ']' | '}') {
            depth = depth.saturating_sub(1);
        }
        tokens.push(Token {
            kind,
            text: &rest[..length],
            place: place..place + length,
            depth,
        });
        if matches!(first, '(' | '[' | '{') {
            depth += 1;
        }
        place += length;
    }
}

/// The length of the word `text` starts with.
fn word(text: &str, belongs: impl Fn(char) -> bool) -> usize {
    text.find(|c| !belongs(c)).unwrap_or(text.len())
}

/// The length of the number `text` starts with: `1`, `1.5`, `1e-3`, `0x1F`.
fn number(text: &str) -> usize {
    let digits = |text: &str| word(text, |c| c.is_ascii_alphanumeric() || c == '_');
    let mut length = digits(text);
    let point = text[length..].strip_prefix('.');
    if let Some(behind) = point.filter(|text| text.starts_with(|c: char| c.is_ascii_digit())) {
        length += 1 + digits(behind);
    }
    let is_exponent = text[..length].ends_with(['e', 'E']) && !text.starts_with("0x");
    if let Some(behind) = text[length..]
        .strip_prefix(['-', '+'])
        .filter(|_| is_exponent)
    {
        length += 1 + digits(behind);
    }
    length
}

/// The length of the text in quotes that `text` starts with.
fn quoted(text: &str, quote: char) -> usize {
    let mut is_escaped = false;
    for (index, c) in text.char_indices().skip(1) {
        if is_escaped {
            is_escaped = false;
        } else if c == '\\' {
            is_escaped = true;
        } else if c == quote {
            return index + 1;
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(template: &str) -> Vec<Vec<&str>> {
        blocks(template)
            .into_iter()
            .map(|block| block.tokens.into_iter().map(|token| token.text).collect())
            .collect()
    }

    #[test]
    fn blocks_end_where_the_engine_ends_them() {
        assert_eq!(
            texts("a { b {{- x.y|z -}} {# {{ no }} #} {%if 'it\\'s }}'%} {{ {'a': {}}[1.5] }}"),
            [
                vec!["x", ".", "y", "|", "z"],
                vec!["if", "'it\\'s }}'"],
                vec!["{", "'a'", ":", "{", "}", "}", "[", "1.5", "]"],
            ]
        );
        assert_eq!(
            texts("{%- raw %}{{ no | here }}{# {% endraw -%}{{ x }}{#}{{ y }}#}{{ 1e-3 }}"),
            [vec!["x"], vec!["1e-3"]]
        );
        assert_eq!(texts("{{ never closed"), [vec!["never", "closed"]]);
    }

    #[test]
    fn a_piece_knows_its_place_and_its_depth() {
        let template = "ü{{ f(a, [b]) }}";
        let blocks = blocks(template);
        let tokens = blocks.first().map_or(&[][..], |block| &block.tokens);
        assert!(tokens.iter().all(|t| &template[t.place.clone()] == t.text));
        let depths: Vec<usize> = tokens.iter().map(|token| token.depth).collect();
        assert_eq!(depths, [0, 0, 1, 1, 1, 2, 1, 0]);
    }
}
