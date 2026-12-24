// SPDX-License-Identifier: Apache-2.0
//! From the bytes of a calendar to its lines (RFC 5545, section 3.1).

use super::problem::{Problem, Problems, What};

/// The most lines that a calendar can have, without the empty ones. In one of
/// ten megabytes they are twenty letters long then.
const MOST_LINES: usize = 500_000;

/// The parameters that somebody asks for. The others are not kept.
const PARAMETERS: [&str; 3] = ["TZID", "RANGE", "VALUE"];

/// One line, `NAME;PARAMETER=value:value`, with those that continue it.
#[derive(Debug, Clone)]
pub struct Line {
    /// Where it begins, counted from 1.
    pub at: usize,
    /// In capitals.
    pub name: String,
    parameters: Vec<(&'static str, String)>,
    pub value: String,
}

impl Line {
    /// The value of the parameter `name`.
    pub fn parameter(&self, name: &str) -> Option<&str> {
        let found = self.parameters.iter().find(|(known, _)| *known == name);
        found.map(|(_, value)| value.as_str())
    }
}

/// The lines in `bytes`. One that is none is told.
///
/// # Errors
/// There are too many.
pub fn lines(bytes: &[u8], problems: &mut Problems) -> Result<Vec<Line>, Problem> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut lines = Vec::new();
    let mut pieces = bytes.split(|byte| *byte == b'\n').enumerate().peekable();
    while let Some((index, first)) = pieces.next() {
        // A long line is broken wherever its length says so, in the middle of
        // a letter too. So the pieces are put together before they are text.
        let mut whole = without_end(first).to_vec();
        while let Some((_, [b' ' | b'\t', rest @ ..])) =
            pieces.next_if(|(_, piece)| piece.starts_with(b" ") || piece.starts_with(b"\t"))
        {
            whole.extend_from_slice(without_end(rest));
        }
        if whole.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let at = index + 1;
        let text = String::from_utf8(whole).unwrap_or_else(|error| {
            problems.tell(Problem::new(at, What::Letters));
            String::from_utf8_lossy(error.as_bytes()).into_owned()
        });
        let Some(line) = line(at, &text) else {
            problems.tell(Problem::new(at, What::NoLine));
            continue;
        };
        if lines.len() == MOST_LINES {
            return Err(Problem::new(at, What::TooManyLines));
        }
        lines.push(line);
    }
    Ok(lines)
}

fn without_end(piece: &[u8]) -> &[u8] {
    piece.strip_suffix(b"\r").unwrap_or(piece)
}

fn line(at: usize, text: &str) -> Option<Line> {
    let (head, value) = split(text, ':')?;
    let mut parameters = Vec::new();
    let (name, mut rest) = split(head, ';').map_or((head, None), |(name, rest)| (name, Some(rest)));
    while let Some(text) = rest {
        let one;
        (one, rest) = split(text, ';').map_or((text, None), |(one, rest)| (one, Some(rest)));
        if let Some((name, value)) = one.split_once('=') {
            let name = name.trim();
            let known = PARAMETERS
                .iter()
                .find(|known| known.eq_ignore_ascii_case(name));
            // The first one counts.
            let is_there = |known: &str| parameters.iter().any(|(there, _)| *there == known);
            if let Some(known) = known.filter(|known| !is_there(known)) {
                // Nearly every line has one or none, and there can be many lines.
                parameters.reserve_exact(1);
                parameters.push((*known, value.trim().trim_matches('"').to_owned()));
            }
        }
    }
    let name = name.trim().to_ascii_uppercase();
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.');
    (!name.is_empty() && name.bytes().all(is_name)).then(|| Line {
        at,
        name,
        parameters,
        value: value.to_owned(),
    })
}

/// `text` in front of the first `mark` that is not between quotes, and behind
/// it.
fn split(text: &str, mark: char) -> Option<(&str, &str)> {
    let mut is_quoted = false;
    let place = text.find(|letter| {
        is_quoted ^= letter == '"';
        letter == mark && !is_quoted
    })?;
    Some((&text[..place], &text[place + mark.len_utf8()..]))
}

/// What a person has written, in the form of section 3.3.11.
pub fn text(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    let mut letters = value.chars();
    while let Some(letter) = letters.next() {
        if letter != '\\' {
            text.push(letter);
            continue;
        }
        match letters.next() {
            Some('n' | 'N') => text.push('\n'),
            Some(letter @ ('\\' | ';' | ',' | ':' | '"')) => text.push(letter),
            other => {
                text.push('\\');
                text.extend(other);
            }
        }
    }
    text
}
