// SPDX-License-Identifier: Apache-2.0
//! What a device says about itself, made fit to be shown and kept.

/// More of a name or a model is not shown.
const LONGEST: usize = 100;

/// `text` without characters that nobody sees or that change how the others are
/// shown, and without space around it, cut at 100 characters; nothing if nothing is left.
pub fn clean(text: &str) -> Option<String> {
    let kept: String = text
        .chars()
        .filter(|character| !is_hidden(*character))
        .collect();
    let short: String = kept.trim().chars().take(LONGEST).collect();
    let short = short.trim_end();
    (!short.is_empty()).then(|| short.to_owned())
}

fn is_hidden(character: char) -> bool {
    character.is_control()
        || matches!(character,
            // Letters of Korean without a shape.
            '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}'
            | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// `text` as one word that a person can type: letters, digits and `-_.:@`, and
/// `-` for everything else. Letters that show nothing are left out: nobody could
/// type them.
pub fn word(text: &str) -> String {
    let plain = |c: char| {
        if c.is_alphanumeric() || "-_.:@".contains(c) {
            c
        } else {
            '-'
        }
    };
    let is_seen = |c: &char| !(c.is_alphanumeric() && is_hidden(*c));
    let seen = text.chars().filter(is_seen);
    seen.take(LONGEST).map(plain).collect()
}

/// The hexadecimal digits of `text` in small letters, if there are `count` of
/// them and nothing else but `:`, `-` and `.` between them.
pub fn hex(text: &str, count: usize) -> Option<String> {
    let digits: String = text
        .chars()
        .filter(|character| !matches!(character, ':' | '-' | '.'))
        .collect::<String>()
        .to_ascii_lowercase();
    (digits.len() == count && digits.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(digits)
}

/// Bytes as hexadecimal digits.
pub fn hex_of(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        // Writing into a string cannot fail.
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_that_nobody_sees_are_left_out() {
        for hidden in [
            '\u{0}', '\n', '\u{1b}', '\u{9b}', '\u{200b}', '\u{200f}', '\u{2028}', '\u{202e}',
            '\u{2060}', '\u{2069}', '\u{feff}',
        ] {
            assert_eq!(
                clean(&format!("a{hidden}b")).as_deref(),
                Some("ab"),
                "{hidden:?}"
            );
        }
        assert_eq!(
            clean("B\u{fc}ro \u{2014} 1").as_deref(),
            Some("B\u{fc}ro \u{2014} 1")
        );
        assert_eq!(clean(" \u{200b} "), None);
    }

    #[test]
    fn letters_that_show_nothing_are_left_out() {
        for empty in ['\u{3164}', '\u{115f}', '\u{1160}', '\u{ffa0}'] {
            let text = format!("{empty}a{empty}b{empty}");
            assert_eq!(clean(&text).as_deref(), Some("ab"), "{empty:?}");
            assert_eq!(word(&text), "ab", "{empty:?}");
            assert_eq!(clean(&empty.to_string()), None);
        }
        // These are letters like any other.
        assert_eq!(
            clean("\u{ac70}\u{c2e4}").as_deref(),
            Some("\u{ac70}\u{c2e4}")
        );
        assert_eq!(word("\u{1100}\u{1161}"), "\u{1100}\u{1161}");
    }
}
