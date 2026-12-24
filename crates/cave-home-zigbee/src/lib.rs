// SPDX-License-Identifier: Apache-2.0
//! cave-home-zigbee — a Zigbee network of the household's own.
//!
//! A radio stick of Silicon Labs in the hub, or one on the home network that
//! passes on its serial port, becomes the centre of a Zigbee network
//! ([`mesh`]), and the devices in it become lamps, switches, blinds, radiators,
//! locks, buttons and sensors of the home (the module `home`, with the feature of that name, which
//! is on by default).
//!
//! ```no_run
//! # #[cfg(feature = "home")]
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_zigbee::home::Zigbee;
//! use cave_home_zigbee::mesh::{Mesh, MeshConfig, Port};
//! use std::time::Duration;
//!
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let port = Port::from_text("/dev/serial/by-id/usb-example");
//! let mesh = Mesh::start(MeshConfig::new(port, "/var/lib/cave-home"))?;
//! let zigbee = Zigbee::start(home.clone(), mesh.clone());
//! // Somebody presses "add a device", and then resets a lamp.
//! mesh.permit_join(Duration::from_secs(180)).await?;
//! // … and it is in `home.states()`. At the end, whoever relies on something
//! // stops before it.
//! zigbee.stop().await;
//! mesh.stop().await?;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # Clean room
//!
//! Charter §6.1 and ADR-002: everything here is from public documents, which
//! `parity.manifest.toml` lists. `Koenkk/zigbee2mqtt` and the libraries it is
//! made of are copyleft and have not been read, nor have `zigpy` and `bellows`.
//!
//! **Nothing here has met a real stick yet.** It has been tried with one that is
//! written for the tests.
//!
//! # What runs, and what is only a model
//!
//! What runs is [`mesh`] on top of [`ezsp`] ([`ezsp::ncp`], [`ezsp::link`],
//! [`ezsp::port`]), with the messages of [`zcl`] and the clusters [`onoff`],
//! [`level_control`], [`color_control`], [`ias_zone`] and
//! [`occupancy_sensing`].
//!
//! The rest is an earlier model of a stack that nothing which runs uses:
//! [`coordinator`], [`network`], [`transport`], [`deconz`], [`events`],
//! [`groups`], [`scenes`], [`ota`]. What is missing is listed in
//! `parity.manifest.toml` under `[[unmapped]]`.

#![doc(html_root_url = "https://docs.rs/cave-home-zigbee")]

pub mod attribute_reporting;
pub mod color_control;
pub mod coordinator;
pub mod deconz;
pub mod error;
pub mod events;
pub mod ezsp;
pub mod groups;
#[cfg(feature = "home")]
pub mod home;
pub mod ias_zone;
pub mod level_control;
pub mod mesh;
pub mod network;
pub mod occupancy_sensing;
pub mod onoff;
pub mod ota;
pub mod pairing;
pub mod prelude;
pub mod scenes;
pub mod transport;
pub mod zcl;
