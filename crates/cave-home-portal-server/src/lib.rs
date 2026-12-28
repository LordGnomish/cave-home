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
//!     name: Some("Villa Miller".to_owned()),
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
//!
//! # Signing in
//!
//! Everybody in the home signs in with the same name and password ([`People`]).
//! The hub makes them up at its first start, in `portal-sign-in.txt` in the
//! data folder. After some wrong tries the next ones wait for each other, up to
//! ten seconds for each of the same address and half a second for each other
//! address. Four of one address may wait, which is forty seconds for the last
//! one, and 32 altogether. One more is told at once to try again in a moment.
//!
//! No page is the answer to a password, because nobody could go back to it
//! later. After a try that did not succeed the browser is on the page for
//! signing in again, which says why, once. Nothing that somebody has typed is
//! on it. Only a browser that has not sent back the cookie of its page is told
//! at once: it may keep none, and could not be told on the next page. It is the
//! same with every other form that leads to nothing, unless the script of a page
//! has sent it: that stays where it is, and shows what the answer says.
//!
//! A browser that has signed in has a cookie with 256 random bits. It stays
//! signed in, over every restart, until nobody has used it for 90 days: the
//! hub keeps a hash of the cookie in `portal-sessions.json`. With a new
//! `portal-sign-in.txt` everybody signs in again.
//!
//! Over HTTPS the cookie has another name, `__Host-cave-home-session`, and is
//! `Secure`: a browser sends it back over HTTPS only, and nothing that comes over a
//! plain connection can take its place. So whoever goes from the plain page to the
//! encrypted one signs in once more there. Without HTTPS the cookie belongs to the
//! name of the hub and not to the port of the Portal (RFC 6265, section 8.5): a
//! browser sends it to every program that has pages at the same name. A program that
//! is not part of the home needs a name of its own.
//!
//! A form counts only with the token of its session, and only from a page of
//! the home. That is one with the name that the browser asks the home for. A
//! name in the web passes for it when its owner has it lead to the hub; nobody
//! is signed in there, because the browser has the cookie for another name.
//!
//! # What has been
//!
//! The page of a device shows its last day, week or month if the program names
//! somebody who [`Remembers`] that ([`PreparedPortal::with_past`]).
//!
//! # Limits
//!
//! Whatever a browser can take has an end: connections, the size and the time
//! of a request, the time for an answer, open pages, sessions. Every number is
//! in `src/limits.rs`, with its reason.
//!
//! With IPv6 a computer has as many addresses as it likes, so what is counted for
//! each address counts for its network there.
//!
//! # How it is reached
//!
//! [`Entrance`] says that, and by default it is as simple as it can be: plain
//! requests, under any name. With an acceptor for TLS the same port takes encrypted
//! connections too; the first byte tells which one it is. Plain requests are answered
//! as well, or led to the encrypted page ([`Plain`]). Under which names the home is
//! known can change while it runs ([`KnownNames`]).
//!
//! A proxy that is in [`Entrance::proxies`] says for whom it asks, with
//! `X-Forwarded-For`, `X-Forwarded-Proto` and `X-Forwarded-Host`. From anybody else
//! nobody reads these headers. Behind a proxy that is not named there everybody has
//! one address and shares what is counted for each, and it has to pass on `Host` as
//! the browser has sent it. nginx sends events at once by itself, because the stream
//! asks it to (`X-Accel-Buffering`).
//!
//! # Devices that only send
//!
//! A weather station leaves what it measures at an address that the home has made up
//! ([`Entrance::deliveries`]). Without somebody who listens there is none.
//!
//! # The log
//!
//! [`Log`] gets a sentence for the person at the hub now and then, with
//! nothing of the household's in it but the id of a device that could not do
//! what somebody has asked it for. docs/ui-language.md has all of them.

mod accept;
mod action;
mod answer;
mod asked;
mod changes;
mod codes;
mod connection;
mod cookies;
mod deliveries;
mod device;
mod door;
mod energy;
mod entrance;
mod error;
mod events;
mod form;
mod forwarded;
mod greeting;
mod guests;
mod hex;
mod kept;
mod language;
mod limits;
mod message;
mod names;
mod origin;
mod past;
mod patience;
mod portal;
mod refusal;
mod register;
mod sessions;
mod settings;
mod sign_in;
mod site;
mod socket;
mod streams;
#[cfg(test)]
mod testing;
mod together;
mod tries;
mod view;
mod wish;
mod words;

pub use deliveries::{Deliveries, Delivery};
pub use energy::EnergySource;
pub use entrance::{Entrance, Known, KnownNames, Plain, Trust};
pub use error::PortalError;
pub use past::{Asked, Forgotten, Remembers};
pub use portal::{Portal, PreparedPortal};
pub use settings::{DeviceAccess, HubAddress, Log, PortalConfig};
pub use sign_in::{People, SignIn};
