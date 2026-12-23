// SPDX-License-Identifier: Apache-2.0
//! An `OpenSprinkler` in the home: the controller that opens the valves in the
//! garden.
//!
//! The hub is told where the controller is and its password. It asks the
//! controller over the network of the house, without a cloud, and from firmware
//! 2.1.9 on.
//!
//! ```no_run
//! use cave_home_hub::Home;
//! use cave_home_water::opensprinkler::{
//!     ControllerSettings, OpenSprinkler, OpenSprinklerConfig, Password,
//! };
//!
//! # async fn example(home: &Home) -> Result<(), Box<dyn std::error::Error>> {
//! let mut garden = ControllerSettings::new("192.0.2.30".parse()?);
//! garden.password = Some(Password::new("what the household has chosen"));
//! let config = OpenSprinklerConfig {
//!     controllers: vec![garden],
//!     memory: Some("/var/lib/cave-home/opensprinkler.json".into()),
//!     ..OpenSprinklerConfig::default()
//! };
//! let sprinkler = OpenSprinkler::start(config, home)?;
//! // From here on the garden is in the home, whenever the controller is there.
//! sprinkler.stop().await;
//! # Ok(())
//! # }
//! ```
//!
//! # What is in the home
//!
//! | The controller has | The home has |
//! |---|---|
//! | a station | `valve`, with how long it still runs and what has started it, and `number` for how long it runs when somebody opens it |
//! | a station for a pump (master) | `valve` that only shows how it is: the controller opens it with the others |
//! | a programme | `switch` for whether it runs by itself, `button` that starts it now |
//! | what runs | `sensor` with the name of the programme, `manual`, `once` or `idle` |
//! | the last run, the watering level | `sensor` |
//! | the rain delay | `number` in hours, as many as are left |
//! | whether it waters at all, a pause | `switch`, `binary_sensor` |
//! | a sensor for rain or soil, a switch | `binary_sensor` |
//! | a water meter | `sensor` for the flow and for the water used today |
//!
//! Services of its own are `opensprinkler.run_station` for a valve, and
//! `stop_all`, `set_rain_delay` and `pause` for the switch of the whole garden.
//!
//! # Nothing waters for ever
//!
//! A station is never opened without its time, which is 18 hours at most, and
//! the controller itself closes it when that is over (`/cm` with `t`). So water
//! ends also if the hub is started again, is switched off or loses its network
//! while it runs. For that reason the hub closes nothing when it stops.
//!
//! A command to close, whose answer gets lost, is sent once more. One to open is
//! not: the water may run already.
//!
//! # How it behaves
//!
//! - **The home shows what the controller says**, a moment after a command and
//!   every five seconds otherwise ([`Pace`]).
//! - **One question at a time.** It is a small computer. Every answer has a size
//!   and a time.
//! - **One that is away is asked again**, with longer and longer pauses. A wrong
//!   password is tried every five minutes only.
//! - **A programme is known by its name**, because the controller has no other
//!   mark for it: its number changes when another one is deleted. One with a new
//!   name is a new one, so that no rule starts something else than it says.

mod adapter;
mod config;
mod durations;
mod keeper;
mod net;
mod orders;
mod said;
mod shown;
mod view;
mod words;

pub use adapter::{ControllerStatus, OpenSprinkler, StartError};
pub use config::{
    Address, ControllerSettings, NoAddress, OpenSprinklerConfig, Pace, Password, VolumeUnit,
};
pub use words::{Language, Trouble};

/// The name of this family in the home.
const PLATFORM: &str = "opensprinkler";

/// Where the log lines come from.
const LOG: &str = "cave_home_water";
