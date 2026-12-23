// SPDX-License-Identifier: Apache-2.0
//! What a person has to change in a text.

use std::fmt;

/// One thing that is wrong in a text. Shown, it is a sentence for the person
/// who wrote that text:
///
/// ```
/// use cave_home_helpers::{Config, Text};
///
/// let text = "timer:\n  bath:\n    durration: 00:10:00\n";
/// let problems = Config::read(&[Text::configuration("configuration.yaml", text)]);
/// assert_eq!(
///     problems.err().map(|problems| problems[0].to_string()).as_deref(),
///     Some("configuration.yaml, line 3, timer \"bath\": `durration` is not a setting of a \
///           timer; did you mean `duration`?")
/// );
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The name of the text, as it was given.
    pub file: String,
    /// Counted from 1.
    pub line: usize,
    /// What it is in, if it is in something that has a name: `timer "bath"`.
    pub part: Option<String>,
    /// What is wrong, and what to do about it.
    pub what: String,
    /// The text and the line of the other one, if there are two of something.
    pub other: Option<(String, usize)>,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, line {}", self.file, self.line)?;
        if let Some(part) = &self.part {
            write!(f, ", {part}")?;
        }
        write!(f, ": {}", self.what)?;
        if let Some((file, line)) = &self.other {
            write!(f, ", in {file}, line {line}")?;
        }
        Ok(())
    }
}

/// The problems so far, and where the reader is.
#[derive(Debug)]
pub struct Findings {
    pub file: String,
    pub part: Option<String>,
    pub problems: Vec<Problem>,
}

impl Findings {
    pub fn new(file: &str) -> Self {
        Self {
            file: file.to_owned(),
            part: None,
            problems: Vec::new(),
        }
    }

    pub fn tell(&mut self, line: usize, what: impl Into<String>) {
        self.tell_of_two(line, what, None);
    }

    /// The same, and where the `other` one is.
    pub fn tell_of_two(
        &mut self,
        line: usize,
        what: impl Into<String>,
        other: Option<(String, usize)>,
    ) {
        self.problems.push(Problem {
            file: self.file.clone(),
            line,
            part: self.part.clone(),
            what: what.into(),
            other,
        });
    }
}

/// A piece of a text for a message: in one line, and not longer than a person
/// reads.
pub fn cut(text: &str) -> String {
    const LONGEST: usize = 60;
    let mut piece: String = text
        .chars()
        .take(LONGEST)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if text.chars().nth(LONGEST).is_some() {
        piece.push('…');
    }
    piece
}

/// The one of `names` that `name` is a slip of, if it is one.
pub fn nearest<'n>(name: &str, names: &[&'n str]) -> Option<&'n str> {
    let slips = if name.chars().count() < 5 { 1 } else { 2 };
    names
        .iter()
        .map(|known| (slips_between(name, known), *known))
        .filter(|(count, _)| *count <= slips)
        .min_by_key(|(count, _)| *count)
        .map(|(_, known)| known)
}

/// How many letters have to be put in, taken out, changed or swapped with
/// their neighbour to make `b` of `a`.
fn slips_between(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 2 {
        return usize::MAX;
    }
    let mut rows: Vec<Vec<usize>> = vec![(0..=b.len()).collect()];
    for (i, letter) in a.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, other) in b.iter().enumerate() {
            let changed = rows[i][j] + usize::from(letter != other);
            let mut least = changed.min(rows[i][j + 1] + 1).min(row[j] + 1);
            if i > 0 && j > 0 && *letter == b[j - 1] && a[i - 1] == *other {
                least = least.min(rows[i - 1][j - 1] + 1);
            }
            row.push(least);
        }
        rows.push(row);
    }
    rows[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::nearest;

    #[test]
    fn a_slip_is_known() {
        let names = ["duration", "name", "icon", "restore"];
        for (slip, name) in [
            ("durration", Some("duration")),
            ("duraiton", Some("duration")),
            ("nmae", Some("name")),
            ("Icon", Some("icon")),
            ("mode", None),
            ("restored", Some("restore")),
        ] {
            assert_eq!(nearest(slip, &names), name, "{slip}");
        }
    }
}
