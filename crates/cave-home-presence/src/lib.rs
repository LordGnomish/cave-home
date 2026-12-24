// SPDX-License-Identifier: Apache-2.0
//! cave-home-presence — the home knows where it is, where the sun stands and
//! who is there.
//!
//! [`Presence::start`] puts four kinds of things into the home, with the names
//! and attributes they have in Home Assistant, in the release that
//! `parity.manifest.toml` names, and keeps them up to date until
//! [`Presence::stop`]:
//!
//! | | |
//! |---|---|
//! | `sun.sun` | `above_horizon` or `below_horizon`, where the sun stands, and when it rises, sets and so on next |
//! | `zone.…` | how many people are in it, `unknown` while it may be nobody or not; `zone.home` is always there |
//! | `device_tracker.…` | a phone: `home`, `not_home`, or the name of the smallest zone it is in |
//! | `person.…` | the same for a person, from all of their devices |
//!
//! It also has the bus of the home say when somebody or something comes into a
//! zone or goes out of it, which is what `trigger: zone` of a rule waits for,
//! and tells the clock of the home where it stands, by which the rules with the
//! sun go. So it starts **before** the rules are added: a home that does not
//! know where it is refuses those that need it.
//!
//! ```no_run
//! use cave_home_automation::place::Place;
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_presence::{Person, Phone, Presence, PresenceConfig, Seen};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let config = PresenceConfig {
//!     // Latitude, longitude, and metres above the sea.
//!     place: Some(Place::new(41.01, 28.98, 40.0)?),
//!     phones: vec![Phone::new("ayse_phone", "Ayşe's phone")],
//!     people: vec![Person {
//!         id: "ayse".to_owned(),
//!         name: "Ayşe".to_owned(),
//!         devices: vec!["device_tracker.ayse_phone".to_owned()],
//!         // Ayşe has agreed.
//!         is_followed: true,
//!     }],
//!     ..PresenceConfig::default()
//! };
//! let presence = Presence::start(config, home.clone())?;
//! // Whoever looks after the network, whenever the phone is there:
//! presence.report("device_tracker.ayse_phone", Seen::OnNetwork)?;
//! assert!(home.states().is_state("person.ayse", "home"));
//! // Who relies on the home stops before it.
//! presence.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # An empty house
//!
//! A zone counts 0 people when nobody is there, and not when nobody was seen
//! yet: then it is `unknown`, as long as somebody who is followed is, or nobody
//! at all is known. A number above 0 is how many are there at least. The
//! attribute `persons_unknown` says how many people the home does not know the
//! place of, with those who are not followed. In Home Assistant it is 0 in all
//! these cases.
//!
//! It goes from 0 to `unknown` and back when the only device of somebody who is
//! away cannot be reached for a while. A `numeric_state` trigger with `below: 1`
//! starts each time it is 0 again. `trigger: state` with `from: "1"` and
//! `to: "0"` starts once, and not if the last one leaves unseen.
//!
//! # Devices of other adapters
//!
//! A person can have any `device_tracker` of the home. Of two that say where
//! they are the one with the latest news counts. An adapter that asks its device
//! again and again reports the same state again and again, and that is no news.
//! If the device has really found out anew that it is where it was, the adapter
//! says so with an attribute that is another one then: the time of the position.
//!
//! # Privacy
//!
//! - Nobody is followed until it is switched on for them
//!   ([`Person::is_followed`], [`Presence::follow`]). A report about anybody
//!   else is refused and leaves no trace.
//! - The home knows where somebody **is**, for as long as it runs, or in which
//!   zones they were seen last while nobody sees them, and not where they were
//!   before. Nothing of it is in a file. Whoever records states has to
//!   leave `person`, `device_tracker` and `zone` out to keep it that way: a zone
//!   has those who are there in its attribute `persons`. `cave-home run` does.
//! - Neither the place of the home nor a position is in a line of the log, in an
//!   error of this crate or in a `{:?}` of its types ([`Seen`],
//!   [`PresenceConfig`], [`Zone`], [`Presence`]). A `State` or an `Event` of the
//!   home is another matter: with `{:?}` they show all they have.
//!
//! # After a start
//!
//! Nobody knows who is there until a phone is reported, and `unknown` says so.
//! A rule that starts when somebody comes home had better name where they come
//! from (`from: not_home`), or it starts then as well.
//!
//! Whoever leaves before the first report about them does so unseen, and with the
//! first report nobody has come into a zone: they may have been in it all the time.
//! `trigger: zone` waits for somebody who goes from one place to another. While a
//! router does not answer everybody counts for it as being where they were seen last.
//!
//! Settings that change while the home runs go through [`Presence::change`]: a
//! stop and another start would have everybody leave and come home.
//!
//! # Close to a pole
//!
//! Within half a degree of a pole the formulas find no sunrise and no sunset, and
//! a rule that waits for one never starts. `sun.sun` still says whether it is
//! day.

#[cfg(test)]
mod compared;
mod config;
mod error;
mod find;
mod people;
mod presence;
mod seen;
mod sun;
mod view;

pub use config::{DEFAULT_CONSIDER_HOME, Person, Phone, PresenceConfig, Zone};
pub use error::PresenceError;
pub use presence::Presence;
pub use seen::Seen;
