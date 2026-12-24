// SPDX-License-Identifier: Apache-2.0
//! What there is to say about a text: what is wrong in it, and what is not used.
//!
//! A message is its parts, so that the Portal can say it in the language of the
//! household. [`Display`](fmt::Display) says it in English.

use super::MAX_BYTES;
use std::fmt;

/// Something in the text that has to change before the home can use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The line of the text, counted from 1.
    pub line: usize,
    /// The thing the line belongs to, if it belongs to one.
    pub thing: Option<ThingName>,
    pub kind: ProblemKind,
}

/// Something in the text that a home here does not use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub line: usize,
    pub thing: Option<ThingName>,
    pub kind: NoteKind,
}

/// How to name a thing to a person: by its name, or by its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThingName {
    pub part: Part,
    /// The place in its list, counted from 1.
    pub number: usize,
    pub name: Option<String>,
}

/// A kind of thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    Light,
    Switch,
    Cover,
    Climate,
    Sensor,
    BinarySensor,
    Scene,
}

/// What is wrong. Words of the text that are very long are cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProblemKind {
    /// More than [`MAX_BYTES`].
    TooLong,
    /// Too many blocks inside one another.
    TooDeep,
    /// It cannot be read from here on.
    Unreadable(Unreadable),
    /// `---` in the middle.
    SecondText,
    /// `&name` or `*name`.
    Repeated,
    /// `!include` and the like.
    Tag,
    FieldTwice {
        field: String,
        first_line: usize,
    },
    /// The file is no list of kinds.
    NoFields,
    /// KNX has no such kind of thing.
    UnknownPart {
        word: String,
        nearest: Option<&'static str>,
    },
    UnknownField {
        field: String,
        part: Part,
        nearest: Option<&'static str>,
    },
    /// None of `fields`, of which there has to be one.
    Missing {
        fields: &'static [&'static str],
        part: Part,
    },
    /// More than one of `fields`, of which there can be one.
    OnlyOne {
        fields: &'static [&'static str],
        part: Part,
    },
    /// Nothing behind the colon.
    Nothing {
        field: String,
    },
    /// An empty list.
    Empty {
        field: String,
    },
    /// `found` is what stands there instead.
    WrongValue {
        field: String,
        expected: Expected,
        found: String,
    },
    /// A word that is none of those a field can have. `words` is empty if they
    /// are too many to tell.
    WrongWord {
        field: String,
        word: String,
        words: &'static [&'static str],
        nearest: Option<&'static str>,
    },
    GroupAddress {
        text: String,
    },
    /// `i-…`, a group Home Assistant has for itself.
    InternalAddress {
        text: String,
    },
    /// Another thing of this kind has the same addresses.
    SameAddress {
        part: Part,
        first_line: usize,
    },
}

/// Why a text cannot be read as YAML.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    /// A tab where only spaces can stand.
    Tab,
    Quote,
    Bracket,
    Indentation,
    Other,
}

/// What a field needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Expected {
    Text,
    GroupAddress,
    TrueOrFalse,
    Number,
    /// Not below 0.
    Positive,
    From(f64, f64),
    WholeFrom(i64, i64),
    SyncState {
        /// Whether it can be `false`.
        or_never: bool,
    },
    Fields,
}

/// The limits are no `NaN`.
impl Eq for Expected {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteKind {
    /// Home Assistant has this kind of thing and a home here has not yet.
    PartNotYet(&'static str),
    /// The thing works without this field.
    FieldNotYet {
        field: &'static str,
        part: Part,
    },
    NoEffect {
        field: &'static str,
    },
    /// It has the same addresses as another thing of this kind. Home Assistant tells
    /// them apart by `unique_id`.
    SameAddress {
        part: Part,
        first_line: usize,
    },
    /// `tunneling` and the like: that is for the hub to know.
    Connection {
        field: &'static str,
    },
}

impl Part {
    /// What it is in the home and in the file.
    #[must_use]
    pub const fn domain(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Switch => "switch",
            Self::Cover => "cover",
            Self::Climate => "climate",
            Self::Sensor => "sensor",
            Self::BinarySensor => "binary_sensor",
            Self::Scene => "scene",
        }
    }
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Climate => "thermostat",
            Self::BinarySensor => "binary sensor",
            other => other.domain(),
        })
    }
}

impl fmt::Display for ThingName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.name {
            Some(name) => write!(f, "{} \"{name}\"", self.part),
            None => write!(f, "{} {}", self.part, self.number),
        }
    }
}

fn place(f: &mut fmt::Formatter<'_>, line: usize, thing: Option<&ThingName>) -> fmt::Result {
    write!(f, "line {line}")?;
    if let Some(thing) = thing {
        write!(f, ", {thing}")?;
    }
    f.write_str(": ")
}

impl std::error::Error for Problem {}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        place(f, self.line, self.thing.as_ref())?;
        self.kind.fmt(f)
    }
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        place(f, self.line, self.thing.as_ref())?;
        self.kind.fmt(f)
    }
}

/// "`a`, `b` or `c`"
fn one_of(f: &mut fmt::Formatter<'_>, words: &[&str]) -> fmt::Result {
    for (index, word) in words.iter().enumerate() {
        if index > 0 {
            f.write_str(if index + 1 == words.len() {
                " or "
            } else {
                ", "
            })?;
        }
        write!(f, "`{word}`")?;
    }
    Ok(())
}

fn did_you_mean(f: &mut fmt::Formatter<'_>, nearest: Option<&str>) -> fmt::Result {
    nearest.map_or(Ok(()), |nearest| write!(f, "; did you mean `{nearest}`?"))
}

impl fmt::Display for ProblemKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => write!(f, "this is too much text; up to {MAX_BYTES} bytes are read"),
            Self::TooDeep => f.write_str("too many blocks stand inside one another here"),
            Self::Unreadable(why) => why.fmt(f),
            Self::SecondText => f.write_str("`---` starts a second text; everything is in one"),
            Self::Repeated => f.write_str(
                "blocks that are repeated with `&` and `*` are not possible yet; write it out",
            ),
            Self::Tag => f.write_str(
                "words with `!` in front are not possible yet; write here what stands in the other \
                 file",
            ),
            Self::FieldTwice { field, first_line } => write!(
                f,
                "`{field}` stands here a second time; the first one is in line {first_line}"
            ),
            Self::NoFields => f.write_str(
                "this has to be fields such as `light:` and `switch:`, each with a list below it",
            ),
            Self::UnknownPart { word, nearest } => {
                write!(f, "`{word}` is nothing that KNX has here")?;
                did_you_mean(f, *nearest)
            }
            Self::UnknownField {
                field,
                part,
                nearest,
            } => {
                write!(f, "`{field}` is not a field of a {part}")?;
                did_you_mean(f, *nearest)
            }
            Self::Missing { fields, part } => {
                write!(f, "a {part} needs ")?;
                one_of(f, fields)
            }
            Self::OnlyOne { fields, part } => {
                write!(f, "a {part} has only one of ")?;
                one_of(f, fields)
            }
            Self::Nothing { field } => write!(f, "there is nothing behind `{field}`"),
            Self::Empty { field } => write!(f, "there is nothing in `{field}`"),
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
                if words.is_empty() {
                    return Ok(());
                }
                f.write_str("; it can be ")?;
                one_of(f, words)
            }
            Self::GroupAddress { text } => write!(
                f,
                "`{text}` is not a group address; one looks like `1/2/3`, up to `31/7/255`"
            ),
            Self::InternalAddress { text } => write!(
                f,
                "`{text}` is an address inside Home Assistant, which is not possible here yet"
            ),
            Self::SameAddress { part, first_line } => write!(
                f,
                "it has the same address as another {part}, in line {first_line}; the home could \
                 not tell the two apart"
            ),
        }
    }
}

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Tab => "a line starts with a tab; only spaces can stand there",
            Self::Quote => "a quotation mark does not close, or there is more text behind it",
            Self::Bracket => "a bracket does not close",
            Self::Indentation => {
                "this line does not start under the others of its block, or there is a colon too \
                 many or too few in it"
            }
            Self::Other => "this line cannot be read",
        })
    }
}

impl fmt::Display for Expected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text => f.write_str("a text"),
            Self::GroupAddress => f.write_str("a group address"),
            Self::TrueOrFalse => f.write_str("`true` or `false`"),
            Self::Number => f.write_str("a number"),
            Self::Positive => f.write_str("a number that is not below 0"),
            Self::From(least, most) => write!(f, "a number from {least} to {most}"),
            Self::WholeFrom(least, most) => write!(f, "a whole number from {least} to {most}"),
            Self::SyncState { or_never } => {
                let never = if *or_never { "`false`, " } else { "" };
                write!(
                    f,
                    "`true`, {never}a number of minutes from 2 to 1440, or `init`, `expire 60`, \
                     `every 60`"
                )
            }
            Self::Fields => f.write_str("fields, each with a colon"),
        }
    }
}

impl fmt::Display for NoteKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PartNotYet(word) => write!(
                f,
                "`{word}` is not possible yet; nothing of it is in the home"
            ),
            Self::FieldNotYet { field, part } => write!(
                f,
                "`{field}` is not possible yet; the {part} works without it"
            ),
            Self::NoEffect { field } => write!(f, "`{field}` changes nothing here"),
            Self::SameAddress { part, first_line } => write!(
                f,
                "it has the same address as another {part}, in line {first_line}, and `unique_id` \
                 is not possible yet; it is not in the home"
            ),
            Self::Connection { field } => write!(
                f,
                "`{field}` changes nothing here: the address of the KNX interface is a setting of \
                 the hub"
            ),
        }
    }
}
