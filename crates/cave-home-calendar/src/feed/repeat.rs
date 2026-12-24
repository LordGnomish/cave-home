// SPDX-License-Identifier: Apache-2.0
//! How an event repeats: `RRULE` of RFC 5545, section 3.3.10.
//!
//! Everything here goes by what a clock on the wall shows. Which moment that
//! is depends on the zone of the event, and is found out by whoever asks.
//!
//! The RFC leaves some rules open, and some that it rules out are written all
//! the same. The answers are those of python-dateutil then, which Home
//! Assistant asks:
//!
//! - The first start counts only if the rule meets it.
//! - The first week of a weekly rule begins with the first start, for
//!   `BYSETPOS` as well.
//! - A number in front of a day (`2MO`) means nothing in a rule that is
//!   neither monthly nor yearly.
//!
//! dateutil is asked in `tests/tools/repeats.py`.

use jiff::Span;
use jiff::civil::{Date, DateTime, Time, Weekday};
use std::cell::Cell;

/// How many days are looked at for one rule. Every day of eight hundred years
/// is less.
const MOST_STEPS: i64 = 300_000;

/// How many of them a look at the clock counts for, which takes longer. So one
/// for every second is followed for eight hours.
const CLOCK: i64 = 10;

/// The most starts of one round. A rule with more is not followed.
const MOST_OF_A_ROUND: usize = 100_000;

/// How long the lists of a rule can be until looking at a day counts twice.
const LONG_LIST: usize = 50;

/// How often a rule comes round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Often {
    Yearly,
    Monthly,
    Weekly,
    Daily,
    Hourly,
    Minutely,
    Secondly,
}

/// The last start of a rule, as it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    /// Every start on this day still counts.
    Day(Date),
    /// By the clock of the event.
    Wall(DateTime),
    /// By that of Greenwich.
    Utc(DateTime),
}

/// An `RRULE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repeat {
    often: Often,
    interval: i64,
    pub count: Option<u32>,
    pub until: Option<Until>,
    months: Vec<i16>,
    weeks: Vec<i16>,
    year_days: Vec<i16>,
    month_days: Vec<i16>,
    /// Each with which of them it is in the month or the year, 0 for all.
    week_days: Vec<(i16, Weekday)>,
    hours: Vec<i8>,
    minutes: Vec<i8>,
    seconds: Vec<i8>,
    places: Vec<i16>,
    week_start: Weekday,
}

const DAYS: [(&str, Weekday); 7] = [
    ("MO", Weekday::Monday),
    ("TU", Weekday::Tuesday),
    ("WE", Weekday::Wednesday),
    ("TH", Weekday::Thursday),
    ("FR", Weekday::Friday),
    ("SA", Weekday::Saturday),
    ("SU", Weekday::Sunday),
];

fn week_day(text: &str) -> Option<Weekday> {
    let found = DAYS.iter().find(|(name, _)| *name == text);
    found.map(|(_, day)| *day)
}

/// The whole numbers in `text`, each between 1 and `last` or, where that is
/// allowed, between -`last` and -1.
fn signed(text: &str, last: i16) -> Option<Vec<i16>> {
    let numbers = text.split(',').map(|text| {
        let number: i16 = text.trim().parse().ok()?;
        (number != 0 && (-last..=last).contains(&number)).then_some(number)
    });
    let mut numbers = numbers.collect::<Option<Vec<_>>>()?;
    numbers.sort_unstable();
    numbers.dedup();
    Some(numbers)
}

fn from_zero(text: &str, last: i8) -> Option<Vec<i8>> {
    let numbers = text.split(',').map(|text| {
        let number: i8 = text.trim().parse().ok()?;
        (0..=last).contains(&number).then_some(number)
    });
    let mut numbers = numbers.collect::<Option<Vec<_>>>()?;
    numbers.sort_unstable();
    numbers.dedup();
    Some(numbers)
}

fn week_days(text: &str) -> Option<Vec<(i16, Weekday)>> {
    let days = text.split(',').map(|text| {
        let text = text.trim();
        let (number, day) = text.split_at_checked(text.len().checked_sub(2)?)?;
        let day = week_day(day)?;
        if number.is_empty() {
            return Some((0, day));
        }
        let number: i16 = number.parse().ok()?;
        (number != 0 && (-53..=53).contains(&number)).then_some((number, day))
    });
    let mut days = days.collect::<Option<Vec<_>>>()?;
    days.sort_unstable_by_key(|(number, day)| (*number, day.to_monday_zero_offset()));
    days.dedup();
    Some(days)
}

impl Repeat {
    /// Reads `text`, the end of the rule with `until`.
    ///
    /// # Errors
    /// The part of it that makes no sense.
    pub fn read(text: &str, until: impl Fn(&str) -> Option<Until>) -> Result<Self, String> {
        let text = text.trim().to_ascii_uppercase();
        let mut often = None;
        let mut rule = Self {
            often: Often::Daily,
            interval: 1,
            count: None,
            until: None,
            months: Vec::new(),
            weeks: Vec::new(),
            year_days: Vec::new(),
            month_days: Vec::new(),
            week_days: Vec::new(),
            hours: Vec::new(),
            minutes: Vec::new(),
            seconds: Vec::new(),
            places: Vec::new(),
            week_start: Weekday::Monday,
        };
        for part in text.split(';').filter(|part| !part.trim().is_empty()) {
            let (name, value) = part.split_once('=').ok_or(part)?;
            let value = value.trim();
            let is_read = match name.trim() {
                "FREQ" => {
                    often = Some(often_of(value).ok_or(part)?);
                    Some(())
                }
                "INTERVAL" => value.parse::<u32>().ok().filter(|n| *n > 0).map(|number| {
                    rule.interval = i64::from(number);
                }),
                "COUNT" => value.parse::<u32>().ok().map(|n| rule.count = Some(n)),
                "UNTIL" => until(value).map(|until| rule.until = Some(until)),
                "BYMONTH" => signed(value, 12)
                    .filter(|months| months.iter().all(|month| *month > 0))
                    .map(|months| rule.months = months),
                "BYWEEKNO" => signed(value, 53).map(|weeks| rule.weeks = weeks),
                "BYYEARDAY" => signed(value, 366).map(|days| rule.year_days = days),
                "BYMONTHDAY" => signed(value, 31).map(|days| rule.month_days = days),
                "BYDAY" => week_days(value).map(|days| rule.week_days = days),
                "BYHOUR" => from_zero(value, 23).map(|hours| rule.hours = hours),
                "BYMINUTE" => from_zero(value, 59).map(|minutes| rule.minutes = minutes),
                "BYSECOND" => from_zero(value, 59).map(|seconds| rule.seconds = seconds),
                "BYSETPOS" => signed(value, 366).map(|places| rule.places = places),
                "WKST" => week_day(value).map(|day| rule.week_start = day),
                // A part that this does not know would make the days wrong.
                name if name.starts_with("X-") => Some(()),
                _ => None,
            };
            is_read.ok_or(part)?;
        }
        rule.often = often.ok_or(text.as_str())?;
        Ok(rule)
    }

    /// Its starts from `since` on, in their order, when the event starts first
    /// at `start`. `last` is the last one that anybody wants to know: without
    /// it, a rule that nothing meets would be followed for ever.
    pub fn starts<'r>(
        &'r self,
        start: DateTime,
        since: DateTime,
        last: DateTime,
        effort: &'r Effort,
    ) -> Starts<'r> {
        let mut days = Days {
            in_months: self.months.clone(),
            of_month: self.month_days.clone(),
            of_week: self.week_days.clone(),
        };
        let says_no_day = self.weeks.is_empty()
            && self.year_days.is_empty()
            && self.month_days.is_empty()
            && self.week_days.is_empty();
        if says_no_day {
            match self.often {
                Often::Yearly => {
                    if days.in_months.is_empty() {
                        days.in_months.push(i16::from(start.month()));
                    }
                    days.of_month.push(i16::from(start.day()));
                }
                Often::Monthly => days.of_month.push(i16::from(start.day())),
                Often::Weekly => days.of_week.push((0, start.weekday())),
                _ => {}
            }
        }
        if self.often > Often::Monthly {
            for (number, _) in &mut days.of_week {
                *number = 0;
            }
        }
        let times = if self.often < Often::Hourly {
            self.times(start.time(), effort)
        } else {
            Vec::new()
        };
        let lists = days.in_months.len()
            + days.of_month.len()
            + days.of_week.len()
            + self.year_days.len()
            + self.weeks.len();
        let of_a_day = i64::try_from(lists / LONG_LIST).unwrap_or(MOST_STEPS) + 1;
        Starts {
            rule: self,
            days,
            times,
            start,
            since,
            last,
            round: if self.count.is_some() {
                0
            } else {
                self.first_round(start, since)
            },
            left: self.count,
            found: Vec::new().into_iter(),
            steps: 0,
            of_a_day,
            effort,
        }
    }

    /// Whether it repeats more often than daily.
    pub fn is_short(&self) -> bool {
        self.often > Often::Daily
    }

    /// The last start of a rule that counts them, if it can be found.
    pub fn last(&self, start: DateTime, effort: &Effort) -> Option<DateTime> {
        self.count?;
        let mut starts = self.starts(start, start, DateTime::MAX, effort);
        let last = starts.by_ref().last();
        // Another end than the last one to count is none of the rule.
        last.filter(|_| starts.left == Some(0))
    }

    /// The times that this meets on a day or, if a round is shorter, in the hour,
    /// the minute or the second of `given`. That is also taken for what the rule
    /// does not say.
    fn times(&self, given: Time, effort: &Effort) -> Vec<Time> {
        let or = |said: &[i8], given: i8, shorter: Often| {
            if said.is_empty() || self.often >= shorter {
                vec![given]
            } else {
                said.to_vec()
            }
        };
        let hours = or(&self.hours, given.hour(), Often::Hourly);
        let minutes = or(&self.minutes, given.minute(), Often::Minutely);
        let seconds = or(&self.seconds, given.second(), Often::Secondly);
        // Not more than there are seconds in a day.
        let count = hours.len() * minutes.len() * seconds.len();
        if !effort.spend(i64::try_from(count).map_or(MOST_STEPS, |count| count - 1)) {
            return Vec::new();
        }
        let mut times = Vec::with_capacity(count);
        for hour in hours {
            for minute in &minutes {
                let time = |second: &i8| Time::new(hour, *minute, *second, 0).ok();
                times.extend(seconds.iter().filter_map(time));
            }
        }
        times
    }

    /// The seconds of a round, for those that are shorter than a day.
    const fn seconds_of_round(&self) -> i64 {
        self.interval
            * match self.often {
                Often::Hourly => 3600,
                Often::Minutely => 60,
                _ => 1,
            }
    }

    /// A round that is not behind the one with `since` in it.
    fn first_round(&self, start: DateTime, since: DateTime) -> i64 {
        if since <= start {
            return 0;
        }
        let years = i64::from(since.year()) - i64::from(start.year());
        let days = days_between(start.date(), since.date());
        let round = match self.often {
            Often::Yearly => years / self.interval,
            Often::Monthly => {
                let months = i64::from(since.month()) - i64::from(start.month());
                (years * 12 + months) / self.interval
            }
            Often::Weekly => days / 7 / self.interval,
            Often::Daily => days / self.interval,
            _ => start.duration_until(since).as_secs() / self.seconds_of_round(),
        };
        (round - 1).max(0)
    }
}

fn often_of(text: &str) -> Option<Often> {
    Some(match text {
        "YEARLY" => Often::Yearly,
        "MONTHLY" => Often::Monthly,
        "WEEKLY" => Often::Weekly,
        "DAILY" => Often::Daily,
        "HOURLY" => Often::Hourly,
        "MINUTELY" => Often::Minutely,
        "SECONDLY" => Often::Secondly,
        _ => return None,
    })
}

/// What a rule says about days, with what follows from the first start.
struct Days {
    in_months: Vec<i16>,
    of_month: Vec<i16>,
    of_week: Vec<(i16, Weekday)>,
}

/// How much can still be done for one question about a whole calendar. Without
/// a limit, a calendar with some thousand odd rules would keep a home busy.
#[derive(Debug)]
pub struct Effort {
    left: Cell<i64>,
    is_short: Cell<bool>,
}

impl Effort {
    /// For one question.
    pub const fn new() -> Self {
        Self::of(10)
    }

    /// For all time zones that one calendar describes.
    pub const fn of_zones() -> Self {
        Self::of(60)
    }

    const fn of(rules: i64) -> Self {
        Self {
            left: Cell::new(rules * MOST_STEPS),
            is_short: Cell::new(false),
        }
    }

    /// Returns whether there was still something left.
    fn spend(&self, steps: i64) -> bool {
        let left = self.left.get();
        self.left.set(left.saturating_sub(steps));
        if left < 0 {
            self.is_short.set(true);
        }
        left >= 0
    }

    /// Whether something was left out because it would have taken too long.
    pub fn is_short(&self) -> bool {
        self.is_short.get()
    }
}

/// The starts of a rule.
pub struct Starts<'r> {
    rule: &'r Repeat,
    days: Days,
    /// For a rule whose rounds are at least a day long.
    times: Vec<Time>,
    start: DateTime,
    since: DateTime,
    last: DateTime,
    /// The one that comes next.
    round: i64,
    /// How many starts there are still, if the rule counts them.
    left: Option<u32>,
    /// What is left of the last round.
    found: std::vec::IntoIter<DateTime>,
    /// How many days or times it has looked at.
    steps: i64,
    /// How many of them looking at one day counts for.
    of_a_day: i64,
    effort: &'r Effort,
}

impl Iterator for Starts<'_> {
    type Item = DateTime;

    fn next(&mut self) -> Option<DateTime> {
        loop {
            for found in self.found.by_ref() {
                if found < self.start {
                    continue;
                }
                if let Some(left) = &mut self.left {
                    *left = left.checked_sub(1)?;
                }
                if found > self.last {
                    return None;
                }
                if found >= self.since {
                    return Some(found);
                }
            }
            if self.left == Some(0) {
                return None;
            }
            let round = self.look()?;
            self.found = round.into_iter();
        }
    }
}

impl Starts<'_> {
    /// The starts of the next round. `None` behind the last one.
    fn look(&mut self) -> Option<Vec<DateTime>> {
        if self.steps > MOST_STEPS || self.effort.left.get() < 0 {
            self.effort.is_short.set(true);
            return None;
        }
        let rounds = self.round.checked_mul(self.rule.interval)?;
        self.round += 1;
        let first = self.start.date();
        let (from, to) = match self.rule.often {
            Often::Yearly => {
                let year = i64::from(first.year()).checked_add(rounds)?;
                let year = i16::try_from(year).ok()?;
                let first = Date::new(year, 1, 1).ok()?;
                (first, first.last_of_year())
            }
            Often::Monthly => {
                let months = i64::from(first.month()) - 1 + rounds;
                let year = i64::from(first.year()).checked_add(months / 12)?;
                let month = i8::try_from(months % 12 + 1).ok()?;
                let first = Date::new(i16::try_from(year).ok()?, month, 1).ok()?;
                (first, first.last_of_month())
            }
            Often::Weekly => {
                let into = first.weekday().since(self.rule.week_start);
                let week = first.checked_sub(Span::new().days(into)).ok()?;
                let week = later(week, rounds.checked_mul(7)?)?;
                (week.max(first), later(week, 6)?)
            }
            Often::Daily => {
                let day = later(first, rounds)?;
                (day, day)
            }
            _ => return self.look_at_the_clock(),
        };
        if from > self.last.date() {
            return None;
        }
        self.spend((days_between(from, to) + 1) * self.of_a_day);
        let mut days = Vec::new();
        let mut day = from;
        while day <= to {
            if self.has(day) {
                days.push(day);
            }
            let Ok(next) = day.tomorrow() else { break };
            day = next;
        }
        let times = std::mem::take(&mut self.times);
        let chosen = self.choose(&days, &times);
        self.times = times;
        chosen
    }

    /// What of this round counts, or `None` if that is too much.
    fn choose(&mut self, days: &[Date], times: &[Time]) -> Option<Vec<DateTime>> {
        let places = &self.rule.places;
        let mut count = days.len().saturating_mul(times.len());
        if !places.is_empty() {
            count = count.min(places.len());
        }
        if count > MOST_OF_A_ROUND {
            self.effort.is_short.set(true);
            return None;
        }
        // Those days were counted when they were looked at.
        let more = count.saturating_sub(days.len());
        self.spend(i64::try_from(more).unwrap_or(MOST_STEPS));
        Some(chosen(days, times, places))
    }

    fn spend(&mut self, steps: i64) {
        self.steps = self.steps.saturating_add(steps);
        self.effort.spend(steps);
    }

    /// The same for a rule whose rounds are shorter than a day.
    fn look_at_the_clock(&mut self) -> Option<Vec<DateTime>> {
        let rule = self.rule;
        let seconds = (self.round - 1).checked_mul(rule.seconds_of_round())?;
        let passed = jiff::SignedDuration::from_secs(seconds);
        let now = self.start.checked_add(passed).ok()?;
        self.spend(CLOCK);
        let begins = match rule.often {
            Often::Hourly => now.with().minute(0).second(0).build().ok()?,
            Often::Minutely => now.with().second(0).build().ok()?,
            _ => now,
        };
        if begins > self.last {
            return None;
        }
        let is_one_of = |said: &[i8], shown: i8| said.is_empty() || said.contains(&shown);
        let is_met = is_one_of(&rule.hours, now.hour())
            && (rule.often < Often::Minutely || is_one_of(&rule.minutes, now.minute()))
            && (rule.often < Often::Secondly || is_one_of(&rule.seconds, now.second()));
        if !self.has(now.date()) {
            // The rest of this day is none either.
            let left = 86_400 - seconds_of_day(now);
            self.round += (left - 1) / rule.seconds_of_round();
            return Some(Vec::new());
        }
        if !is_met {
            if rule.often > Often::Hourly && !is_one_of(&rule.hours, now.hour()) {
                // And the rest of this hour.
                let left = 3600 - seconds_of_day(now) % 3600;
                self.round += (left - 1) / rule.seconds_of_round();
            }
            return Some(Vec::new());
        }
        let at = rule.times(now.time(), self.effort);
        self.choose(&[now.date()], &at)
    }

    /// Whether the rule has starts on `day`.
    fn has(&self, day: Date) -> bool {
        let days = &self.days;
        if !days.in_months.is_empty() && !days.in_months.contains(&i16::from(day.month())) {
            return false;
        }
        let from_the_end = |place: i16, length: i16| place - length - 1;
        let is_in = |said: &[i16], place: i16, length: i16| {
            said.is_empty() || said.contains(&place) || said.contains(&from_the_end(place, length))
        };
        let (of_month, of_year) = (i16::from(day.day()), day.day_of_year());
        let (month, year) = (i16::from(day.days_in_month()), day.days_in_year());
        is_in(&days.of_month, of_month, month)
            && is_in(&self.rule.year_days, of_year, year)
            && (self.rule.weeks.is_empty() || self.has_week(day))
            && self.has_week_day(day)
    }

    fn has_week_day(&self, day: Date) -> bool {
        let said = &self.days.of_week;
        if said.is_empty() {
            return true;
        }
        let is_in_month = self.rule.often == Often::Monthly || !self.days.in_months.is_empty();
        let (place, length) = if is_in_month {
            (i16::from(day.day()), i16::from(day.days_in_month()))
        } else {
            (day.day_of_year(), day.days_in_year())
        };
        let from_start = (place - 1) / 7 + 1;
        let from_end = -((length - place) / 7 + 1);
        said.iter().any(|(number, week_day)| {
            *week_day == day.weekday() && (*number == 0 || [from_start, from_end].contains(number))
        })
    }

    /// Whether `day` is in one of the weeks of the rule. The first week of a
    /// year is the first with four days in it.
    fn has_week(&self, day: Date) -> bool {
        let said = &self.rule.weeks;
        let (first, weeks) = self.weeks_of(day.first_of_year());
        let place = day.day_of_year() - 1 - first;
        if place < 0 {
            // It belongs to the last week of the year before.
            let before = day.first_of_year().yesterday().ok();
            let last = before.map(|before| self.weeks_of(before.first_of_year()).1);
            return said.contains(&-1) || last.is_some_and(|last| said.contains(&last));
        }
        let week = place / 7 + 1;
        if week > weeks {
            // And this to the first week of the next one.
            return said.contains(&1);
        }
        said.contains(&week) || said.contains(&(week - weeks - 1))
    }

    /// How many days into the year that begins with `first_day` its first week
    /// begins, and how many weeks it has.
    fn weeks_of(&self, first_day: Date) -> (i16, i16) {
        let into = i16::from(first_day.weekday().since(self.rule.week_start));
        let first = if into <= 3 { -into } else { 7 - into };
        let days = first_day.days_in_year() - first;
        (first, days / 7 + i16::from(days % 7 >= 4))
    }
}

fn seconds_of_day(moment: DateTime) -> i64 {
    let (hours, minutes) = (i64::from(moment.hour()), i64::from(moment.minute()));
    (hours * 60 + minutes) * 60 + i64::from(moment.second())
}

fn days_between(from: Date, to: Date) -> i64 {
    from.duration_until(to).as_hours() / 24
}

fn later(day: Date, days: i64) -> Option<Date> {
    let days = Span::new().try_days(days).ok()?;
    day.checked_add(days).ok()
}

/// Every one of `times` on each of `days`, or those at the `places` in this
/// row, counted from 1 or from the end.
fn chosen(days: &[Date], times: &[Time], places: &[i16]) -> Vec<DateTime> {
    let length = days.len() * times.len();
    let at = |place: usize| {
        let day = days.get(place / times.len())?;
        Some(day.to_datetime(*times.get(place % times.len())?))
    };
    if places.is_empty() {
        return (0..length).filter_map(at).collect();
    }
    let place = |place: &i16| {
        let number = usize::from(place.unsigned_abs());
        if *place > 0 {
            Some(number - 1).filter(|place| *place < length)
        } else {
            length.checked_sub(number)
        }
    };
    let mut places: Vec<usize> = places.iter().filter_map(place).collect();
    places.sort_unstable();
    places.dedup();
    places.into_iter().filter_map(at).collect()
}
