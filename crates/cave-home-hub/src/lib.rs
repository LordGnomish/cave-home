// SPDX-License-Identifier: Apache-2.0
//! cave-home-hub — the running home.
//!
//! A home has one event bus, one state machine, one service registry and one
//! automation engine, those of cave-home-automation, and the registries of
//! devices, entities and areas of cave-home-core (ADR-035). This crate starts
//! them, keeps them together and stops them, and has no network code: a device
//! comes in through the adapter of its family, a person through the Portal.
//!
//! - The program: [`Home::prepare`], [`PreparedHome::start`], [`Home::stop`].
//! - An adapter: [`Home::add_entity`] with a [`Control`] for the commands,
//!   [`Home::report`], [`Home::set_available`], [`Home::remove_entity`].
//! - Whoever shows the home: [`Home::states`], [`Home::entities`],
//!   [`Home::devices`], [`Home::areas`] and the events of [`Home::bus`]. What
//!   a person wants of a device is a call of [`Home::services`].
//! - What the home does by itself: [`Home::automations`].
//!
//! Names, rooms and entity ids survive a restart, in one file in the data
//! folder ([`FILE_NAME`]). States do not: after a start an entity is
//! `unavailable` until its adapter adds it again.
//!
//! Where a person or an automation meets the home, it behaves as Home
//! Assistant does, release 2026.5.2.

mod automations;
mod bus;
mod control;
mod entity;
mod error;
mod home;
mod known;
mod services;
mod storage;
mod views;

use std::collections::BTreeMap;

pub use automations::Automations;
pub use control::{Command, Control, ControlError};
pub use entity::NewEntity;
pub use error::{HomeError, Refused};
pub use home::{Home, HomeConfig, PreparedHome};
pub use storage::FILE_NAME;
pub use views::{Areas, Devices, Entities, States};

// What the interface is made of, so that an adapter needs no other crate.
pub use cave_home_automation::automation::{Automation, AutomationConfig};
pub use cave_home_automation::{
    Context, Event, EventBus, EventOrigin, HassError, ListenerHandle, ServiceRegistry, State,
};
pub use cave_home_core::{AreaEntry, DeviceEntry, DeviceInfo, RegistryEntry};
pub use futures::future::BoxFuture;

/// What a state has besides its value, `brightness` say, by name.
pub type Attributes = BTreeMap<String, serde_json::Value>;
