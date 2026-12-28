// SPDX-License-Identifier: Apache-2.0
//! The history of a home on its disk: a log, sorted segments, and what is
//! asked of them.
//!
//! [`History`] is written by the [recorder](crate::recorder) and read by
//! whoever shows the home. The design is that of the storage engine of
//! `InfluxDB` 2.x (a write-ahead log, sorted and compressed segments that are
//! put together to larger ones, files for a stretch of time that are removed
//! as a whole), written anew for one home and one small computer: ADR-023
//! with its amendment.
//!
//! # What it promises
//!
//! - What was [saved](History::save) is there after a power cut, at whatever
//!   moment it comes. The recorder saves every second.
//! - A damaged file costs its own content and nothing else. It is set aside
//!   under a name that begins with `damaged-`, and the log of the program
//!   names it. Of a file of which only a part is damaged the rest is kept.
//!   What the disk does not read is asked for again: it counts as damaged only
//!   after ten tidyings in a row.
//! - A full disk stops the writing and nothing else. What happens meanwhile
//!   stays in memory, up to some 200,000 states, and is written when there is
//!   room again.
//! - Putting files together takes a quarter of the free room at most, and
//!   never more than the files of a day, or of a month of averages.
//! - Reading does not hold up the writing. The two share a lock for as long as
//!   it takes to copy what is in memory of one entity.
//!
//! # What is written
//!
//! Every change of a state goes to the log. Once 65,536 states are in memory,
//! or a day is over, they are written to a segment of details. When a day is
//! over (in UTC, ten minutes later) its segments are put together to one, and
//! the averages of five minutes and of an hour are calculated from it. After
//! ten days the details go, after two months the averages of five minutes,
//! and after ten years the rest ([`Keep`]).
//!
//! For a home with 200 sensors, each of which says another number about once a
//! minute, and a recorder that saves every second, a day was measured with
//! (`store/tests/scale.rs` does a quarter of it, `examples/much_history.rs`
//! asks the kernel):
//!
//! | | |
//! |---|---|
//! | states | 287,874 |
//! | bytes given to the disk | 12.1 million |
//! | what the disk makes of them | 86,230 pages of 4096 bytes: 353 million bytes |
//! | details of the day | 1.25 million bytes: 4.3 for a state |
//! | its averages | 356,000 bytes and 72,000 bytes |
//!
//! So nearly all that an SD card has to bear are the pages that are written
//! every second, one each time. A recorder that saves every ten seconds
//! writes about 50 million bytes (calculated from the above), and loses up to
//! ten seconds in a power cut.
//!
//! What a page asks ([`History::page`]) was measured with a year of 200
//! sensors, 100 lamps and 20 doors on a computer that was slowed down ten
//! times, to about what a small one of the size of a card does: a page took
//! 0.17 seconds at most, the averages of a day of all sensors one second.
//!
//! # Attributes
//!
//! An attribute that people look at over time, the brightness of a light say,
//! has a history like that of an entity, under the id of its entity, a `#` and
//! its name: `light.hall#brightness`. [`History::entities`] and
//! [`History::events`] leave these out, [`History::attributes`] names them.
//!
//! # Times
//!
//! All times are milliseconds since 1970 in UTC. A day in a file is a day in
//! UTC; days in the time zone of the home are a matter of the question
//! ([`Zone`]). The hours of the averages are those of the home
//! ([`Settings::zone`]), which begin at half past where the clock is half an
//! hour off; midnight in UTC cuts such an hour in two. An entity never has two states in the same millisecond.
//!
//! # The files
//!
//! All are in the folder [`FOLDER_NAME`] of the data folder, for their owner
//! only. Numbers of a fixed width are little-endian. A *number* below is a
//! variable-length one (LEB128), a *signed* one is that of 0, -1, 1, -2, …; a
//! *text* is its length in bytes as a number and UTF-8. Checksums are CRC-32
//! as in gzip.
//!
//! | Name | Content |
//! |---|---|
//! | `log-NUMBER` | what has happened since the last segment |
//! | `detail-DAY-1-NUMBER` | every change of a day |
//! | `fiveminutes-DAY-DAYS-NUMBER` | averages of five minutes of a day, or of up to 8 days |
//! | `hours-DAY-DAYS-NUMBER` | averages of an hour, and the changes of what is no number, of a day or of up to 32 days |
//! | `unfinished-NUMBER` | a file that is being written; removed at the start |
//! | `damaged-…` | a file that was set aside, with its name |
//!
//! `DAY` is the first day in days since 1970. No two files ever have the same
//! `NUMBER`, and a later file has a higher one. There is no list of the files:
//! a segment says which files' content is in it, and those are removed after
//! it is there, or at the next start. So there is no moment at which something
//! is missing.
//!
//! A file is written under its unfinished name, brought to the disk, renamed,
//! and the folder is brought to the disk. Bytes 4 to 7 of every file are the
//! version, two bytes, and the same with every bit turned round, in every
//! version there will be. A program that finds a newer version than its own
//! changes nothing and says so ([`HistoryError::Newer`]). This one writes
//! version 2 and reads version 1, in which there was no record of the kind 7
//! and hours were counted in whole ones.
//!
//! ## A log
//!
//! `CHHL`, the version, eight bytes with the number of the file, and the
//! checksum of these 16 bytes. Then records, and zeros to the end: the file
//! has its full size of a megabyte from the beginning, so that adding a record
//! changes one page and nothing in the lists of the file system.
//!
//! A record is `CA 5E`, the length of the content in four bytes, a checksum,
//! the number of the record in eight bytes, and the content. The checksum is
//! that of the number of the file, the number of the record, both in eight
//! bytes, and the content. A record holds everything that was told since the
//! last one and is brought to the disk at once, so only the last one can be
//! torn. If whole records come after one that is not, the file is damaged.
//! When two records have the same number, the later one counts: it was written
//! again because the disk did not say that the first had arrived.
//!
//! The content is a row of
//!
//! | First byte | Then |
//! |---|---|
//! | 0 | an entity: the number it has in this file, its id as a text |
//! | 1 | what is known about an entity: its number, the time, four texts (name, unit, device class, state class), each with its length and one more, or 0 for none |
//! | 2 | the clock was wrong: a number and a signed one; the states in the logs from that number on, up to here, were so many milliseconds later |
//! | 3 | nothing is known any more: entity, time |
//! | 4 | a decimal number: entity, time, how many decimals in a byte, its digits as a signed number |
//! | 5 | another number: entity, time, the eight bytes of an `f64` |
//! | 6 | a word: entity, time, a text |
//! | 7 | an entity has another id, or none any more: a number, 0, the id as a text, the new one or an empty text; it is about all that was told before, and about the files with a lower number than that. As long as there is such a file, it is told again at the beginning of the next log, and is not about what was told in between |
//!
//! where a time is a signed number, the difference to the time before in the
//! same record.
//!
//! ## A segment
//!
//! `CHHS`, the version, then blocks, the index, and at the end where the index
//! begins in eight bytes, its length in four, its checksum, and `CHHS` again.
//!
//! The index has the kind in a byte (0 details, 1 five minutes, 2 hours), the
//! number, the first day (signed), how many days (signed), a bit for each day
//! of which there is something, the level in a byte (how often it was put
//! together), a byte that says whether the days are over, the number of the
//! details that the averages are from, when it was written (signed), how many
//! files it replaces and their numbers, how many words there are and the
//! words, and how many entities there are. Then, for each entity in the order
//! of their ids:
//!
//! - its id;
//! - how often something was told about it, each with the time and four
//!   numbers: the places of the texts among the words, counted from 1, 0 for
//!   none;
//! - the state when the first day began and the state when the last one was
//!   over: a byte 0 for one that is not known, or 1, since when it was, and
//!   two blocks of one state with their lengths, that state and the last
//!   number up to then;
//! - how many blocks of states there are and, for each, its length, its
//!   checksum, the first time, how much later the last one is, and how many
//!   states are in it; then the same for averages. The blocks are in the file
//!   in this order, without anything between them.
//!
//! A block has 1024 states or averages at most. That of states begins with how
//! many words are in it and their places in the index. Then come bits, the
//! highest of a byte first: one that says whether the states are of several
//! kinds, two with the kind of the first (0 nothing, 1 a number, 2 a word),
//! and the states. A state is its time, its kind in two bits if there are
//! several, and its value. A word is its place among those of the block in as
//! many bits as are needed for the highest.
//!
//! A *difference* is written as `0` for none, or as `10`, `110`, `1110` or
//! `11110` and the signed number in 9, 14, 25 or 34 bits for times and in 3, 6,
//! 10 or 20 bits for digits, or as `11111` and 64 bits.
//!
//! A time is the difference between its distance from the time before and the
//! distance before that. A number is one of
//!
//! - `00` and the difference of its digits to the digits before: 21.5 is 215
//!   with one decimal;
//! - `01`, how many decimals it has in four bits, and that difference, for
//!   which the digits before are brought to as many decimals;
//! - `10` for the same `f64` as the last one;
//! - `110` and the bits that differ from the last one, in the place where they
//!   were the last time;
//! - `111`, how many zeros come before the bits that differ and how many these
//!   are less one, in six bits each, and these bits.
//!
//! An average is the number of its five minutes since 1970 or, for one of an
//! hour, of the quarter of an hour at which it begins, written as a time; a `1` if the number was known all the time, or a `0` and
//! for how many milliseconds in 22 bits; how often it changed, written as a
//! time; and four numbers: the average, the smallest, the largest and the
//! growth of a meter or, of an angle, how far its directions agree (more than 0, to 1; 0 when that is not
//! known).
//! Each of these five goes on from its own one before. The
//! average is rounded to two decimals more than the device says.

mod bits;
mod coding;
mod disk;
mod history;
mod hot;
mod log;
mod page;
mod query;
mod recent;
mod segment;
mod tidy;
mod value;
mod window;
mod zone;

#[cfg(test)]
mod tests;

pub use history::{FOLDER_NAME, History};
pub use page::{Amount, Moment, NoSpan, Page, Series, Span, Stretch};
pub use query::{Entity, EntityStates, Event, Known, Point, StateAt, Statistics};
pub use recent::{IsOn, On, Part, Piece, Recent};
pub use value::{Change, Description, EVENT_TYPE, Entry, LAST_RESET, Number, Value, part, split};
pub use zone::{Period, Zone};

use crate::retention::{RetentionPolicy, Tier};
use std::io;
use std::path::PathBuf;

/// What the history keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub keep: Keep,
    /// The time zone of the home: its days and hours are those of the averages
    /// that are kept for years.
    pub zone: Zone,
    /// How many bytes all files together may have. When there are more, the
    /// oldest details go first, then the oldest averages. A little more is
    /// possible for a moment: a day is written anew before it is removed.
    pub limit: u64,
    /// How many bytes of the disk stay free, for the rest of the home. With
    /// less than that nothing is written.
    pub keep_free: u64,
}

impl Default for Settings {
    /// Two gigabytes, and 100 megabytes stay free.
    fn default() -> Self {
        Self {
            keep: Keep::default(),
            zone: Zone::utc(),
            limit: 2_000_000_000,
            keep_free: 100_000_000,
        }
    }
}

/// For how long what is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keep {
    /// Every change of every state.
    pub detail_days: u16,
    /// The averages of five minutes. Not less than the details.
    pub five_minutes_days: u16,
    /// The averages of an hour, and the changes of what is no number, `on`
    /// and `off` say. Not less than the averages of five minutes.
    pub hours_days: u16,
}

impl Default for Keep {
    /// Ten days, two months and ten years. Ten days is also what Home
    /// Assistant keeps in detail (`purge_keep_days` of its recorder).
    fn default() -> Self {
        Self {
            detail_days: 10,
            five_minutes_days: 60,
            hours_days: 3_653,
        }
    }
}

impl Keep {
    /// It as the rules of [`crate::retention`], in milliseconds.
    #[must_use]
    pub fn policy(&self) -> RetentionPolicy {
        let detail = self.detail_days.max(1);
        let five_minutes = self.five_minutes_days.max(detail);
        let hours = self.hours_days.max(five_minutes);
        let days = |days: u16| i64::from(days) * segment::DAY;
        RetentionPolicy::new(vec![
            Tier::raw(days(detail)),
            Tier::rollup(days(five_minutes), segment::FIVE_MINUTES),
            Tier::rollup(days(hours), segment::HOUR),
        ])
    }
}

/// Why there is no history. The sentences are for the person at the hub.
#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    /// The folder cannot be made, read or written.
    #[error(
        "the history of your home in `{}` cannot be used ({reason}) — make the folder readable \
         and writable for cave-home",
        folder.display()
    )]
    Folder { folder: PathBuf, reason: io::Error },
    /// A newer version of the program wrote something in it.
    #[error(
        "the history of your home in `{}` was written by a newer version of cave-home — start \
         that version, or put the folder somewhere else: your home then starts a new history",
        folder.display()
    )]
    Newer { folder: PathBuf },
    /// The history is open already, in this program or in another one.
    #[error(
        "the history of your home in `{}` is in use — cave-home is running already",
        folder.display()
    )]
    InUse { folder: PathBuf },
    /// The recorder has stopped, and what happened last is not on the disk.
    #[error(
        "the history of your home in `{}` could not be saved ({reason}) — what happened last is \
         not in it",
        folder.display()
    )]
    NotSaved { folder: PathBuf, reason: io::Error },
    /// Not all files have the new id of an entity, or some have one yet that
    /// was taken out.
    #[error(
        "the history of your home in `{}` could not be changed completely ({reason}) — it goes \
         on by itself as soon as that is possible",
        folder.display()
    )]
    NotMoved { folder: PathBuf, reason: io::Error },
    /// The operating system gave the history no thread to run on.
    #[error("this computer could not start the history of your home ({0})")]
    NoThread(io::Error),
}
