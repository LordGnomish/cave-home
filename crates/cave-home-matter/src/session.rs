// SPDX-License-Identifier: Apache-2.0
//! What two sides have when they have agreed on a session, whichever way they
//! did ([`crate::pase`], [`crate::case`]).

use crate::crypto::{Key, derive};
use crate::error::MatterError;
use crate::tlv::Value;
use std::fmt;
use std::time::Duration;

/// The keys of a session. Each direction has its own.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionKeys {
    /// For what the side sends that has begun.
    pub i2r_key: Key,
    /// For what the other side sends.
    pub r2i_key: Key,
    /// Shows that an answer about a certificate belongs to this session.
    pub attestation_challenge: Key,
}

/// It does not show them.
impl fmt::Debug for SessionKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionKeys").finish_non_exhaustive()
    }
}

impl SessionKeys {
    /// The keys that come from `secret` (4.14.1.3 and 4.14.2.6.6).
    ///
    /// # Errors
    /// None that can happen.
    pub(crate) fn derive(secret: &[u8], salt: &[u8], info: &[u8]) -> Result<Self, MatterError> {
        let all: [u8; 48] = derive(secret, salt, info)?;
        let part = |from: usize| {
            let mut key = [0; 16];
            key.copy_from_slice(&all[from..from + 16]);
            key
        };
        Ok(Self {
            i2r_key: part(0),
            r2i_key: part(16),
            attestation_challenge: part(32),
        })
    }
}

/// How fast a device answers, in thousandths of a second (4.12.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// How long to wait before a message is sent once more to a device that may
    /// be asleep.
    pub idle_ms: u32,
    /// The same for one that has just said something.
    pub active_ms: u32,
    /// How long it stays awake after it has said something.
    pub threshold_ms: u16,
}

/// What the specification assumes about a device that does not say it.
impl Default for Timing {
    fn default() -> Self {
        Self {
            idle_ms: 500,
            active_ms: 300,
            threshold_ms: 4000,
        }
    }
}

impl Timing {
    /// Longer than any device may ask for (4.3.4). Whoever says more is taken
    /// at this.
    pub(crate) const LONGEST: u32 = 3_600_000;

    #[must_use]
    pub fn to_value(self) -> Value {
        Value::structure([
            (1, Some(Value::from(self.idle_ms))),
            (2, Some(Value::from(self.active_ms))),
            (3, Some(Value::from(self.threshold_ms))),
        ])
    }

    /// What `value` says, and what is assumed for the rest.
    #[must_use]
    pub fn from_value(value: &Value) -> Self {
        let number = |name| value.get(name).and_then(Value::number::<u32>);
        let known = Self::default();
        Self {
            idle_ms: number(1).unwrap_or(known.idle_ms).min(Self::LONGEST),
            active_ms: number(2).unwrap_or(known.active_ms).min(Self::LONGEST),
            threshold_ms: value
                .get(3)
                .and_then(Value::number)
                .unwrap_or(known.threshold_ms),
        }
    }

    #[must_use]
    pub fn threshold(self) -> Duration {
        Duration::from_millis(u64::from(self.threshold_ms))
    }
}

/// The value in the body of a message.
pub(crate) fn read(body: &[u8]) -> Result<Value, MatterError> {
    Value::from_bytes(body).map_err(|error| MatterError::Handshake(error.to_string()))
}

/// What is called `name` in there, if it is so many bytes.
pub(crate) fn exact<const N: usize>(value: &Value, name: u8) -> Result<[u8; N], MatterError> {
    value
        .get(name)
        .and_then(Value::bytes)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| incomplete(name))
}

/// The number of a session that is called `name` in there.
pub(crate) fn session_id(value: &Value, name: u8) -> Result<u16, MatterError> {
    value
        .get(name)
        .and_then(Value::number)
        // 0 means that there is no session.
        .filter(|id| *id != 0)
        .ok_or_else(|| incomplete(name))
}

pub(crate) fn incomplete(name: u8) -> MatterError {
    MatterError::Handshake(format!("part {name} of a message is missing"))
}
