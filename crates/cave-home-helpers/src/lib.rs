// SPDX-License-Identifier: Apache-2.0
//! cave-home-helpers — the things of a home that are no devices.
//!
//! A switch that says that guests are here, the time at which the night
//! begins, a timer for the fan in the bathroom, a scene for the film, a script
//! for leaving the house: they exist only in software, and rules use them
//! everywhere. They are written as in the `configuration.yaml` of Home
//! Assistant and behave as they do there; `parity.manifest.toml` says in which
//! release.
//!
//! ```no_run
//! use cave_home_helpers::{Config, Helpers, Text};
//! use cave_home_hub::{Home, HomeConfig};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let text = r#"
//! input_boolean:
//!   guests:
//!     name: Guests are here
//! timer:
//!   bathroom_fan:
//!     duration: "00:15:00"
//!     restore: true
//! "#;
//! let scripts = "good_night:\n  sequence:\n    - action: script.lights_out\n";
//! let read = Config::read(&[
//!     Text::configuration("configuration.yaml", text),
//!     Text::section("script", "scripts.yaml", scripts),
//! ]);
//! let config = match read {
//!     Ok(config) => config,
//!     Err(problems) => {
//!         for problem in problems {
//!             eprintln!("{problem}");
//!         }
//!         return Ok(());
//!     }
//! };
//! let helpers = Helpers::start(config, &home)?;
//! // Now the rules that use them are added, and then they hear what happened
//! // while the home stood still.
//! helpers.rules_are_there()?;
//! // At the end:
//! helpers.stop().await?;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What there is
//!
//! | section | services |
//! |---|---|
//! | `input_boolean` | `turn_on`, `turn_off`, `toggle` |
//! | `input_button` | `press` |
//! | `input_number` | `set_value`, `increment`, `decrement` |
//! | `input_select` | `select_option`, `select_first`, `select_last`, `select_next`, `select_previous`, `set_options` |
//! | `input_text` | `set_value` |
//! | `input_datetime` | `set_datetime` |
//! | `counter` | `increment`, `decrement`, `reset`, `set_value` |
//! | `timer` | `start`, `change`, `pause`, `cancel`, `finish` |
//! | `schedule` | `get_schedule` |
//! | `scene` | `turn_on`, `apply`, `create`, `delete` |
//! | `script` | `turn_on`, `turn_off`, `toggle`, and one with the name of each script |
//!
//! Each of them is an entity of the home with the id that stands in the file,
//! `timer.bathroom_fan` say. A call names entities or rooms, or `all`;
//! the home finds out whom it is for ([`cave_home_hub::service`]).
//!
//! # What they are worth
//!
//! A second after a change it is in a file in the data folder of the home
//! ([`FILE_NAME`]), so neither a restart nor a power failure takes it back.
//! While changes go on without a rest, the pauses between two saves grow to a
//! minute, which spares an SD card; as much can be lost then. A timer with
//! `restore: true` goes on, or says that it is over as soon as the rules are
//! there ([`Helpers::rules_are_there`]). A file that is damaged is put aside,
//! and everything begins as if it was new.
//!
//! What is taken out of the files is remembered for a week, and leaves the home
//! at the first start after that.
//!
//! # What is different from Home Assistant
//!
//! - One slip in a file, and nothing of that configuration is used:
//!   [`Config::read`] says everything that is wrong with it, by line. The
//!   program reads each section by itself, and one with a slip in it is as it
//!   was before.
//! - `on` where a text belongs, and `5:00` for a length of time, could mean two
//!   things, and the person is asked for quotes.
//! - A weekly plan sees within a minute that somebody has set the clock.
//! - A text whose `pattern` nobody can read is a mistake in the file. There every
//!   call for it is an error.
//! - Scripts that begin one another a hundred times in five seconds do so
//!   without a wait, and end with a line in the log. There they go on for ever.
//! - A scene that `scene.create` has made is still there after a
//!   [`Helpers::reload`].
//! - A script takes no values yet, and has no answer.

mod acting;
#[cfg(test)]
mod compared;
mod config;
mod error;
mod kinds;
mod memory;
mod problem;
mod reach;
mod reader;
mod running;
mod saving;
mod scene;
mod script;
mod steps;
mod value;
mod when;
mod yaml;

pub use config::{Config, Text};
pub use error::HelpersError;
pub use memory::FILE_NAME;
pub use problem::Problem;
pub use running::Helpers;
