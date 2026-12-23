// SPDX-License-Identifier: Apache-2.0
//! What somebody reports about a phone or a person, and what is left of it
//! after a while.

use std::fmt;
use std::time::Duration;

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
    /// When it was reported.
    pub heard: Heard,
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
    /// When it came in, or when the first word about it was heard.
    came: Duration,
    /// Since when it has not been seen, by how long the clock has been
    /// running: that somebody sets the clock sends nobody away.
    since: Duration,
    /// When it counts as gone, if nobody sees it until then. Settings that change
    /// later bring nobody back.
    gone: Duration,
}

/// What the reports come to at a moment.
#[derive(Clone, Copy, PartialEq)]
pub enum Now {
    /// Nobody has said enough.
    Unknown,
    /// Since that time.
    OnNetwork(Heard),
    /// It is not in the network since that time, and nothing else is known.
    Gone(Heard),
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
                let stays = self.is_in_the_network(now);
                let came = self.network.as_ref().filter(|_| stays);
                self.network = Some(Network {
                    was_there: true,
                    came: came.map_or(now, |network| network.came),
                    since: now,
                    gone: now.saturating_add(self.consider_home),
                });
            }
            // The time runs since it was seen last. For one that was never
            // seen it begins with the first word about it.
            Seen::OffNetwork => {
                let gone = now.saturating_add(self.consider_home);
                self.network.get_or_insert(Network {
                    was_there: false,
                    came: now,
                    since: now,
                    gone,
                });
            }
            Seen::At {
                latitude,
                longitude,
                accuracy,
            } => {
                self.position = Some(Position {
                    heard: heard(now),
                    point: (latitude, longitude),
                    accuracy,
                });
            }
        }
    }

    /// How long it is until the phone counts as gone, if nobody sees it.
    pub fn left(&self, now: Duration) -> Option<Duration> {
        let left = self.network.as_ref()?.gone.checked_sub(now);
        left.filter(|left| !left.is_zero())
    }

    fn is_in_the_network(&self, now: Duration) -> bool {
        let was_there = self.network.as_ref().is_some_and(|one| one.was_there);
        was_there && self.left(now).is_some()
    }

    /// Have it sleep for this long since it was seen last. If it counts as gone
    /// `now`, that is for the next time it is seen.
    pub fn may_sleep_for(&mut self, consider_home: Duration, now: Duration) {
        self.consider_home = consider_home;
        let is_gone = self.left(now).is_none();
        if let Some(network) = self.network.as_mut().filter(|_| !is_gone) {
            network.gone = network.since.saturating_add(consider_home);
        }
    }

    pub fn at(&self, now: Duration) -> Now {
        match (&self.network, self.position) {
            (Some(network), _) if self.is_in_the_network(now) => {
                Now::OnNetwork(heard(network.came))
            }
            // It may be older than what others have said since. Its time is that
            // of the report, not that of the moment in which it counts again.
            (_, Some(position)) => Now::At(position),
            (Some(network), None) if self.left(now).is_none() => Now::Gone(heard(network.gone)),
            _ => Now::Unknown,
        }
    }
}

/// When something was heard of a device last, to compare it with others: by how
/// long the clock of the home had been running, which nobody can set. Before the
/// clock began it is negative.
pub type Heard = time::Duration;

pub fn heard(running: Duration) -> Heard {
    running.try_into().unwrap_or(Heard::MAX)
}
