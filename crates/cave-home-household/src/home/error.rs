// SPDX-License-Identifier: Apache-2.0
//! What can go wrong with the lists of a home. The sentences are for the person
//! at the hub.

use cave_home_hub::Refused;
use thiserror::Error;

/// Why a home does not have its lists.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ListsError {
    /// Nothing changes any more: this part or the whole home has stopped.
    #[error("your home does not look after its lists any more")]
    Stopped,
    #[error("`{0}` cannot be the id of a list — take small letters, digits and `_`")]
    Id(String),
    #[error("two lists have the id `{0}`")]
    SameId(String),
    #[error("a list needs a name")]
    NoName,
    #[error(transparent)]
    Home(Refused),
}

impl From<Refused> for ListsError {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Stopped => Self::Stopped,
            other => Self::Home(other),
        }
    }
}
