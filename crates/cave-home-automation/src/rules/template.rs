// SPDX-License-Identifier: Apache-2.0
//! A look at a template before it runs.
//!
//! A template that asks for something the engine does not have ends in an
//! error each time it runs, and an error is a condition that is not met: a
//! rule that never does anything and does not say why. So every name in a
//! template is looked up first. The engine answers what it has
//! ([`Names`]); on top of that come the few things it has under a name of
//! Home Assistant's and with another meaning.

use crate::template::Names;

use super::cut;
use super::nearest::nearest;
use super::problem::{NotYet, ProblemKind};

/// The functions for states. How they are called is looked at as well.
const STATES: &str = "states";
const IS_STATE: &str = "is_state";
const STATE_ATTR: &str = "state_attr";

/// Functions the engine has and that mean something else in Home Assistant:
/// `now()` and `today_at()` are the time of the home there, with an hour to
/// ask for. Here they are texts, and in UTC.
const OTHER_FUNCTIONS: [&str; 2] = ["now", "today_at"];

/// Filters the engine has and that mean something else: every text is true
/// for its `bool`, `off` and `false` as well.
const OTHER_FILTERS: [&str; 1] = ["bool"];

/// The most pieces a template can have, and the most brackets inside one
/// another.
///
/// The engine reads a template level by level: every `+ 1`, `| round` or
/// `{% elif … %}` stands one level deeper than the one before, as a bracket
/// does. A template in a rule is a line or two; one beyond this is not shown
/// to the engine at all.
const MAX_TOKENS: usize = 600;
const MAX_BRACKETS: usize = 16;

/// Blocks that take in another file.
const FILES: [&str; 4] = ["include", "import", "from", "extends"];

/// The names worth to be suggested.
const SUGGESTED: [&str; 11] = [
    STATES, IS_STATE, STATE_ATTR, "float", "round", "default", "length", "lower", "upper", "trim",
    "replace",
];

/// A piece of a template between `{{` and `}}` or `{%` and `%}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token<'t> {
    Name(&'t str),
    /// A text in quotes or the digits of a number.
    Value,
    Sign(char),
}

/// What keeps `template` from being used, nothing if it can be.
pub(super) fn check(names: &Names, template: &str) -> Vec<ProblemKind> {
    let blocks = blocks(template);
    let count: usize = blocks.iter().map(Vec::len).sum();
    if count > MAX_TOKENS || blocks.iter().any(|tokens| brackets(tokens) > MAX_BRACKETS) {
        return vec![ProblemKind::LongTemplate];
    }
    let Some(looked_up) = names.looked_up(template) else {
        return vec![ProblemKind::BrokenTemplate];
    };
    let mut problems = Vec::new();
    for tokens in blocks {
        for index in 0..tokens.len() {
            problems.extend(check_token(names, &tokens, index));
        }
    }
    for name in looked_up {
        if OTHER_FUNCTIONS.contains(&name.as_str()) || !names.has(&name) {
            problems.push(unknown(&name));
        }
    }
    problems
}

/// What is wrong with the name at `index`, seen with what stands around it.
fn check_token(names: &Names, tokens: &[Token<'_>], index: usize) -> Option<ProblemKind> {
    let Token::Name(name) = tokens[index] else {
        return None;
    };
    let before = |steps: usize| {
        index
            .checked_sub(steps)
            .and_then(|i| tokens.get(i))
            .copied()
    };
    let is_called = tokens.get(index + 1) == Some(&Token::Sign('('));
    let arguments = if is_called {
        arguments(&tokens[index + 2..])
    } else {
        Vec::new()
    };
    match before(1) {
        None if FILES.contains(&name) => Some(unknown(name)),
        // `{% filter name %}`
        Some(Token::Name("filter")) if before(2).is_none() => filter(names, name, &arguments),
        Some(Token::Sign('|')) => filter(names, name, &arguments),
        Some(Token::Name("is")) if name != "not" && !names.has_test(name) => Some(unknown(name)),
        Some(Token::Name("not"))
            if before(2) == Some(Token::Name("is")) && !names.has_test(name) =>
        {
            Some(unknown(name))
        }
        // A value has no functions of its own here; a loop does.
        Some(Token::Sign('.')) => {
            (is_called && before(2) != Some(Token::Name("loop"))).then(|| unknown(name))
        }
        _ => function(name, tokens, index, is_called, &arguments),
    }
}

/// A filter: `value | name(arguments)`.
///
/// The engine takes `float` with one argument, `round` with one or none and
/// `int` with none. With more of them, or with one by its name
/// (`default=0`), it ends in an error each time.
fn filter(names: &Names, name: &str, arguments: &[&[Token<'_>]]) -> Option<ProblemKind> {
    if OTHER_FILTERS.contains(&name) || !names.has_filter(name) {
        return Some(unknown(name));
    }
    let most = match name {
        // Without the number to use in its place, a text that is no number
        // is an error in Home Assistant and 0 here.
        "float" if arguments.is_empty() => {
            return Some(ProblemKind::TemplateDefault { name: "float" });
        }
        "float" | "round" => 1,
        "int" => 0,
        _ => return None,
    };
    let by_name = arguments.iter().find_map(|argument| match argument {
        [Token::Name(option), Token::Sign('='), ..] => Some(*option),
        _ => None,
    });
    if let Some(option) = by_name {
        return Some(unknown(option));
    }
    (arguments.len() > most).then(|| unknown(&format!("{name}(…)")))
}

/// The functions for states, called in a way the engine does not know. It
/// would not say so: it takes no notice of what is too much.
fn function(
    name: &str,
    tokens: &[Token<'_>],
    index: usize,
    is_called: bool,
    arguments: &[&[Token<'_>]],
) -> Option<ProblemKind> {
    let expected = match name {
        STATES => 1,
        IS_STATE | STATE_ATTR => 2,
        _ => return None,
    };
    if !is_called {
        return match (name, tokens.get(index + 1), tokens.get(index + 2)) {
            (STATES, Some(Token::Sign('.')), Some(Token::Name(domain))) => {
                Some(unknown(&format!("{STATES}.{domain}")))
            }
            _ => Some(unknown(name)),
        };
    }
    if name == IS_STATE && arguments.get(1).and_then(|a| a.first()) == Some(&Token::Sign('[')) {
        let list = NotYet::ListInTemplate { name: IS_STATE };
        return Some(ProblemKind::NotYet(list));
    }
    if let Some(extra) = arguments.get(expected) {
        return Some(match extra {
            [Token::Name(option), Token::Sign('='), ..] => unknown(option),
            _ => unknown(&format!("{name}(…)")),
        });
    }
    (arguments.len() < expected).then_some(ProblemKind::BrokenTemplate)
}

fn unknown(name: &str) -> ProblemKind {
    ProblemKind::TemplateName {
        name: cut(name),
        nearest: nearest(name, SUGGESTED).filter(|nearest| *nearest != name),
    }
}

/// The arguments of a call, from behind its opening bracket.
fn arguments<'a, 't>(tokens: &'a [Token<'t>]) -> Vec<&'a [Token<'t>]> {
    let mut arguments = Vec::new();
    let mut open = 0_usize;
    let mut start = 0;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Sign('(' | '[' | '{') => open += 1,
            Token::Sign(')' | ']' | '}') if open > 0 => open -= 1,
            Token::Sign(',' | ')') if open == 0 => {
                if start < index {
                    arguments.push(&tokens[start..index]);
                }
                start = index + 1;
                if *token == Token::Sign(')') {
                    break;
                }
            }
            _ => {}
        }
    }
    arguments
}

/// How many brackets stand inside one another.
fn brackets(tokens: &[Token<'_>]) -> usize {
    let mut open = 0_usize;
    let mut most = 0;
    for token in tokens {
        match token {
            Token::Sign('(' | '[' | '{') => open += 1,
            Token::Sign(')' | ']' | '}') => open = open.saturating_sub(1),
            _ => {}
        }
        most = most.max(open);
    }
    most
}

/// The tokens of every block of a template. Remarks, the text between the
/// blocks and what stands in `raw` are left out.
///
/// It follows the engine closely enough that these are never fewer than the
/// engine looks at, also where the template has a mistake in it.
fn blocks(template: &str) -> Vec<Vec<Token<'_>>> {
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
        let (tokens, after) = block(inside, end);
        rest = after;
        blocks.push(tokens);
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

/// The tokens up to `end`, and what comes behind it. As in the engine, a
/// block ends only where as many brackets have closed as have opened.
fn block<'t>(text: &'t str, end: &str) -> (Vec<Token<'t>>, &'t str) {
    let mut tokens = Vec::new();
    let mut rest = text;
    let mut balance = 0_isize;
    loop {
        rest = rest.trim_start();
        let Some(first) = rest.chars().next() else {
            return (tokens, rest);
        };
        if balance == 0 {
            if let Some(after) = rest.strip_prefix(end) {
                return (tokens, after);
            }
        }
        let is_letter = |c: char| c.is_alphanumeric() || c == '_';
        let length = match first {
            '"' | '\'' => quoted(rest, first),
            // `1.5` and `0x1F` are several tokens here. It does no harm.
            '0'..='9' => word(rest, |c| c.is_ascii_digit()),
            c if is_letter(c) => word(rest, is_letter),
            c => c.len_utf8(),
        };
        let (token, after) = rest.split_at(length);
        rest = after;
        balance += match first {
            '(' | '[' | '{' => 1,
            ')' | ']' | '}' => -1,
            _ => 0,
        };
        tokens.push(match first {
            '"' | '\'' | '0'..='9' => Token::Value,
            c if is_letter(c) => Token::Name(token),
            c => Token::Sign(c),
        });
    }
}

/// The length of the word `text` starts with.
fn word(text: &str, belongs: impl Fn(char) -> bool) -> usize {
    text.find(|c| !belongs(c)).unwrap_or(text.len())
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

    #[test]
    fn blocks_end_where_the_engine_ends_them() {
        use Token::{Name, Sign, Value};
        assert_eq!(
            blocks("a { b {{- x.y|z }} {# {{ no }} #} {% if 'it\\'s }}' -%} {{ {'a': {}}[15] }}"),
            [
                vec![Name("x"), Sign('.'), Name("y"), Sign('|'), Name("z")],
                vec![Name("if"), Value, Sign('-')],
                vec![
                    Sign('{'),
                    Value,
                    Sign(':'),
                    Sign('{'),
                    Sign('}'),
                    Sign('}'),
                    Sign('['),
                    Value,
                    Sign(']'),
                ],
            ]
        );
        assert_eq!(
            blocks("{%- raw %}{{ nothing | here }}{# {% endraw -%}{{ x }}{#}{{ y }}#}{{ raw }}"),
            [vec![Name("x")], vec![Name("raw")]]
        );
    }

    #[test]
    fn arguments_are_split_at_their_own_commas() {
        let blocks = blocks("{{ f(a, [1, 2], g(3, 4)) }}");
        let tokens = blocks.first().map_or(&[][..], |tokens| &tokens[2..]);
        let lengths: Vec<usize> = arguments(tokens).iter().map(|a| a.len()).collect();
        assert_eq!(lengths, [1, 5, 6]);
        assert_eq!(arguments(&[Token::Sign(')')]).len(), 0);
    }
}
