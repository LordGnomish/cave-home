// SPDX-License-Identifier: Apache-2.0
//! What can go wrong. The sentences are for the person at the hub, and none of
//! them says where somebody or something is.

use cave_home_automation::place::NoPlace;
use cave_home_hub::Refused;
use thiserror::Error;

/// Why the home does not know who is there, or has not taken a report.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PresenceError {
    /// Nothing changes any more: this part or the whole home has stopped.
    #[error("your home does not look after who is there any more")]
    Stopped,
    #[error("your home knows nobody and no phone called `{0}`")]
    Unknown(String),
    /// There is one in this home, and it has not stopped.
    #[error("your home looks after who is there already")]
    AlreadyThere,
    /// Nobody has switched it on for this person, or for a person with this
    /// phone.
    #[error("your home does not follow `{0}`, because nobody has switched that on")]
    NotFollowed(String),
    /// The numbers of a report or of a zone.
    #[error("this is no place: {0}")]
    NoPlace(#[from] NoPlace),
    #[error("the accuracy of a position has to be a number of metres, 0 or more")]
    Accuracy,
    #[error("the radius of a zone has to be a number of metres, 0 or more")]
    ZoneRadius,
    #[error("a zone needs a name")]
    ZoneWithoutName,
    #[error("the radius of your home has to be a number of metres above 0")]
    HomeRadius,
    #[error("`{0}` cannot be the id of a phone or a person — take small letters, digits and `_`")]
    Id(String),
    #[error("`{0}` needs some time in which it may sleep, or it is never at home")]
    NeverAtHome(String),
    #[error("two phones or two people have the id `{0}`")]
    SameId(String),
    #[error(
        "`{0}` is no device that can say where somebody is — its id looks like \
         `device_tracker.phone`"
    )]
    Device(String),
    /// The program has called it from outside of its Tokio runtime.
    #[error("your home could not begin to look after who is there")]
    NoRuntime,
    #[error(transparent)]
    Home(Refused),
}

impl From<Refused> for PresenceError {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Stopped => Self::Stopped,
            other => Self::Home(other),
        }
    }
}
