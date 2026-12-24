// SPDX-License-Identifier: Apache-2.0
//! The time zones of a calendar: those the world knows by name, and those that
//! it describes itself (`VTIMEZONE` of RFC 5545, section 3.6.5).
//!
//! A name that the world knows counts before a description under it. Both say
//! the same, and the files of the computer are kept up to date.

use super::lines::Line;
use super::problem::{Problem, What, cut};
use super::repeat::{Effort, Repeat, Until};
use super::when::{self, Second, When, Whose, greenwich, wall_in_greenwich};
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::{TimeZone, TimeZoneDatabase};

/// The names that Windows gives to time zones, which are in the calendars of
/// Outlook and Exchange. Each stands for the zone that the CLDR of Unicode
/// lists for the whole world in release 49.1
/// (<https://github.com/unicode-org/cldr/blob/main/common/supplemental/windowsZones.xml>).
/// The `ical` package has the same table. The licence is in
/// `windows-LICENSE.txt`.
const WINDOWS: &str = include_str!("windows.txt");

/// The years in which a zone that is described turns its clocks. Before and
/// after them it goes on as at the end.
const YEARS: (i16, i16) = (1900, 2200);

/// How often the clocks of such a zone can be turned, by all of its parts.
const MOST_TURNS: usize = 2000;

/// The same for all zones that one calendar describes.
const MOST_OF_ALL: usize = 100_000;

/// What is left of the limits that these zones share.
pub struct Room {
    effort: Effort,
    turns: usize,
}

impl Room {
    pub const fn new() -> Self {
        Self {
            effort: Effort::of_zones(),
            turns: MOST_OF_ALL,
        }
    }
}

/// No name of a zone is longer.
const LONGEST_NAME: usize = 255;

/// A time zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Zone {
    Named(TimeZone),
    Described(Described),
}

/// A zone that a calendar describes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Described {
    /// How far it was in front of Greenwich at first, in seconds.
    before: i64,
    /// The first time on its clocks that counts by the new offset, and that
    /// offset.
    turns: Vec<(DateTime, i64)>,
}

/// The zone of the world called `name`.
pub fn named(name: &str) -> Option<Zone> {
    if name.len() > LONGEST_NAME {
        return None;
    }
    let known = |name: &str| {
        let zone = TimeZone::get(name);
        let zone = zone.or_else(|_| TimeZoneDatabase::bundled().get(name));
        zone.ok().map(Zone::Named)
    };
    let of_windows = |name: &str| {
        let mut names = WINDOWS.lines().filter_map(|line| line.split_once('='));
        names
            .find(|(theirs, _)| *theirs == name)
            .map(|(_, ours)| ours)
    };
    if let Some(zone) = known(name).or_else(|| known(of_windows(name)?)) {
        return Some(zone);
    }
    // `/example.org/20260101/Europe/Berlin`: a name that says who gives it.
    let parts = name.strip_prefix('/')?.split('/').collect::<Vec<_>>();
    // `America/Argentina/Ushuaia` has three parts, and no name has more.
    let ends = [3, 2].map(|count| parts.len().checked_sub(count).filter(|from| *from > 0));
    let mut ends = ends.into_iter().flatten();
    ends.find_map(|from| known(&parts[from..].join("/")))
}

impl Zone {
    /// Which second it is when the clocks there show `wall`: the first of two,
    /// and for a time that they leave out, as if they had not been turned yet.
    pub fn second(&self, wall: DateTime) -> Second {
        let as_there = match self {
            Self::Named(zone) => {
                let moment = zone.to_ambiguous_timestamp(wall).compatible();
                return moment.map_or_else(|_| greenwich(wall), Timestamp::as_second);
            }
            Self::Described(zone) => zone.offset(wall),
        };
        greenwich(wall) - as_there
    }
}

impl Zone {
    /// What the clocks there show at `second`.
    pub fn wall(&self, second: Second) -> DateTime {
        let in_greenwich = wall_in_greenwich(second);
        let offset = match self {
            Self::Named(zone) => Timestamp::from_second(second)
                .map_or(0, |moment| i64::from(zone.to_offset(moment).seconds())),
            // Right but for the hours after a turn.
            Self::Described(zone) => zone.offset(in_greenwich),
        };
        wall_in_greenwich(second.saturating_add(offset))
    }
}

impl Described {
    fn offset(&self, wall: DateTime) -> i64 {
        let turned = self.turns.partition_point(|(from, _)| *from <= wall);
        let last = turned.checked_sub(1).and_then(|last| self.turns.get(last));
        last.map_or(self.before, |(_, offset)| *offset)
    }
}

/// One of the parts of a description: standard time, or summer time.
#[derive(Default)]
pub struct Part {
    pub lines: Vec<Line>,
}

impl Part {
    fn line(&self, name: &str) -> Option<&Line> {
        self.lines.iter().find(|line| line.name == name)
    }

    /// The moments in which its time begins, each as the clocks show it that
    /// are turned then, and the offsets in front of it and from it on.
    fn turns(&self, effort: &Effort) -> Result<(Vec<DateTime>, i64, i64), Problem> {
        let nothing = |line: &Line| Problem::new(line.at, What::NoDate(cut(&line.value)));
        let need = |name| {
            self.line(name).ok_or_else(|| {
                let at = self.lines.first().map_or(1, |line| line.at);
                Problem::new(at, What::NoDate(name.to_owned()))
            })
        };
        let offset = |name| {
            let line = need(name)?;
            when::offset(&line.value).ok_or_else(|| nothing(line))
        };
        let (from, to) = (offset("TZOFFSETFROM")?, offset("TZOFFSETTO")?);
        let start = need("DTSTART")?;
        let first = when::when(&start.value, &Whose::Home).ok_or_else(|| nothing(start))?;
        let first = first.wall();
        let mut turns = Vec::new();
        for line in self.lines.iter().filter(|line| line.name == "RDATE") {
            for text in line.value.split(',') {
                let turn = when::when(text, &Whose::Home).ok_or_else(|| nothing(line))?;
                turns.push(turn.wall());
            }
        }
        if let Some(line) = self.line("RRULE") {
            let no_rule = |part: String| Problem::new(line.at, What::NoRule(cut(&part)));
            let rule = Repeat::read(&line.value, until).map_err(no_rule)?;
            let year = |year| DateTime::new(year, 1, 1, 0, 0, 0, 0).unwrap_or(first);
            let mut last = year(YEARS.1);
            match rule.until {
                Some(Until::Day(day)) => last = day.at(23, 59, 59, 0).min(last),
                Some(Until::Wall(wall)) => last = wall.min(last),
                Some(Until::Utc(wall)) => {
                    last = wall_in_greenwich(greenwich(wall) + from).min(last);
                }
                None => {}
            }
            let starts = rule.starts(first, year(YEARS.0), last, effort);
            // One more than there can be, which is seen then.
            turns.extend(starts.take(MOST_TURNS + 1));
        } else {
            turns.push(first);
        }
        Ok((turns, from, to))
    }
}

/// The end of a rule, as a day or a time.
pub fn until(text: &str) -> Option<Until> {
    Some(match when::when(text, &Whose::Home)? {
        When::Day(day) => Until::Day(day),
        When::Time(wall, Whose::Greenwich) => Until::Utc(wall),
        When::Time(wall, _) => Until::Wall(wall),
    })
}

/// The zone that `parts` describe.
///
/// # Errors
/// A line of them makes no sense, there is none, or they turn the clocks too
/// often.
pub fn described(at: usize, parts: &[Part], room: &mut Room) -> Result<Zone, Problem> {
    let too_many = || Problem::new(at, What::TooManyTurns);
    let most = MOST_TURNS.min(room.turns);
    if most == 0 {
        return Err(too_many());
    }
    let mut turns = Vec::new();
    for part in parts {
        let (moments, from, to) = part.turns(&room.effort)?;
        // When the clocks are put forward, the times that they leave out
        // still count by the old offset.
        let left_out = jiff::SignedDuration::from_secs((to - from).max(0));
        turns.extend(moments.into_iter().map(|moment| {
            let begins = moment.checked_add(left_out).unwrap_or(moment);
            (begins, from, to)
        }));
        if turns.len() > most || room.effort.is_short() {
            if most < MOST_TURNS {
                // Nobody looks at those behind it any more.
                room.turns = 0;
            }
            return Err(too_many());
        }
    }
    room.turns -= turns.len();
    turns.sort_by_key(|(begins, ..)| *begins);
    let Some((_, before, _)) = turns.first().copied() else {
        return Err(Problem::new(at, What::NoDate("VTIMEZONE".to_owned())));
    };
    let turns = turns.into_iter().map(|(begins, _, to)| (begins, to));
    Ok(Zone::Described(Described {
        before,
        turns: turns.collect(),
    }))
}
