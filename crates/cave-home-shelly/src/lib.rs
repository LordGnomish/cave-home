// SPDX-License-Identifier: Apache-2.0
//! `cave-home-shelly` — Shelly devices in the home.
//!
//! Relays, dimmers, coloured lamps, blinds, plugs, meters, thermostats and
//! battery sensors by Shelly, of all generations, over the network of the
//! house. There is no cloud and no account: the hub talks to each device, and
//! each device to the hub.
//!
//! ```no_run
//! use cave_home_hub::Home;
//! use cave_home_shelly::{Password, Setting, Shelly, ShellyConfig, ShellyDevice};
//!
//! # async fn example(home: &Home) -> Result<(), Box<dyn std::error::Error>> {
//! let lamp: ShellyDevice = "192.0.2.20".parse::<cave_home_shelly::Address>()?.into();
//! let mut heating: ShellyDevice = "192.0.2.21".parse::<cave_home_shelly::Address>()?.into();
//! heating.password = Some(Password::new("what the household has chosen"));
//!
//! let shelly = Shelly::start(ShellyConfig::at_home(vec![lamp, heating]), home)?;
//! // From here on the devices come and go by themselves.
//! shelly.set("climate.living_room", Setting::Temperature(21.5)).await?;
//! for device in shelly.devices() {
//!     if let Some(trouble) = device.trouble {
//!         println!("{}: {}", device.address, trouble.message(Default::default()));
//!     }
//! }
//! shelly.stop().await;
//! # Ok(())
//! # }
//! ```
//!
//! # What a device is in the home
//!
//! | The device has | The home has |
//! |---|---|
//! | a relay | `switch`, or `light` if the household has said that a lamp is connected (`consumption_type`, `appliance_type`) |
//! | a dimmer, white, colours | `light` with the color modes it knows |
//! | an output for a blind | `cover` with a position if it is calibrated, and with slats if it has some |
//! | a button | `event`, and `shelly.click` on the bus of the home |
//! | a switch on the wall | `binary_sensor` |
//! | a meter | `sensor` for power, energy, voltage, current; a part for each phase |
//! | temperature, humidity, light, battery | `sensor` |
//! | water, smoke, gas, a door, movement | `binary_sensor` with the class for it |
//! | a thermostat, the valve of a radiator | `climate`, and `number` for the position of the valve |
//! | values the household has made | `switch`, `number`, `select`, `text`, `sensor` or `binary_sensor`, by how it wants to see them |
//! | newer software | `update`, which only says so |
//!
//! Ids, names, classes and units are those of Home Assistant 2026.5.2. A box
//! with several outputs is one device with a part for each.
//!
//! # How it behaves
//!
//! - **The home shows what the device says.** A command is done when the device
//!   has answered, and the state follows when it tells of the change. A command
//!   that fails says so to whoever has given it.
//! - **One thing after the other.** A newer command replaces one that waits and
//!   sets the same, so a finger on a slider costs a handful of messages.
//! - **A device that is gone is tried again**, with longer and longer pauses
//!   ([`Pace`]). A wrong password is tried every five minutes only.
//! - **A sensor that sleeps is not gone.** It stays in the home for 2.2 of its
//!   periods, also after a restart of the hub if there is a file for its last
//!   words ([`ShellyConfig::memory`]).
//! - **A device is known by its MAC address.** Another one at the same address
//!   is another device. With [`ShellyDevice::mac`], nothing else is let in, and
//!   a password goes to nobody else.
//! - **Who calls is let in only if it sleeps.** Such a call has no password, so
//!   a relay or a lamp has to be told to the hub by its address.
//!
//! # What it changes in a device
//!
//! One thing: a battery sensor of the second generation or later that is awake,
//! and that knows no hub, is told where this one is, and is started again for
//! it. Home Assistant does the same. Nothing else is ever set but by a command.
//!
//! # What is missing
//!
//! Devices are not found by themselves, `cave-home run` does not start this
//! yet, and the home has no services for `climate`, `number`, `select` and
//! `text`: [`Shelly::set`] is the way until it has. The whole list is in
//! `parity.manifest.toml`, the sources are in `SOURCES.md`.

mod adapter;
mod address;
mod config;
mod doors;
mod gen1;
mod gen2;
mod keeper;
mod memory;
mod models;
mod net;
mod orders;
mod places;
mod shown;
mod thing;
mod trouble;
mod value;
mod words;

pub use adapter::{DeviceStatus, NoRuntime, Shelly};
pub use address::{Address, NoAddress};
pub use config::{Changes, Pace, Password, ShellyConfig, ShellyDevice};
pub use gen2::things::LEAK as LEAK_SENSOR;
pub use orders::Setting;
pub use trouble::Trouble;
pub use words::Language;

/// Where the log lines of the adapter come from.
const LOG: &str = "cave_home_shelly";
