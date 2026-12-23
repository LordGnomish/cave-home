// SPDX-License-Identifier: Apache-2.0
//! cave-home-devices — the devices of a household in its home.
//!
//! Devices talk to the message broker inside the hub, and the home knows
//! entities, states and services. An adapter stands between the two for one
//! family of devices: what they say becomes entities and states, and what the
//! home wants of them becomes commands. Each family is a module, and
//! [`tasmota`] is the first one.
//!
//! An adapter needs a client of the broker inside the process
//! ([`LocalClient`](cave_home_mqtt::runtime::LocalClient)) and the
//! [`Home`](cave_home_hub::Home). It opens no connection and keeps no file:
//! names, rooms and entity ids are the home's, and how a device is, only the
//! device can say.
//!
//! ```no_run
//! use cave_home_devices::tasmota::Tasmota;
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_mqtt::broker::auth::Authenticator;
//! use cave_home_mqtt::broker::{Broker, BrokerConfig};
//! use cave_home_mqtt::runtime::Server;
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let broker = Broker::new(BrokerConfig::default(), Authenticator::default());
//! let server = Server::new(broker);
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let client = server.local_client("tasmota").await?;
//! let tasmota = Tasmota::start(client, home.clone()).await?;
//! // … `server.serve_tcp(listener)` lets the devices in, and a lamp that says
//! // that it is there appears in `home.states()` a moment later. From then on:
//! let data = serde_json::json!({ "entity_id": "light.reading_lamp", "brightness": 128 });
//! home.services().call("light", "turn_on", Some(data), None, false).await?;
//! // Who relies on something stops before it.
//! tasmota.stop().await;
//! home.stop().await?;
//! server.stop().await;
//! # Ok(())
//! # }
//! ```

pub mod tasmota;
