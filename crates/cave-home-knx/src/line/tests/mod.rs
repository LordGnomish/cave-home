// SPDX-License-Identifier: Apache-2.0
//! The rules of a tunnel and of routing, step by step and by a clock that the
//! test turns.

mod routing;
mod tunnel;

use crate::{GroupAddress, GroupTelegram, IndividualAddress};
use std::time::Duration;

pub type TestResult = Result<(), Box<dyn std::error::Error>>;

pub const fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

/// Somebody at 1.1.250 switches the group `number` on.
pub fn telegram(number: u16) -> Result<GroupTelegram, crate::KnxError> {
    let source = IndividualAddress::parse("1.1.250")?;
    GroupTelegram::write_small(source, GroupAddress::from_raw(number), 1)
}
