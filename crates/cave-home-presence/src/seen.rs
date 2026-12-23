// SPDX-License-Identifier: Apache-2.0
//! What somebody reports about a phone or a person, and what is left of it
//! after a while.

use std::fmt;
use std::time::Duration;
use time::OffsetDateTime;

/// How a phone was seen.
#[derive(Clone, Copy, PartialEq)]
pub enum Seen {
    /// It is in the network of the home at this moment.
    ///
    /// This is said again and again for as long as it is there, more often
    /// than [`Phone::consider_home`](crate::Phone::consider_home): when nobody
    /// says it any more, the phone is gone after that time.
    OnNetwork,
    /// Somebody has looked, and it is not in the network. It may only sleep:
    /// it is gone when it was not seen for
    /// [`consider_home`](crate::Phone::consider_home), not before.
    ///
    /// Who hears of a phone only when it comes and goes says
    /// [`OnNetwork`](Self::OnNetwork) again and again in between.
    OffNetwork,
    /// Its app says that it is here, in degrees, give or take `accuracy`
    /// metres. This counts until the next report.
    At {
        latitude: f64,
        longitude: f64,
        accuracy: f64,
    },
}

/// Without the position: what is written with `{:?}` ends in a log.
impl fmt::Debug for Seen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OnNetwork => "OnNetwork",
            Self::OffNetwork => "OffNetwork",
            Self::At { .. } => "At { .. }",
        })
    }
}

/// Where a phone has said it is.
#[derive(Clone, Copy, PartialEq)]
pub struct Position {
    /// Latitude and longitude.
    pub point: (f64, f64),
    pub accuracy: f64,
}

/// The last reports about one phone, or about a person without one.
///
/// The network and a position are kept beside each other: a phone that is in
/// the network is at home, wherever its app believes to be.
pub struct Sightings {
    consider_home: Duration,
    network: Option<Network>,
    position: Option<Position>,
}

struct Network {
    /// Whether it was in there, or nobody has seen it since the start.
    was_there: bool,
    /// Since when it has not been seen, by how long the clock has been
    /// running: that somebody sets the clock sends nobody away.
    since: Duration,
}

/// What the reports come to at a moment.
#[derive(Clone, Copy, PartialEq)]
pub enum Now {
    /// Nobody has said enough.
    Unknown,
    OnNetwork,
    /// It is not in the network, and nothing else is known.
    Gone,
    At(Position),
}

impl Sightings {
    pub const fn new(consider_home: Duration) -> Self {
        Self {
            consider_home,
            network: None,
            position: None,
        }
    }

    pub const fn forget(&mut self) {
        *self = Self::new(self.consider_home);
    }

    /// `now` is how long the clock has been running.
    pub fn note(&mut self, seen: Seen, now: Duration) {
        match seen {
            Seen::OnNetwork => {
                self.network = Some(Network {
                    was_there: true,
                    since: now,
                });
            }
            // The time runs since it was seen last. For one that was never
            // seen it begins with the first word about it.
            Seen::OffNetwork => {
                self.network.get_or_insert(Network {
                    was_there: false,
                    since: now,
                });
            }
            Seen::At {
                latitude,
                longitude,
                accuracy,
            } => {
                self.position = Some(Position {
                    point: (latitude, longitude),
                    accuracy,
                });
            }
        }
    }

    /// How long it is until the phone counts as gone, if nobody sees it.
    pub fn left(&self, now: Duration) -> Option<Duration> {
        let gone = self.network.as_ref()?.since + self.consider_home;
        gone.checked_sub(now).filter(|left| !left.is_zero())
    }

    pub fn at(&self, now: Duration) -> Now {
        let may_sleep = self.left(now).is_some();
        match (&self.network, self.position) {
            (Some(network), _) if network.was_there && may_sleep => Now::OnNetwork,
            (_, Some(position)) => Now::At(position),
            (Some(_), None) if !may_sleep => Now::Gone,
            _ => Now::Unknown,
        }
    }
}

/// When something was heard of a device last, to compare it with others.
pub type Heard = OffsetDateTime;
