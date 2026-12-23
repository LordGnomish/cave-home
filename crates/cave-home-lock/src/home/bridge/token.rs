// SPDX-License-Identifier: Apache-2.0
//! The access code of a bridge, which is never sent and never shown.
//!
//! A question to the bridge has the time, a number and a SHA-256 of both together
//! with the code (Bridge HTTP API 1.13.3, section 3.2). The bridge takes a
//! question only once and only for a short time.

use crate::home::words::hex;
use sha2::{Digest, Sha256};
use std::fmt;
use std::hash::{BuildHasher, RandomState};
use time::macros::format_description;
use time::{OffsetDateTime, UtcOffset};

/// The access code ("API token") of a bridge, from the Nuki app. It does not
/// show up where it is printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    #[must_use]
    pub const fn new(token: String) -> Self {
        Self(token)
    }

    /// What tells the calls of the bridge to this home from others. Nobody
    /// finds the code in it.
    pub(super) fn key(&self) -> String {
        let hash = Sha256::digest(format!("cave-home calls,{}", self.0));
        hex(hash.get(..16).unwrap_or_default())
    }

    /// The part of a question that shows that this home knows the code, at the
    /// time `now` and with a `number` that no other question of this second has.
    fn sign(&self, now: OffsetDateTime, number: u16) -> String {
        let form = format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z");
        let now = now.to_offset(UtcOffset::UTC).format(form);
        let now = now.unwrap_or_default();
        let hash = Sha256::digest(format!("{now},{number},{}", self.0));
        format!("ts={now}&rnr={number}&hash={}", hex(&hash))
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

/// Signs questions, each of them with another number.
pub struct Signer {
    token: Token,
    number: u16,
}

impl Signer {
    /// It begins anywhere: a hub that was started twice in a second does not ask
    /// with the same numbers.
    pub fn new(token: Token) -> Self {
        let [first, second, ..] = RandomState::new().hash_one(()).to_ne_bytes();
        Self {
            token,
            number: u16::from_ne_bytes([first, second]),
        }
    }

    pub fn sign(&mut self) -> String {
        self.number = self.number.wrapping_add(1);
        self.token.sign(OffsetDateTime::now_utc(), self.number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    /// Calculated with `sha256sum`.
    #[test]
    fn a_question_is_signed_with_the_time_a_number_and_the_code() {
        let token = Token::new("home1234".to_owned());
        let now = datetime!(2026-12-23 22:00:05 +1);
        let hash = "379ae46f1c06b037a4becdaf1798a872e9795292334f33fc2e9bf342c8e63878";
        assert_eq!(
            token.sign(now, 815),
            format!("ts=2026-12-23T21:00:05Z&rnr=815&hash={hash}")
        );
    }

    #[test]
    fn no_question_is_like_the_one_before() {
        let mut signer = Signer::new(Token::new("home1234".to_owned()));
        assert_ne!(signer.sign(), signer.sign());
    }

    #[test]
    fn nobody_reads_the_code() {
        let token = Token::new("home1234".to_owned());
        assert_eq!(format!("{token:?}"), "Token(..)");
        assert!(!token.key().contains("home1234"));
        assert_eq!(token.key().len(), 32);
        assert_ne!(token.key(), Token::new("home1235".to_owned()).key());
    }
}
