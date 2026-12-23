// SPDX-License-Identifier: Apache-2.0
//! The pieces of a template, cut where the engine cuts them.

/// A piece of a template between `{{` and `}}` or `{%` and `%}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Token<'t> {
    Name(&'t str),
    /// A text, with its quotes.
    Text(&'t str),
    Number(&'t str),
    Sign(char),
}

impl<'t> Token<'t> {
    /// How many bytes of the template it takes.
    pub(super) const fn len(self) -> usize {
        match self {
            Self::Name(text) | Self::Text(text) | Self::Number(text) => text.len(),
            Self::Sign(sign) => sign.len_utf8(),
        }
    }

    /// What stands in the quotes, if this is a text.
    pub(crate) fn quoted(self) -> Option<&'t str> {
        match self {
            Self::Text(text) => text.get(1..text.len().checked_sub(1)?),
            _ => None,
        }
    }
}

/// What stands between `{{` and `}}`, or between `{%` and `%}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Block<'t> {
    /// `{% … %}`: the first token says what it does.
    pub is_tag: bool,
    pub tokens: Vec<Token<'t>>,
    /// Where in the template each token begins.
    pub places: Vec<usize>,
}

impl Block<'_> {
    /// How many brackets stand inside one another.
    pub(crate) fn brackets(&self) -> usize {
        let mut open = 0_usize;
        let mut most = 0;
        for token in &self.tokens {
            match token {
                Token::Sign('(' | '[' | '{') => open += 1,
                Token::Sign(')' | ']' | '}') => open = open.saturating_sub(1),
                _ => {}
            }
            most = most.max(open);
        }
        most
    }
}

/// The blocks of a template. Remarks, the text between the blocks and what
/// stands in `raw` are left out.
///
/// It follows the engine closely enough that the tokens are never fewer than
/// the engine looks at, also where the template has a mistake in it.
pub(crate) fn blocks(template: &str) -> Vec<Block<'_>> {
    let mut blocks = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        rest = &rest[start + 1..];
        let (inside, end) = if let Some(remark) = rest.strip_prefix('#') {
            rest = remark.split_once("#}").map_or("", |(_, after)| after);
            continue;
        } else if let Some(inside) = rest.strip_prefix('{') {
            (inside, "}}")
        } else if let Some(inside) = rest.strip_prefix('%') {
            if let Some(raw) = after_tag(inside, "raw") {
                rest = after_raw(raw);
                continue;
            }
            (inside, "%}")
        } else {
            continue;
        };
        // `{{-` is only about spaces.
        let inside = inside.strip_prefix(['-', '+']).unwrap_or(inside);
        let (block, after) = block(template, inside, end);
        rest = after;
        blocks.push(block);
    }
    blocks
}

/// What comes behind the block that `text` begins in the middle of, if it is
/// `name` and nothing else.
fn after_tag<'t>(text: &'t str, name: &str) -> Option<&'t str> {
    let is_space = |c: char| c.is_ascii_whitespace();
    let without_sign = |text: &'t str| text.strip_prefix(['-', '+']).unwrap_or(text);
    let name = without_sign(text)
        .trim_start_matches(is_space)
        .strip_prefix(name)?;
    without_sign(name.trim_start_matches(is_space)).strip_prefix("%}")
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

/// The tokens of `text`, which is an end of `template`, up to `end`, and what
/// comes behind it. As in the engine, a block ends only where as many
/// brackets have closed as have opened.
fn block<'t>(template: &str, text: &'t str, end: &str) -> (Block<'t>, &'t str) {
    let mut block = Block {
        is_tag: end == "%}",
        tokens: Vec::new(),
        places: Vec::new(),
    };
    let mut rest = text;
    let mut balance = 0_isize;
    loop {
        rest = rest.trim_start();
        let Some(first) = rest.chars().next() else {
            return (block, rest);
        };
        if balance == 0 {
            if let Some(after) = rest.strip_prefix(end) {
                return (block, after);
            }
        }
        let is_letter = |c: char| c.is_alphanumeric() || c == '_';
        let length = match first {
            '"' | '\'' => quoted(rest, first),
            '0'..='9' => number(rest),
            c if is_letter(c) => word(rest, is_letter),
            c => c.len_utf8(),
        };
        block.places.push(template.len() - rest.len());
        let (token, after) = rest.split_at(length);
        rest = after;
        balance += match first {
            '(' | '[' | '{' => 1,
            ')' | ']' | '}' => -1,
            _ => 0,
        };
        block.tokens.push(match first {
            '"' | '\'' => Token::Text(token),
            '0'..='9' => Token::Number(token),
            c if is_letter(c) => Token::Name(token),
            c => Token::Sign(c),
        });
    }
}

/// The length of the word `text` starts with.
fn word(text: &str, belongs: impl Fn(char) -> bool) -> usize {
    text.find(|c| !belongs(c)).unwrap_or(text.len())
}

/// The length of the number `text` starts with: `0x1F`, `1_000`, `2.5`, `1e-3`.
fn number(text: &str) -> usize {
    let bytes = text.as_bytes();
    let is_digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    let is_name = |at: usize| {
        let next = text.get(at..).and_then(|rest| rest.chars().next());
        next.is_some_and(|c| c.is_alphabetic() || c == '_')
    };
    if let Some(b"0b" | b"0B" | b"0o" | b"0O" | b"0x" | b"0X") = bytes.get(..2) {
        let is_hex = matches!(bytes[1], b'x' | b'X');
        let digits = bytes[2..]
            .iter()
            .take_while(|b| b.is_ascii_digit() || **b == b'_' || (is_hex && b.is_ascii_hexdigit()));
        return 2 + digits.count();
    }
    let (mut at, mut has_point, mut has_power) = (0, false, false);
    while let Some(byte) = bytes.get(at) {
        match byte {
            b'0'..=b'9' | b'_' => {}
            b'.' if !has_point && !has_power => {
                let is_power = matches!(bytes.get(at + 1), Some(b'e' | b'E'))
                    && (is_digit(at + 2) || matches!(bytes.get(at + 2), Some(b'+' | b'-')));
                // `1.real` is a number and a name.
                if is_name(at + 1) && !is_power {
                    break;
                }
                has_point = true;
            }
            b'e' | b'E' if !has_power => {
                has_power = true;
                if matches!(bytes.get(at + 1), Some(b'+' | b'-')) {
                    at += 1;
                }
            }
            _ => break,
        }
        at += 1;
    }
    at
}

/// The length of the text in quotes that `text` starts with.
fn quoted(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (index, c) in text.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == quote {
            return index + 1;
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(template: &str) -> Vec<Vec<Token<'_>>> {
        blocks(template).into_iter().map(|b| b.tokens).collect()
    }

    #[test]
    fn blocks_end_where_the_engine_ends_them() {
        use Token::{Name, Number, Sign, Text};
        assert_eq!(
            tokens("a { b {{- x.y|z }} {# {{ no }} #} {% if 'it\\'s }}' -%} {{ {'a': {}}[15] }}"),
            [
                vec![Name("x"), Sign('.'), Name("y"), Sign('|'), Name("z")],
                vec![Name("if"), Text("'it\\'s }}'"), Sign('-')],
                vec![
                    Sign('{'),
                    Text("'a'"),
                    Sign(':'),
                    Sign('{'),
                    Sign('}'),
                    Sign('}'),
                    Sign('['),
                    Number("15"),
                    Sign(']'),
                ],
            ]
        );
        assert_eq!(
            tokens("{%- raw %}{{ nothing | here }}{# {% endraw -%}{{ x }}{#}{{ y }}#}{{ raw }}"),
            [vec![Name("x")], vec![Name("raw")]]
        );
    }

    #[test]
    fn a_number_is_one_piece() {
        for number in ["0", "2.5", "1_000", "0x1F", "0b10", "1e3", "2.5E-3", "7."] {
            let template = format!("{{{{ {number}+a }}}}");
            let expected = vec![vec![
                Token::Number(number),
                Token::Sign('+'),
                Token::Name("a"),
            ]];
            assert_eq!(tokens(&template), expected, "{number}");
        }
        assert_eq!(tokens("{{ 1.real }}")[0].len(), 3);
    }

    #[test]
    fn tokens_know_their_place() {
        let template = "ş{{ 'ş' ~ a.b }}{% if  x %}";
        for block in blocks(template) {
            for (token, place) in block.tokens.iter().zip(&block.places) {
                let there = &template[*place..*place + token.len()];
                let text = match token {
                    Token::Name(text) | Token::Text(text) | Token::Number(text) => (*text).into(),
                    Token::Sign(sign) => sign.to_string(),
                };
                assert_eq!(there, text);
            }
        }
    }
}
