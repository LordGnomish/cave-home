// SPDX-License-Identifier: Apache-2.0
//! The code on the box of a device, as a person types or scans it.
//!
//! There are three forms (Matter core specification, 5.1): eleven digits,
//! twenty-one digits, and the text of the square code, which begins with
//! `MT:`. All of them hold the secret that only the owner of the device
//! knows, and something to tell the device by from others that are new in the
//! network at the same time.

use crate::error::MatterError;
use crate::setup_payload::{
    QR_CODE_PREFIX, SetupPayload, parse_manual_pairing_code, parse_qr_payload,
};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// What is in the code of a device.
#[derive(Clone, PartialEq, Eq)]
pub struct SetupCode {
    /// The secret. It is good for one thing: adding the device to a home.
    pub passcode: u32,
    /// What the device calls itself while it waits to be added.
    pub discriminator: Discriminator,
    /// The numbers of the maker and of the product, if the code has them.
    pub maker: Option<(u16, u16)>,
}

/// It does not show the secret: what is printed ends up in a log.
impl fmt::Debug for SetupCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetupCode")
            .field("discriminator", &self.discriminator)
            .field("maker", &self.maker)
            .finish_non_exhaustive()
    }
}

/// The number a device calls itself by while it waits to be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Discriminator {
    /// All twelve bits, from a square code.
    Long(u16),
    /// The first four of them. There is no room for more in the digits.
    Short(u8),
}

impl Discriminator {
    /// Whether this can be the device that calls itself `announced`.
    #[must_use]
    pub fn matches(self, announced: u16) -> bool {
        match self {
            Self::Long(all) => all == announced,
            Self::Short(first) => u16::from(first) == announced >> 8,
        }
    }
}

/// What was typed is not the code of a device. The sentence is for whoever
/// typed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error(
    "this is not the code of a device — type the 11 or 21 digits next to the Matter sign once \
     more, or scan the square code"
)]
pub struct NotACode;

impl FromStr for SetupCode {
    type Err = NotACode;

    fn from_str(typed: &str) -> Result<Self, NotACode> {
        let typed = typed.trim().to_ascii_uppercase();
        if typed.starts_with(QR_CODE_PREFIX) {
            let payload = parse_qr_payload(&typed).map_err(|_: MatterError| NotACode)?;
            let long = Discriminator::Long(payload.discriminator);
            return Ok(Self::new(&payload, long));
        }
        let digits: String = typed
            .chars()
            .filter(|c| *c != '-' && !c.is_whitespace())
            .collect();
        let payload = parse_manual_pairing_code(&digits).map_err(|_: MatterError| NotACode)?;
        let first = u8::try_from(payload.discriminator).map_err(|_| NotACode)?;
        Ok(Self::new(&payload, Discriminator::Short(first)))
    }
}

impl SetupCode {
    fn new(payload: &SetupPayload, discriminator: Discriminator) -> Self {
        // A maker with the number 0 is none (2.5.2).
        let maker = (payload.vendor_id, payload.product_id);
        Self {
            passcode: payload.passcode,
            discriminator,
            maker: Some(maker).filter(|(maker, _)| *maker != 0),
        }
    }
}
