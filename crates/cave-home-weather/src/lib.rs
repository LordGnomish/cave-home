// SPDX-License-Identifier: Apache-2.0
//! cave-home-weather — the weather at the home, and what is to come.
//!
//! [`Weather::start`] adds `weather.home`, with the conditions, attributes and
//! units that it has in Home Assistant, and the service
//! `weather.get_forecasts`, which answers with the coming hours or days. Both
//! are there until [`Weather::stop`].
//!
//! ```no_run
//! use cave_home_automation::place::Place;
//! use cave_home_hub::Home;
//! use cave_home_weather::{Contact, Weather, WeatherConfig};
//!
//! # async fn run(home: Home) -> Result<(), Box<dyn std::error::Error>> {
//! let config = WeatherConfig {
//!     place: Some(Place::new(59.9139, 10.7522, 20.0)?),
//!     ..WeatherConfig::new(Contact::new("ada@home.example.org")?)
//! };
//! let weather = Weather::start(config, home).await?;
//! // … and before the home stops:
//! weather.stop().await;
//! # Ok(())
//! # }
//! ```
//!
//! # Who is asked, and what they hear
//!
//! The forecast comes from the Norwegian Meteorological Institute, MET Norway
//! (<https://api.met.no/weatherapi/locationforecast/2.0/documentation>), for
//! every place on earth. **Nobody is asked before [`Weather::start`]**, and that
//! is for a household to switch on. What leaves the house then:
//!
//! - The place, rounded to two decimals of a degree, which is about a kilometre,
//!   and the height, rounded to 50 metres. The forecast is no better with more.
//! - The name of the program, `cave-home`, and whom the service can reach about
//!   the home ([`Contact`]).
//! - As with everything on the internet, the address of the connection. MET
//!   Norway writes in its terms that it keeps both in its logs.
//!
//! # The terms
//!
//! Anybody may use the data, also to earn money with it, if they say where it
//! comes from (CC BY 4.0, <https://creativecommons.org/licenses/by/4.0/>):
//! `weather.home` has that in its attribute `attribution`, and whoever shows the
//! weather shows that too. MET Norway wants its clients to wait
//! until the time that an answer names, and for places outside of the north at
//! least three hours; to say what they have already; not to come all at the
//! same minute; and to pause when they are told. All of this is done here.
//!
//! **Two things are for a household to decide before a program starts this
//! part**: whether it accepts the terms of MET Norway
//! (<https://api.met.no/doc/TermsOfService>), and whom the service can reach about
//! the requests of its home. So there is no [`WeatherConfig`] without a
//! [`Contact`], and `cave-home` starts the weather only when the settings name
//! the service and one.
//!
//! Two other sources were considered. Open-Meteo is only free for uses that earn
//! no money, and it counts its callers by the address of their connection, which
//! many homes share with their neighbours. The open data of the German weather
//! service has files for some thousand stations instead of a forecast for a
//! place.
//!
//! # A day without internet
//!
//! A forecast reaches ten days into the future, and it is kept on the disk of
//! the home. So `weather.home` goes on from hour to hour with the last one, also
//! after a restart, and is `unavailable` only when that has nothing to say about
//! this hour any more. Its attribute `last_answer` says when the service has
//! answered for the last time, so that a rule or a page can tell an old forecast
//! from a new one.

mod ask;
mod condition;
mod contact;
mod error;
mod forecast;
mod kept;
mod pace;
mod service;
pub mod warnings;
mod weather;

pub use contact::Contact;
pub use error::WeatherError;
pub use weather::Weather;

use cave_home_automation::place::Place;

/// The service that is asked.
pub const SERVICE: &str = "https://api.met.no/weatherapi/locationforecast/2.0/complete";

/// What `weather.home` says about where the forecast comes from, as the terms of
/// the data want it.
pub const ATTRIBUTION: &str = "Based on data from MET Norway (https://api.met.no), CC BY 4.0 \
                               (https://creativecommons.org/licenses/by/4.0/)";

/// Which weather a home has.
#[derive(Debug, Clone, PartialEq)]
pub struct WeatherConfig {
    /// Whom the service can reach about the home.
    pub contact: Contact,
    /// Where the home is. `None` for the place that the clock of the home knows
    /// (`cave_home_hub::Clock::place`).
    pub place: Option<Place>,
    /// The service that is asked: [`SERVICE`], or one of your own that answers in
    /// the same way.
    pub service: String,
}

impl WeatherConfig {
    /// The weather at the home, from [`SERVICE`].
    #[must_use]
    pub fn new(contact: Contact) -> Self {
        Self {
            contact,
            place: None,
            service: SERVICE.to_owned(),
        }
    }
}
