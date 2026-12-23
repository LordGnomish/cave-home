// SPDX-License-Identifier: Apache-2.0
//! cave-home-portal-server — sends the pages of the home to its people.
//!
//! cave-home-portal makes the pages and cave-home-hub has the home; this crate
//! is what a browser talks to. The program that starts the home does it in two
//! steps, so that whatever can go wrong is known before anything runs:
//! [`PreparedPortal::prepare`] sees to the files, [`PreparedPortal::start`]
//! takes the open port and the running home.
//!
//! ```no_run
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_portal_server::{DeviceAccess, Log, PortalConfig, PreparedPortal};
//! use tokio::net::TcpListener;
//!
//! # async fn run(end: impl Future<Output = ()>) -> Result<(), Box<dyn std::error::Error>> {
//! let prepared = PreparedPortal::prepare(PortalConfig {
//!     data_dir: "/var/lib/cave-home".into(),
//!     device_sign_in: DeviceAccess {
//!         address: "192.0.2.10".to_owned(),
//!         name: "home".to_owned(),
//!         password_file: "device-sign-in.txt".to_owned(),
//!     },
//!     log: Log::new(|line| println!("cave-home: {line}")),
//! })?;
//! let listener = TcpListener::bind("0.0.0.0:8123").await?;
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//!
//! println!("sign in with {}", prepared.sign_in().path().display());
//! let portal = prepared.start(listener, home.clone());
//! // Until the program has to `end`, or the port cannot be used any more.
//! portal.run_until(end).await?;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```

mod accept;
mod action;
mod answer;
mod connection;
mod error;
mod events;
mod form;
mod guests;
mod hex;
mod kept;
mod language;
mod limits;
mod origin;
mod patience;
mod portal;
mod sessions;
mod settings;
mod sign_in;
mod site;
mod streams;
#[cfg(test)]
mod testing;
mod tries;
mod view;
mod words;

pub use error::PortalError;
pub use portal::{Portal, PreparedPortal};
pub use settings::{DeviceAccess, Log, PortalConfig};
pub use sign_in::{People, SignIn};
