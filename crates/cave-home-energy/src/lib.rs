// SPDX-License-Identifier: Apache-2.0
//! cave-home-energy — what the roof gives and what the house takes.
//!
//! [`Energy`] is the balance of the house. It asks no device: the adapters of
//! the inverters, the meters and the wallboxes show their sensors in the home,
//! the household says which of them stands for which part of the house, and
//! this works out what follows. The rules are in [`balance`].
//!
//! ```no_run
//! use cave_home_energy::{Energy, EnergyConfig, Flow, Grid, Roof};
//! use cave_home_hub::{Home, HomeConfig};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let config = EnergyConfig {
//!     grid: Some(Grid {
//!         power: Flow { entity: "sensor.meter_power".into(), inverted: false },
//!         taken: Some("sensor.meter_energy_from_the_grid".into()),
//!         given: Some("sensor.meter_energy_to_the_grid".into()),
//!     }),
//!     roofs: vec![Roof {
//!         power: "sensor.roof_ac_power".into(),
//!         energy: Some("sensor.roof_total_energy".into()),
//!     }],
//!     file: Some("/var/lib/cave-home/energy.json".into()),
//!     ..EnergyConfig::default()
//! };
//! let energy = Energy::start(config, &home)?;
//! // … `sensor.solar_power_to_spare` and the others are in `home.states()`.
//! energy.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What the home gets
//!
//! For each part of the house that is named:
//!
//! | unique id | what it is |
//! |---|---|
//! | `grid_power` | what comes from the grid, below 0 what goes there |
//! | `solar_power` | what the panels give, without a battery behind the same inverter |
//! | `battery_power` | what the batteries give, below 0 what they take |
//! | `car_power` | what the cars take |
//! | `rest_power` | what everything else in the house takes |
//! | `spare_power` | what goes to the grid and does not come out of a battery |
//! | `solar_energy`, `grid_energy_taken`, `grid_energy_given`, `battery_energy_taken`, `battery_energy_given`, `car_energy`, `rest_energy` | the kilowatt-hours of the day, since `last_reset` |
//!
//! A sum with a part that says nothing is `unknown`, and its attribute
//! `missing` names the part. If more goes out of the house than comes in, the
//! rest is `unknown` with `does_not_add_up`: a part of the house is not named,
//! or a meter counts the other way around.
//!
//! # The day
//!
//! A day begins at midnight by the clock of the home, and the counters of the
//! day are kept in a file over a restart. When a counter was away at midnight,
//! or when the hub is new, the day begins when all counters of a sum are
//! known, and `last_reset` says when that was. A counter that begins again at
//! 0 goes on from there, by the rule Home Assistant has for it.
//!
//! # For the adapters
//!
//! [`Board`] shows sensors with the classes and the units of Home Assistant,
//! [`Settings`] has the services with which something is set, [`http`] asks a
//! device in the house one question, and [`Pace`] says how long to wait.

pub mod address;
pub mod balance;
pub mod day;
mod house;
pub mod http;
mod kept;
mod pace;
pub mod set;
mod shown;
#[cfg(feature = "testing")]
pub mod testing;

pub use address::{Address, NoAddress};
pub use house::{Battery, Car, Energy, EnergyConfig, EnergyError, Flow, Grid, Roof};
pub use kept::Kept;
pub use pace::{Pace, Pauses};
pub use set::{Allowed, NotDone, Places, Settable, Settings, Wish};
pub use shown::{Board, Kind, Lang, Name, Thing, moment, number, on_off, read_number, tidy};
