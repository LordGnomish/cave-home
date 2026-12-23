// SPDX-License-Identifier: Apache-2.0
//! What a person has to change, and where.

use std::cmp::Ordering;
use std::fmt::{self, Display, Formatter};
use std::sync::Arc;

/// How much of a text from a file is shown in a message, in characters.
const SHOWN: usize = 60;

/// The most problems that are told of one section. More than these is not a
/// list somebody works through.
pub const MOST: usize = 1000;

/// A file of the home, by the name a person knows.
#[derive(Debug, PartialEq, Eq)]
pub struct FileName {
    /// From the folder of the home on: `rooms/bath.yaml`.
    pub name: String,
    /// The how manieth of the files that have been opened.
    pub number: usize,
}

/// Where something stands: a file and a line in it.
///
/// Places have the order in which the files are read, and in one file that of
/// the lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub(crate) file: Arc<FileName>,
    /// Counted from 1; 0 is the file as a whole.
    pub(crate) line: usize,
    pub(crate) column: usize,
}

impl Place {
    /// The name of the file, from the folder of the home on.
    #[must_use]
    pub fn file(&self) -> &str {
        &self.file.name
    }

    /// The line, counted from 1. 0 stands for the file as a whole.
    #[must_use]
    pub const fn line(&self) -> usize {
        self.line
    }

    fn order(&self) -> (usize, usize, usize, &str) {
        (self.file.number, self.line, self.column, &self.file.name)
    }
}

impl Ord for Place {
    fn cmp(&self, other: &Self) -> Ordering {
        self.order().cmp(&other.order())
    }
}

impl PartialOrd for Place {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Display for Place {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.file.name)?;
        if self.line > 0 {
            write!(f, ", line {}", self.line)?;
        }
        Ok(())
    }
}

/// Something a person has to change, or should know: one line with the file,
/// the line in it and a sentence.
///
/// Nothing that comes from a secret is ever in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    place: Place,
    what: String,
}

impl Problem {
    /// `what` is the sentence, without a full stop.
    #[must_use]
    pub fn new(place: &Place, what: impl Into<String>) -> Self {
        Self {
            place: place.clone(),
            what: what.into(),
        }
    }

    #[must_use]
    pub const fn place(&self) -> &Place {
        &self.place
    }

    /// The sentence without the place.
    #[must_use]
    pub fn what(&self) -> &str {
        &self.what
    }
}

impl Display for Problem {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.place, self.what)
    }
}

/// `problems` without those that are told already. A block that is repeated is
/// looked at each time.
pub fn each_once(problems: Vec<Problem>) -> Vec<Problem> {
    let mut once: Vec<Problem> = Vec::new();
    for problem in problems {
        if once.len() < MOST && !once.contains(&problem) {
            once.push(problem);
        }
    }
    once
}

/// `text` as it is shown in a message: in one line, and not all of a long one.
pub fn shown(text: &str) -> String {
    let mut shown = String::new();
    let mut length = 0;
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()) {
        if word.is_empty() {
            continue;
        }
        if length > 0 {
            shown.push(' ');
            length += 1;
        }
        for c in word.chars() {
            if length >= SHOWN {
                shown.push('…');
                return shown;
            }
            shown.push(c);
            length += 1;
        }
    }
    shown
}

/// `names` in a sentence: `a`, `b` or `c`.
pub fn one_of(names: &[impl AsRef<str>]) -> String {
    let mut sentence = String::new();
    for (index, name) in names.iter().enumerate() {
        sentence.push_str(match index {
            0 => "",
            _ if index + 1 == names.len() => " or ",
            _ => ", ",
        });
        sentence.push('`');
        sentence.push_str(name.as_ref());
        sentence.push('`');
    }
    sentence
}

/// The end of a sentence about a name that is not known: `; did you mean …?`,
/// or nothing.
pub fn did_you_mean(nearest: Option<&str>) -> String {
    nearest.map_or_else(String::new, |name| format!("; did you mean `{name}`?"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_shown_in_one_line_and_cut() {
        for (text, expected) in [
            ("", ""),
            ("strip", "strip"),
            (" a  b\n\tc\u{7}d ", "a b c d"),
            (&"x".repeat(60), &*"x".repeat(60)),
            (&"x".repeat(61), &*("x".repeat(60) + "…")),
            (&"ü".repeat(70), &*("ü".repeat(60) + "…")),
        ] {
            assert_eq!(shown(text), expected);
        }
    }

    #[test]
    fn names_stand_in_a_sentence() {
        assert_eq!(one_of(&["a"]), "`a`");
        assert_eq!(one_of(&["a", "b"]), "`a` or `b`");
        assert_eq!(one_of(&["a", "b", "c"]), "`a`, `b` or `c`");
    }
}
