// SPDX-License-Identifier: Apache-2.0
//! The form that a code or a text has to have, as a lock (`code_format`) or a
//! text (`pattern`) says it: a regular expression.
//!
//! In Home Assistant it is one of Python. What this home cannot read of those
//! (<https://docs.rs/regex>), a look ahead or `\Z` say, nobody can keep to, and
//! then nothing is sent to the device.

use parking_lot::Mutex;
use regex::Regex;
use std::collections::VecDeque;
use std::sync::LazyLock;

/// How many are kept. A home has a few, and a device could say another one each
/// time.
const MOST: usize = 100;

/// Those that were read last, `None` for one that nobody can read. To read one
/// takes much longer than to compare something with it, and the home waits
/// meanwhile.
static READ: LazyLock<Mutex<Patterns>> = LazyLock::new(Mutex::default);

#[derive(Default)]
struct Patterns(VecDeque<(String, Option<Regex>)>);

impl Patterns {
    /// What `pattern` says, and whether it has been read for that.
    fn get(&mut self, pattern: &str) -> (Option<Regex>, bool) {
        if let Some((_, known)) = self.0.iter().find(|(known, _)| known == pattern) {
            return (known.clone(), false);
        }
        // It counts from the beginning on, and not necessarily to the end
        // (`re.match` in Python).
        let read = Regex::new(&format!("^(?:{pattern})")).ok();
        if self.0.len() == MOST {
            self.0.pop_front();
        }
        self.0.push_back((pattern.to_owned(), read.clone()));
        (read, true)
    }
}

/// Whether `text` is of the form that `pattern` says, `None` if nobody can read
/// that.
pub fn is_like(pattern: &str, text: &str) -> Option<bool> {
    let (pattern, _) = READ.lock().get(pattern);
    Some(pattern?.is_match(text))
}

#[cfg(test)]
mod tests {
    use super::{MOST, Patterns, is_like};

    #[test]
    fn a_pattern_is_read_once() {
        let mut patterns = Patterns::default();
        for (pattern, is_read) in [
            (r"\d{4}", true),
            (r"\d{4}", false),
            ("(", true),
            ("(", false),
        ] {
            assert_eq!(patterns.get(pattern).1, is_read, "{pattern}");
        }
        // Until there have been many others.
        for number in 0..MOST - 1 {
            assert!(patterns.get(&number.to_string()).1);
        }
        assert!(patterns.get(r"\d{4}").1);
        assert!(!patterns.get("0").1);
        assert_eq!(patterns.0.len(), MOST);
    }

    #[test]
    fn a_text_is_of_a_form_from_its_beginning_on() {
        for (pattern, text, expected) in [
            (r"\d{4}", "1234", Some(true)),
            (r"\d{4}", "12345", Some(true)),
            (r"\d{4}$", "12345", Some(false)),
            (r"\d{4}", " 1234", Some(false)),
            ("a|b", "xb", Some(false)),
            ("(", "(", None),
            // Python reads these two.
            (r"(?=\d)\w+", "1a", None),
            (r"\d+\Z", "1", None),
        ] {
            for _ in 0..2 {
                assert_eq!(is_like(pattern, text), expected, "{pattern}: {text}");
            }
        }
    }
}
