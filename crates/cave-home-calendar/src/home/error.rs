// SPDX-License-Identifier: Apache-2.0
//! What can go wrong with the calendars of a home. The sentences are for the
//! person at the hub, and none of them says an address.

use cave_home_hub::Refused;
use thiserror::Error;

/// Why a home does not have its calendars.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CalendarError {
    /// Nothing changes any more: this part or the whole home has stopped.
    #[error("your home does not look after its calendars any more")]
    Stopped,
    #[error("the address of a calendar has to begin with `https://`")]
    Address,
    #[error("`{0}` cannot be the id of a calendar — take small letters, digits and `_`")]
    Id(String),
    #[error("two calendars have the id `{0}`")]
    SameId(String),
    #[error("a calendar needs a name")]
    NoName,
    #[error("a calendar cannot be asked for more often than every {} minutes", super::OFTEN.as_secs() / 60)]
    TooOften,
    /// The program has called it from outside of its Tokio runtime.
    #[error("your home could not begin to look after its calendars")]
    NoRuntime,
    #[error(transparent)]
    Home(Refused),
}

impl From<Refused> for CalendarError {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Stopped => Self::Stopped,
            other => Self::Home(other),
        }
    }
}
