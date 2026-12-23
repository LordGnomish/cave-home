// SPDX-License-Identifier: Apache-2.0
//! What a household keeps secret: the key of a device and its password.
//!
//! Neither of them is ever shown, not even by `{:?}`.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// The key of a device: 32 bytes, which its settings show as 44 characters.
#[derive(Clone, PartialEq, Eq)]
pub struct Key([u8; 32]);

/// The text is no key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error(
    "this is not the key of a device: one has 44 characters and ends with `=`; copy it from the \
     settings of the device once more"
)]
pub struct NoKey;

impl Key {
    pub(crate) const fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl From<[u8; 32]> for Key {
    fn from(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

impl FromStr for Key {
    type Err = NoKey;

    /// The key as the settings of the device show it. Spaces around it do not
    /// matter.
    fn from_str(text: &str) -> Result<Self, NoKey> {
        let bytes = STANDARD.decode(text.trim()).map_err(|_| NoKey)?;
        bytes.try_into().map(Self).map_err(|_| NoKey)
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(..)")
    }
}

/// The password of a device with software from before 2026.1.0.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    pub(crate) fn text(&self) -> &str {
        &self.0
    }
}

impl From<String> for Password {
    fn from(password: String) -> Self {
        Self(password)
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::{Key, NoKey, Password};

    #[test]
    fn a_key_is_read_as_the_settings_show_it() {
        let text = format!(" {}=\n", "A".repeat(43));
        assert_eq!(text.parse(), Ok(Key::from([0; 32])));
        let text = format!("{}8=", "/".repeat(42));
        assert_eq!(text.parse(), Ok(Key::from([255; 32])));
        for text in [
            "",
            "secret",
            &"A".repeat(43),
            &"A".repeat(44),
            &format!("{}=", "?".repeat(43)),
        ] {
            assert_eq!(text.parse::<Key>(), Err(NoKey), "{text}");
        }
    }

    #[test]
    fn neither_of_them_is_shown() {
        let key = Key::from([65; 32]);
        assert_eq!(format!("{key:?}"), "Key(..)");
        let password = Password::from("open please".to_owned());
        assert_eq!(format!("{password:?}"), "Password(..)");
    }
}
