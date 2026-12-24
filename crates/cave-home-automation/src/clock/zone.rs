// SPDX-License-Identifier: Apache-2.0
//! Time zones: how far the clocks of a place are from UTC.
//!
//! Only this file knows `jiff`, which reads the time zone files of the
//! computer. They are kept up to date with the rest of the system, and that
//! is worth something: governments change their minds about summer time. For
//! a computer without these files, or without this one, `jiff` has a copy.

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::{AmbiguousOffset, TimeZone, TimeZoneDatabase, reset_system_time_zone_cache};
use std::sync::OnceLock;
use thiserror::Error;
use time::{OffsetDateTime, PrimitiveDateTime, UtcOffset};

/// There is no time zone with this name.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("there is no time zone `{0}`; a name looks like `Europe/Istanbul`")]
pub struct UnknownZone(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Zone(TimeZone);

impl Zone {
    /// That of this computer as it is now: what `TZ` says, or
    /// `/etc/localtime`. `None` if neither says it.
    pub fn system() -> Option<Self> {
        // `jiff` keeps for some minutes what it has read.
        reset_system_time_zone_cache();
        TimeZone::try_system().ok().map(Self)
    }

    pub const fn utc() -> Self {
        Self(TimeZone::UTC)
    }

    pub fn named(name: &str) -> Result<Self, UnknownZone> {
        TimeZone::get(name)
            .or_else(|_| TimeZoneDatabase::bundled().get(name))
            .map(Self)
            .map_err(|_| UnknownZone(name.to_owned()))
    }

    pub fn name(&self) -> Option<&str> {
        self.0.iana_name()
    }

    /// `moment` on the clocks of this place.
    pub fn show(&self, moment: OffsetDateTime) -> OffsetDateTime {
        let offset = Timestamp::from_second(moment.unix_timestamp())
            .ok()
            .map(|moment| self.0.to_offset(moment).seconds())
            .and_then(|seconds| UtcOffset::from_whole_seconds(seconds).ok());
        // Nobody lives where one of these fails: the year 9999.
        offset
            .and_then(|offset| moment.checked_to_offset(offset))
            .unwrap_or(moment)
    }

    /// The short name of the time there at `moment`: `CET`, or `+03`.
    pub fn name_at(&self, moment: OffsetDateTime) -> String {
        Timestamp::from_second(moment.unix_timestamp())
            .map(|moment| self.0.to_offset_info(moment).abbreviation().to_owned())
            .unwrap_or_default()
    }

    /// How far the clocks of this place are from UTC when they show `wall`. A
    /// time they show twice is the first of the two, and one they leave out
    /// counts as if they had not been turned yet, both as in Python.
    pub fn offset_at(&self, wall: PrimitiveDateTime) -> UtcOffset {
        let civil = |number: u8| i8::try_from(number).unwrap_or(0);
        let shown = DateTime::new(
            i16::try_from(wall.year()).unwrap_or(i16::MAX),
            civil(wall.month().into()),
            civil(wall.day()),
            civil(wall.hour()),
            civil(wall.minute()),
            civil(wall.second()),
            0,
        );
        let offset = shown.map(
            |shown| match self.0.to_ambiguous_timestamp(shown).offset() {
                AmbiguousOffset::Unambiguous { offset } => offset,
                AmbiguousOffset::Gap { before, .. } | AmbiguousOffset::Fold { before, .. } => {
                    before
                }
            },
        );
        offset
            .ok()
            .and_then(|offset| UtcOffset::from_whole_seconds(offset.seconds()).ok())
            .unwrap_or(UtcOffset::UTC)
    }

    /// When the clocks of this place are turned next, behind `moment`: from
    /// this second on they show another time than they would have.
    pub fn next_turn(&self, moment: OffsetDateTime) -> Option<OffsetDateTime> {
        let moment = Timestamp::from_second(moment.unix_timestamp()).ok()?;
        let turn = self.0.following(moment).next()?;
        OffsetDateTime::from_unix_timestamp(turn.timestamp().as_second()).ok()
    }
}

/// The time zones that a clock has gone by, the latest one last. A clock gets
/// another one a few times in its life at most, and none is taken away, so that
/// whoever has asked for the name of one can go on reading it.
#[derive(Debug)]
pub(super) struct Zones {
    zone: Zone,
    next: OnceLock<Box<Self>>,
}

impl Zones {
    pub const fn new(zone: Zone) -> Self {
        Self {
            zone,
            next: OnceLock::new(),
        }
    }

    pub fn latest(&self) -> &Zone {
        &self.last().zone
    }

    /// Go by `zone` from now on. Of two that come at the same moment one counts.
    pub fn add(&self, zone: Zone) {
        let _ = self.last().next.set(Box::new(Self::new(zone)));
    }

    fn last(&self) -> &Self {
        let mut last = self;
        while let Some(next) = last.next.get() {
            last = next;
        }
        last
    }
}
