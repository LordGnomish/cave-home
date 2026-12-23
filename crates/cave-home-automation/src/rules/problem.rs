// SPDX-License-Identifier: Apache-2.0
//! What there is to say about a text: what is wrong in it, what is not
//! possible yet, and which fields change nothing.
//!
//! A [`Problem`] is its parts: the line, the rule and a [`ProblemKind`] with
//! the words that stand in the text. The Portal says it in the language of
//! the household; [`Display`](fmt::Display) says it in English. None of the
//! enums is `non_exhaustive`, so that a new kind that nobody has translated
//! does not compile.

use std::fmt;

use super::{MAX_BYTES, MAX_DEPTH};

/// Something in the text that has to change before the home can use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The line of the text, counted from 1.
    pub line: usize,
    /// The rule the line belongs to; `None` in front of the first one, and
    /// where there is no list of rules.
    pub rule: Option<RuleName>,
    pub kind: ProblemKind,
}

/// How to name a rule to a person: by its alias, or by its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleName {
    /// The place in the list, counted from 1.
    pub number: usize,
    pub alias: Option<String>,
}

/// What is wrong. Words of the text that are very long are cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProblemKind {
    /// More than [`MAX_BYTES`].
    TooLong,
    /// Blocks inside one another beyond [`MAX_DEPTH`].
    TooDeep,
    /// Too much once everything that is repeated is written out.
    TooMuch,
    /// It cannot be read from here on.
    Unreadable(Unreadable),
    /// `---` in the middle: a file holds one list.
    SecondText,
    /// No list of rules. `field` is the first field if there are fields.
    NotAList { field: Option<String> },
    /// Something else where a rule, a trigger, a condition or a step belongs.
    NotAPart { part: Part, found: Found },
    /// The part has no such field. `nearest` is the one that was meant, if
    /// one looks alike.
    UnknownField {
        field: String,
        part: Part,
        nearest: Option<&'static str>,
    },
    /// The same field twice in one place.
    FieldTwice { field: String, first_line: usize },
    /// A field under its older and its newer name.
    TwoNames {
        old: &'static str,
        new: &'static str,
    },
    /// `not:` next to `or:` in one block: two conditions, and the dash in
    /// front of the second is missing.
    SecondCondition {
        first: &'static str,
        second: &'static str,
    },
    /// A field that has to be there is not.
    Missing { field: &'static str, part: Part },
    /// Neither `above` nor `below`.
    NoLimit { part: Part },
    /// None of `fields`, of which there has to be one.
    MissingOneOf {
        fields: &'static [&'static str],
        part: Part,
    },
    /// A list without anything in it.
    Empty { field: String },
    /// A value of the wrong kind.
    WrongValue {
        field: String,
        expected: Expected,
        found: Found,
    },
    /// A word that is none of those a field can have.
    WrongWord {
        field: &'static str,
        word: String,
        words: &'static [&'static str],
        nearest: Option<&'static str>,
    },
    /// Not `domain.name`.
    EntityId { text: String },
    /// Not `domain.name` either.
    ActionName { text: String },
    /// `“on”`: marks from a phone or a word processor, which YAML takes for a
    /// part of the text.
    PrintedQuotes { text: String },
    /// `true`, `false`, `yes` or `no` where a state belongs.
    YesOrNoAsState { text: String },
    /// `on`, `off`, `yes` or `no` without quotes among the data of an action.
    WordOrYesNo { text: String, yes: bool },
    /// `0123`, `0x1F`, `1_000`: a number for one reader of YAML, another
    /// number or a text for the next.
    NumberOrText { text: String },
    /// `5:00` without quotes.
    HoursOrMinutes { text: String },
    /// Longer than the engine can wait.
    WaitTooLong,
    /// `above` is not smaller than `below`.
    NothingBetween { above: String, below: String },
    /// The id of another rule.
    SameId { id: String, first_line: usize },
    /// A template with more in it than is shown to the engine.
    LongTemplate,
    /// A text without `{{ … }}` where a template belongs.
    NoTemplate { field: &'static str },
    /// The template cannot be read.
    BrokenTemplate,
    /// Something the engine does not have, or has with another meaning.
    TemplateName {
        name: String,
        nearest: Option<&'static str>,
    },
    /// A text that a template compares with a number, such as the state of an
    /// entity. The two have no order, and are never the same.
    TextWithNumber { text: String },
    /// Home Assistant can do it, a home here cannot.
    NotYet(NotYet),
}

/// Why a text cannot be read as YAML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unreadable {
    /// A tab where only spaces can stand.
    Tab,
    /// A character that cannot be seen: a space of another kind, or a mark
    /// for the direction of writing.
    Invisible,
    /// A quotation mark that does not close.
    Quote,
    /// More text behind the closing quotation mark, which is often the first
    /// one of the next text.
    BehindQuote,
    /// A bracket that does not close.
    Bracket,
    /// A bracket that is closed by one of another kind.
    WrongBracket,
    /// A colon in a text without quotes.
    Colon,
    /// A line that should be a field and has no colon, or no space behind it.
    NoColon,
    /// A line that starts at a place where none of the lines above does.
    Indentation,
    /// A character no text without quotes can start with.
    Character(char),
    /// `{{ … }}` without quotes.
    TemplateWithoutQuotes,
    /// `*name` without a `&name` above it.
    UnknownBlock(String),
    /// `*name` inside the block `&name`.
    BlockInItself,
    /// A list or a block as the name of a field.
    FieldName,
    /// Anything else.
    Other,
}

/// What Home Assistant can do and a home here cannot do yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotYet {
    /// A kind of trigger.
    Trigger(String),
    /// A kind of condition.
    Condition(String),
    /// A kind of step, by the field that names it.
    Step(&'static str),
    /// A mode other than `single`.
    Mode(String),
    /// `variables`, `trigger_variables`.
    Variables,
    /// `use_blueprint`.
    Blueprint,
    /// `attribute`.
    Attribute,
    /// `from` or `to` without a value: any change of the state.
    AnyState { field: &'static str },
    /// `not_from`, `not_to`.
    Except { field: &'static str },
    /// `value_template` of a number.
    CalculatedNumber,
    /// The id of an entity as `above` or `below`.
    LimitOfEntity { field: &'static str },
    /// An entity whose time is meant, where a time of day belongs.
    TimeOfEntity { field: &'static str },
    /// The id of a helper as the state to compare with.
    StateOfEntity { text: String },
    /// An event that nothing in a home sends to rules.
    Event(String),
    /// `context` of an event.
    Sender,
    /// A list in `event_data`.
    ListInEventData,
    /// `while`, `until` or `for_each`.
    Repeat(&'static str),
    /// More than one trigger to wait for.
    SeveralWaits,
    /// To go on when the time of a wait is up.
    GoOnAfterTimeout,
    /// `continue_on_error: true`.
    GoOnAfterError,
    /// `response_variable`.
    Answer,
    /// A room, a floor, a label or a device as the target.
    Target(&'static str),
    /// A template in a field that has to have its value already.
    Template { field: String },
    /// `!input`, `!secret`, `!include`.
    Tag(String),
    /// `<<`.
    Merge,
}

/// A part of a file, with its kind where that decides which fields it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Rule,
    Trigger(Option<&'static str>),
    Condition(Option<&'static str>),
    Step(Option<&'static str>),
    /// One of the options of `choose`.
    Choice,
    Target,
    Duration,
    /// Not of a rule, but of the list of zones.
    Zone,
}

/// What a field needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expected {
    Text,
    State,
    EntityId,
    Number,
    WholeNumber,
    TrueOrFalse,
    Duration,
    /// A duration that can be negative.
    Offset,
    /// The id of a zone.
    Zone,
    Latitude,
    Longitude,
    Metres,
    /// `17:30`, with seconds or without.
    TimeOfDay,
    /// `mon` to `sun`.
    Weekday,
    /// A number from 0 to `last`, `/n` for every nth of them, `*` for all.
    Pattern {
        last: u8,
    },
    Fields,
}

/// What stands there instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Nothing,
    Text(String),
    List,
    Fields,
    /// Something that is nobody's business, a wrong number of a place.
    Hidden,
}

/// A field that Home Assistant has and that changes nothing here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub field: &'static str,
    pub part: Part,
    /// The lines it stands in.
    pub lines: Vec<usize>,
}

impl std::error::Error for Problem {}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}", self.line)?;
        if let Some(rule) = &self.rule {
            write!(f, ", {rule}")?;
        }
        write!(f, ": {}", self.kind)
    }
}

impl fmt::Display for RuleName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.alias {
            Some(alias) => write!(f, "rule \"{alias}\""),
            None => write!(f, "rule {}", self.number),
        }
    }
}

impl fmt::Display for ProblemKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => write!(f, "this is too much text; up to {MAX_BYTES} bytes are read"),
            Self::TooDeep => write!(
                f,
                "too many blocks stand inside one another here; up to {MAX_DEPTH} are read"
            ),
            Self::TooMuch => f.write_str(
                "with everything it repeats written out, this is too much to read; make fewer \
                 rules or shorter lists of it",
            ),
            Self::Unreadable(why) => why.fmt(f),
            Self::SecondText => {
                f.write_str("`---` starts a second text; all rules stand in one list")
            }
            Self::NotAList { field: Some(field) } if field.starts_with("automation") => write!(
                f,
                "leave out the line `{field}:`; the text has to be the list of rules alone, and \
                 every rule starts with a dash"
            ),
            Self::NotAList { .. } => f.write_str(
                "the text has to be a list of rules, and every rule starts with a dash, as in \
                 `- alias: Hallway`",
            ),
            Self::NotAPart { part, found } => write!(
                f,
                "{found} stands where {part} is expected; it needs {}",
                Expected::Fields
            ),
            Self::UnknownField {
                field,
                part,
                nearest,
            } => {
                write!(f, "`{field}` is not a field of {part}")?;
                did_you_mean(f, *nearest)
            }
            Self::FieldTwice { field, first_line } => write!(
                f,
                "`{field}` stands here a second time; the first one is in line {first_line}"
            ),
            Self::TwoNames { old, new } => write!(
                f,
                "`{old}` is the older name of `{new}`; keep one of the two"
            ),
            Self::SecondCondition { first, second } => write!(
                f,
                "`{second}` starts a second condition next to `{first}`; put a dash in front of it"
            ),
            Self::Missing { field, part } => write!(f, "{part} needs `{field}`"),
            Self::NoLimit { part } => write!(f, "{part} needs `above` or `below`"),
            Self::MissingOneOf { fields, part } => {
                write!(f, "{part} needs ")?;
                one_of(f, fields)
            }
            Self::Empty { field } => write!(f, "there is nothing in `{field}`"),
            Self::WrongValue {
                field,
                expected,
                found: Found::Nothing,
            } => write!(f, "there is nothing behind `{field}`; it needs {expected}"),
            Self::WrongValue {
                field,
                expected,
                found,
            } => write!(f, "`{field}` needs {expected}, not {found}"),
            Self::WrongWord {
                field,
                word,
                words,
                nearest,
            } => {
                write!(f, "`{field}` cannot be `{word}`")?;
                if nearest.is_some() {
                    return did_you_mean(f, *nearest);
                }
                f.write_str("; it can be ")?;
                one_of(f, words)
            }
            Self::EntityId { text } => write!(
                f,
                "`{text}` is not the id of an entity; an id looks like `light.stairs`"
            ),
            Self::ActionName { text } => write!(
                f,
                "`{text}` is not the name of an action; a name looks like `light.turn_on`"
            ),
            Self::SameId { id, first_line } => write!(
                f,
                "another rule has the id `{id}` already, in line {first_line}"
            ),
            Self::NothingBetween { above, below } => write!(
                f,
                "no number is above {above} and below {below} at the same time"
            ),
            Self::NotYet(what) => what.fmt(f),
            _ => self.fmt_meaning(f),
        }
    }
}

impl ProblemKind {
    /// The kinds that are about what a value means.
    fn fmt_meaning(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PrintedQuotes { text } => write!(
                f,
                "`{text}` stands in printed quotation marks, which belong to the text here; use \
                 the straight ones, as in `\"on\"`"
            ),
            Self::YesOrNoAsState { text } => write!(
                f,
                "`{text}` without quotes is not a state; write `on` or `off`, or put it in \
                 quotes if the state is really called that"
            ),
            Self::WordOrYesNo { text, yes } => write!(
                f,
                "`{text}` without quotes can be a word, or a {}; write `\"{text}\"` for the \
                 word, or `{yes}`",
                if *yes { "yes" } else { "no" }
            ),
            Self::NumberOrText { text } => write!(
                f,
                "`{text}` without quotes is not read as the same number everywhere; put it in \
                 quotes if it is a text, such as a code"
            ),
            Self::HoursOrMinutes { text } => {
                let first = text.split(':').next().unwrap_or(text);
                write!(
                    f,
                    "`{text}` without quotes can be {first} hours or {first} minutes; write \
                     hours, minutes and seconds, as in `\"00:05:00\"`"
                )
            }
            Self::WaitTooLong => {
                f.write_str("this is longer than a rule can wait, about two years")
            }
            Self::LongTemplate => f.write_str(
                "this template is too long; make it shorter, or several conditions of it",
            ),
            Self::NoTemplate { field } => write!(
                f,
                "there is no template in `{field}`; a template looks like \
                 `\"{{{{ is_state('light.stairs', 'on') }}}}\"`"
            ),
            Self::TemplateName { name, nearest } => {
                write!(f, "a template cannot use `{name}` here yet")?;
                did_you_mean(f, *nearest)
            }
            Self::TextWithNumber { text } => write!(
                f,
                "`{text}` is a text, also when it looks like a number; put `| float(0)` behind \
                 it to compare it with a number"
            ),
            _ => f.write_str(
                "the template has a mistake in it; check its brackets, quotes and commas",
            ),
        }
    }
}

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tab => {
                f.write_str("a tab stands at the beginning of the line; indent with spaces")
            }
            Self::Invisible => f.write_str(
                "this line has an invisible character in it, as copied texts have; type it again \
                 with ordinary spaces",
            ),
            Self::Quote => f.write_str("a quotation mark opens here and does not close"),
            Self::BehindQuote => f.write_str(
                "something stands behind a text in quotes; a quotation mark is missing here or \
                 in a line above",
            ),
            Self::Bracket => f.write_str("a bracket opens here and does not close"),
            Self::WrongBracket => f.write_str("the brackets in this line do not belong together"),
            Self::Colon => f.write_str(
                "a second colon stands in this line; put the text in quotes if the colon \
                 belongs to it",
            ),
            Self::NoColon => f.write_str(
                "the name of a field needs a colon and a space behind it, as in `to: \"on\"`",
            ),
            Self::Indentation => f.write_str(
                "this line starts at another place than the lines it belongs to; check the \
                 spaces at its beginning",
            ),
            Self::Character(character) => write!(
                f,
                "a text that starts with `{character}` has to stand in quotes"
            ),
            Self::TemplateWithoutQuotes => {
                f.write_str("a template has to stand in quotes, as in `\"{{ … }}\"`")
            }
            Self::UnknownBlock(name) => write!(
                f,
                "`*{name}` repeats a block that is marked `&{name}`, and there is none above"
            ),
            Self::BlockInItself => f.write_str("this block would contain itself"),
            Self::FieldName => f.write_str("the name of a field has to be a word"),
            Self::Other => f.write_str(
                "this line cannot be read; look for a bracket, a quotation mark or a colon that \
                 does not belong here",
            ),
        }
    }
}

impl fmt::Display for NotYet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Trigger(kind) => {
                write!(f, "a trigger of the kind `{kind}` is not possible yet")
            }
            Self::Condition(kind) => {
                write!(f, "a condition of the kind `{kind}` is not possible yet")
            }
            Self::Step(field) => write!(f, "the step `{field}` is not possible yet"),
            Self::Mode(mode) => write!(
                f,
                "the mode `{mode}` is not possible yet; a rule here runs once at a time \
                 (`single`)"
            ),
            Self::Variables => f.write_str("variables are not possible yet"),
            Self::Blueprint => f.write_str("a rule made from a blueprint is not possible yet"),
            Self::Attribute => f.write_str(
                "looking at an attribute (`attribute`) is not possible yet; a rule looks at the \
                 state",
            ),
            Self::AnyState { field } => write!(
                f,
                "an empty `{field}`, for a change {field} any state, is not possible yet"
            ),
            Self::Except { field } => {
                write!(f, "leaving states out (`{field}`) is not possible yet")
            }
            Self::CalculatedNumber => {
                f.write_str("calculating the number first (`value_template`) is not possible yet")
            }
            Self::LimitOfEntity { field } => write!(
                f,
                "the state of another entity as the limit (`{field}`) is not possible yet; write \
                 a number"
            ),
            Self::TimeOfEntity { field } => write!(
                f,
                "taking the time from an entity (`{field}`) is not possible yet; write {}",
                Expected::TimeOfDay
            ),
            Self::StateOfEntity { text } => {
                write!(
                    f,
                    "comparing with the state of `{text}` is not possible yet"
                )
            }
            Self::Event(name) => {
                write!(f, "reacting to the event `{name}` is not possible yet")
            }
            Self::Sender => {
                f.write_str("asking who is behind an event (`context`) is not possible yet")
            }
            Self::ListInEventData => f.write_str("a list in `event_data` is not possible yet"),
            Self::Repeat(field) => write!(
                f,
                "repeating with `{field}` is not possible yet; a number of times (`count`) is"
            ),
            Self::SeveralWaits => {
                f.write_str("waiting for more than one thing at a time is not possible yet")
            }
            Self::GoOnAfterTimeout => f.write_str(
                "going on when the time is up is not possible yet; with `continue_on_timeout: \
                 false` the rule stops then",
            ),
            Self::GoOnAfterError => f.write_str(
                "going on after a step that failed (`continue_on_error`) is not possible yet",
            ),
            Self::Answer => f.write_str(
                "using the answer of an action (`response_variable`) is not possible yet",
            ),
            Self::Target(field) => write!(
                f,
                "choosing with `{field}` is not possible yet; name the entities with `entity_id`"
            ),
            Self::Template { field } => {
                write!(f, "a template in `{field}` is not possible yet")
            }
            Self::Tag(tag) => write!(f, "`{tag}` is not possible yet; write what it stands for"),
            Self::Merge => f.write_str(
                "taking over the fields of another block (`<<`) is not possible yet; write them \
                 out",
            ),
        }
    }
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, name) = match self {
            Self::Rule => return f.write_str("a rule"),
            Self::Choice => return f.write_str("an option"),
            Self::Target => return f.write_str("a target"),
            Self::Duration => return f.write_str("a duration"),
            Self::Zone => return f.write_str("a zone"),
            Self::Trigger(kind) => (kind, "trigger"),
            Self::Condition(kind) => (kind, "condition"),
            Self::Step(kind) => (kind, "step"),
        };
        match kind {
            Some(kind) if kind.starts_with(['a', 'e', 'i', 'o', 'u']) => {
                write!(f, "an `{kind}` {name}")
            }
            Some(kind) => write!(f, "a `{kind}` {name}"),
            None => write!(f, "a {name}"),
        }
    }
}

impl fmt::Display for Expected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Pattern { last } => {
                return write!(
                    f,
                    "a number up to {last}, `\"/5\"` for every fifth, or `\"*\"` for all"
                );
            }
            Self::Text => "a text",
            Self::State => "a state",
            Self::EntityId => "the id of an entity, such as `light.stairs`",
            Self::Number => "a number",
            Self::WholeNumber => "a whole number",
            Self::TrueOrFalse => "`true` or `false`",
            Self::Duration => "a duration such as `\"00:05:00\"` or `minutes: 5`",
            Self::Offset => {
                "a duration such as `\"00:05:00\"` or `minutes: 5`, with a minus in front for \
                 before"
            }
            Self::Zone => "the id of a zone, such as `zone.home`",
            Self::Latitude => "a number from -90 to 90, with a point and no comma",
            Self::Longitude => "a number from -180 to 180, with a point and no comma",
            Self::Metres => "a number of metres",
            Self::TimeOfDay => "a time of day such as `\"17:30\"`",
            Self::Weekday => "a day of the week such as `mon`",
            Self::Fields => "fields with a name and a colon",
        })
    }
}

impl fmt::Display for Found {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nothing => f.write_str("nothing"),
            Self::Text(text) => write!(f, "`{text}`"),
            Self::List => f.write_str("a list"),
            Self::Fields => f.write_str("a block of fields"),
            Self::Hidden => f.write_str("what stands there"),
        }
    }
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` of {} has no effect here (", self.field, self.part)?;
        f.write_str(if self.lines.len() == 1 {
            "line "
        } else {
            "lines "
        })?;
        for (index, line) in self.lines.iter().enumerate() {
            let comma = if index == 0 { "" } else { ", " };
            write!(f, "{comma}{line}")?;
        }
        f.write_str(")")
    }
}

fn did_you_mean(f: &mut fmt::Formatter<'_>, nearest: Option<&str>) -> fmt::Result {
    nearest.map_or(Ok(()), |nearest| write!(f, "; did you mean `{nearest}`?"))
}

/// `a`, `b` or `c`.
fn one_of(f: &mut fmt::Formatter<'_>, words: &[&str]) -> fmt::Result {
    for (index, word) in words.iter().enumerate() {
        let before = match index {
            0 => "",
            _ if index + 1 == words.len() => " or ",
            _ => ", ",
        };
        write!(f, "{before}`{word}`")?;
    }
    Ok(())
}
