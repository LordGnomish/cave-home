// SPDX-License-Identifier: Apache-2.0
//! The home finds what is in it.
//!
//! [`Finder::start`] looks around in the networks of the home and at the USB
//! ports of the hub, and goes on until [`Finder::stop`]. It asks and listens
//! with mDNS and DNS-SD (RFC 6762 and 6763) and SSDP (`UPnP`), and searches for
//! KNX gateways and `UniFi` devices. What it finds is a list of devices, each
//! with what its adapter has to be told.
//!
//! It never connects to a device, pairs with one or changes one. The only
//! thing it fetches is the description that a device offers over SSDP.
//!
//! ```no_run
//! use cave_home_finder::{Change, Config, Finder};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let finder = Finder::start(Config::new("/var/lib/cave-home".into()))?;
//! let (there, mut changes) = finder.watch();
//! for device in there {
//!     println!("{} at {:?}", device.id, device.place);
//! }
//! while let Some(change) = changes.next().await {
//!     match change {
//!         Change::Came(device) if device.is_new() => println!("new: {}", device.id),
//!         Change::Moved { found, .. } => println!("tell its adapter: {:?}", found.place),
//!         _ => {}
//!     }
//! }
//! finder.stop().await;
//! # Ok(())
//! # }
//! ```
//!
//! How it is made:
//!
//! - `dns`: the messages of mDNS. `mdns`: when to ask, and who is there.
//! - `ssdp`, `knx`, `unifi`, `sticks`: the other ways to find something.
//! - `table`: what a device is, by what it says about itself.
//! - `book`: from all that is seen to a list of devices, and what has changed.
//! - `store`: the files for the next start. [`saved`] reads them beside a finder.
//! - `notice`: a device in the words for a family, and what to do with it.
//! - `net`: the networks and the sockets. `finder`: all of it together.

mod book;
mod dns;
mod finder;
mod found;
mod kind;
mod knx;
mod mdns;
mod net;
mod notice;
mod pace;
mod ports;
pub mod saved;
mod sighting;
mod ssdp;
mod sticks;
mod store;
mod table;
mod text;
mod unifi;
mod words;

pub use finder::{Changes, Config, Finder};
pub use found::{Change, Found, Known, Place, Standing};
pub use kind::{Kind, Language};
pub use net::Interfaces;
pub use notice::{Notice, Step};
pub use ports::Ports;
pub use sticks::StickPlaces;
pub use words::{FinderError, Trouble};

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
