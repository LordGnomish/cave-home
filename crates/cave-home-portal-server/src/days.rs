// SPDX-License-Identifier: Apache-2.0
//! What is in the calendars of the home for the next days.
//!
//! The calendars are asked like by a rule, with `calendar.get_events`, one after
//! the other: one that does not answer leaves the others as they are. A group is
//! not asked, because the calendars in it are.

use cave_home_hub::{Clock, Home, State};
use cave_home_portal::page::{Day, Planned};
use serde_json::{Value, json};
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, OffsetDateTime};

/// How many days there are on the page, with today.
const DAYS: u32 = 14;

/// The most entries on the page. A family has no use for more, and a calendar
/// from the internet can have any number.
const MOST: usize = 500;

/// The most characters of a name or a place. The page is not the place for a
/// whole letter.
const LONGEST: usize = 200;

/// The state of a calendar that nobody has read yet.
const UNAVAILABLE: &str = "unavailable";

/// The minutes of a day.
const WHOLE_DAY: u16 = 24 * 60;

/// The minutes at which something begins and ends on a day. It may have begun
/// before, or go on over midnight; with neither it is there all day.
type Times = (Option<u16>, Option<u16>);

/// What the page shows (`cave_home_portal::page::DaysView`).
pub struct Ahead {
    pub days: Vec<Day>,
    /// The names of the calendars that have not answered.
    pub silent: Vec<String>,
    pub is_all: bool,
}

/// Something in a calendar.
struct Event {
    span: Span,
    /// Without the time.
    entry: Planned,
}

/// When something is, by the clock of the home.
#[derive(Clone, Copy)]
struct Span {
    first: Date,
    last: Date,
    /// The minute of the first day at which it begins.
    from: u16,
    /// The minute of the last day at which it ends.
    until: u16,
}

/// The calendars of `home`, without the groups of them. A group names what is in it,
/// but not before one of these has been read.
fn calendars(home: &Home) -> Vec<State> {
    let mut all = home.states().all(Some("calendar"));
    all.retain(|calendar| !calendar.attributes.contains_key("entity_id"));
    all
}

/// Whether `home` has a calendar.
pub fn are_there(home: &Home) -> bool {
    !calendars(home).is_empty()
}

/// Ask every calendar of `home`.
pub async fn of(home: &Home) -> Ahead {
    let calendars = calendars(home);
    let today = home.clock().now().date();
    let mut silent = Vec::new();
    let mut events = Vec::new();
    for calendar in &calendars {
        // The home would write a line into the log each time that it is asked
        // for one that is not available.
        let answer = if calendar.state == UNAVAILABLE {
            None
        } else {
            ask(home, &calendar.entity_id).await
        };
        let Some(answer) = answer else {
            silent.push(calendar.name());
            continue;
        };
        let name = (calendars.len() > 1).then(|| calendar.name());
        let read = answer.iter();
        events.extend(read.filter_map(|event| Event::read(event, home.clock(), name.as_deref())));
    }
    let (days, is_all) = sorted(today, &events);
    Ahead {
        days,
        silent,
        is_all,
    }
}

/// The events of the calendar `id` from now on, `None` if it does not say.
async fn ask(home: &Home, id: &str) -> Option<Vec<Value>> {
    let data = json!({
        "entity_id": id,
        // Until the last day is over, whatever time it is now, and also when
        // the clocks are changed in between.
        "duration": { "days": DAYS + 1 },
    });
    let services = home.services();
    let answer = services.call("calendar", "get_events", Some(data), None, true);
    match answer.await.ok()??.get_mut(id)?.get_mut("events")?.take() {
        Value::Array(events) => Some(events),
        _ => None,
    }
}

impl Event {
    /// `event` as the service says it, in `calendar`. One without a time that
    /// anybody can read is left out.
    fn read(event: &Value, clock: &Clock, calendar: Option<&str>) -> Option<Self> {
        let text = |name: &str| event.get(name).and_then(Value::as_str);
        let entry = Planned {
            from: None,
            until: None,
            name: cut(text("summary").unwrap_or_default()),
            place: text("location")
                .filter(|place| !place.trim().is_empty())
                .map(cut),
            calendar: calendar.map(cut),
            is_certain: text("status") != Some("TENTATIVE"),
        };
        let span = Span::read(text("start")?, text("end")?, clock)?;
        Some(Self { span, entry })
    }
}

/// The beginning of `text`, with a mark if that is not all of it.
pub fn cut(text: &str) -> String {
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", text.get(..end).unwrap_or_default().trim_end()),
        None => text.to_owned(),
    }
}

impl Span {
    /// From `start` to `end`: two days, of which the second one is not part of
    /// it, or two moments.
    fn read(start: &str, end: &str, clock: &Clock) -> Option<Self> {
        // A moment has a day in front as well, so it goes first.
        let day = |text| Some((Date::parse(text, &Iso8601::DATE).ok()?, 0));
        let moment = |text| {
            let moment = OffsetDateTime::parse(text, &Rfc3339).ok()?;
            let moment = clock.show(moment);
            let minute = u16::from(moment.hour()) * 60 + u16::from(moment.minute());
            Some((moment.date(), minute))
        };
        let (first, from) = moment(start).or_else(|| day(start))?;
        let (last, until) = moment(end).or_else(|| day(end))?;
        // What ends at midnight is not on the day that begins then.
        let (last, until) = match last.previous_day() {
            Some(before) if until == 0 && first < last => (before, WHOLE_DAY),
            _ => (last, until),
        };
        Some(Self {
            first,
            last,
            from,
            until,
        })
    }

    /// The minutes at which it begins and ends on `day`, `None` if it is not on
    /// that day.
    fn on(self, day: Date) -> Option<Times> {
        if day < self.first || self.last < day {
            return None;
        }
        let from = (day == self.first).then_some(self.from);
        let until = (day == self.last).then_some(self.until);
        if from.unwrap_or(0) == 0 && until.unwrap_or(WHOLE_DAY) == WHOLE_DAY {
            return Some((None, None));
        }
        Some((from, until))
    }
}

/// `minute` of a day as an hour and a minute. The end of a day is 0:00.
fn clock_time(minute: u16) -> (u8, u8) {
    let part = |number: u16| u8::try_from(number).unwrap_or_default();
    (part(minute / 60 % 24), part(minute % 60))
}

/// `events` on the days from `today` on, and whether that is all of them.
fn sorted(today: Date, events: &[Event]) -> (Vec<Day>, bool) {
    let (mut shown, mut left, mut is_all) = (Vec::new(), MOST, true);
    let days = std::iter::successors(Some(today), |day| day.next_day());
    for (days_ahead, day) in (0..DAYS).zip(days) {
        let on_it = events.iter().filter_map(|event| {
            let times = event.span.on(day)?;
            Some((times, &event.entry))
        });
        let mut on_it: Vec<(Times, &Planned)> = on_it.collect();
        // What is there all day comes first, and then what has begun before.
        // What begins at the same time stays in the order of the calendars.
        on_it.sort_by_key(|((from, until), _)| (from.is_some() || until.is_some(), *from));
        is_all &= on_it.len() <= left;
        on_it.truncate(left);
        left -= on_it.len();
        if on_it.is_empty() {
            continue;
        }
        let entries = on_it.into_iter().map(|((from, until), entry)| Planned {
            from: from.map(clock_time),
            until: until.map(clock_time),
            ..entry.clone()
        });
        shown.push(Day {
            days_ahead,
            weekday: day.weekday().number_from_monday(),
            day: day.day(),
            month: day.month().into(),
            entries: entries.collect(),
        });
    }
    (shown, is_all)
}

#[cfg(test)]
mod tests {
    use super::{Event, LONGEST, MOST, sorted};
    use crate::testing::TestResult;
    use cave_home_hub::Clock;
    use cave_home_portal::page::Day;
    use serde_json::{Value, json};
    use time::Date;
    use time::macros::date;

    const TODAY: Date = date!(2026 - 12 - 24);

    /// The page of [`TODAY`] with `events`, by the clock of Berlin.
    fn page(
        events: &[Value],
    ) -> Result<(Vec<Day>, bool), Box<dyn std::error::Error + Send + Sync>> {
        let clock = Clock::system().in_zone("Europe/Berlin")?;
        let events = events.iter();
        let events: Vec<_> = events
            .filter_map(|event| Event::read(event, &clock, None))
            .collect();
        Ok(sorted(TODAY, &events))
    }

    fn event(start: &str, end: &str) -> Value {
        json!({ "summary": "x", "start": start, "end": end })
    }

    /// How many days ahead, when it begins and when it ends.
    type Seen = (u32, Option<(u8, u8)>, Option<(u8, u8)>);

    fn seen(events: &[Value]) -> Result<Vec<Seen>, Box<dyn std::error::Error + Send + Sync>> {
        let (days, is_all) = page(events)?;
        assert!(is_all);
        let entries = days.iter().flat_map(|day| {
            let entries = day.entries.iter();
            entries.map(|entry| (day.days_ahead, entry.from, entry.until))
        });
        Ok(entries.collect())
    }

    #[test]
    fn something_is_on_each_of_its_days() -> TestResult {
        for (start, end, expected) in [
            // The day at the end is not part of it.
            ("2026-12-25", "2026-12-26", vec![(1, None, None)]),
            (
                "2026-12-20",
                "2026-12-26",
                vec![(0, None, None), (1, None, None)],
            ),
            (
                "2026-12-25T09:00:00+01:00",
                "2026-12-25T10:30:00+01:00",
                vec![(1, Some((9, 0)), Some((10, 30)))],
            ),
            // It counts by the clock of the home.
            (
                "2026-12-25T23:30:00+00:00",
                "2026-12-26T00:30:00+00:00",
                vec![(2, Some((0, 30)), Some((1, 30)))],
            ),
            (
                "2026-12-25T22:00:00+01:00",
                "2026-12-27T02:00:00+01:00",
                vec![
                    (1, Some((22, 0)), None),
                    (2, None, None),
                    (3, None, Some((2, 0))),
                ],
            ),
            // What ends at midnight is not on the next day.
            (
                "2026-12-25T22:00:00+01:00",
                "2026-12-26T00:00:00+01:00",
                vec![(1, Some((22, 0)), Some((0, 0)))],
            ),
            (
                "2026-12-25T22:00:00+01:00",
                "2026-12-27T00:00:00+01:00",
                vec![(1, Some((22, 0)), None), (2, None, None)],
            ),
            (
                "2026-12-25T00:00:00+01:00",
                "2026-12-26T00:00:00+01:00",
                vec![(1, None, None)],
            ),
            // Something without a length, also at midnight.
            (
                "2026-12-25T07:00:00+01:00",
                "2026-12-25T07:00:00+01:00",
                vec![(1, Some((7, 0)), Some((7, 0)))],
            ),
            (
                "2026-12-25T00:00:00+01:00",
                "2026-12-25T00:00:00+01:00",
                vec![(1, Some((0, 0)), Some((0, 0)))],
            ),
            // The last day of the page, and the one after it.
            ("2027-01-06", "2027-01-08", vec![(13, None, None)]),
            ("2027-01-07", "2027-01-08", vec![]),
            ("2026-12-23", "2026-12-24", vec![]),
            ("soon", "2026-12-26", vec![]),
        ] {
            assert_eq!(seen(&[event(start, end)])?, expected, "{start} {end}");
        }
        Ok(())
    }

    #[test]
    fn a_day_begins_with_what_is_there_all_day() -> TestResult {
        let found = seen(&[
            event("2026-12-24T08:00:00+01:00", "2026-12-24T09:00:00+01:00"),
            event("2026-12-24T07:00:00+01:00", "2026-12-24T09:00:00+01:00"),
            event("2026-12-23T07:00:00+01:00", "2026-12-24T10:00:00+01:00"),
            event("2026-12-24", "2026-12-25"),
        ])?;
        let expected = [
            (0, None, None),
            (0, None, Some((10, 0))),
            (0, Some((7, 0)), Some((9, 0))),
            (0, Some((8, 0)), Some((9, 0))),
        ];
        assert_eq!(found, expected);
        Ok(())
    }

    #[test]
    fn a_day_has_its_date() -> TestResult {
        let (days, _) = page(&[event("2027-01-01", "2027-01-02")])?;
        let day = days.first().ok_or("no day")?;
        assert_eq!((day.weekday, day.day, day.month), (5, 1, 1));
        Ok(())
    }

    #[test]
    fn what_somebody_has_written_is_not_longer_than_the_page_can_have() -> TestResult {
        let exactly = "ü".repeat(LONGEST);
        let longer = format!("{exactly}ü");
        for (text, expected) in [
            (&exactly, exactly.clone()),
            (&longer, format!("{exactly}…")),
        ] {
            let mut event = event("2026-12-24", "2026-12-25");
            event["summary"] = json!(text);
            event["location"] = json!(text);
            let (days, _) = page(&[event])?;
            let entry = days.first().and_then(|day| day.entries.first());
            let entry = entry.ok_or("no entry")?;
            assert_eq!(entry.name, expected);
            assert_eq!(entry.place.as_ref(), Some(&expected));
        }
        Ok(())
    }

    #[test]
    fn what_is_not_certain_and_what_has_no_place_is_known() -> TestResult {
        let plain = event("2026-12-24", "2026-12-25");
        let mut unsure = plain.clone();
        unsure["status"] = json!("TENTATIVE");
        unsure["location"] = json!(" ");
        let mut sure = plain.clone();
        sure["status"] = json!("CONFIRMED");
        let (days, _) = page(&[plain, unsure, sure])?;
        let entries = days.iter().flat_map(|day| &day.entries);
        let known: Vec<_> = entries
            .map(|entry| (entry.is_certain, entry.place.clone()))
            .collect();
        assert_eq!(known, [(true, None), (false, None), (true, None)]);
        Ok(())
    }

    /// The first ones are there, and the page can say that there is more.
    #[test]
    fn a_page_has_so_many_entries_and_no_more() -> TestResult {
        let on_the_first = vec![event("2026-12-24", "2026-12-25"); MOST - 1];
        let later = event("2026-12-26", "2026-12-27");
        for (more, is_everything) in [(1, true), (2, false)] {
            let mut events = vec![later.clone(); more];
            events.extend(on_the_first.clone());
            let (days, is_all) = page(&events)?;
            let counts: Vec<_> = days
                .iter()
                .map(|day| (day.days_ahead, day.entries.len()))
                .collect();
            assert_eq!(counts, [(0, MOST - 1), (2, 1)]);
            assert_eq!(is_all, is_everything);
        }
        Ok(())
    }
}
