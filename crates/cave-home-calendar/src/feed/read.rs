// SPDX-License-Identifier: Apache-2.0
//! From the lines of a calendar to its events (RFC 5545, section 3.6; RFC
//! 7986 for the name of a calendar and how often to read it).
//!
//! What cannot be used is told with its line, and the rest is taken: one event
//! that somebody has written wrongly does not take the others out of the home.

use super::lines::{self, Line};
use super::problem::{Problem, Problems, What, cut};
use super::repeat::{Effort, Repeat};
use super::series::{Change, Lasts, Series, Status, Texts, Then};
use super::when::{self, When, Whose};
use super::zone::{self, Part, Zone};
use super::{Calendar, MAX_BYTES};
use jiff::civil::{Date, Time};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

/// How many blocks can be in each other. A calendar has three.
const DEEPEST: usize = 16;

/// The most days that a calendar can list one by one (`RDATE`, `EXDATE`).
const MOST_DAYS: usize = 100_000;

/// The longest text of an event, in bytes. Every event that it is in has it, and
/// so has the state of the calendar.
pub const LONGEST_TEXT: usize = 16 * 1024;

/// How often a change can belong to more than one row of events.
const MOST_CHANGES: usize = 200_000;

/// A calendar, and what in it cannot be used.
#[derive(Debug, Clone)]
pub struct Read {
    pub calendar: Calendar,
    /// In the order of the lines.
    pub problems: Vec<Problem>,
}

impl Read {
    /// A calendar in which nobody has written anything yet.
    pub(crate) const fn empty() -> Self {
        Self {
            calendar: Calendar {
                name: None,
                refresh: None,
                series: Vec::new(),
            },
            problems: Vec::new(),
        }
    }
}

/// Something between a `BEGIN` and its `END`.
#[derive(Default)]
struct Block {
    at: usize,
    name: String,
    lines: Vec<Line>,
}

/// The events and zones of a calendar, before anybody has looked into them.
#[derive(Default)]
struct Blocks {
    /// The lines of the calendar itself.
    own: Vec<Line>,
    events: Vec<Block>,
    zones: Vec<(Block, Vec<Part>)>,
}

/// See [`Calendar::read`].
pub fn read(bytes: &[u8]) -> Result<Read, Problem> {
    if bytes.len() > MAX_BYTES {
        return Err(Problem::new(1, What::TooLong));
    }
    let mut problems = Problems::default();
    let lines = lines::lines(bytes, &mut problems)?;
    let blocks = blocks(lines, &mut problems)?;
    let mut zones = HashMap::new();
    let mut room = zone::Room::new();
    for (block, parts) in &blocks.zones {
        let Some(name) = value(&block.lines, "TZID").map(lines::text) else {
            continue;
        };
        // Those of a parameter have none around them.
        let name = name.trim().to_owned();
        // A description of a zone that the world knows is not looked at, and one
        // that is there again neither.
        if !zones.contains_key(&name) && zone::named(&name).is_none() {
            match zone::described(block.at, parts, &mut room) {
                Ok(zone) => drop(zones.insert(name, Some(Arc::new(zone)))),
                Err(problem) => problems.tell(problem),
            }
        }
    }
    let effort = Effort::new();
    let mut reader = Reader {
        zones,
        own: Whose::Home,
        problems,
        effort,
        days: Some(MOST_DAYS),
    };
    let zone = blocks.own.iter().find(|line| line.name == "X-WR-TIMEZONE");
    if let Some(line) = zone {
        reader.own = reader.zone(line, &lines::text(&line.value));
    }
    let events = blocks.events.iter();
    let events = events.filter_map(|block| reader.event(block)).collect();
    let mut problems = reader.problems;
    let series = put_together(events, &mut problems);
    let own = |name| value(&blocks.own, name);
    let name = own("NAME").or_else(|| own("X-WR-CALNAME"));
    let name = name.map(|name| lines::text(name).trim().to_owned());
    let refresh = own("REFRESH-INTERVAL").or_else(|| own("X-PUBLISHED-TTL"));
    let refresh = refresh.and_then(when::length).and_then(|length| {
        let seconds = u64::try_from(length.days * 86_400 + length.seconds).ok()?;
        Some(Duration::from_secs(seconds)).filter(|refresh| !refresh.is_zero())
    });
    Ok(Read {
        calendar: Calendar {
            name: name.filter(|name| !name.is_empty()),
            refresh,
            series,
        },
        problems: problems.told(),
    })
}

/// `text` of `line`, but only the day if the line says that it has days. Some
/// have a time behind it all the same.
fn as_said<'t>(line: &Line, text: &'t str) -> &'t str {
    let value = line.parameter("VALUE");
    let is_day = value.is_some_and(|value| value.eq_ignore_ascii_case("DATE"));
    let day = text.split(['T', 't']).next().filter(|_| is_day);
    day.unwrap_or(text)
}

/// `end` for an event that begins at `start`: a day, or a time, as that one is.
/// Some calendars mix the two.
fn like(start: &When, end: When) -> When {
    let wall = end.wall();
    let next = |day: Date| day.tomorrow().unwrap_or(day);
    match (start, &end) {
        // Its last day counts, unless that one has only begun.
        (When::Day(_), When::Time(..)) if wall.time() != Time::midnight() => {
            When::Day(next(wall.date()))
        }
        (When::Day(_), When::Time(..)) => When::Day(wall.date()),
        // Until that day begins. On the same one, until it is over.
        (When::Time(..), When::Day(day)) if *day == start.wall().date() => {
            start.at(next(*day).to_datetime(Time::midnight()))
        }
        (When::Time(..), When::Day(_)) => start.at(wall),
        _ => end,
    }
}

fn value<'l>(lines: &'l [Line], name: &str) -> Option<&'l str> {
    let found = lines.iter().find(|line| line.name == name);
    found.map(|line| line.value.as_str())
}

/// Sorts `lines` by the blocks they are in.
fn blocks(lines: Vec<Line>, problems: &mut Problems) -> Result<Blocks, Problem> {
    let mut found = Blocks::default();
    let mut open: Vec<Block> = Vec::new();
    let mut parts: Vec<Part> = Vec::new();
    let mut is_calendar = false;
    let mut last = 1;
    for line in lines {
        last = line.at;
        let name = line.value.trim().to_ascii_uppercase();
        match line.name.as_str() {
            "BEGIN" => {
                if open.is_empty() && name != "VCALENDAR" {
                    break;
                }
                is_calendar = true;
                if open.len() == DEEPEST {
                    return Err(Problem::new(line.at, What::TooDeep));
                }
                open.push(Block {
                    at: line.at,
                    name,
                    lines: Vec::new(),
                });
            }
            "END" => {
                let Some(place) = open.iter().rposition(|block| block.name == name) else {
                    problems.tell(Problem::new(line.at, What::WrongEnd));
                    continue;
                };
                // What is inside of it and has no end of its own ends as well.
                for block in open.drain(place..).rev() {
                    match block.name.as_str() {
                        "VCALENDAR" => found.own.extend(block.lines),
                        "VEVENT" => found.events.push(block),
                        "STANDARD" | "DAYLIGHT" => parts.push(Part { lines: block.lines }),
                        "VTIMEZONE" => found.zones.push((block, std::mem::take(&mut parts))),
                        _ => {}
                    }
                }
            }
            _ => match open.last_mut() {
                Some(block) => block.lines.push(line),
                None => break,
            },
        }
    }
    if !is_calendar {
        return Err(Problem::new(1, What::NoCalendar));
    }
    if open.is_empty() {
        Ok(found)
    } else {
        Err(Problem::new(last, What::Stops))
    }
}

/// An event as it is written: one, a whole series, or the change of one in a
/// series.
struct Draft {
    /// Its line.
    at: usize,
    uid: String,
    /// For the later of two that change the same one.
    sequence: i64,
    /// Which one of the series it changes, and whether all behind it too.
    changes: Option<(When, bool)>,
    is_cancelled: bool,
    series: Series,
}

struct Reader {
    /// `None` for one that nobody knows, which was told.
    zones: HashMap<String, Option<Arc<Zone>>>,
    /// Whose clock shows the times that name no zone.
    own: Whose,
    problems: Problems,
    effort: Effort,
    /// How many days can still be listed. `None` once somebody was told.
    days: Option<usize>,
}

/// The event is left out, and why was told.
struct LeftOut;

impl Reader {
    fn tell(&mut self, line: &Line, what: What) -> LeftOut {
        self.problems.tell(Problem::new(line.at, what));
        LeftOut
    }

    /// Whose clock shows the times in `line`.
    fn whose(&mut self, line: &Line) -> Whose {
        // It has no marks in front of its commas, but for some programs.
        let name = line.parameter("TZID").map(lines::text).unwrap_or_default();
        if name.trim().is_empty() {
            return self.own.clone();
        }
        self.zone(line, &name)
    }

    /// The clocks of the zone `name`, which is in `line`.
    fn zone(&mut self, line: &Line, name: &str) -> Whose {
        let name = name.trim();
        if name.is_empty() {
            return Whose::Home;
        }
        if matches!(name.to_ascii_uppercase().as_str(), "UTC" | "GMT" | "Z") {
            return Whose::Greenwich;
        }
        if !self.zones.contains_key(name) {
            let zone = zone::named(name).map(Arc::new);
            if zone.is_none() {
                self.tell(line, What::NoZone(cut(name)));
            }
            self.zones.insert(name.to_owned(), zone);
        }
        let zone = self.zones.get(name).cloned().flatten();
        zone.map_or(Whose::Home, Whose::Zone)
    }

    fn event(&mut self, block: &Block) -> Option<Draft> {
        self.draft(block).ok()
    }

    fn when(&mut self, line: &Line) -> Result<When, LeftOut> {
        let whose = self.whose(line);
        when::when(as_said(line, &line.value), &whose)
            .ok_or_else(|| self.tell(line, What::NoTime(cut(&line.value))))
    }

    /// Everything in the lines `name`. What is no day and no time is told, and
    /// the others count.
    fn every<T>(
        &mut self,
        block: &Block,
        name: &str,
        read: impl Fn(&str, &Whose) -> Option<T>,
    ) -> Vec<T> {
        let mut every = Vec::new();
        for line in block.lines.iter().filter(|line| line.name == name) {
            let whose = self.whose(line);
            for text in line.value.split(',').filter(|text| !text.trim().is_empty()) {
                let Some(days) = self.days else {
                    return every;
                };
                self.days = days.checked_sub(1);
                if self.days.is_none() {
                    self.tell(line, What::TooManyDays);
                    return every;
                }
                match read(as_said(line, text), &whose) {
                    Some(one) => every.push(one),
                    None => drop(self.tell(line, What::NoDate(cut(text)))),
                }
            }
        }
        every
    }

    fn draft(&mut self, block: &Block) -> Result<Draft, LeftOut> {
        let line = |name: &str| block.lines.iter().find(|line| line.name == name);
        let is_cut = Cell::new(false);
        let cut_text = |mut text: String| {
            if text.len() > LONGEST_TEXT {
                is_cut.set(true);
                let end = (0..=LONGEST_TEXT).rev();
                let end = end.into_iter().find(|end| text.is_char_boundary(*end));
                text.truncate(end.unwrap_or_default());
                // It would keep the room of the whole one.
                text.shrink_to_fit();
            }
            text
        };
        let text = |name: &str| line(name).map(|line| cut_text(lines::text(&line.value)));
        let some_text = |name| text(name).filter(|text| !text.is_empty());
        let Some(start) = line("DTSTART") else {
            self.problems.tell(Problem::new(block.at, What::NoStart));
            return Err(LeftOut);
        };
        let first = self.when(start)?;
        let lasts = self.lasts(&first, line("DTEND"), line("DURATION"))?;
        let rule = line("RRULE").map(|line| {
            let read = Repeat::read(&line.value, zone::until);
            let read = read.map_err(|part| self.tell(line, What::NoRule(cut(&part))))?;
            Ok((read, line.value.trim().to_owned()))
        });
        let (repeat, rule) = rule.transpose()?.unzip();
        let ends = repeat
            .as_ref()
            .and_then(|repeat| repeat.last(first.wall(), &self.effort));
        let more = self.every(block, "RDATE", |text, whose| {
            // A time, or one with its end or its length behind it.
            let (start, end) = text
                .split_once('/')
                .map_or((text, None), |(start, end)| (start, Some(end)));
            let start = when::when(start, whose)?;
            let Some(end) = end else {
                return Some((start, None));
            };
            let lasts = when::length(end).map(Lasts::Length);
            let lasts = lasts.or_else(|| when::when(end, whose).map(Lasts::Until))?;
            Some((start, Some(lasts)))
        });
        let except = self.every(block, "EXDATE", when::when);
        let changes = line("RECURRENCE-ID").map(|line| {
            let range = line.parameter("RANGE").unwrap_or_default();
            let is_for_all_behind = range.eq_ignore_ascii_case("THISANDFUTURE");
            Ok((self.when(line)?, is_for_all_behind))
        });
        let changes = changes.transpose()?;
        // Half a rule or half a day would be a wrong one.
        let is_short = |text: &String| text.len() <= LONGEST_TEXT;
        let rule = rule.filter(is_short);
        let recurrence_id = line("RECURRENCE-ID").map(|line| line.value.trim().to_owned());
        let recurrence_id = recurrence_id.filter(is_short);
        let status = line("STATUS").map(|line| line.value.trim().to_ascii_uppercase());
        let sequence = line("SEQUENCE").and_then(|line| line.value.trim().parse().ok());
        let uid = text("UID").unwrap_or_default();
        let (summary, description, location) = (
            text("SUMMARY").unwrap_or_default(),
            some_text("DESCRIPTION"),
            some_text("LOCATION"),
        );
        if is_cut.get() {
            self.problems.tell(Problem::new(block.at, What::LongText));
        }
        Ok(Draft {
            at: block.at,
            sequence: sequence.unwrap_or(0),
            changes,
            is_cancelled: status.as_deref() == Some("CANCELLED"),
            series: Series {
                texts: Arc::new(Texts {
                    summary,
                    description,
                    location,
                    uid: Some(uid.clone()).filter(|uid| !uid.is_empty()),
                    recurrence_id,
                    rrule: rule,
                    status: match status.as_deref() {
                        Some("CONFIRMED") => Some(Status::Confirmed),
                        Some("TENTATIVE") => Some(Status::Tentative),
                        _ => None,
                    },
                }),
                first,
                lasts,
                repeat,
                ends,
                more,
                except,
                changed: Arc::default(),
            },
            uid,
        })
    }

    fn lasts(
        &mut self,
        start: &When,
        end: Option<&Line>,
        length: Option<&Line>,
    ) -> Result<Lasts, LeftOut> {
        if let Some(line) = end {
            let end = self.when(line)?;
            return Ok(Lasts::Until(like(start, end)));
        }
        let Some(line) = length else {
            return Ok(Lasts::Unsaid);
        };
        let length = when::length(&line.value);
        let length = length.ok_or_else(|| self.tell(line, What::NoLength(cut(&line.value))))?;
        Ok(Lasts::Length(length))
    }
}

/// Puts the changes of single events into their series.
fn put_together(drafts: Vec<Draft>, problems: &mut Problems) -> Vec<Series> {
    let mut series: Vec<Series> = Vec::new();
    let mut of: HashMap<String, Vec<usize>> = HashMap::new();
    let mut other: Vec<Draft> = Vec::new();
    for draft in drafts {
        if draft.changes.is_some() {
            other.push(draft);
        } else if !draft.is_cancelled {
            if !draft.uid.is_empty() && draft.series.repeats() {
                of.entry(draft.uid).or_default().push(series.len());
            }
            series.push(draft.series);
        }
    }
    leave_out(&mut of, &other, problems);
    // The last one that says something about an event is right.
    other.sort_by_key(|draft| draft.sequence);
    let mut seen = HashSet::new();
    let mut changed: HashMap<String, Vec<Change>> = HashMap::new();
    for draft in other.into_iter().rev() {
        let Some((which, is_for_all_behind)) = draft.changes else {
            continue;
        };
        if !draft.uid.is_empty() && !seen.insert((draft.uid.clone(), which.wall())) {
            continue;
        }
        let has_series = of.contains_key(&draft.uid);
        let instead = (!draft.is_cancelled).then_some(draft.series);
        // It stands for itself, also without its series.
        let is_alone = !has_series || !is_for_all_behind;
        if has_series {
            let then = match &instead {
                _ if !is_for_all_behind => Then::GoOn,
                Some(instead) => Then::Move(Box::new(instead.clone())),
                None => Then::End,
            };
            let changed = changed.entry(draft.uid).or_default();
            changed.push(Change { which, then });
        }
        series.extend(instead.filter(|_| is_alone));
    }
    for (uid, changed) in changed {
        let changed = Arc::new(changed);
        for place in of.get(&uid).into_iter().flatten() {
            if let Some(series) = series.get_mut(*place) {
                series.changed = changed.clone();
            }
        }
    }
    series
}

/// Takes those series out of `of` that would have to be compared with too many
/// changes. One for each of them is what a calendar has.
fn leave_out(of: &mut HashMap<String, Vec<usize>>, changes: &[Draft], problems: &mut Problems) {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for draft in changes {
        *counts.entry(&draft.uid).or_default() += 1;
    }
    let mut left = MOST_CHANGES;
    for draft in changes {
        // At the first of them.
        let Some(count) = counts.remove(draft.uid.as_str()) else {
            continue;
        };
        let series = of.get(&draft.uid).map_or(0, Vec::len);
        let more = series.saturating_sub(1).saturating_mul(count);
        if let Some(less) = left.checked_sub(more) {
            left = less;
        } else {
            problems.tell(Problem::new(draft.at, What::TooManyChanges));
            of.remove(&draft.uid);
        }
    }
}
