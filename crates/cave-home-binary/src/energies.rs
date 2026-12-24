// SPDX-License-Identifier: Apache-2.0
//! What the page about the energy of the home shows: the counters of the house
//! ([`crate::adapters`]) out of the history of the home ([`crate::memory`]).

use crate::memory::Memory;
use cave_home_energy::EnergyConfig;
use cave_home_energy::day::{Calendar, Day};
use cave_home_energy::report::{Measured, Part, Report, Slot, to_kwh};
use cave_home_history::store::{History, Period, Zone};
use cave_home_hub::{BoxFuture, Clock};
use cave_home_portal::page::{self, Column, Time, When};
use cave_home_portal_server::EnergySource;
use time::{Duration, OffsetDateTime};

/// Knows what the home has made and taken, as far as it remembers it.
pub struct Energies {
    memory: Memory,
    clock: Clock,
}

impl Energies {
    pub const fn new(memory: Memory, clock: Clock) -> Self {
        Self { memory, clock }
    }
}

impl EnergySource for Energies {
    fn is_there(&self) -> bool {
        self.memory.house().is_some()
    }

    fn energies(&self, time: Time) -> BoxFuture<'_, Option<page::Energies>> {
        Box::pin(async move {
            let house = self.memory.house()?;
            let now = self.clock.now();
            let parts = parts(&Calendar::of(&self.clock), now, time);
            let zone = self.clock.zone().and_then(Zone::named);
            let zone = zone.unwrap_or_else(Zone::utc);
            let answer = self.memory.ask(move |history| {
                let measured = measured(history, &house, &parts, (now, &zone));
                let mut energies = energies(&Report::of(&house, &measured), &parts);
                energies.since = since(history, &measured, &parts, &zone);
                energies
            });
            answer.await.ok()
        })
    }
}

/// An hour or a day of the time that the page is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stretch {
    /// In milliseconds since 1970, the end not included.
    start: i64,
    end: i64,
    when: When,
}

const fn millis(moment: OffsetDateTime) -> i64 {
    moment.unix_timestamp().saturating_mul(1000)
}

/// The hours of the day in which `now` is, or the days of its week or its month,
/// those to come as well.
fn parts(calendar: &Calendar, now: OffsetDateTime, time: Time) -> Vec<Stretch> {
    let Some(today) = calendar.day(now, 0) else {
        return Vec::new();
    };
    if time == Time::Today {
        let hours: Vec<OffsetDateTime> = today.hours().collect();
        let ends = hours.iter().skip(1).copied().chain([today.end]);
        let hour = |(start, end): (&OffsetDateTime, OffsetDateTime)| Stretch {
            start: millis(*start),
            end: millis(end),
            when: When::Hour(calendar.local(*start).hour()),
        };
        return hours.iter().zip(ends).map(hour).collect();
    }
    let date = today.start.date();
    let (before, count) = if time == Time::Week {
        (date.weekday().number_days_from_monday(), 7)
    } else {
        (date.day() - 1, date.month().length(date.year()))
    };
    let days = (0..i32::from(count)).filter_map(|day| calendar.day(now, day - i32::from(before)));
    let day = |Day { start, end }| Stretch {
        start: millis(start),
        end: millis(end),
        when: When::Day {
            day: start.day(),
            weekday: start.weekday().number_days_from_monday(),
        },
    };
    days.map(day).collect()
}

/// What the counters of `house` have counted in each of `parts` until `now`. An
/// hour belongs to the part in which it begins.
fn measured(
    history: &History,
    house: &EnergyConfig,
    parts: &[Stretch],
    (now, zone): (OffsetDateTime, &Zone),
) -> Measured {
    let Some(from) = parts.first().map(|part| part.start) else {
        return Measured::new();
    };
    let to = millis(now + Duration::seconds(1));
    let meters = house.meters();
    let ids: Vec<&str> = meters.iter().map(String::as_str).collect();
    let mut measured = Measured::new();
    for (id, hours) in history.statistics(&ids, from, to, Period::Hour, zone) {
        let about = history.described(&id, to);
        let unit = about
            .and_then(|about| about.unit.clone())
            .unwrap_or_default();
        let rows = measured.entry(id.to_string()).or_default();
        for hour in hours {
            // The first one can begin before the time does.
            let start = hour.start.max(from);
            let part = parts.partition_point(|part| part.start <= start);
            let part = part.checked_sub(1).and_then(|part| parts.get(part));
            if let Some((part, kwh)) = part.zip(to_kwh(hour.growth, &unit)) {
                *rows.entry(part.start).or_default() += kwh;
            }
        }
    }
    measured
}

/// How far back somebody looks whether a counter was known before.
const LONG_BEFORE: i64 = 32 * 24 * 60 * 60 * 1000;

/// The first of `parts` in which every counter in `measured` is known, if that is
/// not the first of all: the home has begun to remember one of them within that
/// time. One that only was away when the time began has gone on counting.
fn since(history: &History, measured: &Measured, parts: &[Stretch], zone: &Zone) -> Option<When> {
    let from = parts.first()?.start;
    let is_late = |(id, rows): &(&String, i64)| {
        *rows > from && {
            let before = history.statistics(&[id], from - LONG_BEFORE, from, Period::Day, zone);
            before.iter().all(|(_, days)| days.is_empty())
        }
    };
    let firsts = measured
        .iter()
        .filter_map(|(id, rows)| Some((id, *rows.first_key_value()?.0)));
    let (_, latest) = firsts.filter(is_late).max_by_key(|(_, first)| *first)?;
    let part = parts.iter().find(|part| part.start == latest)?;
    Some(part.when)
}

/// `report` as the page has it, with a column for each of `parts`.
fn energies(report: &Report, parts: &[Stretch]) -> page::Energies {
    let known = |part: Part, amount: f64| report.has(part).then(|| amount.max(0.0));
    let flows = &report.flows;
    let can_give = report.has(Part::Roof) || report.has(Part::Battery) || flows.to_grid > 0.0;
    let used = report.used.map(|used| used.total.max(0.0));
    let missing = report.missing.iter().map(|part| match part {
        Part::Grid => page::Part::Grid,
        Part::Roof => page::Part::Sun,
        Part::Battery => page::Part::Battery,
        Part::Car => page::Part::Car,
    });
    let column = |part: &Stretch| {
        let mut slots = report.slots.iter();
        let slot = slots.find(|slot| slot.start == part.start);
        let used = slot.map(|slot: &Slot| slot.used).unwrap_or_default();
        Column {
            when: part.when,
            sun: used.sun,
            battery: used.battery,
            grid: used.grid,
        }
    };
    page::Energies {
        used,
        own: report.own(),
        cars: report.cars.map(|cars| cars.max(0.0)),
        sun: known(Part::Roof, flows.sun),
        from_grid: known(Part::Grid, flows.from_grid),
        to_grid: known(Part::Grid, flows.to_grid).filter(|_| can_give),
        from_battery: known(Part::Battery, flows.from_battery),
        to_battery: known(Part::Battery, flows.to_battery),
        since: None,
        silent: Vec::new(),
        missing: missing.collect(),
        columns: parts.iter().map(column).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cave_home_energy::{Flow, Grid, Roof};
    use cave_home_history::store::{Change, Description, Number, Settings, Value};
    use cave_home_hub::TestClock;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use time::macros::datetime;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn clock(zone: &str, now: OffsetDateTime) -> Result<Clock, Box<dyn std::error::Error>> {
        Ok(TestClock::at(now).clock().in_zone(zone)?)
    }

    /// A folder of its own, which is removed when the test is over.
    struct Place(PathBuf);

    impl Place {
        fn new() -> std::io::Result<Self> {
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("cave-home-energies-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder)?;
            Ok(Self(folder))
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_day_has_all_its_hours_and_a_month_all_its_days() -> TestResult {
        // The clock is put forward on Sunday, 29 March 2026.
        let now = datetime!(2026-03-29 12:00 +2);
        let calendar = Calendar::of(&clock("Europe/Berlin", now)?);
        let hours = parts(&calendar, now, Time::Today);
        assert_eq!(hours.len(), 23);
        assert_eq!(hours[2].when, When::Hour(3));
        for time in Time::ALL {
            let parts = parts(&calendar, now, time);
            assert!(parts.windows(2).all(|two| two[0].end == two[1].start));
            let moment = millis(now);
            assert!(parts[0].start <= moment && moment < parts[parts.len() - 1].end);
        }
        let day = |parts: &[Stretch], at: usize| parts.get(at).map(|part| part.when);
        let week = parts(&calendar, now, Time::Week);
        let is = |day, weekday| Some(When::Day { day, weekday });
        assert_eq!(
            (week.len(), day(&week, 0), day(&week, 6)),
            (7, is(23, 0), is(29, 6))
        );
        let month = parts(&calendar, now, Time::Month);
        assert_eq!(
            (month.len(), day(&month, 0), day(&month, 30)),
            (31, is(1, 6), is(31, 1))
        );
        // In autumn an hour is there twice.
        let now = datetime!(2026-10-25 12:00 +1);
        let hours = parts(&calendar, now, Time::Today);
        assert_eq!(
            (hours.len(), hours[2].when, hours[3].when),
            (25, When::Hour(2), When::Hour(2))
        );
        Ok(())
    }

    /// A roof that makes a kilowatt-hour every half an hour, and half of it goes to
    /// the grid. The clock is half an hour off, and so are the hours of the day.
    #[tokio::test]
    async fn the_page_has_what_the_home_remembers() -> TestResult {
        let place = Place::new()?;
        let zone = "Asia/Kolkata";
        // Tuesday, 03:10 in the house.
        let now = datetime!(2026-06-02 03:10 +5:30);
        let settings = Settings {
            keep_free: 0,
            zone: Zone::named(zone).ok_or("no such zone")?,
            ..Settings::default()
        };
        let history = Arc::new(History::open(&place.0, &settings)?);
        let about = Arc::new(Description {
            unit: Some("Wh".into()),
            state_class: Some("total_increasing".into()),
            ..Description::default()
        });
        let begin = datetime!(2026-06-01 00:05 +5:30);
        let steps = (0..=54_i64).flat_map(|step| {
            let at = millis(begin + Duration::minutes(30 * step));
            [("roof", 1000), ("out", 500), ("in", 0)].map(|(id, each)| Change {
                entity_id: format!("sensor.{id}").into(),
                at,
                value: Value::Number(Number::decimal(step * each, 0)),
                description: Some(about.clone()),
            })
        });
        history.record(&steps.collect::<Vec<_>>());
        history.save()?;
        history.know_until(millis(now));

        let sensor = |name: &str| Some(format!("sensor.{name}"));
        let house = EnergyConfig {
            grid: Some(Grid {
                power: Flow::default(),
                taken: sensor("in"),
                given: sensor("out"),
            }),
            roofs: vec![Roof {
                power: "sensor.power".to_owned(),
                energy: sensor("roof"),
            }],
            ..EnergyConfig::default()
        };
        let memory = Memory::default();
        let source = Energies::new(memory.clone(), clock(zone, now)?);
        memory.counts_with(Some(house.clone()));
        assert!(!source.is_there(), "nobody remembers anything");
        assert_eq!(source.energies(Time::Today).await, None);
        memory.is_now(Some(history));
        assert!(source.is_there());

        let is = |amount: Option<f64>, expected: f64| {
            amount.is_some_and(|amount| (amount - expected).abs() < 1e-9)
        };
        let today = source.energies(Time::Today).await.ok_or("nothing")?;
        // From 00:05 to 03:05 the roof has said something new seven times.
        assert!(is(today.sun, 7.0) && is(today.to_grid, 3.5), "{today:?}");
        assert!(is(today.used, 3.5) && is(today.own, 1.0), "{today:?}");
        assert_eq!((today.from_battery, today.cars), (None, None));
        let suns: Vec<f64> = today.columns.iter().take(5).map(|one| one.sun).collect();
        assert_eq!(
            (today.columns.len(), suns),
            (24, vec![1.0, 1.0, 1.0, 0.5, 0.0])
        );
        let week = source.energies(Time::Week).await.ok_or("nothing")?;
        assert!(is(week.sun, 54.0), "{week:?}");
        assert!(
            is(week.columns.first().map(|monday| monday.sun), 23.5),
            "{week:?}"
        );
        // The home has remembered since the first of June, a Monday.
        assert_eq!((today.since, week.since), (None, None));
        let later = datetime!(2026-06-02 03:10 +5:30) - Duration::days(1);
        let source = Energies::new(memory.clone(), clock(zone, later)?);
        assert_eq!(
            source.energies(Time::Today).await.ok_or("nothing")?.since,
            None
        );
        let from_then = move |history: &History| {
            let hours = |from: i64, many: i64| -> Vec<Stretch> {
                let hour = |hour: i64| Stretch {
                    start: from + hour * 3_600_000,
                    end: from + (hour + 1) * 3_600_000,
                    when: When::Hour(u8::try_from(hour).unwrap_or(u8::MAX)),
                };
                (0..many).map(hour).collect()
            };
            let zone = Zone::named("Asia/Kolkata").unwrap_or_else(Zone::utc);
            let begin = millis(datetime!(2026-05-31 22:00 +5:30));
            let parts = hours(begin, 6);
            let now = datetime!(2026-06-01 03:10 +5:30);
            let measured = measured(history, &house, &parts, (now, &zone));
            since(history, &measured, &parts, &zone)
        };
        assert_eq!(memory.ask(from_then).await?, Some(When::Hour(2)));
        memory.counts_with(None);
        assert!(!source.is_there());
        Ok(())
    }
}
