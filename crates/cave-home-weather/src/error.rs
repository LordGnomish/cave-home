// SPDX-License-Identifier: Apache-2.0
//! What can go wrong. The sentences are for the person at the hub, and none of
//! them says where the home is.

use cave_home_hub::Refused;
use thiserror::Error;

/// Why a home does not have the weather.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WeatherError {
    /// Nothing changes any more: this part or the whole home has stopped.
    #[error("your home does not look after the weather any more")]
    Stopped,
    #[error(
        "your home does not know where it is, and so not which weather it has — give it its \
         latitude and longitude"
    )]
    NoPlace,
    #[error("the address of a weather service has to begin with `https://`")]
    Service,
    #[error(
        "a region has a name or a number of the German weather service, such as `Zwiesel` or \
         `809276148`"
    )]
    Region,
    #[error(
        "a weather service wants to know whom it can reach about your home: a mail address, or \
         the address of a page"
    )]
    Contact,
    /// Somebody has copied it from a page.
    #[error(
        "nobody can be reached at an address of `{0}`, which is only an example — write your own \
         mail address, or the address of your own page"
    )]
    Example(&'static str),
    /// The program has called it from outside of its Tokio runtime.
    #[error("your home could not begin to look after the weather")]
    NoRuntime,
    #[error(transparent)]
    Home(Refused),
}

impl From<Refused> for WeatherError {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Stopped => Self::Stopped,
            other => Self::Home(other),
        }
    }
}
