// SPDX-License-Identifier: Apache-2.0
//! The sign-in for the people of the home: one for all of them, made up by the
//! hub at its first start.
//!
//! cave-home-sign-in, which makes and reads the file, says how it looks and
//! who can read it.
//!
//! # The length of the password
//!
//! It is typed on the small keyboard of a phone, so it is as short as it may
//! be: three groups of four characters. Each character is one of 19, which
//! makes 2.2 million billion passwords, or 51 bits. Nobody can try them
//! anywhere but at the hub, because no file and no page has anything made from
//! the password alone; and the hub looks at two a second at most
//! ([`crate::limits`]). Whoever tries for ten years without a pause finds it
//! with a chance of 1 to 3.5 million. The password for devices is twice as
//! long: the broker does not count tries, and it is typed once for each device.

use cave_home_sign_in::Purpose;
use sha2::{Digest, Sha256};
use subtle::{Choice, ConstantTimeEq};

/// The people of the home.
#[derive(Debug, Clone, Copy)]
pub struct People;

impl Purpose for People {
    const FILE_NAME: &'static str = "portal-sign-in.txt";
    const USER_NAME: &'static str = "family";
    const GROUPS: usize = 3;
    const REMARK: &'static str = "\
The sign-in for the people in your home.

Open the page of your home on a phone, a tablet or a computer, and type this
name and this password. You can leave out the dashes, and capital letters are
fine too. Each phone, tablet or computer stays signed in.

Keep this file private. Your home reads it at every start and never changes
it. If you delete it, the next start makes a new sign-in, and everybody has
to sign in again with the new one.";
    const WHOSE: &'static str = "your family";
    const WHO_NEEDS_IT: &'static str = "your family then needs";
}

/// The name and the password the people of the home sign in with.
pub type SignIn = cave_home_sign_in::SignIn<People>;

/// Whether `name` and `password` are those of `sign_in`. How long that takes
/// says nothing about where they differ.
pub fn is_right(sign_in: &SignIn, name: &str, password: &str) -> bool {
    let is_name = is_same(name, People::USER_NAME);
    let is_password = is_same(password, sign_in.password());
    (is_name & is_password).into()
}

fn is_same(typed: &str, expected: &str) -> Choice {
    let [typed, expected] = [typed, expected].map(|text| Sha256::digest(what_counts(text)));
    typed.as_slice().ct_eq(expected.as_slice())
}

/// What counts of what somebody types. A phone writes the first letter large,
/// puts a blank behind a word it knows and makes one long dash of two, and the
/// dashes of a password are only there to be read. None of that is one of the
/// characters of a password, so it is not easier to guess.
fn what_counts(text: &str) -> String {
    let is_dash = |character| matches!(character, '-' | '\u{2010}'..='\u{2015}' | '\u{2212}');
    text.chars()
        .filter(|character| !character.is_whitespace() && !is_dash(*character))
        .map(|character| character.to_ascii_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::what_counts;
    use cave_home_sign_in::CHARACTERS;

    #[test]
    fn only_what_no_password_has_makes_no_difference() {
        assert_eq!(what_counts("Acde-FHJK mnpr\t"), "acdefhjkmnpr");
        assert_eq!(what_counts("acde—fhjk – mnpr"), "acdefhjkmnpr");
        for character in CHARACTERS {
            let text = char::from(*character).to_string();
            assert_eq!(what_counts(&text), text);
        }
        // Another alphabet, and signs, are no slip of a phone.
        for text in ["ä", "а", "ı", "3.", "_", "acde/fhjk"] {
            assert_eq!(what_counts(text), text);
        }
    }
}
