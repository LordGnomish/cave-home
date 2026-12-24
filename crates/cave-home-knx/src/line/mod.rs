// SPDX-License-Identifier: Apache-2.0
//! The line from the hub to the bus: a tunnel to a KNX interface over UDP or
//! TCP, or routing in the group of the routers.
//!
//! A [`Line`] opens the connection, keeps it, and opens it again after a pause
//! when it is gone. It has no task of its own: whoever has it calls
//! [`Line::next`] again and again, and gets everything that happens in its
//! order.
//!
//! ```no_run
//! use cave_home_knx::line::{Line, LineConfig, LineEvent, Way};
//! use cave_home_knx::{GroupAddress, GroupTelegram};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let mut line = Line::new(LineConfig::new(Way::tunnel("192.0.2.20")));
//! loop {
//!     match line.next().await {
//!         LineEvent::Up { address } => {
//!             let lamp = GroupAddress::parse("1/0/9")?;
//!             line.send(1, GroupTelegram::write_small(address, lamp, 1)?);
//!         }
//!         LineEvent::Sent(1) => break,
//!         other => println!("{other:?}"),
//!     }
//! }
//! line.close().await;
//! # Ok(())
//! # }
//! ```
//!
//! One telegram is on its way to the bus at a time: the next one goes when the
//! interface has said that the one before was sent, so a tunnel is never
//! faster than the bus. In routing, telegrams keep the distance the
//! specification asks for and pause when a router wants it.
//!
//! KNX IP Secure is not here yet. An interface that wants a key is
//! [`Trouble::Secured`], and secured telegrams in routing are
//! [`LineEvent::Secured`].

mod find;
mod routing;
mod socket;
#[cfg(test)]
mod tests;
mod tunnel;

pub use find::{Found, describe, search};

use crate::cemi::{Cemi, Heard, Message};
use crate::knxip::{Description, Family, KNXIP_GROUP, KNXIP_PORT, Status};
use crate::{GroupAddress, GroupTelegram, IndividualAddress};
use socket::Link;
use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::net::Ipv4Addr;
use std::pin::Pin;
use std::time::Duration;
use tokio::time::{Instant, sleep_until};
use tunnel::News;

/// How the hub reaches the bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Way {
    /// A tunnel to an interface, over UDP. Every interface has that.
    Udp {
        /// Its name or address in the network.
        host: String,
        port: u16,
        /// The hub is behind something that changes addresses, a container
        /// for instance: the interface is to answer where the question came
        /// from.
        route_back: bool,
    },
    /// The same over TCP, which newer interfaces have.
    Tcp { host: String, port: u16 },
    /// Routing: everybody in `group` hears everything.
    Routing {
        group: Ipv4Addr,
        port: u16,
        /// Which network card, by the address of the hub in that network.
        /// `None` leaves it to the system.
        local: Option<Ipv4Addr>,
        /// The address of the hub on the bus, which nobody else may have.
        address: IndividualAddress,
    },
}

impl Way {
    /// A tunnel over UDP to the interface `host`, as most houses have it.
    pub fn tunnel(host: impl Into<String>) -> Self {
        Self::Udp {
            host: host.into(),
            port: KNXIP_PORT,
            route_back: false,
        }
    }

    /// Routing as the specification sets it up, with the hub as 0.0.240, the
    /// address Home Assistant takes.
    #[must_use]
    pub const fn routing() -> Self {
        Self::Routing {
            group: KNXIP_GROUP,
            port: KNXIP_PORT,
            local: None,
            address: IndividualAddress::from_raw(240),
        }
    }
}

/// Where it goes, in words for the log.
impl fmt::Display for Way {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Udp { host, .. } | Self::Tcp { host, .. } => {
                write!(f, "the KNX interface at {host}")
            }
            Self::Routing { group, .. } => write!(f, "the KNX routers at {group}"),
        }
    }
}

/// How long things may take. The values are those of the specification, or of
/// xknx where it has none; tests take shorter ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times {
    /// For the answer to a request.
    pub answer: Duration,
    /// Until a telegram has arrived at the interface.
    pub ack: Duration,
    /// From there until it was on the bus.
    pub confirmation: Duration,
    /// Between two questions whether the tunnel is there.
    pub heartbeat: Duration,
    /// For the answer to a goodbye.
    pub goodbye: Duration,
    /// For what an interface says about itself.
    pub description: Duration,
    /// The first pause before the connection is tried again. Each further one
    /// is twice as long.
    pub first_pause: Duration,
    pub longest_pause: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            answer: Duration::from_secs(10),
            ack: Duration::from_secs(1),
            confirmation: Duration::from_secs(3),
            heartbeat: Duration::from_secs(30),
            goodbye: Duration::from_secs(1),
            description: Duration::from_secs(2),
            first_pause: Duration::from_secs(1),
            longest_pause: Duration::from_secs(60),
        }
    }
}

/// The settings of a [`Line`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineConfig {
    pub way: Way,
    pub times: Times,
}

impl LineConfig {
    #[must_use]
    pub fn new(way: Way) -> Self {
        Self {
            way,
            times: Times::default(),
        }
    }
}

/// Why there is no connection. The sentences are for the person at the hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// Nobody in the network has this name.
    NoSuchName,
    NoAnswer,
    /// All connections of the interface are taken.
    Full,
    /// The interface wants a key (KNX IP Secure).
    Secured,
    Refused(Status),
    /// The interface has ended the connection, or forgotten it.
    Ended,
    /// It does not answer any more.
    Lost,
    /// It is there, and the cable of the bus is not.
    BusGone,
    /// It has left out telegrams.
    OutOfStep,
    /// The network of the hub does not work, for this reason.
    Network(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchName => f.write_str("nobody in your network has this name"),
            Self::NoAnswer => {
                f.write_str("it does not answer; check that it has power and that its address is right")
            }
            Self::Full => f.write_str(
                "all its connections are in use; end another program that uses it, or have one more \
                 connection set up in it",
            ),
            Self::Secured => f.write_str(
                "it only talks to those who have a key (KNX Secure), which cave-home cannot do yet; \
                 have a connection without a key set up in it",
            ),
            Self::Refused(status) => {
                write!(f, "it does not want this connection ({status:?})")
            }
            Self::Ended => f.write_str("it has ended the connection"),
            Self::Lost => f.write_str("it does not answer any more"),
            Self::BusGone => {
                f.write_str("it has lost the KNX cable of the house; check the cable and its power supply")
            }
            Self::OutOfStep => f.write_str("messages from it got lost on the way"),
            Self::Network(reason) => write!(f, "the network of the hub does not work ({reason})"),
        }
    }
}

/// Why a telegram was not on the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotSent {
    /// There is no connection, or it ended before the telegram was through.
    NoConnection,
    /// The interface has it and does not say what became of it.
    NotConfirmed,
    /// It was sent, and nothing in the house has taken it.
    NobodyTookIt,
    /// The value in it is longer than a telegram can be.
    TooLong,
}

impl fmt::Display for NotSent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoConnection => "there is no connection to KNX at the moment",
            Self::NotConfirmed => "the KNX interface does not say whether it has passed it on",
            Self::NobodyTookIt => "nothing on the KNX cable has taken the command",
            Self::TooLong => "the value is too long for KNX",
        })
    }
}

/// What happens on a [`Line`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineEvent {
    /// The connection is there. The hub has this address on the bus.
    Up {
        address: IndividualAddress,
    },
    /// The connection is gone, or could not be made. It is tried again.
    Down(Trouble),
    /// Somebody on the bus has said this.
    Telegram(GroupTelegram),
    /// The telegram with this ticket ([`Line::send`]) was on the bus.
    Sent(u64),
    NotSent(u64, NotSent),
    /// This telegram was on the bus after all, some time after it was
    /// [not confirmed](NotSent::NotConfirmed). It is the last one of these.
    Late(u64),
    /// Somebody has spoken and wants a key for it: to this group, or to
    /// nobody knows whom.
    Secured(Option<GroupAddress>),
    /// A router was too slow and has lost so many telegrams.
    RouterLost(u16),
}

type Step<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// See the [module](self).
pub struct Line {
    config: LineConfig,
    state: State,
    /// How often in a row it did not work.
    failures: u32,
    events: VecDeque<LineEvent>,
}

enum State {
    /// Nothing before this moment.
    Pause(Instant),
    /// The socket is made. What is awaited is kept, so that nothing begins
    /// anew when somebody stops waiting for [`Line::next`].
    Opening(Step<Result<Link, Trouble>>),
    Open {
        link: Box<Link>,
        /// Since when it can be used.
        since: Option<Instant>,
    },
    /// It did not work for this reason. The interface is asked whether it
    /// wants a key.
    Asking(Trouble, Step<Option<Description>>),
    Closed,
}

impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Line")
            .field("config", &self.config)
            .field("is_up", &self.is_up())
            .finish_non_exhaustive()
    }
}

impl Line {
    /// It connects as soon as somebody waits for [`next`](Self::next).
    #[must_use]
    pub fn new(config: LineConfig) -> Self {
        Self {
            state: State::Pause(Instant::now()),
            config,
            failures: 0,
            events: VecDeque::new(),
        }
    }

    /// Whether telegrams can go.
    #[must_use]
    pub const fn is_up(&self) -> bool {
        matches!(self.state, State::Open { since: Some(_), .. })
    }

    /// Have `telegram` on the bus. What became of it is
    /// [`LineEvent::Sent`] or [`LineEvent::NotSent`] with the same `ticket`;
    /// without a connection it is the second one at once. No telegram waits
    /// for a connection: what somebody wanted long ago is nobody's wish any
    /// more.
    pub fn send(&mut self, ticket: u64, telegram: GroupTelegram) {
        match &mut self.state {
            // One that is not open yet says so itself.
            State::Open { link, .. } => link.send(ticket, telegram),
            _ => self
                .events
                .push_back(LineEvent::NotSent(ticket, NotSent::NoConnection)),
        }
    }

    /// The next thing that happens. Nothing gets lost when this is dropped
    /// before it is done. After [`close`](Self::close) nothing happens.
    pub async fn next(&mut self) -> LineEvent {
        loop {
            if let Some(event) = self.events.pop_front() {
                return event;
            }
            // Nothing is awaited between the end of a step and what follows
            // from it.
            match &mut self.state {
                State::Pause(until) => {
                    sleep_until(*until).await;
                    self.state = State::Opening(Box::pin(Link::open(self.config.clone())));
                }
                State::Opening(opening) => match opening.await {
                    Ok(link) => {
                        let link = Box::new(link);
                        self.state = State::Open { link, since: None };
                        self.take_news();
                    }
                    Err(trouble) => self.failed(trouble),
                },
                State::Open { link, .. } => {
                    link.step().await;
                    self.take_news();
                }
                State::Asking(trouble, asking) => {
                    let description = asking.await;
                    let wants_key = description
                        .is_some_and(|interface| interface.wants_key_for(Family::Tunnelling));
                    let trouble = if wants_key {
                        Trouble::Secured
                    } else {
                        trouble.clone()
                    };
                    self.rest(trouble);
                }
                State::Closed => std::future::pending().await,
            }
        }
    }

    /// Everything the link has to tell.
    fn take_news(&mut self) {
        loop {
            let State::Open { link, since } = &mut self.state else {
                return;
            };
            let Some(news) = link.news() else {
                return;
            };
            match news {
                News::Open(address) => {
                    *since = Some(Instant::now());
                    self.events.push_back(LineEvent::Up { address });
                }
                News::Heard(cemi) => match Cemi::decode(&cemi) {
                    Ok(Heard::Group(cemi)) if cemi.message == Message::Indication => {
                        self.events.push_back(LineEvent::Telegram(cemi.telegram));
                    }
                    Ok(Heard::Secured(group)) => {
                        self.events.push_back(LineEvent::Secured(Some(group)));
                    }
                    Ok(_) => {}
                    Err(error) => tracing::debug!(target: super::LOG, "{error}"),
                },
                News::Sent(ticket) => self.events.push_back(LineEvent::Sent(ticket)),
                News::NotSent(ticket, why) => {
                    self.events.push_back(LineEvent::NotSent(ticket, why));
                }
                News::Late(ticket) => self.events.push_back(LineEvent::Late(ticket)),
                News::RouterLost(count) => {
                    self.events.push_back(LineEvent::RouterLost(count));
                }
                News::Secured => self.events.push_back(LineEvent::Secured(None)),
                News::Closed(trouble) => self.failed(trouble),
                News::Over => self.state = State::Closed,
            }
        }
    }

    /// There is no connection because of `trouble`.
    fn failed(&mut self, trouble: Trouble) {
        if let State::Open { link, .. } = &mut self.state {
            link.say_the_rest();
        }
        let was_open = match &self.state {
            State::Open {
                since: Some(since), ..
            } => {
                // One that lasted was a good one.
                if since.elapsed() >= self.config.times.heartbeat {
                    self.failures = 0;
                }
                true
            }
            _ => false,
        };
        let may_want_a_key = matches!(trouble, Trouble::NoAnswer | Trouble::Refused(_));
        let interface = match &self.config.way {
            Way::Udp { host, port, .. } | Way::Tcp { host, port } => Some((host.clone(), *port)),
            Way::Routing { .. } => None,
        };
        match interface.filter(|_| may_want_a_key && !was_open) {
            Some((host, port)) => {
                let patience = self.config.times.description;
                let asking = async move {
                    let interface = socket::resolve(&host, port).await.ok()?;
                    describe(interface, patience).await.ok()?
                };
                self.state = State::Asking(trouble, Box::pin(asking));
            }
            None => self.rest(trouble),
        }
    }

    /// Say what is wrong, and try it again after a pause.
    fn rest(&mut self, trouble: Trouble) {
        let Times {
            first_pause,
            longest_pause,
            ..
        } = self.config.times;
        let pause = 2_u32
            .checked_pow(self.failures)
            .and_then(|times| first_pause.checked_mul(times))
            .map_or(longest_pause, |pause| pause.min(longest_pause));
        self.failures = self.failures.saturating_add(1);
        self.state = State::Pause(Instant::now() + pause);
        self.events.push_back(LineEvent::Down(trouble));
    }

    /// End the connection, so that somebody else can have it. That takes no
    /// longer than [`Times::goodbye`].
    pub async fn close(&mut self) {
        if let State::Open { link, .. } = &mut self.state {
            // The link knows itself how long it waits for the answer.
            link.close();
            'open: loop {
                while let Some(news) = link.news() {
                    if matches!(news, News::Over | News::Closed(_)) {
                        break 'open;
                    }
                }
                link.step().await;
            }
        }
        self.state = State::Closed;
        self.events.clear();
    }
}
