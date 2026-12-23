// SPDX-License-Identifier: Apache-2.0
//! A look at a template before it runs.
//!
//! A template that asks for something the engine does not have ends in an
//! error each time it runs, and an error is a condition that is not met: a
//! rule that never does anything and does not say why. So every name in a
//! template is looked up first, also one in quotes that a list is asked with
//! (`map('states')`). The engine answers what it has ([`Names`]); on top of
//! that come the few things it has under a name of Home Assistant's and with
//! another meaning.
//!
//! The most common slip is an error of the same kind: a state is a text, and
//! `states('sensor.cellar') > 65` compares it with a number. It is told as
//! far as it can be seen without running the template; what cannot be seen
//! ends in an error when it runs, and the condition is not met.

use std::collections::{BTreeMap, BTreeSet};

use crate::template::operators::{self, Comparison};
use crate::template::pieces::{Block, Token, blocks};
use crate::template::{METHODS, Names};

use super::cut;
use super::nearest::nearest;
use super::problem::ProblemKind;

/// The functions for states, each with the least and the most arguments.
const STATES: &str = "states";
const FUNCTIONS: [(&str, usize, usize); 6] = [
    (STATES, 1, 3),
    ("is_state", 2, 2),
    ("is_state_attr", 3, 3),
    ("state_attr", 2, 2),
    ("has_value", 1, 1),
    ("is_number", 1, 1),
];

/// The functions that can be named without being called: `states.light`.
const OBJECTS: [&str; 1] = [STATES];

/// Functions that only the engine has.
const OTHER_FUNCTIONS: [&str; 1] = ["debug"];

/// Filters the engine has and Home Assistant has not, or with another
/// meaning: `indent` takes everything for a text.
const OTHER_FILTERS: [&str; 5] = ["chain", "indent", "lines", "split", "zip"];

/// Tests that only the engine has.
const OTHER_TESTS: [&str; 4] = ["endingwith", "int", "safe", "startingwith"];

/// The filters whose arguments are looked at: how many each takes, and which
/// of them can be given by name. With another one it ends in an error each
/// time.
const FILTERS: &[(&str, usize, &[&str])] = &[
    ("float", 1, &["default"]),
    ("int", 2, &["default", "base"]),
    ("bool", 1, &["default"]),
    ("round", 3, &["precision", "method", "default"]),
    ("sort", 3, &["reverse", "case_sensitive", "attribute"]),
    ("state_attr", 1, &[]),
    ("default", 2, &[]),
    ("d", 2, &[]),
    ("replace", 2, &[]),
    ("join", 1, &[]),
    ("trim", 1, &[]),
    (STATES, 2, &["rounded", "with_unit"]),
    ("has_value", 0, &[]),
    ("is_number", 0, &[]),
    ("abs", 0, &[]),
    ("sum", 2, &["attribute", "start"]),
    ("min", 2, &["case_sensitive", "attribute"]),
    ("max", 2, &["case_sensitive", "attribute"]),
    ("first", 0, &[]),
    ("last", 0, &[]),
    ("list", 0, &[]),
    ("length", 0, &[]),
    ("count", 0, &[]),
    ("unique", 0, &[]),
    ("reverse", 0, &[]),
    ("lower", 0, &[]),
    ("upper", 0, &[]),
    ("title", 0, &[]),
    ("capitalize", 0, &[]),
    ("string", 0, &[]),
];

/// The most pieces a template can have, and the most brackets inside one
/// another.
///
/// The engine reads a template level by level: every `+ 1`, `| round` or
/// `{% elif … %}` stands one level deeper than the one before, as a bracket
/// does. A template in a rule is a line or two; one beyond this is not shown
/// to the engine at all.
const MAX_TOKENS: usize = 600;
/// The same for all of its blocks together: a message has more of them.
const MAX_ALL_TOKENS: usize = 6_000;
/// How many `{% elif %}` and blocks inside one another there can be.
const MAX_BLOCKS: usize = 64;
const MAX_BRACKETS: usize = 16;

/// Blocks that take in another file.
const FILES: [&str; 4] = ["include", "import", "from", "extends"];

/// The names worth to be suggested.
const SUGGESTED: [&str; 13] = [
    STATES,
    "is_state",
    "state_attr",
    "has_value",
    "is_number",
    "float",
    "round",
    "default",
    "length",
    "lower",
    "upper",
    "trim",
    "replace",
];

/// What a template can use.
#[derive(Clone, Copy)]
pub(super) struct Known<'k> {
    /// What the engine has.
    pub names: &'k Names,
    /// The variables of the rule.
    pub variables: &'k BTreeSet<String>,
    /// Set if it has to get along without the home: the names that have no
    /// value then either.
    pub before: Option<&'k [&'static str]>,
}

/// How deep the engine goes for the blocks of a template: an `{% elif %}`
/// stands inside the one before.
fn depth(blocks: &[Block<'_>]) -> usize {
    let (mut open, mut most) = (0_usize, 0);
    for block in blocks.iter().filter(|block| block.is_tag) {
        match block.tokens.first() {
            Some(Token::Name("if" | "elif" | "for" | "macro" | "call" | "with" | "filter")) => {
                open += 1;
                most = most.max(open);
            }
            Some(Token::Name(
                "endif" | "endfor" | "endmacro" | "endcall" | "endwith" | "endfilter",
            )) => open = open.saturating_sub(1),
            _ => {}
        }
    }
    most
}

/// What keeps `template` from being used, nothing if it can be.
pub(super) fn check(known: Known<'_>, template: &str) -> Vec<ProblemKind> {
    let names = known.names;
    let blocks = blocks(template);
    let count: usize = blocks.iter().map(|block| block.tokens.len()).sum();
    if count > MAX_ALL_TOKENS
        || blocks
            .iter()
            .any(|block| block.tokens.len() > MAX_TOKENS || block.brackets() > MAX_BRACKETS)
        || depth(&blocks) > MAX_BLOCKS
    {
        return vec![ProblemKind::LongTemplate];
    }
    let Some(written) = operators::write(template) else {
        return vec![ProblemKind::LongTemplate];
    };
    let Some(looked_up) = names.looked_up(template) else {
        return vec![ProblemKind::BrokenTemplate];
    };
    let mut problems = Vec::new();
    for block in &blocks {
        for index in 0..block.tokens.len() {
            problems.extend(check_token(names, &block.tokens, index));
        }
    }
    for name in looked_up {
        let is_there = !OTHER_FUNCTIONS.contains(&name.as_str()) && names.has(&name);
        let is_there = is_there || known.variables.contains(&name);
        if !is_there && !is_set(&blocks, &name) && !is_only_looked_for(&blocks, &name) {
            problems.push(unknown(&name));
        }
    }
    if let Some(before) = known.before {
        problems.extend(of_the_home(names, before, &blocks));
    }
    let variables = variables(&blocks);
    let compared = written.comparisons.iter();
    problems.extend(compared.filter_map(|comparison| text_with_number(comparison, &variables)));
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
        Some(Token::Name("is")) if name != "not" => test(names, name),
        Some(Token::Name("not")) if before(2) == Some(Token::Name("is")) => test(names, name),
        // The functions that a text, a list or a time has. A loop has others.
        Some(Token::Sign('.')) => {
            let is_loop = before(2) == Some(Token::Name("loop"));
            (is_called && !is_loop && !METHODS.contains(&name)).then(|| unknown(name))
        }
        _ => function(name, tokens, index, is_called, &arguments),
    }
}

/// A test: `value is name`.
fn test(names: &Names, name: &str) -> Option<ProblemKind> {
    (OTHER_TESTS.contains(&name) || !names.has_test(name)).then(|| unknown(name))
}

/// The name in front of `=` in an argument that is given by name.
const fn by_name<'t>(argument: &[Token<'t>]) -> Option<&'t str> {
    match argument {
        [Token::Name(name), Token::Sign('='), ..] => Some(*name),
        _ => None,
    }
}

/// A filter: `value | name(arguments)`.
fn filter(names: &Names, name: &str, arguments: &[&[Token<'_>]]) -> Option<ProblemKind> {
    if OTHER_FILTERS.contains(&name) || !names.has_filter(name) {
        return Some(unknown(name));
    }
    // What a list is asked with stands in quotes, and has to be there too.
    let quoted = |place: usize| {
        arguments.get(place).map(|argument| match argument {
            [text] => text.quoted(),
            _ => None,
        })
    };
    let not_there = || unknown(&format!("{name}(…)"));
    match name {
        "map" => {
            return match quoted(0) {
                Some(Some(inside)) => filter(names, inside, &arguments[1..]),
                // `map(attribute='state')`
                Some(None) if arguments.iter().all(|a| by_name(a).is_some()) => None,
                _ => Some(not_there()),
            };
        }
        "select" | "reject" | "selectattr" | "rejectattr" => {
            let place = usize::from(name.ends_with("attr"));
            return match quoted(place) {
                Some(Some(inside)) => test(names, inside),
                Some(None) => Some(not_there()),
                None => None,
            };
        }
        _ => {}
    }
    let (_, most, known) = FILTERS.iter().find(|(filter, ..)| *filter == name)?;
    let other = arguments
        .iter()
        .find_map(|argument| by_name(argument).filter(|given| !known.contains(given)));
    if let Some(other) = other {
        return Some(unknown(other));
    }
    (arguments.len() > *most).then(not_there)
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
    let (_, least, most) = FUNCTIONS.iter().find(|(function, ..)| *function == name)?;
    if !is_called {
        // `{% if x is defined %}` and the like ask for nothing.
        let is_named = OBJECTS.contains(&name) || tokens.get(index + 1) == Some(&Token::Sign('='));
        return (!is_named).then(|| unknown(name));
    }
    let named = ["rounded", "with_unit"];
    let other = arguments.iter().find_map(|argument| by_name(argument));
    if let Some(other) = other.filter(|other| name != STATES || !named.contains(other)) {
        return Some(unknown(other));
    }
    if let Some(extra) = arguments.get(*most) {
        let extra = by_name(extra).map_or_else(|| unknown(&format!("{name}(…)")), unknown);
        return Some(extra);
    }
    (arguments.len() < *least).then_some(ProblemKind::BrokenTemplate)
}

/// Whether every place that has `name` asks whether it is there, or says what
/// to take instead.
fn is_only_looked_for(blocks: &[Block<'_>], name: &str) -> bool {
    blocks.iter().all(|block| {
        let tokens = &block.tokens;
        tokens.iter().enumerate().all(|(index, token)| {
            let before = index.checked_sub(1).and_then(|before| tokens.get(before));
            if *token != Token::Name(name) || matches!(before, Some(Token::Sign('.' | '|'))) {
                return true;
            }
            match tokens.get(index + 1..index + 3) {
                Some(
                    [Token::Sign('|'), Token::Name("default" | "d")]
                    | [Token::Name("is"), Token::Name("defined" | "undefined")],
                ) => true,
                Some([Token::Name("is"), Token::Name("not")]) => matches!(
                    tokens.get(index + 3),
                    Some(Token::Name("defined" | "undefined"))
                ),
                _ => false,
            }
        })
    })
}

/// What a template without the home names all the same.
fn of_the_home(names: &Names, without: &[&str], blocks: &[Block<'_>]) -> Vec<ProblemKind> {
    let mut problems = Vec::new();
    for block in blocks {
        for (index, token) in block.tokens.iter().enumerate() {
            let before = index
                .checked_sub(1)
                .and_then(|before| block.tokens.get(before));
            let Token::Name(name) = token else { continue };
            let is_field = before == Some(&Token::Sign('.'));
            if !is_field && (!names.is_limited(name) || without.contains(name)) {
                problems.push(ProblemKind::AskedBefore {
                    name: (*name).to_owned(),
                });
            }
        }
    }
    problems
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

/// Whether `name` is set by the template wherever it is used. What is set
/// inside `{% if %}` is there behind it as well, and what is set inside a
/// loop only there. (The engine runs it like that, and does not know it when
/// it is asked which names are missing.)
fn is_set(blocks: &[Block<'_>], name: &str) -> bool {
    // One for every loop that is open, and one for the template.
    let mut scopes = vec![false];
    for block in blocks {
        let tokens = block.tokens.as_slice();
        let tag = tokens.first().filter(|_| block.is_tag);
        // The names a tag gives a value to stand in front of `=` or `in`.
        let given = match tag {
            Some(Token::Name("set")) => tokens.iter().position(|t| *t == Token::Sign('=')),
            Some(Token::Name("for")) => tokens.iter().position(|t| *t == Token::Name("in")),
            _ => None,
        };
        let (given, used) = tokens.split_at(given.unwrap_or(0));
        let is_used = used.iter().enumerate().any(|(index, token)| {
            let before = index.checked_sub(1).and_then(|before| used.get(before));
            let is_field = matches!(before, Some(Token::Sign('.' | '|')));
            *token == Token::Name(name) && !is_field
        });
        if is_used && !scopes.contains(&true) {
            return false;
        }
        let is_given = given.contains(&Token::Name(name));
        match tag {
            Some(Token::Name("for" | "macro" | "call" | "with" | "filter")) => {
                scopes.push(is_given);
            }
            Some(Token::Name("endfor" | "endmacro" | "endcall" | "endwith" | "endfilter")) => {
                scopes.pop();
            }
            _ if is_given => {
                if let Some(scope) = scopes.last_mut() {
                    *scope = true;
                }
            }
            _ => {}
        }
    }
    true
}

/// What a value is, as far as it can be seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
    /// Something else, or nobody knows before the template runs.
    Other,
}

/// The names the template sets, and what they are. One that is set twice to
/// different things is something else.
fn variables<'t>(blocks: &[Block<'t>]) -> BTreeMap<&'t str, Kind> {
    let mut variables = BTreeMap::new();
    for block in blocks.iter().filter(|block| block.is_tag) {
        let mut tokens = block.tokens.as_slice();
        // `-%}` is only about spaces.
        if let [inside @ .., Token::Sign('-' | '+')] = tokens {
            tokens = inside;
        }
        let (names, kind) = match tokens {
            [
                Token::Name("set"),
                Token::Name(name),
                Token::Sign('='),
                value @ ..,
            ] => (vec![*name], kind(value, &variables)),
            [
                Token::Name("set" | "for" | "macro" | "call" | "with"),
                rest @ ..,
            ] => {
                let names = rest.iter().filter_map(|token| match token {
                    Token::Name(name) => Some(*name),
                    _ => None,
                });
                (names.collect(), Kind::Other)
            }
            _ => continue,
        };
        for name in names {
            let known = variables.entry(name).or_insert(kind);
            if *known != kind {
                *known = Kind::Other;
            }
        }
    }
    variables
}

/// The places of the tokens that stand in no brackets. An opening bracket
/// stands for everything up to its closing one.
fn outside(tokens: &[Token<'_>]) -> Vec<usize> {
    let mut places = Vec::new();
    let mut open = 0_usize;
    for (index, token) in tokens.iter().enumerate() {
        if open == 0 {
            places.push(index);
        }
        match token {
            Token::Sign('(' | '[' | '{') => open += 1,
            Token::Sign(')' | ']' | '}') => open = open.saturating_sub(1),
            _ => {}
        }
    }
    places
}

fn kind(tokens: &[Token<'_>], variables: &BTreeMap<&str, Kind>) -> Kind {
    let outside = outside(tokens);
    // The signs between two values. A `-` behind another sign, or in front of
    // everything, belongs to the value that follows.
    let between: Vec<(usize, char)> = outside
        .iter()
        .filter_map(|&index| {
            let is_behind_a_value = match tokens[..index].last()? {
                Token::Sign(before) => matches!(before, ')' | ']' | '}'),
                _ => true,
            };
            match tokens[index] {
                Token::Sign(sign) if is_behind_a_value => Some((index, sign)),
                _ => None,
            }
        })
        .collect();
    let has = |wanted: &[char]| between.iter().any(|(_, sign)| wanted.contains(sign));
    let is_question = outside.iter().any(|index| {
        matches!(
            tokens[*index],
            Token::Name("if" | "and" | "or" | "not" | "in" | "is")
                | Token::Sign('<' | '>' | '=' | '!' | ',')
        )
    });
    if is_question {
        return Kind::Other;
    }
    if has(&['~']) {
        return Kind::Text;
    }
    // Only numbers can be subtracted and divided.
    if has(&['-', '/', '%']) {
        return Kind::Number;
    }
    let mut parts = between
        .iter()
        .filter(|(_, sign)| matches!(sign, '+' | '*'))
        .peekable();
    if let Some((first, _)) = parts.peek() {
        let mut so_far = kind(&tokens[..*first], variables);
        while let Some((place, sign)) = parts.next() {
            // What is added is of the same kind.
            if *sign == '+' {
                break;
            }
            let end = parts.peek().map_or(tokens.len(), |(next, _)| *next);
            let factor = match &tokens[place + 1..end] {
                // `**` is for numbers only.
                [Token::Sign('*'), ..] => Kind::Number,
                factor => kind(factor, variables),
            };
            so_far = match (so_far, factor) {
                // `2 * 'ab'` is a text.
                (Kind::Text, _) | (_, Kind::Text) => Kind::Text,
                (Kind::Number, Kind::Number) => Kind::Number,
                _ => Kind::Other,
            };
        }
        return so_far;
    }
    let last_filter = outside
        .iter()
        .rposition(|index| tokens[*index] == Token::Sign('|'));
    if let Some(filter) = last_filter {
        let filter = outside[filter];
        let Some(Token::Name(name)) = tokens.get(filter + 1) else {
            return Kind::Other;
        };
        let has_other_default = tokens[filter + 2..]
            .iter()
            .any(|token| matches!(token, Token::Text(_) | Token::Name("none" | "None")));
        return match *name {
            "float" | "int" | "round" if has_other_default => Kind::Other,
            "float" | "int" | "round" | "abs" | "length" | "count" | "sum" => Kind::Number,
            "lower" | "upper" | "title" | "capitalize" | "trim" | "string" | "replace" | "join"
            | STATES => Kind::Text,
            // A state is always there, so this changes nothing about it.
            "default" | "d" => kind(&tokens[..filter], variables),
            _ => Kind::Other,
        };
    }
    match tokens {
        [Token::Number(_)] | [Token::Sign('-' | '+'), ..] => Kind::Number,
        [Token::Text(_)] => Kind::Text,
        [Token::Name(name)] => variables.get(name).copied().unwrap_or(Kind::Other),
        [Token::Name(STATES), Token::Sign('('), ..] if outside.len() == 2 => Kind::Text,
        // `trigger.to_state.state`, `states.sensor.cellar.state`
        [
            Token::Name(STATES | "trigger" | "wait"),
            Token::Sign('.'),
            ..,
            Token::Sign('.'),
            Token::Name("state"),
        ] if outside.len() == tokens.len() => Kind::Text,
        [Token::Sign('('), inside @ .., Token::Sign(')')] if outside.len() == 1 => {
            kind(inside, variables)
        }
        _ => Kind::Other,
    }
}

/// A text that is compared with a number. Asking for the order of the two is
/// an error, and they are never the same.
fn text_with_number(
    comparison: &Comparison<'_>,
    variables: &BTreeMap<&str, Kind>,
) -> Option<ProblemKind> {
    if comparison.operator.ends_with("in") {
        return None;
    }
    let (left, right) = (&comparison.left, &comparison.right);
    let text = match (
        kind(&left.tokens, variables),
        kind(&right.tokens, variables),
    ) {
        (Kind::Text, Kind::Number) => left.text,
        (Kind::Number, Kind::Text) => right.text,
        _ => return None,
    };
    Some(ProblemKind::TextWithNumber { text: cut(text) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_split_at_their_own_commas() {
        let blocks = blocks("{{ f(a, [1, 2], g(3, 4)) }}");
        let tokens = blocks.first().map_or(&[][..], |block| &block.tokens[2..]);
        let lengths: Vec<usize> = arguments(tokens).iter().map(|a| a.len()).collect();
        assert_eq!(lengths, [1, 5, 6]);
        assert_eq!(arguments(&[Token::Sign(')')]).len(), 0);
    }

    #[test]
    fn what_a_value_is_can_often_be_seen() {
        use Kind::{Number, Other, Text};
        let known = BTreeMap::from([("text", Text), ("number", Number)]);
        for (value, expected) in [
            ("5", Number),
            ("-a", Number),
            ("'5'", Text),
            ("states('a')", Text),
            ("(states('a'))", Text),
            ("states('a') | default(0)", Text),
            ("states('a') ~ 5", Text),
            ("states('a') | float(0)", Number),
            ("states('a') | float(none)", Other),
            ("states('a') | float('x')", Other),
            ("(states('a') | float(0) + 2) * 3", Number),
            ("states('a') | float(0) | string", Text),
            ("['a'] | map('states') | list | count", Number),
            ("state_attr('a', 'b')", Other),
            ("states('a') is none", Other),
            ("states('a') if b else 5", Other),
            ("text", Text),
            ("number + 1", Number),
            ("-number | string", Text),
            ("-(states('a') | float(0))", Number),
            ("3 - -2", Number),
            ("2 * -number | string", Text),
            ("2 * 'ab'", Text),
            ("2 * other", Other),
            ("2 * 3 + number", Number),
            ("number ** 2", Number),
            ("number // 2", Number),
            ("other", Other),
            ("[1, 2]", Other),
            ("states('a')[0]", Other),
        ] {
            let template = format!("{{{{ {value} }}}}");
            let blocks = blocks(&template);
            let tokens = blocks.first().map_or(&[][..], |block| &block.tokens);
            assert_eq!(kind(tokens, &known), expected, "{value}");
        }
    }
}
