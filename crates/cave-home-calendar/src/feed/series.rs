// SPDX-License-Identifier: Apache-2.0
//! An event, or a row of them, and when they are in a home.

use super::repeat::{Effort, Repeat, Until};
use super::when::{Length, Second, When, Whose, greenwich, shown, wall_in_greenwich};
use cave_home_automation::clock::Clock;
use jiff::civil::DateTime;
use std::collections::HashSet;
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::format_description;

const DAY: Second = 86_400;

/// How long an event takes that does not say so, or that ends before it
/// begins. Home Assistant shows those of a local calendar for as long
/// (`_get_calendar_event`, `components/local_calendar/calendar.py`).
const SHORT: Second = 30 * 60;

/// How far a time on a wall can be from where it is looked for, because clocks
/// are turned, and more: in 2011 an island left out a whole day.
const FAR: Second = 26 * 3600;

/// The same for a rule that repeats more often than daily, of which nobody
/// looks at a whole day in vain.
const NEAR: Second = 3 * 3600;

/// What a calendar says about an event besides its time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texts {
    pub summary: String,
    pub description: Option<String>,
    pub location: Option<String>,
    pub uid: Option<String>,
    /// For the change of one in a series: which one it was.
    pub recurrence_id: Option<String>,
    pub rrule: Option<String>,
    pub status: Option<Status>,
}

/// Whether something is certain. What is cancelled is in no calendar here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Confirmed,
    Tentative,
}

/// How long an event takes, as it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lasts {
    Unsaid,
    Length(Length),
    Until(When),
}

/// How long it takes, whenever it begins.
#[derive(Debug, Clone, Copy)]
enum Takes {
    Days(i64),
    /// By the clock on the wall: a night shift ends at six, also in the night
    /// in which the clocks are turned.
    Wall(Second),
    Length(Length),
}

impl Lasts {
    /// For an event that begins at `start`.
    fn takes(&self, start: &When, clock: &Clock) -> Takes {
        let between = |end: &When| greenwich(end.wall()) - greenwich(start.wall());
        match (self, start) {
            (Self::Unsaid, When::Day(_)) => Takes::Days(1),
            (Self::Until(end), When::Day(_)) => Takes::Days((between(end) / DAY).max(1)),
            (Self::Length(length), When::Day(_)) => {
                let begun = length.seconds.max(0).div_euclid(DAY);
                let begun = begun + i64::from(length.seconds.rem_euclid(DAY) > 0);
                Takes::Days((length.days + begun).max(1))
            }
            (Self::Unsaid, When::Time(..)) => Takes::Wall(SHORT),
            (Self::Length(length), When::Time(..)) => Takes::Length(*length),
            (Self::Until(end), When::Time(_, whose)) => match end {
                When::Time(_, other) if other != whose => Takes::Length(Length {
                    days: 0,
                    seconds: end.second(clock) - start.second(clock),
                }),
                _ => Takes::Wall(between(end)),
            },
        }
    }
}

impl Takes {
    /// The end of an event that begins at `start`, which is the second
    /// `begins`.
    fn end(self, start: &When, begins: Second, clock: &Clock) -> Second {
        let later = |seconds| start.at(moved(start.wall(), seconds)).second(clock);
        let end = match self {
            Self::Days(days) => later(days * DAY),
            Self::Wall(seconds) => later(seconds),
            Self::Length(length) => later(length.days * DAY) + length.seconds,
        };
        if end > begins { end } else { begins + SHORT }
    }

    const fn seconds(self) -> Second {
        match self {
            Self::Days(days) => days * DAY,
            Self::Wall(seconds) => seconds,
            Self::Length(length) => length.days * DAY + length.seconds,
        }
    }
}

fn moved(wall: DateTime, seconds: Second) -> DateTime {
    wall_in_greenwich(greenwich(wall).saturating_add(seconds))
}

/// Something that is different about a series.
#[derive(Debug, Clone)]
pub struct Change {
    /// The one that is not there any more, or the first of them.
    pub which: When,
    pub then: Then,
}

/// What becomes of those behind it.
#[derive(Debug, Clone)]
pub enum Then {
    /// Nothing changes for them.
    GoOn,
    /// They are moved like this one, and are what it is.
    Move(Box<Series>),
    /// They are cancelled as well.
    End,
}

/// An event that is once, or again and again.
#[derive(Debug, Clone)]
pub struct Series {
    pub texts: Arc<Texts>,
    pub first: When,
    pub lasts: Lasts,
    pub repeat: Option<Repeat>,
    /// The last start of a rule that counts them. It is found once, because all
    /// before it have to be looked at.
    pub ends: Option<DateTime>,
    /// More starts (`RDATE`), with how long they take if that is different.
    pub more: Vec<(When, Option<Lasts>)>,
    /// Those that are left out (`EXDATE`).
    pub except: Vec<When>,
    /// All of one name for the program have the same.
    pub changed: Arc<Vec<Change>>,
}

/// One event in the calendar of a home, with the times on the clocks there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// For one of whole days, midnight.
    pub start: OffsetDateTime,
    /// It is over then.
    pub end: OffsetDateTime,
    /// Whether it takes whole days.
    pub all_day: bool,
    pub(super) texts: Arc<Texts>,
    /// Which one of its series it is.
    recurrence_id: Option<String>,
    /// Whether that is written in its texts. It is not for those behind the first
    /// one of a change.
    is_changed_one: bool,
}

impl Event {
    /// What it is.
    #[must_use]
    pub fn summary(&self) -> &str {
        &self.texts.summary
    }

    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.texts.description.as_deref()
    }

    #[must_use]
    pub fn location(&self) -> Option<&str> {
        self.texts.location.as_deref()
    }

    /// What its calendar tells it from others by. All of a series have the
    /// same.
    #[must_use]
    pub fn uid(&self) -> Option<&str> {
        self.texts.uid.as_deref()
    }

    /// Which one of its series it is: the time it was planned for.
    #[must_use]
    pub fn recurrence_id(&self) -> Option<&str> {
        let own = self.texts.recurrence_id.as_deref();
        let own = own.filter(|_| self.is_changed_one);
        own.or(self.recurrence_id.as_deref())
    }

    /// The rule by which it repeats, as its calendar has it.
    #[must_use]
    pub fn rrule(&self) -> Option<&str> {
        self.texts.rrule.as_deref()
    }

    /// Whether it is certain, if its calendar says so: `confirmed` or
    /// `tentative`.
    #[must_use]
    pub fn status(&self) -> Option<&str> {
        self.texts.status.map(|status| match status {
            Status::Confirmed => "confirmed",
            Status::Tentative => "tentative",
        })
    }

    /// `2027-01-05` for one of whole days, and else `2027-01-05T09:00:00+03:00`.
    #[must_use]
    pub fn start_text(&self) -> String {
        self.shown(self.start)
    }

    /// The same for its end.
    #[must_use]
    pub fn end_text(&self) -> String {
        self.shown(self.end)
    }

    fn shown(&self, moment: OffsetDateTime) -> String {
        let day = format_description!("[year]-[month]-[day]");
        let time = format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second][offset_hour sign:mandatory]:[offset_minute]"
        );
        let shown = if self.all_day {
            moment.format(&day)
        } else {
            moment.format(&time)
        };
        shown.unwrap_or_default()
    }
}

/// From when to when somebody wants to know, and how many of each series at
/// most.
#[derive(Debug, Clone, Copy)]
pub struct Asked<'e> {
    pub from: Second,
    pub to: Second,
    pub most: usize,
    pub effort: &'e Effort,
}

/// Seconds, and for something that is given as a day, days.
struct Moments {
    seconds: HashSet<Second>,
    days: HashSet<DateTime>,
}

impl Moments {
    fn of<'w>(whens: impl Iterator<Item = &'w When>, clock: &Clock) -> Self {
        let mut moments = Self {
            seconds: HashSet::new(),
            days: HashSet::new(),
        };
        for when in whens {
            if when.is_day() {
                moments.days.insert(when.wall());
            } else {
                moments.seconds.insert(when.second(clock));
            }
        }
        moments
    }

    fn has(&self, when: &When, second: Second) -> bool {
        let day = when.wall().date().at(0, 0, 0, 0);
        self.seconds.contains(&second) || self.days.contains(&day)
    }
}

impl Series {
    pub fn repeats(&self) -> bool {
        self.repeat.is_some() || !self.more.is_empty()
    }

    /// Those that are at some time between `from` and `to`, the first ones
    /// first.
    pub fn events(&self, clock: &Clock, asked: Asked<'_>) -> Vec<Event> {
        let takes = self.lasts.takes(&self.first, clock);
        let single = self
            .changed
            .iter()
            .filter(|one| matches!(one.then, Then::GoOn));
        let gone = self.except.iter().chain(single.map(|one| &one.which));
        let gone = Moments::of(gone, clock);
        let mut behind = Vec::new();
        for change in self.changed.iter() {
            let instead = match &change.then {
                Then::GoOn => continue,
                Then::Move(series) => Some(&**series),
                Then::End => None,
            };
            behind.push((change.which.second(clock), change, instead));
        }
        behind.sort_by_key(|(second, ..)| *second);
        let event = |start: &When, takes: Takes| {
            let begins = start.second(clock);
            if self.repeats() && gone.has(start, begins) {
                return None;
            }
            let place = behind.partition_point(|(second, ..)| *second <= begins);
            let change = place.checked_sub(1).and_then(|place| behind.get(place));
            let id = self.repeats().then(|| start.wall());
            let Some((_, change, instead)) = change else {
                return Some(self.at(start, begins, takes, id, clock));
            };
            let instead = (*instead)?;
            let later = greenwich(start.wall()) - greenwich(change.which.wall());
            let start = instead.first.at(moved(instead.first.wall(), later));
            let takes = instead.lasts.takes(&instead.first, clock);
            let mut event = instead.at(&start, start.second(clock), takes, id, clock);
            event.is_changed_one = later == 0;
            Some(event)
        };
        let is_asked = |event: &Event| {
            event.end.unix_timestamp() > asked.from && event.start.unix_timestamp() < asked.to
        };
        let mut events = Vec::new();
        match &self.repeat {
            None => events.extend(event(&self.first, takes).filter(is_asked)),
            Some(repeat) => {
                // A change can bring them from outside into this time.
                let moved = behind.iter().filter_map(|(_, change, instead)| {
                    let instead = (*instead)?;
                    let other = instead.lasts.takes(&instead.first, clock).seconds();
                    let by = greenwich(instead.first.wall()) - greenwich(change.which.wall());
                    Some(by.abs() + other.max(0))
                });
                let moved = moved.max().unwrap_or(0);
                let is_near = repeat.is_short() && !self.first.is_day();
                let far = if is_near { NEAR } else { FAR } + moved;
                let before = far + SHORT + takes.seconds().max(0);
                let wall = |second| self.first.wall_at(second, clock);
                let since = wall(asked.from.saturating_sub(before));
                let mut last = wall(asked.to.saturating_add(far));
                let is_over = self.ends.is_some_and(|ends| ends < since);
                let until = repeat.until.map(|until| self.last(until, clock));
                if let Some(until) = until {
                    last = last.min(wall(until.saturating_add(far)));
                }
                let starts = repeat.starts(self.first.wall(), since, last, asked.effort);
                let mut before = None;
                // Several hours of a whole day are still one day.
                let starts = starts.filter(|wall| {
                    let day = wall.date();
                    !self.first.is_day() || before.replace(day) != Some(day)
                });
                let starts = starts.map(|wall| self.first.at(wall));
                let starts =
                    starts.take_while(|start| until.is_none_or(|last| start.second(clock) <= last));
                let found = starts.filter_map(|start| event(&start, takes).filter(is_asked));
                events.extend(found.take(if is_over { 0 } else { asked.most }));
            }
        }
        if !self.more.is_empty() {
            let more = self.more.iter().filter_map(|(start, lasts)| {
                let takes = lasts
                    .as_ref()
                    .map_or(takes, |lasts| lasts.takes(start, clock));
                event(start, takes).filter(is_asked)
            });
            events.extend(more);
            events.sort_by_key(|event| (event.start, event.end));
            events.dedup_by_key(|event| event.start);
        }
        events
    }

    fn at(
        &self,
        start: &When,
        begins: Second,
        takes: Takes,
        id: Option<DateTime>,
        clock: &Clock,
    ) -> Event {
        let is_day = start.is_day();
        Event {
            start: shown(clock, begins),
            end: shown(clock, takes.end(start, begins, clock)),
            all_day: is_day,
            texts: self.texts.clone(),
            is_changed_one: true,
            recurrence_id: id.map(|wall| {
                let form = if self.first.is_day() {
                    "%Y%m%d"
                } else {
                    "%Y%m%dT%H%M%S"
                };
                wall.strftime(form).to_string()
            }),
        }
    }

    /// The last second in which one of the series can begin.
    fn last(&self, until: Until, clock: &Clock) -> Second {
        match until {
            Until::Day(day) => self.first.at(day.at(23, 59, 59, 0)).second(clock),
            // A calendar that has the end in Greenwich and the event on a day
            // means the day.
            Until::Utc(wall) | Until::Wall(wall) if self.first.is_day() => {
                When::Day(wall.date()).second(clock)
            }
            Until::Utc(wall) => When::Time(wall, Whose::Greenwich).second(clock),
            Until::Wall(wall) => self.first.at(wall).second(clock),
        }
    }
}
