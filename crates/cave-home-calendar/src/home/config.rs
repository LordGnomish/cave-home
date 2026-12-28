// SPDX-License-Identifier: Apache-2.0
//! Which calendars a home has.

use super::{Address, CalendarError, OFTEN};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

/// The calendars of a home. Without any, nothing is read and nobody is asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CalendarsConfig {
    pub calendars: Vec<CalendarConfig>,
}

/// One calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarConfig {
    /// It is `calendar.<id>` in the home, whatever its name is later.
    pub id: String,
    /// What the family calls it.
    pub name: String,
    pub source: Source,
}

/// Where a calendar comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The home keeps it itself, in `calendars/<id>.ics` in its folder, and people
    /// add events to it with `calendar.create_event`. The file is only there when
    /// there is one, and stays when the calendar is taken out.
    Own,
    /// From others in the home, `calendar.family` say, each once: it has all of
    /// their events. One of them can be a group as well, and one that is not there
    /// has none.
    Group(Vec<String>),
    /// A file, in the folder of the home if it does not begin with `/`. It is
    /// read again when somebody has changed it.
    File(PathBuf),
    Internet {
        address: Address,
        /// How long the home waits before it asks again. Without this it is as
        /// long as the calendar itself wants, at least [`OFTEN`] and at most a
        /// day, or an hour.
        every: Option<Duration>,
    },
}

impl CalendarsConfig {
    pub(super) fn check(&self) -> Result<(), CalendarError> {
        let mut ids = BTreeSet::new();
        for calendar in &self.calendars {
            let id = &calendar.id;
            let is_letter = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_';
            let is_id = !id.is_empty()
                && id.len() <= 64
                && id.bytes().all(is_letter)
                && !id.starts_with('_')
                && !id.ends_with('_')
                && !id.contains("__");
            if !is_id {
                return Err(CalendarError::Id(id.clone()));
            }
            if !ids.insert(id) {
                return Err(CalendarError::SameId(id.clone()));
            }
            if calendar.name.trim().is_empty() {
                return Err(CalendarError::NoName);
            }
            if let Source::Internet {
                every: Some(every), ..
            } = calendar.source
            {
                if every < OFTEN {
                    return Err(CalendarError::TooOften);
                }
            }
        }
        Ok(())
    }
}
