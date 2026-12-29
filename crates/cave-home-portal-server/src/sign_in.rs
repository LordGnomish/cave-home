// SPDX-License-Identifier: Apache-2.0
//! The sign-in for the people of the home: one for all of them, made up by the
//! hub at its first start.
//!
//! cave-home-sign-in, which makes and reads the file, says how it looks and
//! who can read it.

use cave_home_portal::serving::SIGN_IN_FILE;
use cave_home_sign_in::{Purpose, counts};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// The people of the home.
///
/// There is one name for all of them. The page for signing in has it in its
/// field already, so that a password manager has something to keep the password
/// with, and it makes no difference what somebody types there: a name that the
/// page shows to everybody keeps nobody out. That will be another matter when
/// each person has a sign-in.
///
/// Their password is typed on the small keyboard of a phone, so it is as short
/// as it may be: three groups of four characters. Each character is one of 19,
/// which makes 2.2 million billion passwords, or 51 bits. Nobody can try them
/// anywhere but at the hub, because no file and no page has anything made from
/// the password alone; and the hub looks at two a second at most. Whoever
/// tries for ten years without a pause finds it with a chance of 1 to 3.5
/// million. The password for devices is twice as long: at their door the hub
/// slows down each address, but not all together, and it is typed once for each
/// device.
///
/// One that a person has chosen is longer
/// ([`LENGTHS`](cave_home_sign_in::LENGTHS)), because nobody chooses evenly.
#[derive(Debug, Clone, Copy)]
pub struct People;

impl Purpose for People {
    const FILE_NAME: &'static str = SIGN_IN_FILE;
    const USER_NAME: &'static str = "family";
    const GROUPS: usize = 3;
    const REMARK: &'static str = "\
The sign-in for the people in your home.

Open the page of your home on a phone, a tablet or a computer, and type this
password. The name is there already. You can leave out the dashes, and capital
letters are fine too. Each phone, tablet or computer stays signed in.

You can put a password of your own in the place of this one, ideally one that
you use nowhere else. It needs 15 to 64 characters, and blanks and dashes do
not count. Your home takes it at its next start, and everybody has to sign in
again with it.

Keep this file private. Your home reads it at every start and never changes
it. If you delete it, the next start makes a new sign-in, and everybody has
to sign in again with the new one.";
    const WHOSE: &'static str = "your family";
    const WHO_NEEDS_IT: &'static str = "your family then needs";
}

/// The name and the password the people of the home sign in with.
pub type SignIn = cave_home_sign_in::SignIn<People>;

/// Whether `password` is the one of `sign_in`. How long that takes says nothing
/// about where they differ.
pub fn is_right(sign_in: &SignIn, password: &str) -> bool {
    let [typed, expected] =
        [password, sign_in.password()].map(|text| Sha256::digest(what_counts(text)));
    typed.as_slice().ct_eq(expected.as_slice()).into()
}

/// What counts of what somebody types, and of the password in the file. A phone
/// writes the first letter large, puts a blank behind a word it knows and makes
/// one long dash of two, and the dashes of a password are only there to be read.
/// None of that is one of the characters of a password from here, so it is not
/// easier to guess, and one that a person has chosen is long enough without it.
fn what_counts(text: &str) -> String {
    text.chars()
        .filter(|character| counts(*character))
        .flat_map(|character| match character {
            // On a Turkish keyboard the capital of i is İ, and that of ı is I.
            'İ' | 'ı' => 'i'.to_lowercase(),
            character => character.to_lowercase(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{People, what_counts};
    use cave_home_sign_in::{CHARACTERS, Purpose, counts};

    #[test]
    fn what_a_phone_changes_makes_no_difference() {
        assert_eq!(what_counts("Acde-FHJK mnpr\t"), "acdefhjkmnpr");
        assert_eq!(what_counts("acde—fhjk – mnpr"), "acdefhjkmnpr");
        assert_eq!(what_counts("Über ÇĞŞ"), "überçğş");
        for character in CHARACTERS {
            let text = char::from(*character).to_string();
            assert_eq!(what_counts(&text), text);
        }
        // The capital of i is İ on a Turkish keyboard, and the small I is ı.
        for text in ["i", "ı", "I", "İ"] {
            assert_eq!(what_counts(text), "i", "{text}");
        }
        // Another alphabet, and signs, are no slip of a phone.
        for text in ["ä", "а", "3.", "_", "acde/fhjk"] {
            assert_eq!(what_counts(text), text);
        }
    }

    /// A password in the file has at least so many characters that count, and
    /// each of them does here. So there is never nothing to compare with.
    #[test]
    fn nothing_that_counts_in_the_file_is_lost() {
        for character in ('\0'..=char::MAX).filter(|one| counts(*one)) {
            assert_ne!(what_counts(&character.to_string()), "", "{character:?}");
        }
        assert_eq!(what_counts(" –-\u{a0}"), "");
    }

    /// In the words of the message about one that is too short.
    #[test]
    fn the_file_says_how_long_a_password_of_ones_own_is() {
        let remark = People::REMARK.replace('\n', " ");
        assert!(remark.contains("password of your own"), "{remark}");
        let rule = "15 to 64 characters, and blanks and dashes do not count";
        assert!(remark.contains(rule), "{remark}");
    }
}
