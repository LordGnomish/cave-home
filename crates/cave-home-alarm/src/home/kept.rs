// SPDX-License-Identifier: Apache-2.0
//! How the alarms are, in a file in the data folder of the home.
//!
//! Home Assistant writes this every quarter of an hour and when it stops
//! (`helpers/restore_state.py`). Here it is written as soon as something has
//! changed: a power failure must not disarm the house.

use super::AlarmsError;
use super::panel::{Mode, Panel, Phase, Rest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::Path;
use std::time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// The name of the file.
pub const FILE_NAME: &str = "alarms.json";

const VERSION: u64 = 1;

/// How an alarm was when it has changed last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    /// Its state, in the words of the home.
    state: String,
    /// What it was before, if it was in between.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<String>,
    /// What it was going to be armed as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next: Option<String>,
    /// When it became so, and when that was going to be over.
    since: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<String>,
    /// How many wrong codes there have been, for the pauses after them.
    #[serde(default)]
    pub wrong_codes: u32,
}

/// An alarm as it is after a start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub phase: Phase,
    /// What there is to say about the time in which the home did not run.
    pub what: Option<Missed>,
}

/// What has been while the home did not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missed {
    /// It was armed, and nobody watched.
    Watch,
    /// It would have begun to sound. It does so now.
    Start,
    /// It sounded, and that would be over by now.
    End,
}

impl Kept {
    /// `phase` as it is when the home has been `running` for so long and its clock
    /// shows `shown`.
    pub fn of(phase: Phase, running: Duration, shown: OffsetDateTime) -> Self {
        let written = |moment: OffsetDateTime| moment.format(&Rfc3339).unwrap_or_default();
        let next = match phase {
            Phase::Arming { to, .. } => Some(to.word().to_owned()),
            _ => None,
        };
        let left = phase.until().map(|until| until.saturating_sub(running));
        Self {
            state: phase.word().to_owned(),
            before: phase.before().map(|rest| rest.word().to_owned()),
            next,
            since: written(shown),
            until: left.map(|left| written(shown + left)),
            wrong_codes: 0,
        }
    }

    /// How it is now, `None` if this says nothing that an alarm can be.
    ///
    /// What was going on goes on. How long the home did not run is what its clock
    /// says: if that shows a time before this was written, nobody knows it, and all
    /// that was left then is left now.
    pub fn now(&self, panel: &Panel, running: Duration, shown: OffsetDateTime) -> Option<Found> {
        let before = self.before.as_deref().and_then(Rest::of);
        let next = self.next.as_deref().and_then(armed);
        let (since, until) = (moment(&self.since)?, self.until.as_deref().map(moment));
        let left = |until: OffsetDateTime| {
            let whole = until - since;
            let left = if shown < since { whole } else { until - shown };
            Duration::try_from(left).ok()
        };
        // How long the home will have been running when it is over.
        let until = match until {
            None => None,
            Some(until) => Some(left(until?).unwrap_or_default().saturating_add(running)),
        };
        let is_over = until == Some(running);
        let found = |phase, what| Found { phase, what };
        Some(match (self.state.as_str(), before, next, until) {
            ("arming", Some(_), Some(to), Some(_)) if is_over => {
                found(Phase::Rests(Rest::Armed(to)), Some(Missed::Watch))
            }
            ("arming", Some(from), Some(to), Some(until)) => {
                found(Phase::Arming { from, to, until }, None)
            }
            ("pending", Some(from), _, Some(_)) if is_over => {
                found(panel.sound(from, running), Some(Missed::Start))
            }
            ("pending", Some(from), _, Some(until)) => found(Phase::Pending { from, until }, None),
            ("triggered", Some(from), _, Some(_)) if is_over => {
                found(Phase::Rests(panel.after(from)), Some(Missed::End))
            }
            ("triggered", Some(from), _, Some(until)) => found(Phase::Sounds { from, until }, None),
            (word, ..) => {
                let rest = Rest::of(word)?;
                let what = matches!(rest, Rest::Armed(_)).then_some(Missed::Watch);
                found(Phase::Rests(rest), what)
            }
        })
    }
}

fn armed(word: &str) -> Option<Mode> {
    Mode::ALL.into_iter().find(|mode| mode.word() == word)
}

fn moment(written: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(written, &Rfc3339).ok()
}

/// All of them, by what tells them apart.
pub type All = BTreeMap<String, Kept>;

#[derive(Debug, Serialize, Deserialize)]
struct Stored {
    version: u64,
    alarms: All,
}

/// What the file in `folder` says, `None` if it is damaged. Then it is put aside.
///
/// # Errors
/// It cannot be read, or a newer version has written it.
pub fn read(folder: &Path) -> Result<Option<All>, AlarmsError> {
    /// All that is known about the file of any version.
    #[derive(Deserialize)]
    struct Header {
        version: u64,
    }
    let path = folder.join(FILE_NAME);
    let content = match fs::read(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Some(All::new())),
        Err(reason) => return Err(AlarmsError::Unreadable { path, reason }),
    };
    let all = match serde_json::from_slice(&content) {
        Ok(Header { version }) if version > VERSION => return Err(AlarmsError::Newer { path }),
        Ok(Header { version: VERSION }) => serde_json::from_slice::<Stored>(&content).ok(),
        _ => None,
    };
    if all.is_none() {
        let aside = path.with_extension("json.damaged");
        let moved = fs::rename(&path, &aside);
        let moved = moved.map_or_else(
            |error| error.to_string(),
            |()| format!("the damaged file is `{}` now", aside.display()),
        );
        tracing::error!(target: "cave_home_alarm", "nobody can read how your alarms were ({moved})");
    }
    Ok(all.map(|stored| stored.alarms))
}

/// Write `alarms` into the file in `folder`. Until that is done, the one of before
/// is there in full. A home without an alarm gets no file.
///
/// # Errors
/// The disk refuses. What the file has said is not so any more, so it is removed,
/// which is possible on a full disk as well: after a start nobody says then that the
/// house was disarmed.
pub fn write(folder: &Path, alarms: All) -> io::Result<()> {
    write_all(folder, alarms).inspect_err(|_| {
        let _ = fs::remove_file(folder.join(FILE_NAME));
        let _ = File::open(folder).and_then(|folder| folder.sync_all());
    })
}

fn write_all(folder: &Path, alarms: All) -> io::Result<()> {
    let path = folder.join(FILE_NAME);
    if alarms.is_empty() && !path.try_exists()? {
        return Ok(());
    }
    let version = VERSION;
    let mut content = serde_json::to_vec_pretty(&Stored { version, alarms })?;
    content.push(b'\n');
    let unfinished = folder.join(format!(".{FILE_NAME}.unfinished"));
    match fs::remove_file(&unfinished) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = cave_home_files::create(&unfinished)?;
    let written = file
        .write_all(&content)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&unfinished, &path));
    if let Err(error) = written {
        let _ = fs::remove_file(&unfinished);
        return Err(error);
    }
    // The new name is on the disk as well.
    File::open(folder)?.sync_all()
}
