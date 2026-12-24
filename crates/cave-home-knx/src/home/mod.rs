// SPDX-License-Identifier: Apache-2.0
//! The KNX installation of a house in its home.
//!
//! ```no_run
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_knx::home::{Knx, KnxConfig};
//! use cave_home_knx::installation;
//! use cave_home_knx::line::Way;
//!
//! # async fn run(text: String) -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! // The text of `knx.yaml`, or what a person has to change in it.
//! let installation = installation::from_text(&text).map_err(|problems| problems[0].clone())?;
//! let config = KnxConfig::new(Way::tunnel("192.0.2.20"), installation);
//! let knx = Knx::start(config, &home)?;
//! // … everything in the file is in `home.states()`, and from now on:
//! let data = serde_json::json!({ "entity_id": "cover.kitchen", "position": 30 });
//! home.services().call("cover", "set_cover_position", Some(data), None, false).await?;
//! knx.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # States
//!
//! Which entities there are, and which attributes they have, is as in Home
//! Assistant (`components/knx`), in the release that `parity.manifest.toml` names.
//! The platform is `knx`, and the unique ids are those of Home Assistant.
//!
//! The home believes what is on the bus. A thing with an address for its state is
//! as it says there: a command changes nothing until it does, and if it says
//! nothing it is asked. A thing without one is as it was told on the bus, by the
//! hub or by somebody at the wall.
//!
//! With every new connection the states are asked, two at a time, and again when
//! nobody has told them for an hour, or as `sync_state` says. Until a thing has
//! answered it is `unknown`; only a blind keeps its place, see below. Without a
//! connection everything is `unavailable`.
//!
//! # Commands
//!
//! They are the services of the home. A call returns when the interface has said
//! that everything was on the bus. One telegram is on its way at a time. While
//! others wait, a newer value for the same address takes the place of an older one,
//! and what nobody waits for any more is not sent. Steps and scenes all count, and
//! when 64 of them wait for one address the next one is an error. Without a
//! connection nothing waits for later.
//!
//! # Blinds
//!
//! One that does not find a place by itself is sent up or down and stopped after the
//! time that takes. It ends where somebody wanted it last:
//!
//! - Which way that is, or whether it is to stop at once, is decided when it is the
//!   turn of the telegram. Until then the blind goes on.
//! - A stop goes before everything else that waits, and is said up to three times.
//! - What was wanted of all blinds before something newer was wanted of this one
//!   does not count for it. It has to go along for a moment, and comes back.
//! - If the connection ends while it is on its way, it comes to its place as soon as
//!   there is one again, unless it is at its end by then. That is known, and in the
//!   log.
//!
//! Nobody knows where it is until it has been at one of its ends. After a break of
//! the connection it is where it was, as far as the home knows: `assumed_state`
//! says so until the bus has told where it is or goes. A garage, a gate or a door that
//! stood is `unknown` then: somebody may have opened it at the wall.
//!
//! # What only the log says
//!
//! One sentence each time it begins: there is no connection, and why; nothing in
//! the house answers for an address; a value is of another kind than the file
//! says; something wants a key; a blind could not be stopped; what the file has and
//! the home has not.

mod asking;
mod climate;
mod color;
mod cover;
mod house;
mod light;
mod orders;
mod point;
mod simple;
#[cfg(test)]
mod tests;
mod thing;
mod travel;

use crate::LOG;
use crate::installation::{Installation, Part};
use crate::line::{Line, LineConfig, LineEvent, Way};
use cave_home_hub::{Control, Home, NewEntity, Refused};
use house::{Entity, House};
use orders::{Handle, Order};
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

/// What the home calls this adapter.
const PLATFORM: &str = "knx";

/// How many orders wait while the adapter is busy. Whoever has another one waits
/// until there is room.
const WAITING_ORDERS: usize = 16;

/// How long the last telegrams may take when the adapter ends.
const LAST_WORDS: Duration = Duration::from_secs(1);

/// How long the hub waits for things on the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// For the answer to a question.
    pub answer: Duration,
    /// For a thing to tell what it has made of a command. Then it is asked.
    pub check: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            answer: Duration::from_secs(2),
            check: Duration::from_secs(1),
        }
    }
}

/// The settings of a [`Knx`].
#[derive(Debug, Clone, PartialEq)]
pub struct KnxConfig {
    /// How to get to the bus.
    pub line: LineConfig,
    /// What there is on it.
    pub installation: Installation,
    pub pace: Pace,
}

impl KnxConfig {
    #[must_use]
    pub fn new(way: Way, installation: Installation) -> Self {
        Self {
            line: LineConfig::new(way),
            installation,
            pace: Pace::default(),
        }
    }
}

/// The KNX installation in a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well, some
/// time later.
pub struct Knx {
    stop: oneshot::Sender<()>,
    /// One task for the connection and all things.
    running: JoinHandle<()>,
}

impl fmt::Debug for Knx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Knx").finish_non_exhaustive()
    }
}

impl Knx {
    /// Add everything in the installation to `home`, connect to the bus and
    /// follow it until it is stopped or the home is.
    ///
    /// It runs on the tokio runtime this is called on. An interface that is not
    /// there yet is no error: everything is `unavailable` until it comes.
    ///
    /// # Errors
    /// The home has stopped already.
    pub fn start(config: KnxConfig, home: &Home) -> Result<Self, Refused> {
        let KnxConfig {
            line,
            installation,
            pace,
        } = config;
        for note in &installation.notes {
            tracing::warn!(target: LOG, "KNX file, {note}");
        }
        let (sender, orders) = mpsc::channel(WAITING_ORDERS);
        let way = orders::Way(sender);
        let mut entities = Vec::new();
        for (place, described) in installation.entities.into_iter().enumerate() {
            let part = described.kind.part();
            let new = NewEntity {
                platform: PLATFORM.to_owned(),
                unique_id: described.kind.unique_id(),
                domain: part.domain().to_owned(),
                name: described.name.clone(),
                device: None,
            };
            let control: Option<Arc<dyn Control>> = match part {
                Part::Sensor | Part::BinarySensor => None,
                Part::Light | Part::Switch | Part::Cover | Part::Climate | Part::Scene => {
                    let way = way.clone();
                    Some(Arc::new(Handle { way, place }))
                }
            };
            let own = home.add(new, control)?;
            own.set_available(false)?;
            entities.push(Entity {
                own,
                name: described.name,
                place: described.place,
                sync: described.sync,
                thing: thing::thing(described.kind, home.clock()),
            });
        }
        let house = House::new(line.way.to_string(), entities, pace);
        let (stop, stopped) = oneshot::channel();
        Ok(Self {
            stop,
            running: tokio::spawn(run(Line::new(line), house, orders, stopped)),
        })
    }

    /// End the connection, and wait until nothing of it runs any more. A blind that
    /// the hub was to stop on its way is stopped where it is. The things
    /// stay in the home and are `unavailable`.
    pub async fn stop(self) {
        let Self { stop, running } = self;
        // Nobody hears it if the home has been stopped before.
        let _ = stop.send(());
        if let Err(error) = running.await {
            tracing::error!(target: LOG, "KNX has ended: {error} — start your home again");
        }
    }
}

/// Everything the bus and the home want of each other, one after the other, until
/// `stopped` resolves or the home has stopped.
async fn run(
    mut line: Line,
    mut house: House,
    mut orders: mpsc::Receiver<Order>,
    mut stopped: oneshot::Receiver<()>,
) {
    loop {
        if let Some((ticket, telegram)) = house.next_out(Instant::now()) {
            line.send(ticket, telegram);
        }
        let next_at = house.next_at(Instant::now());
        let time = async {
            match next_at {
                Some(at) => sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        // In this order: what somebody wants does not wait behind everything the
        // bus has to say.
        let result = tokio::select! {
            biased;
            _ = &mut stopped => break,
            Some(order) = orders.recv() => {
                house.order(order, Instant::now());
                Ok(())
            }
            event = line.next() => house.event(event, Instant::now()),
            () = time => Ok(()),
        };
        // Also while there is a lot to hear, the time goes by.
        if result.and_then(|()| house.due(Instant::now())).is_err() {
            break;
        }
    }
    // If nobody answers, the end does not wait.
    let _ = tokio::time::timeout(LAST_WORDS, say_the_last(&mut line, &mut house)).await;
    house.leave();
    line.close().await;
}

/// A blind that the hub was to stop is stopped now: later there is nobody who
/// could.
async fn say_the_last(line: &mut Line, house: &mut House) {
    // An up or down may just be on its way.
    while house.is_saying() {
        let event = line.next().await;
        // A home that has stopped does not want to know.
        let _ = house.event(event, Instant::now());
    }
    let mut left = HashSet::new();
    for (ticket, telegram) in house.last_words() {
        left.insert(ticket);
        line.send(ticket, telegram);
    }
    while !left.is_empty() {
        if let LineEvent::Sent(ticket) | LineEvent::NotSent(ticket, _) = line.next().await {
            left.remove(&ticket);
        }
    }
}
