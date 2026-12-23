// SPDX-License-Identifier: Apache-2.0
//! Time zones: how far the clocks of a place are from UTC.
//!
//! Only this file knows `jiff`, which reads the time zone files of the
//! computer. They are kept up to date with the rest of the system, and that
//! is worth something: governments change their minds about summer time. For
//! a computer without these files, or without this one, `jiff` has a copy.

use jiff::Timestamp;
use jiff::tz::{TimeZone, TimeZoneDatabase};
use thiserror::Error;
use time::{OffsetDateTime, UtcOffset};

/// There is no time zone with this name.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("there is no time zone `{0}`; a name looks like `Europe/Istanbul`")]
pub struct UnknownZone(pub String);

#[derive(Debug, Clone)]
pub(super) struct Zone(TimeZone);

impl Zone {
    /// That of this computer: what `TZ` says, or `/etc/localtime`.
    pub fn system() -> Self {
        Self(TimeZone::try_system().unwrap_or(TimeZone::UTC))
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

    /// When the clocks of this place are turned next, behind `moment`: from
    /// this second on they show another time than they would have.
    pub fn next_turn(&self, moment: OffsetDateTime) -> Option<OffsetDateTime> {
        let moment = Timestamp::from_second(moment.unix_timestamp()).ok()?;
        let turn = self.0.following(moment).next()?;
        OffsetDateTime::from_unix_timestamp(turn.timestamp().as_second()).ok()
    }
}
