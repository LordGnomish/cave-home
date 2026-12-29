// SPDX-License-Identifier: Apache-2.0
//! The calendars of a home: one that it keeps itself, a file in its folder, or
//! one that somebody else keeps on the internet, such as the collection of the
//! bins or the calendar that a family shares.
//!
//! [`Calendars::start`] adds a `calendar.…` for each of them, with the state and
//! the attributes it has in Home Assistant, and keeps it up to
//! date until [`Calendars::stop`]:
//!
//! | | |
//! |---|---|
//! | `on` | an event goes on |
//! | `off` | none does; the attributes are those of the next one |
//! | `unavailable` | nobody has been able to read the calendar yet, or any in a group |
//!
//! The attributes are `message`, `all_day`, `start_time`, `end_time`, `location`
//! and `description`. Rules go by a calendar with `trigger: calendar`, and the
//! service `calendar.get_events` answers with the events of some time. With
//! `calendar.create_event` a person or a rule adds an event to a calendar that
//! the home keeps itself ([`Source::Own`]), and to no other one. Several of them
//! can be one more, a group, which has the events of all.
//!
//! ```no_run
//! use cave_home_calendar::home::{
//!     Address, CalendarConfig, Calendars, CalendarsConfig, Source,
//! };
//! use cave_home_hub::Home;
//!
//! # async fn run(home: Home) -> Result<(), Box<dyn std::error::Error>> {
//! let config = CalendarsConfig {
//!     calendars: vec![
//!         CalendarConfig {
//!             id: "family".to_owned(),
//!             name: "Family".to_owned(),
//!             source: Source::File("family.ics".into()),
//!         },
//!         CalendarConfig {
//!             id: "bins".to_owned(),
//!             name: "Bins".to_owned(),
//!             source: Source::Internet {
//!                 address: Address::new("https://example.org/bins.ics")?,
//!                 every: None,
//!             },
//!         },
//!     ],
//! };
//! let calendars = Calendars::start(config, home).await?;
//! // … and before the home stops:
//! calendars.stop().await;
//! # Ok(())
//! # }
//! ```
//!
//! # A calendar on the internet
//!
//! Nobody is asked before a household writes an address down. The server gets
//! the address, the name `cave-home`, and what it has said about the calendar
//! that the home has already; it answers with the calendar only when that has
//! changed. When there is no answer, the home goes on with the last good one,
//! also after a restart, and asks again after pauses that grow.
//!
//! The address of a private calendar is a secret. It is in no line of the log,
//! in no error, in no `{:?}`, and in none of the files that this writes.

mod address;
mod calendars;
mod config;
mod create;
mod error;
mod fetch;
mod group;
mod kept;
mod service;

pub use address::Address;
pub use calendars::Calendars;
pub use config::{CalendarConfig, CalendarsConfig, Source};
pub use error::CalendarError;

use std::time::Duration;

/// A calendar on the internet is not asked for more often than this.
pub const OFTEN: Duration = Duration::from_secs(15 * 60);
