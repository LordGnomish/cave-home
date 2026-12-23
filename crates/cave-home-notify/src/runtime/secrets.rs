// SPDX-License-Identifier: Apache-2.0
//! Texts nobody can guess, from the random source of the operating system.

use std::io;

/// Small letters and digits: what ntfy makes its tokens and ids of.
const ALL: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// Those a person can read from paper: of characters that look alike there is
/// not one.
const CLEAR: &[u8] = b"acdefhjkmnprtwxy347";

/// How many characters a message id has.
const ID: usize = 12;

/// A token as ntfy has them: `tk_` and 29 characters.
pub fn token() -> io::Result<String> {
    Ok(format!("tk_{}", characters(ALL, 29)?))
}

/// What only those know who have the message: 32 characters, 165 bits.
pub fn answer() -> io::Result<String> {
    characters(ALL, 32)
}

/// The id of a message, or of something in it.
pub fn id() -> io::Result<String> {
    characters(ALL, ID)
}

/// Whether `text` looks like the id of a message.
pub fn is_id(text: &str) -> bool {
    text.len() == ID && text.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// A password for a person: six groups of four characters, 101 bits.
pub fn password() -> io::Result<String> {
    let characters = characters(CLEAR, 24)?;
    let mut password = String::with_capacity(29);
    for (place, character) in characters.chars().enumerate() {
        if place > 0 && place % 4 == 0 {
            password.push('-');
        }
        password.push(character);
    }
    Ok(password)
}

/// `N` bytes.
pub fn bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(io::Error::from)?;
    Ok(bytes)
}

/// `count` of `these`, each as likely as any other.
fn characters(these: &[u8], count: usize) -> io::Result<String> {
    // A byte beyond the last whole round would make the first ones more
    // likely.
    let even = 256 - 256 % these.len();
    let mut text = String::with_capacity(count);
    while text.len() < count {
        let drawn = bytes::<32>()?;
        let drawn = drawn
            .iter()
            .map(|byte| usize::from(*byte))
            .filter(|byte| *byte < even)
            .map(|byte| char::from(these[byte % these.len()]));
        text.extend(drawn.take(count - text.len()));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_has_its_form() -> io::Result<()> {
        assert_eq!(token()?.len(), 32);
        assert!(token()?.starts_with("tk_"));
        assert!(is_id(&id()?));
        assert!(!is_id("1700000000"));
        assert!(!is_id("abcdefghijk-"));
        let password = password()?;
        assert_eq!(password.split('-').count(), 6);
        assert!(password.split('-').all(|group| group.len() == 4));
        assert_ne!(answer()?, answer()?);
        Ok(())
    }

    #[test]
    fn every_character_comes_up() -> io::Result<()> {
        for these in [ALL, CLEAR] {
            let text = characters(these, 5000)?;
            assert_eq!(text.len(), 5000);
            for byte in these {
                assert!(text.contains(char::from(*byte)));
            }
        }
        Ok(())
    }
}
