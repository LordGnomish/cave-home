// SPDX-License-Identifier: Apache-2.0
//! Which of two versions of a program is newer.
//!
//! The makers of devices count in many ways: `1.10.2`, `2024.12`, `v3`,
//! `20231204`, `1.0.0-beta.2`. Home Assistant asks `awesomeversion` (release
//! 25.8.0, MIT, © 2020-2022 Joakim Sørensen), whose rules these are, read in
//! its source.

use regex::{Captures, Regex};
use std::cmp::Ordering;
use std::sync::LazyLock;

/// How a version is written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    /// `20231204`
    Build,
    /// `2024.12.1`
    Calendar,
    /// `0x1F`
    Hex,
    /// `1.2.3-beta.2`
    Semantic,
    /// The name of a channel: `stable`.
    Channel,
    /// `1.2.3.4`
    Simple,
    /// `1.2rc3`, as in Python.
    Python,
}

/// An expression for a whole text. The ones here are part of the program: if
/// one could not be read, nothing would be of its form.
fn whole(expression: &str) -> Option<Regex> {
    Regex::new(&format!("^(?:{expression})$")).ok()
}

type Like = LazyLock<Option<Regex>>;

static CALENDAR: Like =
    LazyLock::new(|| whole(r"(\d{2}|\d{4})\.\d{1,2}?(\.?\d{1,2}?\.?)?(\.\d)?(\d*(\w+\d+)?)"));
/// Its fourth group is what stands behind the hyphen.
static SEMANTIC: Like = LazyLock::new(|| {
    let number = r"(0|[1-9]\d*)";
    let word = r"(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)";
    let build = "[0-9a-zA-Z-]+";
    whole(&format!(
        r"{number}\.{number}\.{number}(?:-({word}(?:\.{word})*))?(?:\+{build}(?:\.{build})*)?"
    ))
});
static SIMPLE: Like = LazyLock::new(|| whole(r"[vV]?\d+(\.\d+)+"));
static PYTHON: Like = LazyLock::new(|| {
    let number = "(0|[1-9][0-9]*)";
    whole(&format!(
        r"([1-9][0-9]*!)?{number}(\.{number})*([-_.]?(?:alpha|beta|c|pre|preview|a|b|rc){number})?([-_.]?(?:post|r|rev){number})?([-_.]?(?:d|dev){number})?(?:\+[a-z0-9]+(?:[-_.][a-z0-9]+)*)?"
    ))
});
/// A word with a number behind it: all of it, the word and the number.
static WORD: Like = LazyLock::new(|| whole(r"(?:\d+-|\d|)(([a-z]+)\.?(\d*))"));
/// The word and the number at the beginning of several with hyphens.
static FIRST_WORD: Like = LazyLock::new(|| whole(r"([a-z]+)(\d*)-.*"));
static PART: Like = LazyLock::new(|| whole(r"([a-z]+)(\d*)"));
/// The number of a section, with letters around it.
static SECTION: Like = LazyLock::new(|| Regex::new(r"^[a-z]*(\d+)").ok());

fn is_like(expression: &Like, text: &str) -> bool {
    expression.as_ref().is_some_and(|like| like.is_match(text))
}

fn parts_of<'a>(expression: &Like, text: &'a str) -> Option<Captures<'a>> {
    expression.as_ref()?.captures(text)
}

/// The group `number` of `parts`.
fn group<'a>(parts: &Captures<'a>, number: usize) -> &'a str {
    parts.get(number).map_or("", |part| part.as_str())
}

/// The number in `digits`, and the largest there is for a larger one.
fn number(digits: &str) -> u128 {
    if digits.is_empty() {
        return 0;
    }
    digits.parse().unwrap_or(u128::MAX)
}

/// How far a word is from the version itself.
fn rank(word: &str) -> Option<u8> {
    match word {
        "dev" => Some(0),
        "alpha" => Some(1),
        "beta" => Some(2),
        "rc" => Some(3),
        _ => None,
    }
}

/// The same, with the short words.
fn rank_of_any(word: &str) -> Option<u8> {
    match word {
        "d" => Some(0),
        "a" => Some(1),
        "b" => Some(2),
        word => rank(word),
    }
}

struct Version<'a> {
    text: &'a str,
    form: Form,
    /// What it says besides its numbers: `beta.2`.
    addition: Option<&'a str>,
}

impl<'a> Version<'a> {
    /// `None` if it is written in no way there is.
    fn read(text: &'a str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_suffix('.').unwrap_or(text);
        let text = text.strip_prefix(['v', 'V']).unwrap_or(text);
        let is_hex = |digits: &str| {
            !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
        };
        let form = if ["latest", "dev", "stable", "beta"].contains(&text) {
            Form::Channel
        } else if text.strip_prefix("0x").is_some_and(is_hex) {
            Form::Hex
        } else if !text.is_empty() && text.bytes().all(|digit| digit.is_ascii_digit()) {
            Form::Build
        } else if is_like(&CALENDAR, text) {
            Form::Calendar
        } else if is_like(&SEMANTIC, text) {
            Form::Semantic
        } else if is_like(&SIMPLE, text) {
            Form::Simple
        } else if is_like(&PYTHON, text) {
            Form::Python
        } else {
            return None;
        };
        let addition = match form {
            Form::Channel | Form::Hex => None,
            Form::Semantic => behind_the_hyphen(text)
                .map(|all| parts_of(&WORD, all).map_or(all, |parts| group(&parts, 1))),
            _ => parts_of(&WORD, last_section(text)).map(|parts| group(&parts, 1)),
        };
        Some(Self {
            text,
            form,
            addition,
        })
    }

    fn sections(&self) -> usize {
        match self.form {
            Form::Semantic => 3,
            Form::Hex | Form::Channel | Form::Build => 1,
            _ => {
                let sections = self.text.split('.');
                let is_number =
                    |section: &&str| !section.is_empty() && Some(*section) != self.addition;
                sections.filter(is_number).count()
            }
        }
    }

    fn section(&self, place: usize) -> u128 {
        match self.form {
            Form::Hex if place == 0 => {
                u128::from_str_radix(self.text.trim_start_matches("0x"), 16).unwrap_or(u128::MAX)
            }
            Form::Build if place == 0 => number(self.text),
            Form::Hex | Form::Build => 0,
            _ if place >= self.sections() => 0,
            _ => {
                let section = self.text.split('.').nth(place).unwrap_or_default();
                parts_of(&SECTION, section).map_or(0, |parts| number(group(&parts, 1)))
            }
        }
    }

    /// The word in its addition.
    fn word(&self) -> Option<&'a str> {
        let addition = self.addition?;
        parts_of(&WORD, addition)
            .map(|parts| group(&parts, 2))
            .or_else(|| parts_of(&FIRST_WORD, addition).map(|parts| group(&parts, 1)))
    }

    /// How it is to `other`, by its numbers alone.
    fn by_numbers(&self, other: &Self) -> Ordering {
        (0..self.sections().max(other.sections()))
            .map(|place| self.section(place).cmp(&other.section(place)))
            .find(|order| order.is_ne())
            .unwrap_or(Ordering::Equal)
    }
}

fn last_section(text: &str) -> &str {
    text.rsplit('.').next().unwrap_or(text)
}

/// What a semantic version says behind its three numbers.
fn behind_the_hyphen(text: &str) -> Option<&str> {
    let parts = parts_of(&SEMANTIC, text)?;
    Some(parts.get(4)?.as_str())
}

/// Whether `new` is newer than `old`. `None` if nobody can tell, because one of
/// them is written in no way there is.
pub fn is_newer(new: &str, old: &str) -> Option<bool> {
    let without_v = |text: &str| {
        let text = text.trim();
        let text = text.strip_suffix('.').unwrap_or(text);
        text.strip_prefix(['v', 'V']).unwrap_or(text).to_owned()
    };
    if without_v(new) == without_v(old) {
        return Some(false);
    }
    let (new, old) = (Version::read(new)?, Version::read(old)?);
    if new.form == Form::Channel || old.form == Form::Channel {
        return Some(by_channel(&new, &old));
    }
    let numbers = new.by_numbers(&old);
    if numbers.is_ne() {
        return Some(numbers.is_gt());
    }
    Some(by_addition(&new, &old).unwrap_or_else(|| by_words(&new, &old)))
}

/// A channel is newer than every number.
fn by_channel(new: &Version<'_>, old: &Version<'_>) -> bool {
    let place = |version: &Version<'_>| {
        let channels = ["stable", "beta", "latest", "dev"];
        channels.iter().position(|channel| *channel == version.text)
    };
    match (place(new), place(old)) {
        (Some(new), Some(old)) => new > old,
        (new, _) => new.is_some(),
    }
}

/// By what the last section says besides its number. The version itself is
/// newer than one with an addition.
fn by_addition(new: &Version<'_>, old: &Version<'_>) -> Option<bool> {
    let old_addition = old.addition?;
    let Some(new_addition) = new.addition else {
        return Some(true);
    };
    let words = |version: &Version<'_>| {
        parts_of(&WORD, last_section(version.text))
            .map(|parts| (group(&parts, 2).to_owned(), number(group(&parts, 3))))
    };
    if let Some(((new, new_number), (old, old_number))) = words(new).zip(words(old)) {
        return Some(if new == old {
            new_number > old_number
        } else if let Some((new, old)) = rank_of_any(&new).zip(rank_of_any(&old)) {
            new > old
        } else {
            new > old
        });
    }
    let is_digit = |text: &str| text.len() == 1 && text.as_bytes()[0].is_ascii_digit();
    (is_digit(new_addition) && is_digit(old_addition)).then_some(new_addition > old_addition)
}

/// By all the words a semantic version has.
fn by_words(new: &Version<'_>, old: &Version<'_>) -> bool {
    if new.form != Form::Semantic && old.form != Form::Semantic {
        return false;
    }
    let Some((new_word, old_word)) = new.word().zip(old.word()) else {
        return false;
    };
    if new_word != old_word {
        if let Some((new, old)) = rank(new_word).zip(rank(old_word)) {
            return new > old;
        }
    }
    let first_number = |version: &Version<'_>| {
        let all = behind_the_hyphen(version.text)?;
        let parts = parts_of(&WORD, all).map(|parts| group(&parts, 3));
        let digits = parts.or_else(|| parts_of(&FIRST_WORD, all).map(|parts| group(&parts, 2)))?;
        (!digits.is_empty()).then(|| number(digits))
    };
    match (first_number(new), first_number(old)) {
        (Some(new), Some(old)) if new != old => return new > old,
        (Some(_), None) => return false,
        (None, Some(_)) => return true,
        _ => {}
    }
    let all = behind_the_hyphen(new.text).zip(behind_the_hyphen(old.text));
    all.is_some_and(|(new, old)| by_further_words(new, old))
}

/// By what stands behind the second hyphen and those that follow.
fn by_further_words(new: &str, old: &str) -> bool {
    let (new, old) = (new.split('-').skip(1), old.split('-').skip(1));
    let order = new
        .clone()
        .zip(old.clone())
        .find_map(|(new, old)| by_part(new, old));
    order.unwrap_or_else(|| new.count() > old.count())
}

/// `None` if both are the same.
fn by_part(new: &str, old: &str) -> Option<bool> {
    let differ = |new: &str, old: &str| {
        let is_there = !new.is_empty() && !old.is_empty();
        let (new, old) = (number(new), number(old));
        (is_there && new != old).then_some(new > old)
    };
    if let Some((new, old)) = parts_of(&PART, new).zip(parts_of(&PART, old)) {
        let (new_word, old_word) = (group(&new, 1), group(&old, 1));
        if new_word == old_word {
            return differ(group(&new, 2), group(&old, 2));
        }
        let ranks = rank(new_word).zip(rank(old_word));
        return Some(ranks.map_or(new_word > old_word, |(new, old)| new > old));
    }
    differ(first_digits(new), first_digits(old))
}

fn first_digits(text: &str) -> &str {
    let is_digit = |c: char| c.is_ascii_digit();
    let from_there = text.trim_start_matches(|c| !is_digit(c));
    let end = from_there.find(|c| !is_digit(c));
    end.map_or(from_there, |end| &from_there[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_as_old_as_in_home_assistant() -> Result<(), serde_json::Error> {
        let table: Vec<(String, String)> =
            serde_json::from_str(include_str!("../tests/data/versions.json"))?;
        let mut wrong = Vec::new();
        for (new, row) in &table {
            for ((old, _), expected) in table.iter().zip(row.chars()) {
                let given = match is_newer(new, old) {
                    // The same one is not looked at any further there.
                    _ if new == old => '.',
                    Some(true) => '+',
                    Some(false) => '.',
                    None => '?',
                };
                if given != expected {
                    wrong.push(format!("{new} {old}: {given} and not {expected}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
        assert!(table.len() > 80);
        Ok(())
    }
}
