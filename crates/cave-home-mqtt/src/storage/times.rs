// SPDX-License-Identifier: Apache-2.0
//! When what has changed is written.

use crate::broker::kept::Pressing;
use std::time::{Duration, Instant};

/// How long changes are collected before they are written together. A time so
/// long that no clock gets there, [`Duration::MAX`] for example, is never.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveTimes {
    /// How long after the first change that is [`Pressing::Soon`] it is written:
    /// one second. What belongs together, the messages with which a device
    /// introduces itself, comes within that.
    pub soon: Duration,
    /// How far apart two of these are at least: a minute. A device that is away
    /// and is sent something every second costs one write in a minute and not
    /// sixty. It is also the longest time for which such a change is not on
    /// disk, if it is longer than `soon`, and how long after an error the disk is
    /// tried again for the first time.
    pub apart: Duration,
    /// How long after the first change that is [`Pressing::Later`] it is written
    /// if nothing has been before: five minutes. The sensors of a home alone
    /// cause 288 writes in a day.
    pub later: Duration,
}

impl SaveTimes {
    /// The times of a server that has not been given others.
    pub const DEFAULT: Self = Self {
        soon: Duration::from_secs(1),
        apart: Duration::from_secs(60),
        later: Duration::from_secs(300),
    };
}

impl Default for SaveTimes {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// After an error the disk is tried again when [`SaveTimes::apart`] has passed,
/// and after twice as long each time it fails once more, up to this many times
/// as long: an hour. Everything is written at an attempt, and a card that is full
/// or worn out is not to be written all the time.
const LONGEST_PAUSE: u32 = 60;

/// Knows when to save next. It has no clock: whoever uses it says what time it
/// is.
#[derive(Clone, Copy, Debug)]
pub struct Schedule {
    times: SaveTimes,
    /// The first change of each kind that has not been written.
    soon: Option<Instant>,
    later: Option<Instant>,
    /// When something was written last because it was [`Pressing::Soon`].
    last: Option<Instant>,
    /// The disk has failed: when to try again, `None` for never, and the pause
    /// after the next failure.
    failed: Option<(Option<Instant>, Duration)>,
}

impl Schedule {
    #[must_use]
    pub const fn new(times: SaveTimes) -> Self {
        Self {
            times,
            soon: None,
            later: None,
            last: None,
            failed: None,
        }
    }

    /// Something has changed at `now`.
    pub fn changed(&mut self, pressing: Pressing, now: Instant) {
        let since = match pressing {
            Pressing::Soon => &mut self.soon,
            Pressing::Later => &mut self.later,
        };
        since.get_or_insert(now);
    }

    /// When to save, `None` when there is nothing to be saved.
    #[must_use]
    pub fn due(&self) -> Option<Instant> {
        let soon = self.soon.and_then(|since| {
            let earliest = since.checked_add(self.times.soon)?;
            match self.last {
                Some(last) => Some(earliest.max(last.checked_add(self.times.apart)?)),
                None => Some(earliest),
            }
        });
        let later = self
            .later
            .and_then(|since| since.checked_add(self.times.later));
        let due = soon.into_iter().chain(later).min()?;
        match self.failed {
            Some((again, _)) => Some(due.max(again?)),
            None => Some(due),
        }
    }

    /// Saving begins at `now`. What changes from here on is for the next time.
    pub const fn begins(&mut self, now: Instant) {
        if self.soon.take().is_some() {
            self.last = Some(now);
        }
        self.later = None;
    }

    /// Saving has ended at `now`, or the disk has failed. Returns whether that is
    /// news: it has failed for the first time, or works again.
    pub fn ended(&mut self, has_failed: bool, now: Instant) -> bool {
        let before = self.failed.take();
        if has_failed {
            let first = self.times.apart;
            let pause = before.map_or(first, |(_, pause)| pause);
            let longest = first.saturating_mul(LONGEST_PAUSE);
            let next = pause.saturating_mul(2).min(longest);
            self.failed = Some((now.checked_add(pause), next));
            self.soon.get_or_insert(now);
        }
        before.is_some() != has_failed
    }
}
