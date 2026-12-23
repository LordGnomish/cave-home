// SPDX-License-Identifier: Apache-2.0
//! A look at a template before it is ever used: whether the hub has
//! everything it asks for, and how large what it makes can become.

use super::tokens::{Block, Kind, Token, blocks};
use super::{FILTERS, FUNCTIONS, METHODS, TESTS};
use std::collections::{BTreeSet, HashMap};

/// The most pieces a template can have, and the most brackets inside one
/// another. The engine reads a template level by level, and every `+ 1` or
/// `| round` stands one level deeper than the one before.
const MAX_TOKENS: usize = 600;
const MAX_BRACKETS: usize = 16;

/// The most products in a template. Each is a call around the one before it.
const MAX_PRODUCTS: usize = 64;

/// The most copies of what it is given that a template can make.
const MAX_COPIES: u64 = 10_000;

/// How much longer a list can be as a text than what is in it. The engine writes
/// it with quotes, and a sign that cannot be seen as `\u{1}`.
const AS_TEXT: u64 = 10;

/// What makes a list or a map out of something.
const LISTERS: [&str; 12] = [
    "dictsort",
    "from_json",
    "items",
    "keys",
    "list",
    "map",
    "reject",
    "reverse",
    "select",
    "sort",
    "split",
    "values",
];

/// What can make a text longer.
const GROWERS: [&str; 7] = [
    "format",
    "from_json",
    "join",
    "replace",
    "string",
    "to_json",
    "tojson",
];

/// What looks at every item several times, and how often that counts.
const SORTERS: [&str; 2] = ["dictsort", "sort"];
const SORTING: u64 = 8;

/// The most bytes of a text that a filter puts in many places at once, with its
/// quotes, and the most pieces of what it looks for in all of them.
const SHORT: usize = 18;
const FEW: usize = 32;

/// Tags the hub knows. A template that defines a piece of itself, or takes in
/// another file, is not among them.
const TAGS: [&str; 7] = ["if", "elif", "else", "endif", "for", "endfor", "set"];

/// Names every template can use. The rest are functions, or belong to the
/// kind of the device.
const NAMES: [&str; 5] = ["value", "value_json", "entity_id", "name", "loop"];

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

/// A template that can be used.
#[derive(Debug, PartialEq, Eq)]
pub struct Checked {
    /// What the engine is given: each `a < b` has become a call.
    pub source: String,
    /// How large what it makes can become, all of it and the largest piece.
    pub total: Size,
    pub largest: Size,
    /// Whether it makes the same of a message for every thing.
    pub is_only_of_message: bool,
}

/// Look at `template`, which can use the names `own` besides those every
/// template can.
pub fn check(template: &str, own: &[&str]) -> Result<Checked, Fault> {
    let blocks = blocks(template);
    let tokens = blocks.iter().flat_map(|block| &block.tokens);
    if tokens.clone().count() > MAX_TOKENS || tokens.clone().any(|t| t.depth > MAX_BRACKETS) {
        return Err(Fault::Large);
    }
    let count = |block: &Block<'_>| {
        let places = 0..block.tokens.len();
        places
            .filter(|place| is_product(&block.tokens, *place))
            .count()
    };
    if blocks.iter().map(count).sum::<usize>() > MAX_PRODUCTS {
        return Err(Fault::Large);
    }
    let mut edits = Vec::new();
    let mut sizes = Sizes::default();
    for block in &blocks {
        check_names(block)?;
        check_slices(&block.tokens)?;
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
    let is_only_of_message = |(name, place): &(&str, bool)| {
        ["value", "value_json"].contains(name) || (*place && FUNCTIONS.contains(name))
    };
    Ok(Checked {
        is_only_of_message: sizes.free.iter().all(is_only_of_message),
        source: edited(template, edits),
        total: sizes.total,
        largest: sizes.largest,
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
                    Some(sign) if sign.is('|') => {
                        FILTERS.contains(&token.text) && names_what_is_there(&tokens[index..])
                    }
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

/// Whether the filter `tokens` begin with is given the name of a filter or of
/// a test that is there: `select('odd')`.
fn names_what_is_there(tokens: &[Token<'_>]) -> bool {
    let [filter, bracket, name, ..] = tokens else {
        return true;
    };
    if !bracket.is('(') {
        return true;
    }
    let given: Vec<&Token<'_>> = tokens[2..]
        .iter()
        .take_while(|token| token.depth > bracket.depth)
        .collect();
    // It goes to every item of a list in one step.
    let is_short = |token: &&Token<'_>| match token.kind {
        Kind::Text => token.text.len() <= SHORT,
        Kind::Name => ["true", "false", "none", "True", "False", "None"].contains(&token.text),
        Kind::Number | Kind::Sign(_) => true,
    };
    let is_text = name.kind == Kind::Text;
    let named = name.text.trim_matches(['\'', '"']);
    match filter.text {
        "map" if is_text => {
            let puts = ["d", "default", "iif"].contains(&named);
            FILTERS.contains(&named) && (!puts || given.iter().skip(1).all(is_short))
        }
        "map" => {
            let default = given.iter().position(|token| token.is_name("default"));
            name.is_name("attribute")
                && default.is_none_or(|place| given[place + 1..].iter().all(is_short))
        }
        "select" | "reject" if is_text => {
            let is_search = named == "in";
            let is_little = given.len() <= FEW && given.iter().skip(1).all(is_short);
            TESTS.contains(&named) && (!is_search || is_little)
        }
        "select" | "reject" => given.is_empty(),
        _ => true,
    }
}

/// `a[1:5:2]` is a part of `a`. One that goes backwards is not among what the
/// engine can do with everything.
fn check_slices(tokens: &[Token<'_>]) -> Result<(), Fault> {
    for (index, bracket) in tokens.iter().enumerate().filter(|(_, t)| t.is('[')) {
        let inside = tokens[index + 1..]
            .iter()
            .take_while(|token| token.depth > bracket.depth);
        let mut own = inside.filter(|token| token.depth == bracket.depth + 1);
        let mut colons = own.by_ref().filter(|token| token.is(':'));
        if colons.nth(1).is_none() {
            continue;
        }
        let step: Vec<&Token<'_>> = own.collect();
        let is_forward = match step[..] {
            [] => true,
            [step] => {
                step.kind == Kind::Number && step.text.parse().is_ok_and(|step: u32| step > 0)
            }
            _ => false,
        };
        if !is_forward {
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

/// Turn every `a * b` in `tokens` into `_times(a, b)`. A text times a number is
/// the text so many times, and there it has an end.
fn products(tokens: &[Token<'_>], edits: &mut Vec<Edit>) -> Result<(), Fault> {
    for (index, token) in tokens.iter().enumerate() {
        if !is_product(tokens, index) {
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

/// How large something can become.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Size {
    /// How many copies of what the template is given are in it.
    copies: u64,
    /// The bytes of the texts that stand in the template.
    own: u64,
    /// How often there can be in it what filters add ([`growth`]).
    grown: u64,
}

/// The bytes that the filters of a template can add to `length` bytes, all of
/// them together.
pub fn growth(length: u64) -> u64 {
    length.saturating_mul(4).max(4096)
}

impl Size {
    /// The bytes it has if the template is given `length`.
    pub fn bytes(self, length: u64) -> u64 {
        let copies = self.copies.saturating_mul(length);
        let grown = self.grown.saturating_mul(growth(length));
        copies.saturating_add(self.own).saturating_add(grown)
    }

    const fn plus(self, other: Self) -> Self {
        Self {
            copies: self.copies.saturating_add(other.copies),
            own: self.own.saturating_add(other.own),
            grown: self.grown.saturating_add(other.grown),
        }
    }

    const fn times(self, times: u64) -> Self {
        Self {
            copies: self.copies.saturating_mul(times),
            own: self.own.saturating_mul(times),
            grown: self.grown.saturating_mul(times),
        }
    }
}

/// How large the names of a template are.
#[derive(Default)]
struct Sizes<'t> {
    /// Each with whether there can be a list in it.
    names: HashMap<&'t str, (Size, bool)>,
    total: Size,
    largest: Size,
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
        let (value, condition) = match tag.map(|token| token.text) {
            Some("for") => {
                let is_if = |token: &Token<'_>| token.depth == 0 && token.is_name("if");
                let end = tokens[from..].iter().position(is_if);
                tokens[from..].split_at(end.unwrap_or(tokens.len() - from))
            }
            _ => (&tokens[from..], &tokens[..0]),
        };
        let mut size = self.size(value);
        if let Some(place) = sets {
            for name in tokens[1..place].iter().filter(|t| t.kind == Kind::Name) {
                self.names.insert(name.text, size);
            }
        }
        // It knows the names the loop gives.
        size.0 = size.0.plus(self.size(condition).0);
        self.total = self.total.plus(size.0);
        let is_sorted = tokens.iter().any(|token| SORTERS.contains(&token.text));
        let known = self.largest;
        let new = size.0.times(if is_sorted { SORTING } else { 1 });
        self.largest = Size {
            copies: known.copies.max(new.copies),
            own: known.own.max(new.own),
            grown: known.grown.max(new.grown),
        };
    }

    /// How large what `tokens` say can become, and whether there can be a list
    /// in it.
    fn size(&mut self, tokens: &[Token<'t>]) -> (Size, bool) {
        let mut size = Size::default();
        let (mut has_list, mut can_grow) = (false, false);
        // The places at which something is joined to a text, by their depth: one
        // that is inside another one is written out again there.
        let mut joined = BTreeSet::new();
        let mut brackets = Vec::new();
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
                    if is_part {
                        has_list |= LISTERS.contains(&token.text);
                        can_grow |= GROWERS.contains(&token.text);
                    }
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
                    let copy = Size {
                        copies: 1,
                        ..Size::default()
                    };
                    let (known, is_list) = known.unwrap_or((copy, false));
                    has_list |= is_list;
                    size = size.plus(known);
                }
                Kind::Text | Kind::Number => {
                    // `map('replace', …)`
                    can_grow |= GROWERS.contains(&token.text.trim_matches(['\'', '"']));
                    size.own = size.own.saturating_add(token.text.len() as u64);
                }
                Kind::Sign('~') => {
                    joined.insert(token.depth);
                }
                Kind::Sign(':') if brackets.last() == Some(&'[') => {
                    // `value[1:]` is a part of it, and one more of them.
                    size.copies = size.copies.saturating_add(1);
                }
                Kind::Sign(sign @ ('[' | '{' | '(')) => {
                    brackets.push(sign);
                    // And not a part of something: `value[0]`.
                    has_list |= sign != '(' && before.is_none_or(|token| !ends(token));
                }
                Kind::Sign(']' | '}' | ')') => {
                    brackets.pop();
                }
                Kind::Sign(_) => {}
            }
        }
        size.grown = size.grown.saturating_add(u64::from(can_grow));
        if has_list {
            for _ in joined {
                size = size.times(AS_TEXT);
            }
        }
        (size, has_list)
    }
}
