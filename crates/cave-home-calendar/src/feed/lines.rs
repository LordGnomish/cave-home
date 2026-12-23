// SPDX-License-Identifier: Apache-2.0
//! From the bytes of a calendar to its lines (RFC 5545, section 3.1).

use super::problem::{Problem, What};

/// One line, `NAME;PARAMETER=value:value`, with those that continue it.
#[derive(Debug, Clone)]
pub struct Line {
    /// Where it begins, counted from 1.
    pub at: usize,
    /// In capitals.
    pub name: String,
    parameters: Vec<(String, String)>,
    pub value: String,
}

impl Line {
    /// The value of the parameter `name`.
    pub fn parameter(&self, name: &str) -> Option<&str> {
        let found = self.parameters.iter().find(|(known, _)| known == name);
        found.map(|(_, value)| value.as_str())
    }
}

/// The lines in `bytes`. One that is none is among the `problems`.
pub fn lines(bytes: &[u8], problems: &mut Vec<Problem>) -> Vec<Line> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut whole: Vec<(usize, Vec<u8>)> = Vec::new();
    for (index, line) in bytes.split(|byte| *byte == b'\n').enumerate() {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        // A long line is broken wherever its length says so, in the middle of
        // a letter too. So the pieces are put together before they are text.
        match (line, whole.last_mut()) {
            ([b' ' | b'\t', rest @ ..], Some((_, before))) => before.extend_from_slice(rest),
            _ => whole.push((index + 1, line.to_vec())),
        }
    }
    let mut lines = Vec::with_capacity(whole.len());
    for (at, bytes) in whole {
        if bytes.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let text = String::from_utf8(bytes).unwrap_or_else(|error| {
            problems.push(Problem::new(at, What::Letters));
            String::from_utf8_lossy(error.as_bytes()).into_owned()
        });
        match line(at, &text) {
            Some(line) => lines.push(line),
            None => problems.push(Problem::new(at, What::NoLine)),
        }
    }
    lines
}

fn line(at: usize, text: &str) -> Option<Line> {
    let (head, value) = split(text, ':')?;
    let mut parameters = Vec::new();
    let (name, mut rest) = split(head, ';').map_or((head, None), |(name, rest)| (name, Some(rest)));
    while let Some(text) = rest {
        let one;
        (one, rest) = split(text, ';').map_or((text, None), |(one, rest)| (one, Some(rest)));
        if let Some((name, value)) = one.split_once('=') {
            let value = value.trim().trim_matches('"').to_owned();
            parameters.push((name.trim().to_ascii_uppercase(), value));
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
