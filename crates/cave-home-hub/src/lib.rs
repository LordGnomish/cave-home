// SPDX-License-Identifier: Apache-2.0
//! cave-home-hub — the running home.
//!
//! A home has one event bus, one state machine, one service registry and one
//! automation engine, those of cave-home-automation, and the registries of
//! devices, entities and areas of cave-home-core (ADR-035). This crate starts
//! them, keeps them together and stops them, and has no network code: a device
//! comes in through the adapter of its family, a person through the Portal.
//!
//! - The program: [`Home::prepare`], [`PreparedHome::start`], [`Home::stop`], and
//!   [`DataFolder`] if it has files of its own in the folder of the home.
//! - An adapter: [`Home::add`] with a [`Control`] for the commands
//!   ([`command`]), and with the [`OwnEntity`] it gets for that
//!   [`report`](OwnEntity::report) for the state and for what the device can do
//!   ([`feature`]), [`set_available`](OwnEntity::set_available) and
//!   [`remove`](OwnEntity::remove).
//! - Whoever shows the home: [`Home::states`], [`Home::entities`],
//!   [`Home::devices`], [`Home::areas`] and the events of [`Home::bus`]. What
//!   a person wants of a device is a call of [`Home::services`].
//! - What the home does by itself: [`Home::automations`], by the clock of the
//!   home ([`Home::clock`]).
//! - Whoever has more to offer than the home knows: [`Home::add_service`]
//!   ([`service`]).
//!
//! Names, rooms and entity ids survive a restart, in one file in the data
//! folder ([`FILE_NAME`]), which one home at a time has for itself. So do those
//! of something that its adapter has taken out, for when it is there again
//! ([`OwnEntity::remove`]). States do not: after a start an entity is
//! `unavailable` until its adapter adds it again. What it can do is known all
//! the time, from another file that nothing is lost with.
//!
//! # An adapter
//!
//! ```no_run
//! use cave_home_hub::{
//!     Attributes, BoxFuture, Command, Control, ControlError, Home, HomeConfig, NewEntity,
//! };
//! use std::sync::Arc;
//!
//! /// The way to one lamp.
//! struct Lamp;
//!
//! impl Control for Lamp {
//!     fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
//!         Box::pin(async move {
//!             match command {
//!                 // It has said that it can be dimmed, and no more than that.
//!                 Command::TurnOn(on) => println!("on, {:?} of 255", on.brightness),
//!                 Command::TurnOff(_) => println!("off"),
//!                 // Only for other kinds of devices.
//!                 _ => return Err(ControlError::NotSupported),
//!             }
//!             Ok(())
//!         })
//!     }
//! }
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let lamp = NewEntity {
//!     platform: "example".to_owned(),
//!     unique_id: "00005E005301".to_owned(),
//!     domain: "light".to_owned(),
//!     name: "Reading lamp".to_owned(),
//!     device: None,
//! };
//! let lamp = home.add(lamp, Some(Arc::new(Lamp)))?;
//! // Whenever the lamp says something about itself:
//! let looks = [("supported_color_modes", vec!["brightness"].into()), ("brightness", 128.into())];
//! let looks = looks.map(|(name, value)| (name.to_owned(), value));
//! lamp.report("on", Attributes::from(looks))?;
//! // When it does not answer any more:
//! lamp.set_available(false)?;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # Services of its own
//!
//! A helper or an adapter can offer what the home does not know, `timer.start`
//! or `wled.preset`:
//!
//! - A service for entities, rooms and devices with [`Home::add_service`]. The
//!   home finds out whom a call is for. It is offered once for all devices, and
//!   what does it must not own the handle that keeps it:
//!   [`EntityService`](service::EntityService) says why, and
//!   [`service`] has examples.
//! - A service for no entity, `knx.send` say, with `home.services().register`,
//!   which gives it the call as it stands.
//!
//! Where a person or an automation meets the home, it behaves as Home
//! Assistant does. Which release of it that is, and what is different here, is in
//! `parity.manifest.toml`.

mod abilities;
mod automations;
mod bus;
mod calendars;
pub mod color;
pub mod command;
mod control;
mod entity;
mod error;
pub mod feature;
mod folder;
mod home;
mod known;
mod removed;
mod rules;
mod saving;
pub mod service;
mod services;
mod storage;
#[cfg(test)]
mod testing;
pub mod units;
mod views;

use std::collections::BTreeMap;

pub use automations::Automations;
pub use command::Command;
pub use control::{Control, ControlError};
pub use entity::{NewEntity, OwnEntity};
pub use error::{HomeError, Refused};
pub use folder::DataFolder;
pub use home::{Home, HomeConfig, PreparedHome};
pub use storage::{FILE_NAME, FILE_VERSION};
pub use views::{Areas, Devices, Entities, States};

// What the interface is made of, so that an adapter needs no other crate.
pub use cave_home_automation::automation::{Automation, AutomationConfig};
pub use cave_home_automation::calendar::{CalendarEvent, Calendars, Said};
pub use cave_home_automation::clock::{Clock, TestClock, UnknownZone};
pub use cave_home_automation::{
    Context, Event, EventBus, EventOrigin, HassError, ListenerHandle, ServiceRegistry, State,
    SupportsResponse,
};
pub use cave_home_core::{AreaEntry, DeviceEntry, DeviceInfo, EntityCategory, RegistryEntry};
pub use futures::future::BoxFuture;

/// What a state has besides its value, `brightness` say, by name.
pub type Attributes = BTreeMap<String, serde_json::Value>;
