// SPDX-License-Identifier: Apache-2.0
//! How devices and the home speak so that nobody else understands it.
//!
//! - [`key`] — the four keys of a network, and what each is for.
//! - [`label`] — the number on the label of a device, and the square with it.
//! - [`two`] — Security 2: what every newer device speaks.
//! - [`zero`] — Security 0: what a device from before 2017 may speak.
//!
//! What is agreed upon, and how, follows node-zwave-js 15.34.1 (MIT, Copyright
//! (c) 2018-2024 `AlCalzone`), packages `@zwave-js/core` and `@zwave-js/cc`. The
//! tests compare this with what the original has encrypted. AES, AES-CCM,
//! Curve25519 and SHA-1 come from the libraries of `RustCrypto` and dalek.

mod cipher;
pub mod key;
pub mod label;
pub mod two;
pub mod zero;

pub use key::{Class, Key, Keys};
pub use label::{Label, LabelError, Pin};

/// The numbers of the two ends, which are part of what a check value covers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Way {
    /// The number of the network.
    pub home_id: u32,
    /// Who sends.
    pub from: u8,
    /// Whom it is for.
    pub to: u8,
}

/// This computer has no random numbers to give.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("this computer has no random numbers to give")]
pub struct NoChance;

/// Octets nobody can guess.
///
/// # Errors
/// The operating system has none.
pub fn chance<const N: usize>() -> Result<[u8; N], NoChance> {
    let mut octets = [0; N];
    getrandom::fill(&mut octets).map_err(|_| NoChance)?;
    Ok(octets)
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Deserializer, de::Error as _};

    pub type TestError = Box<dyn std::error::Error + Send + Sync>;
    pub type TestResult = Result<(), TestError>;

    /// Octets that are written as text.
    #[derive(Debug)]
    pub struct Hex(pub Vec<u8>);

    impl Hex {
        pub fn of(text: &str) -> Result<Self, TestError> {
            let octets: Result<_, _> = (0..text.len() / 2)
                .map(|place| u8::from_str_radix(&text[place * 2..place * 2 + 2], 16))
                .collect();
            Ok(Self(octets?))
        }

        pub fn array<const N: usize>(&self) -> Result<[u8; N], TestError> {
            Ok(self.0.as_slice().try_into()?)
        }
    }

    impl<'de> Deserialize<'de> for Hex {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let text = String::deserialize(deserializer)?;
            Self::of(&text).map_err(D::Error::custom)
        }
    }

    /// What node-zwave-js has derived and encrypted. `tests/original` has the
    /// file and says how it was made.
    #[derive(Debug, Deserialize)]
    pub struct Recorded {
        pub home: Hex,
        pub device: Hex,
        pub temporary: Parts,
        pub key: Hex,
        pub network: Parts,
        pub two: Two,
        pub zero: Vec<Zero>,
        pub label: Text,
    }

    #[derive(Debug, Deserialize)]
    pub struct Parts {
        pub ccm: Hex,
        pub personal: Hex,
    }

    #[derive(Debug, Deserialize)]
    pub struct Two {
        pub receiver: Hex,
        pub messages: Vec<Message>,
    }

    #[derive(Debug, Deserialize)]
    pub struct Message {
        pub from: u8,
        pub plain: Hex,
        pub sealed: Hex,
    }

    #[derive(Debug, Deserialize)]
    pub struct Zero {
        pub nonce: Hex,
        #[serde(flatten)]
        pub message: Message,
    }

    #[derive(Debug, Deserialize)]
    pub struct Text {
        #[serde(rename = "text")]
        pub digits: String,
        pub smart: String,
        pub simple: String,
        pub asking: Hex,
        pub joining: Hex,
    }

    impl Recorded {
        pub fn read() -> Result<Self, serde_json::Error> {
            serde_json::from_str(include_str!("../../tests/original/security.json"))
        }
    }
}
