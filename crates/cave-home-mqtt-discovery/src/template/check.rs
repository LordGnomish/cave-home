// SPDX-License-Identifier: Apache-2.0
//! A look at a template before it is ever used: whether the hub has
//! everything it asks for, and how large what it makes can become.

use super::tokens::{Block, Kind, Token, blocks};
use super::{FILTERS, FUNCTIONS, METHODS, TESTS};
use std::collections::HashMap;

/// The most pieces a template can have, and the most brackets inside one
/// another. The engine reads a template level by level, and every `+ 1` or
/// `| round` stands one level deeper than the one before.
const MAX_TOKENS: usize = 600;
const MAX_BRACKETS: usize = 16;

/// The most copies of what it is given that a template can make.
const MAX_COPIES: u64 = 10_000;

/// Tags the hub knows. A template that defines a piece of itself, or takes in
/// another file, is not among them.
const TAGS: [&str; 7] = ["if", "elif", "else", "endif", "for", "endfor", "set"];

/// Names every template can use. The rest are functions, or belong to the
/// kind of the device.
const NAMES: [&str; 5] = ["value", "value_json", "entity_id", "name", "loop"];

/// Filters and functions whose result is a number.
const NUMBERS: [&str; 8] = [
    "float", "int", "round", "abs", "length", "count", "add", "multiply",
];

/// Where the two sides of a comparison end.
const WORDS: [&str; 12] = [
    "and", "or", "not", "if", "elif", "else", "in", "is", "set", "for", "true", "false",
];

/// Why a template is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// It cannot be read.
    Broken,
    /// It asks for something the hub does not have.
    Unknown,
    /// It is too long, or makes too much out of what it is given.
    Large,
}

/// How much a template makes out of what it is given, in copies of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Size {
    /// Copies of the whole message.
    pub copies: u64,
    /// Copies of the longest text in the message: `text * 1000` is a thousand
    /// of it.
    pub repeated: u64,
}

impl Size {
    const ONE: Self = Self {
        copies: 1,
        repeated: 0,
    };

    const fn and(self, other: Self) -> Self {
        Self {
            copies: self.copies.saturating_add(other.copies),
            repeated: self.repeated.saturating_add(other.repeated),
        }
    }

    const fn times(self, factor: u64) -> Self {
        Self {
            copies: self.copies,
            repeated: self
                .repeated
                .saturating_add(self.copies)
                .saturating_mul(factor),
        }
    }
}

/// A template that can be used.
#[derive(Debug, PartialEq, Eq)]
pub struct Checked {
    /// What the engine is given: each `a < b` has become a call.
    pub source: String,
    pub size: Size,
    /// Whether it looks at the message as a whole, as a text.
    pub reads_all: bool,
}

/// Look at `template`, which can use the names `own` besides those every
/// template can.
pub fn check(template: &str, own: &[&str]) -> Result<Checked, Fault> {
    let blocks = blocks(template);
    let tokens = blocks.iter().flat_map(|block| &block.tokens);
    if tokens.clone().count() > MAX_TOKENS || tokens.clone().any(|t| t.depth > MAX_BRACKETS) {
        return Err(Fault::Large);
    }
    let mut edits = Vec::new();
    let mut sizes = Sizes::default();
    for block in &blocks {
        check_names(block)?;
        // The order counts where several begin at one place: the first one is
        // around the others.
        comparisons(&block.tokens, &mut edits)?;
        products(&block.tokens, &mut edits)?;
        opposites(&block.tokens, &mut edits);
        sizes.take(block);
    }
    if sizes.total.copies > MAX_COPIES {
        return Err(Fault::Large);
    }
    for (name, place) in &sizes.free {
        let is_known =
            NAMES.contains(name) || own.contains(name) || (*place && FUNCTIONS.contains(name));
        if !is_known {
            return Err(Fault::Unknown);
        }
    }
    Ok(Checked {
        reads_all: sizes.free.iter().any(|(name, _)| *name == "value"),
        source: edited(template, edits),
        size: sizes.total,
    })
}

/// Whether the hub has the tag, the filters, the tests and the methods of
/// `block`.
fn check_names(block: &Block<'_>) -> Result<(), Fault> {
    let tokens = &block.tokens;
    let first = tokens.first().ok_or(Fault::Broken)?;
    if block.is_tag {
        if !(first.kind == Kind::Name && TAGS.contains(&first.text)) {
            return Err(Fault::Unknown);
        }
        let has_value = tokens.iter().any(|token| token.depth == 0 && token.is('='));
        if first.text == "set" && !has_value {
            // What stands up to an `endset` could grow with every line of it.
            return Err(Fault::Unknown);
        }
    }
    for (index, token) in tokens.iter().enumerate() {
        let before = |steps: usize| index.checked_sub(steps).and_then(|i| tokens.get(i));
        let next = tokens.get(index + 1);
        let is_known = match token.kind {
            // `'%.1f' % value`, which the engine does not calculate.
            Kind::Sign('%') => before(1).is_none_or(|token| token.kind != Kind::Text),
            Kind::Name => {
                let is_called = next.is_some_and(|token| token.is('('));
                match before(1) {
                    Some(sign) if sign.is('|') => FILTERS.contains(&token.text),
                    Some(sign) if sign.is('.') => {
                        !is_called
                            || METHODS.contains(&token.text)
                            || before(2).is_some_and(|token| token.is_name("loop"))
                    }
                    Some(word) if word.is_name("is") => {
                        token.text == "not" || TESTS.contains(&token.text)
                    }
                    Some(word)
                        if word.is_name("not")
                            && before(2).is_some_and(|token| token.is_name("is")) =>
                    {
                        TESTS.contains(&token.text)
                    }
                    _ => token.text != "recursive",
                }
            }
            _ => true,
        };
        if !is_known {
            return Err(Fault::Unknown);
        }
    }
    Ok(())
}

/// A text to be put into a template in the place of what stands there.
type Edit = (std::ops::Range<usize>, &'static str);

/// Turn every `a < b` in `tokens` into `_less(a, b)`.
///
/// The engine has an answer for any two values, and what is not there is less
/// than any number. In Home Assistant such a template has no answer, and a
/// device that has said only half of its state does not switch off with it.
fn comparisons(tokens: &[Token<'_>], edits: &mut Vec<Edit>) -> Result<(), Fault> {
    for (index, token) in tokens.iter().enumerate() {
        let is_less = token.is('<');
        if !is_less && !token.is('>') {
            continue;
        }
        let with = |place: usize| tokens.get(place).filter(|sign| sign.is('='));
        let equal = with(index + 1).filter(|sign| sign.place.start == token.place.end);
        let behind = index + 1 + usize::from(equal.is_some());
        let left = &tokens[side(tokens[..index].iter().rev(), token.depth, index)..index];
        let right = &tokens[behind..];
        let right = &right[..right.len() - side(right.iter(), token.depth, right.len())];
        let (Some(start), Some(end)) = (left.first(), right.last()) else {
            return Err(Fault::Broken);
        };
        let is_chain = |token: Option<&Token<'_>>| {
            token.is_some_and(|token| ['<', '>', '=', '!'].iter().any(|sign| token.is(*sign)))
        };
        let first = index - left.len();
        let is_set = tokens.first().is_some_and(|token| token.is_name("set"));
        let before = first.checked_sub(1).and_then(|place| tokens.get(place));
        // `1 < x < 5`, and `a == b < c`: not what two calls would say. A lone
        // `=` gives a name or an option its value.
        let is_given = before.is_some_and(|token| token.is('='))
            && !is_chain(first.checked_sub(2).and_then(|place| tokens.get(place)))
            && (is_set || token.depth > 0);
        if is_chain(tokens.get(behind + right.len())) || (is_chain(before) && !is_given) {
            return Err(Fault::Unknown);
        }
        let call = match (is_less, equal.is_some()) {
            (true, false) => "_less(",
            (true, true) => "_at_most(",
            (false, false) => "_more(",
            (false, true) => "_at_least(",
        };
        edits.push((start.place.start..start.place.start, call));
        edits.push((
            token.place.start..equal.map_or(token.place.end, |sign| sign.place.end),
            ",",
        ));
        edits.push((end.place.end..end.place.end, ")"));
    }
    Ok(())
}

/// Whether the sign at `index` multiplies: `a ** b` and `f(*list)` do not.
fn is_product(tokens: &[Token<'_>], index: usize) -> bool {
    let is_other = |token: &Token<'_>| ['*', '(', ','].iter().any(|sign| token.is(*sign));
    let before = index.checked_sub(1).map(|place| &tokens[place]);
    tokens[index].is('*')
        && !before.is_some_and(is_other)
        && !tokens.get(index + 1).is_some_and(|next| next.is('*'))
}

/// Turn every `a * b` in `tokens` that could repeat a text into
/// `_times(a, b)`, which takes only numbers. How long a text times a number
/// becomes, only the message could say.
fn products(tokens: &[Token<'_>], edits: &mut Vec<Edit>) -> Result<(), Fault> {
    for (index, token) in tokens.iter().enumerate() {
        if !is_product(tokens, index) || repeats(tokens, index).is_some() {
            continue;
        }
        let is_value = |token: &Token<'_>| {
            token.depth > tokens[index].depth
                || token.depth == tokens[index].depth
                    && match token.kind {
                        Kind::Name => !WORDS.contains(&token.text),
                        Kind::Sign(sign) => sign == '.' || sign == '|' || is_bracket(sign),
                        Kind::Text | Kind::Number => true,
                    }
        };
        // To the left everything that is multiplied or divided before.
        let is_factor = |token: &&Token<'_>| {
            is_value(token)
                || token.depth == tokens[index].depth
                    && ['*', '/', '%'].iter().any(|sign| token.is(*sign))
        };
        let left = tokens[..index].iter().rev().take_while(is_factor).count();
        let start = index - left;
        let start = start - usize::from(start > 0 && is_opposite(tokens, start - 1));
        // To the right one value, with its sign and its power.
        let mut end = index + 1;
        while let Some(next) = tokens.get(end) {
            let is_power = next.is('*') && tokens.get(end + 1).is_some_and(|sign| sign.is('*'));
            if is_power {
                end += 2;
            } else if is_value(next) || is_opposite(tokens, end) {
                end += 1;
            } else {
                break;
            }
        }
        let is_test = |place: Option<usize>| {
            place
                .and_then(|place| tokens.get(place))
                .is_some_and(|token| token.is_name("is"))
        };
        // `a is b * c` and `a * b is c`: not what a call would say.
        if is_test(Some(end)) || is_test(start.checked_sub(1)) {
            return Err(Fault::Unknown);
        }
        if left == 0 || end == index + 1 {
            return Err(Fault::Broken);
        }
        let (start, end) = (&tokens[start], &tokens[end - 1]);
        edits.push((start.place.start..start.place.start, "_times("));
        edits.push((token.place.clone(), ","));
        edits.push((end.place.end..end.place.end, ")"));
    }
    Ok(())
}

const fn is_bracket(sign: char) -> bool {
    matches!(sign, '(' | ')' | '[' | ']' | '{' | '}')
}

/// Whether a value can end with `token`.
fn ends(token: &Token<'_>) -> bool {
    match token.kind {
        Kind::Name => !WORDS.contains(&token.text),
        Kind::Sign(_) => token.closes(),
        Kind::Text | Kind::Number => true,
    }
}

/// Whether what stands at `index` is the minus of one value, and not that
/// between two.
fn is_opposite(tokens: &[Token<'_>], index: usize) -> bool {
    tokens.get(index).is_some_and(|token| token.is('-'))
        && !index
            .checked_sub(1)
            .is_some_and(|before| ends(&tokens[before]))
}

/// Turn every `-a.b` in `tokens` into `-(a.b)`. The engine reads it as the
/// opposite of `a`, of which it then wants the `b`.
fn opposites(tokens: &[Token<'_>], edits: &mut Vec<Edit>) {
    for (index, token) in tokens.iter().enumerate().filter(|(_, token)| token.is('-')) {
        let is_difference = !is_opposite(tokens, index);
        let Some(name) = tokens
            .get(index + 1)
            .filter(|next| !is_difference && next.kind == Kind::Name && ends(next))
        else {
            continue;
        };
        // Up to where the name with its parts ends.
        let mut last = name;
        let mut is_part = false;
        for next in &tokens[index + 2..] {
            let belongs = next.depth > token.depth
                || next.depth == token.depth
                    && (is_part
                        || next.is('.')
                        || matches!(next.kind, Kind::Sign('(' | '['))
                        || next.closes());
            if !belongs {
                break;
            }
            is_part = next.is('.') && next.depth == token.depth;
            last = next;
        }
        edits.push((name.place.start..name.place.start, "("));
        edits.push((last.place.end..last.place.end, ")"));
    }
}

/// How many of `tokens`, of which there are `count`, are left when those that
/// belong to one side of a comparison at `depth` have been taken.
fn side<'a>(tokens: impl Iterator<Item = &'a Token<'a>>, depth: usize, count: usize) -> usize {
    // The bracket it all stands in is less deep.
    let belongs = |token: &&Token<'_>| {
        if token.depth != depth {
            return token.depth > depth;
        }
        match token.kind {
            Kind::Name => !WORDS.contains(&token.text) || matches!(token.text, "true" | "false"),
            Kind::Sign(sign) => !matches!(sign, ',' | ':' | '=' | '!' | '<' | '>'),
            Kind::Text | Kind::Number => true,
        }
    };
    count - tokens.take_while(belongs).count()
}

/// `template` with `edits` made.
fn edited(template: &str, mut edits: Vec<Edit>) -> String {
    // What ends at a place comes before what begins there.
    edits.sort_by_key(|(place, text)| (place.start, *text != ")", place.end));
    let mut source = String::with_capacity(template.len() + 16 * edits.len());
    let mut place = 0;
    for (range, text) in edits {
        source.push_str(&template[place..range.start]);
        source.push_str(text);
        place = range.end;
    }
    source.push_str(&template[place..]);
    source
}

/// How large the names of a template are.
#[derive(Default)]
struct Sizes<'t> {
    names: HashMap<&'t str, Size>,
    total: Size,
    /// The names it uses without having set them, and whether each is called.
    free: Vec<(&'t str, bool)>,
}

impl<'t> Sizes<'t> {
    fn take(&mut self, block: &Block<'t>) {
        let tokens = &block.tokens;
        let tag = tokens.first().filter(|_| block.is_tag);
        let sets = match tag.map(|token| token.text) {
            Some("set") => tokens
                .iter()
                .position(|token| token.depth == 0 && token.is('=')),
            Some("for") => tokens
                .iter()
                .position(|token| token.depth == 0 && token.is_name("in")),
            _ => None,
        };
        let from = sets.map_or_else(|| usize::from(tag.is_some()), |place| place + 1);
        let size = self.size(&tokens[from..]);
        self.total = self.total.and(size);
        if let Some(place) = sets {
            for name in tokens[1..place].iter().filter(|t| t.kind == Kind::Name) {
                self.names.insert(name.text, size);
            }
        }
    }

    /// How large what `tokens` say can become.
    fn size(&mut self, tokens: &[Token<'t>]) -> Size {
        let mut size = Size::default();
        let mut factor = 1_u64;
        for (index, token) in tokens.iter().enumerate() {
            let before = index.checked_sub(1).and_then(|place| tokens.get(place));
            let next = tokens.get(index + 1);
            match token.kind {
                Kind::Name => {
                    let is_part = before
                        .is_some_and(|token| token.is('.') || token.is('|') || token.is_name("is"))
                        || token.text == "is";
                    // `f(name=1)`, and not `name == 1`.
                    let is_option = token.depth > 0
                        && next.is_some_and(|sign| sign.is('='))
                        && !tokens.get(index + 2).is_some_and(|sign| sign.is('='));
                    let is_word = WORDS.contains(&token.text)
                        || matches!(token.text, "none" | "None" | "True" | "False");
                    if is_part || is_option || is_word {
                        continue;
                    }
                    let known = self.names.get(token.text).copied();
                    if known.is_none() {
                        let is_called = next.is_some_and(|token| token.is('('));
                        let is_test = index > 1 && tokens[index - 2].is_name("is");
                        if !is_test {
                            self.free.push((token.text, is_called));
                        }
                    }
                    size = size.and(known.unwrap_or(Size::ONE));
                }
                // The others are of numbers (`products`).
                Kind::Sign('*') if is_product(tokens, index) => {
                    factor = factor.saturating_mul(repeats(tokens, index).unwrap_or(1));
                }
                Kind::Text | Kind::Number => size = size.and(Size::ONE),
                Kind::Sign(_) => {}
            }
        }
        if factor > 1 { size.times(factor) } else { size }
    }
}

/// How often the product at `index` can repeat a text: `text * 3` is one text
/// three times. `None` if nobody can say, because neither side is surely a
/// number.
fn repeats(tokens: &[Token<'_>], index: usize) -> Option<u64> {
    let depth = tokens[index].depth;
    let is_side = |token: &&Token<'_>| {
        token.depth > depth
            || token.depth == depth
                && match token.kind {
                    Kind::Name => !WORDS.contains(&token.text),
                    Kind::Sign(sign) => matches!(sign, '.' | '|' | '(' | ')' | '[' | ']'),
                    Kind::Text | Kind::Number => true,
                }
    };
    let mut left: Vec<&Token<'_>> = tokens[..index].iter().rev().take_while(is_side).collect();
    left.reverse();
    let right: Vec<&Token<'_>> = tokens[index + 1..].iter().take_while(is_side).collect();
    let literal = |side: &[&Token<'_>]| match side {
        [token] if token.kind == Kind::Number => {
            // One with a point repeats nothing.
            Some(token.text.parse::<u64>().unwrap_or(1).max(1))
        }
        _ => None,
    };
    match (is_number(&left), is_number(&right)) {
        (true, true) => Some(1),
        _ => literal(&left).or_else(|| literal(&right)),
    }
}

/// Whether what `side` says is a number, or an error.
fn is_number(side: &[&Token<'_>]) -> bool {
    let Some(first) = side.first() else {
        // A sign stands there: `-3 * 4`.
        return true;
    };
    if let [only] = side {
        return only.kind == Kind::Number;
    }
    let ends_in = |text: &str| NUMBERS.contains(&text);
    let filter = side
        .windows(2)
        .rev()
        .find(|pair| pair[0].depth == first.depth && pair[0].is('|'));
    if let Some(pair) = filter {
        return ends_in(pair[1].text);
    }
    let is_call = first.kind == Kind::Name && side[1].is('(');
    if is_call {
        return ends_in(first.text);
    }
    // `(x - 32)`: only numbers have a difference or a quotient.
    first.is('(')
        && side
            .last()
            .is_some_and(|last| last.is(')') && last.depth == first.depth)
        && side[1..]
            .iter()
            .any(|token| token.depth == first.depth + 1 && (token.is('-') || token.is('/')))
}
