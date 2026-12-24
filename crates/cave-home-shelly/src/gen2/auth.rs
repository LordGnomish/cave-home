// SPDX-License-Identifier: Apache-2.0
//! The password of a device of the second generation and later: a digest with
//! SHA-256 (RFC 7616), as the documentation of Shelly describes it for a
//! WebSocket (<https://shelly-api-docs.shelly.cloud/gen2/General/Authentication/>).

use crate::Password;
use crate::value::{at, is_yes, plain, text};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::fmt::Write;
use std::hash::{BuildHasher, Hasher, RandomState};

/// The only name such a device knows.
const USER: &str = "admin";

/// The password for one device, and what the device wants to be told with it.
pub struct Digest {
    realm: String,
    /// Of the name, the realm and the password.
    secret: String,
    /// What the device has given, and how often it was used.
    nonce: Option<(Value, u32)>,
}

impl Digest {
    /// For the device that calls itself `realm`.
    pub fn new(realm: &str, password: &Password) -> Self {
        Self {
            realm: realm.to_owned(),
            secret: hash(&format!("{USER}:{realm}:{}", password.secret)),
            nonce: None,
        }
    }

    /// Take what the device says in the error of a call that had no password,
    /// or an old one. Returns whether it can be answered.
    pub fn learn(&mut self, message: &str) -> bool {
        let Ok(said) = serde_json::from_str::<Value>(message) else {
            return false;
        };
        let nonce = at(&said, &["nonce"]).filter(|nonce| plain(nonce).is_some());
        let is_known = text(&said, &["algorithm"]).is_none_or(|name| name == "SHA-256");
        // The answer is made for this device and is of no use to another one.
        let is_this = text(&said, &["realm"]).is_none_or(|realm| realm == self.realm);
        match nonce.filter(|_| is_known && is_this) {
            Some(nonce) => {
                self.nonce = Some((nonce.clone(), 0));
                true
            }
            None => false,
        }
    }

    /// What goes with the next call, `None` before the device has asked.
    pub fn next(&mut self) -> Option<Value> {
        // It need not be a secret, only another one each time.
        let own = RandomState::new().build_hasher().finish() >> 32;
        self.with(own)
    }

    fn with(&mut self, own: u64) -> Option<Value> {
        let (nonce, count) = self.nonce.as_mut()?;
        *count += 1;
        let count = format!("{count:08x}");
        let what = hash("dummy_method:dummy_uri");
        let given = plain(nonce)?;
        let response = hash(&format!(
            "{}:{given}:{count}:{own}:auth:{what}",
            self.secret
        ));
        Some(json!({
            "realm": self.realm,
            "username": USER,
            "nonce": nonce,
            "cnonce": own,
            "nc": count,
            "response": response,
            "algorithm": "SHA-256",
        }))
    }
}

/// Whether the device says in the error of a call that the password is right, and
/// what it has given for it is out of date (`stale`, RFC 7616). It does so from
/// software 2.0 on.
pub fn is_out_of_date(message: &str) -> bool {
    serde_json::from_str::<Value>(message).is_ok_and(|said| is_yes(&said, &["stale"]))
}

fn hash(text: &str) -> String {
    let mut written = String::new();
    for byte in Sha256::digest(text.as_bytes()) {
        // Writing into a text does not fail.
        let _ = write!(written, "{byte:02x}");
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    const REALM: &str = "shellyplus1-00005e005301";

    #[test]
    fn an_answer_is_what_the_rules_say() -> Result<(), String> {
        let mut digest = Digest::new(REALM, &Password::new("open sesame"));
        assert_eq!(digest.next(), None);
        let asked = json!({
            "auth_type": "digest", "nonce": 1_700_000_000, "nc": 1, "realm": REALM,
            "algorithm": "SHA-256",
        });
        assert!(digest.learn(&asked.to_string()));
        // Worked out with `sha256sum`, step by step as in the documentation.
        for (count, response) in [
            (
                "00000001",
                "11e0243a6942379c06c832e9a89d05136989a956b8d4b57037f0bd939020902c",
            ),
            (
                "00000002",
                "df030bee5a665bd915d0ead95177705b15dabaa246ec2e181f95e2bf07bd5a1b",
            ),
        ] {
            let answer = digest.with(42).ok_or("no answer")?;
            assert_eq!(answer["nc"], json!(count));
            assert_eq!(answer["nonce"], json!(1_700_000_000));
            assert_eq!(answer["response"], json!(response));
        }
        Ok(())
    }

    #[test]
    fn a_nonce_may_be_a_text_and_starts_the_count_again() -> Result<(), String> {
        let mut digest = Digest::new(REALM, &Password::new("open sesame"));
        for nonce in ["AAAAAABn", "AAAAAABo"] {
            assert!(digest.learn(&json!({"nonce": nonce}).to_string()));
            let answer = digest.next().ok_or("no answer")?;
            assert_eq!(
                (&answer["nonce"], &answer["nc"]),
                (&json!(nonce), &json!("00000001"))
            );
        }
        Ok(())
    }

    #[test]
    fn only_a_password_that_is_right_is_out_of_date() {
        for (asked, is_so) in [
            (json!({"nonce": 1, "stale": true}), true),
            (json!({"nonce": 1, "stale": false}), false),
            (json!({"nonce": 1}), false),
        ] {
            assert_eq!(is_out_of_date(&asked.to_string()), is_so);
        }
        assert!(!is_out_of_date("Unauthorized"));
    }

    #[test]
    fn nobody_else_gets_an_answer() {
        let mut digest = Digest::new(REALM, &Password::new("open sesame"));
        for asked in [
            json!({"nonce": 1, "realm": "shellyplus1-00005e0053ff"}),
            json!({"nonce": 1, "algorithm": "MD5"}),
            json!({"nonce": null}),
            json!("Unauthorized"),
        ] {
            assert!(!digest.learn(&asked.to_string()));
        }
        assert!(!digest.learn("Unauthorized"));
        assert_eq!(digest.next(), None);
    }
}
