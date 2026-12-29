// SPDX-License-Identifier: Apache-2.0
//! What a request says besides its body: in headers, or behind the `?` of the
//! address (<https://docs.ntfy.sh/publish/#list-of-all-parameters>).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hyper::HeaderMap;
use hyper::http::request::Parts;

pub struct Params<'r> {
    headers: &'r HeaderMap,
    query: Vec<(String, String)>,
    /// What counts in the place of the headers with these names.
    instead: Vec<(&'static str, String)>,
}

impl<'r> Params<'r> {
    pub fn of(request: &'r Parts) -> Self {
        let query = request.uri.query().unwrap_or_default();
        let query = form_urlencoded::parse(query.as_bytes())
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect();
        Self {
            headers: &request.headers,
            query,
            instead: Vec::new(),
        }
    }

    /// Let `value` count in the place of the header `name`.
    pub fn set(&mut self, name: &'static str, value: String) {
        self.instead.push((name, value));
    }

    /// The first of `names` that says something, among the headers first.
    pub fn get(&self, names: &[&str]) -> Option<String> {
        let header = names.iter().find_map(|name| {
            let set = self.instead.iter().find(|(set, _)| set == name);
            let value = if let Some((_, value)) = set {
                value.into()
            } else {
                String::from_utf8_lossy(self.headers.get(*name)?.as_bytes())
            };
            let value = decoded(value.trim()).trim().to_owned();
            let is_other = *name == "priority" && is_about_request(&value);
            (!value.is_empty() && !is_other).then_some(value)
        });
        header.or_else(|| self.query(names))
    }

    /// The first of `names` that says something behind the `?`.
    pub fn query(&self, names: &[&str]) -> Option<String> {
        names.iter().find_map(|name| {
            let (_, value) = self.query.iter().find(|(given, _)| given == name)?;
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_owned())
        })
    }

    /// Whether one of `names` says yes, or `otherwise`.
    pub fn is(&self, names: &[&str], otherwise: bool) -> bool {
        self.get(names).map_or(otherwise, |value| {
            matches!(value.to_lowercase().as_str(), "1" | "yes" | "true")
        })
    }

    /// The parts of a list with commas.
    pub fn list(&self, names: &[&str]) -> Vec<String> {
        let value = self.get(names).unwrap_or_default();
        let parts = value.split(',').map(str::trim);
        parts
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect()
    }
}

/// Whether `priority` is the header of RFC 9218 with this name, which says how
/// urgent the request is, and not the message: `u=3, i`.
fn is_about_request(priority: &str) -> bool {
    priority.split(',').all(|part| {
        let part = part.trim();
        let urgency = part.strip_prefix("u=");
        matches!(part, "i" | "i=?0" | "i=?1")
            || urgency.is_some_and(|it| !it.is_empty() && it.bytes().all(|it| it.is_ascii_digit()))
    })
}

/// `text` with the words of RFC 2047 in it written out: `=?UTF-8?B?…?=`. What
/// is none stays as it is.
fn decoded(text: &str) -> String {
    let mut done = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("=?") {
        let Some((word, after)) = encoded_word(&rest[start + 2..]) else {
            done.push_str(&rest[..start + 2]);
            rest = &rest[start + 2..];
            continue;
        };
        // Blanks between two such words are not part of the text.
        let before = &rest[..start];
        if !before.trim().is_empty() || done.is_empty() {
            done.push_str(before);
        }
        done.push_str(&word);
        rest = after;
    }
    done.push_str(rest);
    done
}

/// The word that `text` begins with, behind its `=?`, and what follows it.
fn encoded_word(text: &str) -> Option<(String, &str)> {
    let (charset, text) = text.split_once('?')?;
    let (encoding, text) = text.split_once('?')?;
    let (word, after) = text.split_once("?=")?;
    let bytes = match encoding {
        "B" | "b" => STANDARD.decode(word).ok()?,
        "Q" | "q" => quoted_printable(word)?,
        _ => return None,
    };
    let word = match charset.to_lowercase().as_str() {
        "utf-8" | "us-ascii" => String::from_utf8_lossy(&bytes).into_owned(),
        // Its letters are the first 256 of Unicode.
        "iso-8859-1" => bytes.into_iter().map(char::from).collect(),
        _ => return None,
    };
    Some((word, after))
}

fn quoted_printable(word: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(word.len());
    let mut rest = word.as_bytes();
    while let [first, after @ ..] = rest {
        rest = after;
        bytes.push(match first {
            b'_' => b' ',
            b'=' => {
                let digits = std::str::from_utf8(after.get(..2)?).ok()?;
                rest = &after[2..];
                u8::from_str_radix(digits, 16).ok()?
            }
            other => *other,
        });
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::{decoded, is_about_request};

    #[test]
    fn a_priority_of_the_request_is_not_that_of_the_message() {
        for text in ["u=1", "i", "i=?1", "u=3, i", "i=?0,u=2"] {
            assert!(is_about_request(text), "{text}");
        }
        for text in ["", "1", "high", "u=", "u=a", "u=1, high", "i=?2", "u=1,"] {
            assert!(!is_about_request(text), "{text}");
        }
    }

    #[test]
    fn words_in_a_header_are_written_out() {
        for (text, expected) in [
            ("plain =? text ?=", "plain =? text ?="),
            ("=?UTF-8?B?w6Q=?=", "ä"),
            ("a =?utf-8?q?=C3=A4_b?= c", "a ä b c"),
            ("=?UTF-8?B?w6Q=?= =?UTF-8?Q?=C3=A4?=", "ää"),
            ("=?UTF-8?Q?=C?=", "=?UTF-8?Q?=C?="),
            ("=?UTF-8?Q?=ff?=", "\u{fffd}"),
            ("=?ISO-8859-1?B?5PY=?=", "äö"),
            ("=?koi8-r?Q?a?=", "=?koi8-r?Q?a?="),
            ("=?", "=?"),
            ("=?=?UTF-8?Q?a?=", "=?a"),
        ] {
            assert_eq!(decoded(text), expected, "{text}");
        }
    }
}
