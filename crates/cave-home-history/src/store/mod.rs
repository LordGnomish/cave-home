// SPDX-License-Identifier: Apache-2.0
//! The store on disk.

mod bits;
mod coding;
mod disk;
mod history;
mod hot;
mod log;
mod query;
mod segment;
mod tidy;
mod value;
mod window;
mod zone;

#[cfg(test)]
mod tests;

pub use history::{FOLDER_NAME, History};
pub use query::{Entity, EntityStates, Event, Known, Point, StateAt, Statistics};
pub use value::{Change, Description, Entry, Number, Value};
pub use zone::{Period, Zone};

use crate::retention::{RetentionPolicy, Tier};
use std::io;
use std::path::PathBuf;

/// What the history keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub keep: Keep,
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
    /// Assistant keeps in detail (`purge_keep_days` of its recorder, release
    /// 2026.5.2).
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
    /// The recorder has stopped, and what happened last is not on the disk.
    #[error(
        "the history of your home in `{}` could not be saved ({reason}) — what happened last is \
         not in it",
        folder.display()
    )]
    NotSaved { folder: PathBuf, reason: io::Error },
    /// The operating system gave the history no thread to run on.
    #[error("this computer could not start the history of your home ({0})")]
    NoThread(io::Error),
}
