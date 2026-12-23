// SPDX-License-Identifier: Apache-2.0
//! A place on disk for what the broker keeps, so that it is there again after a
//! restart.
//!
//! The broker core has no files. It says what has changed
//! ([`broker::kept`](crate::broker::kept)); this module writes it down and
//! reads it back. [`Storage`] knows how, a [`Disk`] knows where: [`Folder`] is
//! one with real files. The listeners use both by themselves
//! (`runtime::Server::with_storage`).
//!
//! # What holds when the power fails
//!
//! The file is good at any moment. It has the state before a change or the one
//! after it, and what a power cut has left behind the last whole change is cut
//! off at the next start ([`Found::CutOff`]). A file that is damaged in the middle
//! is not from a power cut: it stays under another name ([`Found::Damaged`]).
//!
//! # What can be lost
//!
//! An acknowledgement does not wait for the disk. A home has devices that say
//! something every second, some of them at `QoS` 1, and a memory card that is
//! written every second does not last. So changes are collected and written
//! together ([`SaveTimes`]). When the power fails, or the program is killed,
//! what has been collected since the last time is lost, acknowledged or not:
//!
//! | what | how long it is collected |
//! |---|---|
//! | what is said once: the first retained message of a topic, and that it is removed; subscriptions; sessions that begin or end; messages for a client that is away | one second; when there was such a change in the minute before, up to a minute |
//! | what is soon replaced: the next retained message of a topic; messages under way to a client that is there, and their acknowledgements; who is connected; Wills | up to five minutes, and with everything that is written before that |
//!
//! Nothing is lost when the server is stopped.
//!
//! After a power cut the broker can therefore be behind its clients. What that
//! means for the exchanges at `QoS` 1 and 2 is in the documentation of
//! [`Broker::restore`](crate::broker::Broker::restore).
//!
//! # The disk is slow, full or broken
//!
//! Nobody but the storage waits for it. After an error everything is written
//! anew at the next attempt, one minute later at first, then two, and an hour at
//! last ([`Schedule`]).
//!
//! Where there is no room for a new file next to the old one, the old one goes on
//! as long as there is room for what has changed.

mod folder;
mod journal;
mod record;
mod times;

pub use folder::Folder;
pub use times::{SaveTimes, Schedule};

use crate::broker::kept::{Changes, Clock, Kept};
use journal::Journal;
use std::io::{self, Read};
use std::time::Duration;
use thiserror::Error;

/// Where the file is. A disk has one file, and while that is replaced a second
/// one.
///
/// When a call returns, what it was given is on disk and outlasts a power cut,
/// except for [`Self::add`].
pub trait Disk: Send {
    /// Have the file for oneself, until [`Self::release`] or the end of the
    /// program. This comes before anything else. It is no error if the disk
    /// cannot tell: a home whose disk is broken goes on.
    ///
    /// # Errors
    /// [`InUse`] when another program has it.
    fn claim(&mut self) -> Result<(), InUse> {
        Ok(())
    }

    /// Let others have the file.
    fn release(&mut self) {}

    /// What to call the file in a message to a person.
    fn name(&self) -> String;

    /// What to call the place the file is in.
    fn folder(&self) -> String {
        self.name()
    }

    /// How many bytes more the disk takes, as far as it can tell. A new file is
    /// begun in time then, and not where it does not fit.
    fn room(&self) -> Option<u64> {
        None
    }

    /// The file from its beginning, `None` when there is none.
    ///
    /// # Errors
    /// Whatever keeps the file from being read.
    fn read(&mut self) -> io::Result<Option<Box<dyn Read + '_>>>;

    /// Write `bytes` behind what is in the file.
    ///
    /// # Errors
    /// Whatever keeps `bytes` from being on disk. Some of them may be.
    fn append(&mut self, bytes: &[u8]) -> io::Result<()>;

    /// Begin a new file, which is empty. The other one stays as it is. If there
    /// is a new one that has been begun before, it goes.
    ///
    /// # Errors
    /// Whatever keeps the file from being made.
    fn begin(&mut self) -> io::Result<()>;

    /// Write `bytes` behind what is in the new file.
    ///
    /// # Errors
    /// Whatever keeps `bytes` from being written.
    fn add(&mut self, bytes: &[u8]) -> io::Result<()>;

    /// Put the new file, once all of it is on disk, in the place of the other
    /// one. At any moment there is one of the two.
    ///
    /// # Errors
    /// Whatever keeps that from being done. When there is no room
    /// ([`StorageFull`](io::ErrorKind::StorageFull),
    /// [`QuotaExceeded`](io::ErrorKind::QuotaExceeded)), the old one is still in
    /// its place.
    fn replace(&mut self) -> io::Result<()>;

    /// Put the file out of the way without changing it, and return what it is
    /// called now.
    ///
    /// # Errors
    /// Whatever keeps that from being done.
    fn set_aside(&mut self) -> io::Result<String>;

    /// Have the file under a second name as well, under which it stays when
    /// [`Self::replace`] puts another one in its place. Return that name.
    ///
    /// # Errors
    /// Whatever keeps that from being done.
    fn keep(&mut self) -> io::Result<String> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Another program has the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InUse {
    /// The number of its process, if that is known.
    pub by: Option<u32>,
}

/// What there was when a [`Storage`] was opened.
#[derive(Debug)]
pub enum Found {
    /// There was no file.
    Nothing,
    /// The file is whole.
    Whole,
    /// The end of the file was damaged or not whole, and does not count: that is
    /// what a power cut leaves.
    CutOff,
    /// The file is damaged somewhere else. What stands in front of that is there;
    /// what stands behind it is not.
    Damaged {
        /// Under which name the file stays, if it could be kept. It is replaced
        /// when there is something new.
        kept_as: Option<String>,
    },
    /// Nothing could be read, and the storage begins with nothing.
    Unreadable {
        error: io::Error,
        /// What the file is called now, if it could be put out of the way. It
        /// is replaced otherwise when there is something new.
        kept_as: Option<String>,
    },
}

/// Why a [`Storage`] cannot be used. The message is for whoever looks after the
/// home.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum StorageError {
    /// A later version of this program has written the file. It has not been
    /// touched.
    #[error(
        "{file} was written by a newer version of cave-home, and this version cannot read it. \
         The file has not been changed. Install the newer version again, or move the file to \
         another folder to start without what your devices have said before."
    )]
    Newer { file: String, version: u16 },
    /// Another program keeps its messages there. Two of them would each undo
    /// what the other one writes.
    #[error(
        "{folder} is in use by another cave-home that is running{} — stop that one first, or \
         give this one another folder",
        process(*.by)
    )]
    InUse {
        folder: String,
        /// The number of its process, if that is known.
        by: Option<u32>,
    },
}

fn process(number: Option<u32>) -> String {
    number.map_or_else(String::new, |number| format!(" (process {number})"))
}

/// So far the calendar and the clock that only goes forward may drift apart
/// between two saves, in milliseconds. More than that, and the calendar has been
/// set.
const DRIFT: i128 = 10_000;

/// What the broker keeps, on a [`Disk`].
pub struct Storage {
    journal: Journal,
    /// A moment on both clocks: the last one at which something was saved.
    last: Option<Clock>,
    /// The broker has been stopped: only another stop writes anything.
    is_closed: bool,
}

impl Storage {
    /// Read what `disk` has. What was kept is for
    /// [`Broker::restore`](crate::broker::Broker::restore).
    ///
    /// # Errors
    /// [`StorageError::Newer`] when the file is from a later version, and
    /// [`StorageError::InUse`] when another program has it. There is no other
    /// one: with a file that cannot be read, nothing has been kept.
    pub fn open(disk: impl Disk + 'static) -> Result<(Self, Kept, Found), StorageError> {
        let (journal, kept, found) = Journal::open(Box::new(disk))?;
        let storage = Self {
            journal,
            last: None,
            is_closed: false,
        };
        Ok((storage, kept, found))
    }

    /// What the file is called.
    #[must_use]
    pub fn name(&self) -> String {
        self.journal.name()
    }

    /// Save what has changed. `clock` tells the time, and `take` asks the broker
    /// ([`Broker::take_changes`](crate::broker::Broker::take_changes)); it is
    /// called as often as there are changes left, so that the broker is not held
    /// up by the disk in between.
    ///
    /// With `stopped` this is the last time. Nothing happens afterwards to what
    /// the broker knows, and the next one can rely on that
    /// ([`Kept::stopped`]).
    ///
    /// Returns whether something has been written. Where nothing has changed,
    /// nothing is.
    ///
    /// # Errors
    /// The error of the disk. The file is still good and has what was saved
    /// before, and the next call saves everything there is.
    pub fn save(
        &mut self,
        stopped: bool,
        clock: impl Fn() -> Clock,
        take: impl FnMut(&Clock, bool) -> Changes,
    ) -> io::Result<bool> {
        if self.is_closed && !stopped {
            return Ok(false);
        }
        // After a stop somebody else may have the file already.
        let claimed = self.journal.claim();
        let result = claimed.and_then(|()| self.try_to_save(stopped, clock, take));
        if result.is_err() {
            self.is_lost();
        }
        if stopped {
            self.journal.release();
        }
        self.is_closed = stopped;
        result
    }

    /// Something has gone wrong half-way: everything is saved anew.
    pub(crate) fn is_lost(&mut self) {
        self.journal.is_lost();
    }

    fn try_to_save(
        &mut self,
        stopped: bool,
        clock: impl Fn() -> Clock,
        mut take: impl FnMut(&Clock, bool) -> Changes,
    ) -> io::Result<bool> {
        let now = clock();
        // The moments in the file are by the calendar as it was then.
        if self.last.is_some_and(|last| has_been_set(&last, &now)) {
            self.journal.begin_anew();
        }
        self.last = Some(now);
        let anew = self.journal.wants_all();
        if anew {
            self.journal.begin_anew();
        }
        match self.write(anew, stopped, &clock, &mut take) {
            // Everything there is, once more.
            Err(error) if self.journal.goes_on_with_the_old(&error) => {
                self.write(true, stopped, &clock, &mut take)
            }
            result => result,
        }
    }

    /// Write what has changed, or with `anew` everything there is, and the mark
    /// behind it.
    fn write(
        &mut self,
        mut anew: bool,
        stopped: bool,
        clock: &impl Fn() -> Clock,
        take: &mut impl FnMut(&Clock, bool) -> Changes,
    ) -> io::Result<bool> {
        loop {
            let now = clock();
            let changes = take(&now, anew);
            anew = false;
            self.journal.write(&changes.list)?;
            if changes.complete {
                return self.journal.commit(now.calendar, stopped);
            }
        }
    }
}

/// Whether somebody has set the calendar between `last` and `now`.
fn has_been_set(last: &Clock, now: &Clock) -> bool {
    let passed = now.now.saturating_duration_since(last.now);
    let by_calendar = i128::from(now.calendar) - i128::from(last.calendar);
    (by_calendar - milliseconds(passed)).abs() > DRIFT
}

fn milliseconds(time: Duration) -> i128 {
    i128::try_from(time.as_millis()).unwrap_or(i128::MAX)
}
