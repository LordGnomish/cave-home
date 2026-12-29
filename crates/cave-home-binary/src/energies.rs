// SPDX-License-Identifier: Apache-2.0
//! What the page about the energy of the home shows: the counters of the house
//! ([`crate::adapters`]) out of the history of the home ([`crate::memory`]).

use crate::memory::Memory;
use cave_home_energy::EnergyConfig;
use cave_home_energy::counted::{Heard, Hour, steps};
use cave_home_energy::day::{Calendar, Day};
use cave_home_energy::report::{Measured, Part, Report, Slot, to_kwh};
use cave_home_history::store::{Description, History, Period, Statistics, Zone};
use cave_home_hub::{BoxFuture, Clock};
use cave_home_portal::page::{self, Column, Time, When};
use cave_home_portal_server::EnergySource;
use std::collections::BTreeMap;
use std::sync::Arc;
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

    /// The counters of the house, if there is one: from what the parts give at the
    /// moment nobody learns what a day was.
    fn house(&self) -> Option<EnergyConfig> {
        let house = self.memory.house()?;
        (!house.meters().is_empty()).then_some(house)
    }
}

impl EnergySource for Energies {
    fn is_there(&self) -> bool {
        self.house().is_some()
    }

    fn energies(&self, time: Time) -> BoxFuture<'_, Option<page::Energies>> {
        Box::pin(async move {
            let house = self.house()?;
            let now = self.clock.now();
            let calendar = Calendar::of(&self.clock);
            let parts = parts(&calendar, now, time);
            let zone = self.clock.zone().and_then(Zone::named);
            let zone = zone.unwrap_or_else(Zone::utc);
            let answer = self.memory.ask(move |history| {
                let time = (now, &zone);
                let counters = counted(history, &house, &parts, time);
                shown(&counters, &house, &parts, |at| when(&calendar, now, at))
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

/// The moment `at` as the page says it: the hour if that was today, or else the day.
fn when(calendar: &Calendar, now: OffsetDateTime, at: i64) -> When {
    let at = OffsetDateTime::from_unix_timestamp(at / 1000).unwrap_or(now);
    let at = calendar.local(at);
    if at.date() == calendar.local(now).date() {
        return When::Hour(at.hour());
    }
    When::Day {
        day: at.day(),
        weekday: at.weekday().number_days_from_monday(),
    }
}

const HOUR: i64 = 60 * 60 * 1000;

/// How far before the time that is shown somebody looks: what a counter said before
/// its first step, and when it slept in the last two nights.
const SHORTLY_BEFORE: i64 = 50 * HOUR;

/// How far back somebody looks whether a counter was known before.
const LONG_BEFORE: i64 = 32 * 24 * HOUR;

/// What a counter that counts nothing yet says at most, in kWh.
const NEARLY_NOTHING: f64 = 1.0;

/// What is known of one counter.
struct Counter {
    /// What it has counted in each hour of the time that is shown.
    steps: BTreeMap<i64, f64>,
    heard: Heard,
    /// The hour from which on it is known, if the home has begun to remember it
    /// within the time that is shown, and the others have to wait for it.
    begins: Option<i64>,
}

/// What is known of the counters of `house` from the begin of `parts` until `now`,
/// by their ids. One of which nothing is known is not among them.
fn counted(
    history: &History,
    house: &EnergyConfig,
    parts: &[Stretch],
    (now, zone): (OffsetDateTime, &Zone),
) -> BTreeMap<String, Counter> {
    let Some(from) = parts.first().map(|part| part.start) else {
        return BTreeMap::new();
    };
    let to = millis(now + Duration::seconds(1));
    let meters = house.meters();
    let ids: Vec<&str> = meters.iter().map(String::as_str).collect();
    let all = history.statistics(&ids, from - SHORTLY_BEFORE, to, Period::Hour, zone);
    let counter = |(id, rows): (Arc<str>, Vec<Statistics>)| {
        let hours = in_kwh(&history.descriptions(&id), &rows);
        let (first, last) = (hours.first()?.start, hours.last()?);
        let begins = (first >= from && !is_new(&hours)).then(|| {
            let before = history.statistics(&[&id], from - LONG_BEFORE, first, Period::Day, zone);
            let is_first = before.iter().all(|(_, days)| days.is_empty());
            is_first.then_some(first)
        });
        let mut steps = steps(&hours);
        // The first one can begin before the time does.
        steps.retain(|start, _| start + HOUR > from);
        let heard = match Heard::of(&hours, to) {
            // The house takes from the grid at night as well, whether its meter says so
            // or not.
            Heard::Asleep if house.part_of(&id) == Some(Part::Grid) => {
                Heard::Last(last.start + last.known_for)
            }
            heard => heard,
        };
        Some((
            id.to_string(),
            Counter {
                steps,
                heard,
                begins: begins.flatten().filter(|begins| *begins > from),
            },
        ))
    };
    all.into_iter().filter_map(counter).collect()
}

/// `rows` in kWh, each in the unit that the counter had at its end. An hour in which
/// it did not say that it counts is not among them: what its numbers would say is
/// that nothing has come, and nobody knows that.
fn in_kwh(known: &[(i64, Arc<Description>)], rows: &[Statistics]) -> Vec<Hour> {
    let hour = |row: &Statistics| {
        let since = known.partition_point(|(since, _)| *since < row.start + HOUR);
        let (_, about) = known.get(since.saturating_sub(1))?;
        let class = about.state_class.as_deref();
        let counts = matches!(class, Some("total" | "total_increasing"));
        let unit = about.unit.as_deref().filter(|_| counts)?;
        Some(Hour {
            start: row.start,
            known_for: row.known_for,
            growth: to_kwh(row.growth, unit)?,
            smallest: to_kwh(row.smallest, unit)?,
            largest: to_kwh(row.largest, unit)?,
        })
    };
    rows.iter().filter_map(hour).collect()
}

/// Whether the counter in `hours` is that of a new device: it has begun near 0, has
/// not begun again on the next day as those of many inverters do, and so has had
/// nothing to count before.
fn is_new(hours: &[Hour]) -> bool {
    let (Some(first), Some(last)) = (hours.first(), hours.last()) else {
        return false;
    };
    let is_known_for_a_day = last.start - first.start >= 24 * HOUR;
    let begins_again = |two: &[Hour]| two[1].smallest < 0.9 * two[0].largest;
    first.smallest <= NEARLY_NOTHING && is_known_for_a_day && !hours.windows(2).any(begins_again)
}

/// What `counters` say, as the page has it.
///
/// What only some of them have counted does not add up. So all of them count from
/// when the last one is known, and until one falls silent that should be there. The
/// car waits for nobody and nobody for it: the house is known without it.
fn shown(
    counters: &BTreeMap<String, Counter>,
    house: &EnergyConfig,
    parts: &[Stretch],
    when: impl Fn(i64) -> When,
) -> page::Energies {
    let part_of = |id: &String| house.part_of(id);
    let is_needed = |id: &String| part_of(id) != Some(Part::Car);
    let first = parts.first().map_or(0, |part| part.start);
    let needed = || counters.iter().filter(|(id, _)| is_needed(id));
    let since = needed().filter_map(|(_, counter)| counter.begins).max();
    // Of its first hour the others have counted more than it has.
    let since = since.map(|since| {
        let mut firsts = needed().filter_map(|(_, counter)| counter.steps.first_key_value());
        let is_alone = firsts.any(|(first, _)| *first < since);
        if is_alone { since + HOUR } else { since }
    });
    // One that was heard last before the first hour was over is not known. The others go
    // on without it.
    let is_gone = |id: &String, at: i64| {
        let begin = since.filter(|_| is_needed(id)).unwrap_or(first);
        at < begin + HOUR
    };
    let silent = |(id, counter): (&String, &Counter)| match counter.heard {
        Heard::Last(at) if !is_gone(id, at) => Some((part_of(id)?, at)),
        _ => None,
    };
    let until = needed().filter_map(silent).map(|(_, at)| at).min();

    let mut measured = Measured::new();
    for (id, counter) in counters {
        if matches!(counter.heard, Heard::Last(at) if is_gone(id, at)) {
            continue;
        }
        let mut steps = counter.steps.clone();
        if is_needed(id) {
            steps.retain(|start, _| {
                since.is_none_or(|since| *start >= since)
                    && until.is_none_or(|until| start + HOUR <= until)
            });
        }
        if !steps.is_empty() || counter.heard == Heard::Asleep {
            measured.insert(id.clone(), steps);
        }
    }
    let mut energies = energies(&Report::of(house, &in_parts(&measured, parts)), parts);
    energies.since = since.and_then(|since| Some(part_at(parts, since)?.when));
    let mut silents: Vec<(Part, i64)> = Vec::new();
    for (part, at) in counters.iter().filter_map(silent) {
        match silents.iter_mut().find(|(known, _)| *known == part) {
            Some((_, known)) => *known = at.min(*known),
            None => silents.push((part, at)),
        }
    }
    let silents = silents
        .into_iter()
        .map(|(part, at)| (named(part), when(at)));
    energies.silent = silents
        .filter(|(part, _)| !energies.missing.contains(part))
        .collect();
    energies
}

/// `hours` added up for each of `parts`.
fn in_parts(hours: &Measured, parts: &[Stretch]) -> Measured {
    let mut measured = Measured::new();
    for (id, hours) in hours {
        let rows = measured.entry(id.clone()).or_default();
        for (start, kwh) in hours {
            if let Some(part) = part_at(parts, *start) {
                *rows.entry(part.start).or_default() += kwh;
            }
        }
    }
    measured
}

/// The one of `parts` in which the hour that begins at `start` is.
fn part_at(parts: &[Stretch], start: i64) -> Option<&Stretch> {
    let after = parts.partition_point(|part| part.start <= start);
    parts.get(after.checked_sub(1)?)
}

/// `part` as the page calls it.
const fn named(part: Part) -> page::Part {
    match part {
        Part::Grid => page::Part::Grid,
        Part::Roof => page::Part::Sun,
        Part::Battery => page::Part::Battery,
        Part::Car => page::Part::Car,
    }
}

/// `report` as the page has it, with a column for each of `parts`.
fn energies(report: &Report, parts: &[Stretch]) -> page::Energies {
    let known = |part: Part, amount: f64| report.has(part).then(|| amount.max(0.0));
    let flows = &report.flows;
    let can_give = report.has(Part::Roof) || report.has(Part::Battery) || flows.to_grid > 0.0;
    let used = report.used.map(|used| used.total.max(0.0));
    let missing = report.missing.iter().map(|part| named(*part));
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
    use cave_home_energy::{Battery, Car, Flow, Grid, Roof};
    use cave_home_history::store::{Change, Number, Settings, Value};
    use cave_home_hub::TestClock;
    use std::path::PathBuf;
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

    fn open(place: &Place, zone: &str) -> Result<Arc<History>, Box<dyn std::error::Error>> {
        let settings = Settings {
            keep_free: 0,
            zone: Zone::named(zone).ok_or("no such zone")?,
            ..Settings::default()
        };
        Ok(Arc::new(History::open(&place.0, &settings)?))
    }

    /// A counter in Wh, or what looks like one.
    fn counter(class: Option<&str>) -> Arc<Description> {
        Arc::new(Description {
            unit: Some("Wh".into()),
            state_class: class.map(Into::into),
            ..Description::default()
        })
    }

    /// A house with a roof, and with a meter for both ways at the grid.
    fn house() -> EnergyConfig {
        let sensor = |name: &str| Some(format!("sensor.{name}"));
        EnergyConfig {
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
        }
    }

    fn is(amount: Option<f64>, expected: f64) -> bool {
        amount.is_some_and(|amount| (amount - expected).abs() < 1e-9)
    }

    /// A roof that makes a kilowatt-hour every half an hour, and half of it goes to
    /// the grid. The clock is half an hour off, and so are the hours of the day.
    #[tokio::test]
    async fn the_page_has_what_the_home_remembers() -> TestResult {
        let place = Place::new()?;
        let zone = "Asia/Kolkata";
        // Tuesday, 03:10 in the house.
        let now = datetime!(2026-06-02 03:10 +5:30);
        let history = open(&place, zone)?;
        let about = counter(Some("total_increasing"));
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

        let memory = Memory::default();
        let source = Energies::new(memory.clone(), clock(zone, now)?);
        memory.counts_with(Some(house()));
        assert!(!source.is_there(), "nobody remembers anything");
        assert_eq!(source.energies(Time::Today).await, None);
        memory.is_now(Some(history));
        assert!(source.is_there());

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
            let counters = counted(history, &house(), &parts, (now, &zone));
            shown(&counters, &house(), &parts, |_| When::Hour(0)).since
        };
        assert_eq!(memory.ask(from_then).await?, Some(When::Hour(2)));
        let mut without_counters = house();
        without_counters.grid = None;
        without_counters.roofs[0].energy = None;
        for house in [Some(without_counters), None] {
            memory.counts_with(house);
            assert!(!source.is_there());
            assert_eq!(source.energies(Time::Today).await, None);
        }
        Ok(())
    }

    /// The house takes 400 Wh in each hour. From eight to six the roof makes 2 kWh,
    /// and the grid gets the rest. The home knows the roof since `later`, and the
    /// grid since the first of June.
    fn a_sunny_june(
        place: &Place,
        roof: &Arc<Description>,
        later: OffsetDateTime,
    ) -> Result<Arc<History>, Box<dyn std::error::Error>> {
        let history = open(place, "Europe/Berlin")?;
        let begin = datetime!(2026-06-01 00:05 +2);
        let grid = counter(Some("total_increasing"));
        let (mut sums, mut changes) = ([0, 0, 5_000_000], Vec::new());
        for hour in 0..24 * 12_i64 {
            let at = begin + Duration::hours(hour);
            let is_sunny = (8..18).contains(&at.hour());
            let grown = if is_sunny {
                [0, 1600, 2000]
            } else {
                [400, 0, 0]
            };
            let ids = [("in", &grid), ("out", &grid), ("roof", roof)];
            for ((sum, grown), (id, about)) in sums.iter_mut().zip(grown).zip(ids) {
                *sum += grown;
                if id == "roof" && at < later {
                    continue;
                }
                changes.push(Change {
                    entity_id: format!("sensor.{id}").into(),
                    at: millis(at),
                    value: Value::Number(Number::decimal(*sum, 0)),
                    description: Some(about.clone()),
                });
            }
        }
        history.record(&changes);
        history.save()?;
        history.know_until(millis(begin + Duration::hours(24 * 12 - 1)));
        Ok(history)
    }

    async fn asked(
        history: Arc<History>,
        now: OffsetDateTime,
        time: Time,
    ) -> Result<page::Energies, Box<dyn std::error::Error>> {
        let memory = Memory::default();
        memory.counts_with(Some(house()));
        memory.is_now(Some(history));
        let source = Energies::new(memory, clock("Europe/Berlin", now)?);
        Ok(source.energies(time).await.ok_or("nothing")?)
    }

    /// What the grid has counted before that does not add up with a roof that nobody
    /// knew.
    #[tokio::test]
    async fn a_part_that_comes_later_begins_to_count_for_all_of_them() -> TestResult {
        let place = Place::new()?;
        let later = datetime!(2026-06-10 15:00 +2);
        let history = a_sunny_june(&place, &counter(Some("total_increasing")), later)?;
        let now = datetime!(2026-06-12 22:10 +2);
        let on_the_tenth = When::Day {
            day: 10,
            weekday: 2,
        };
        // From four in the afternoon on: 8, 24 and 23 hours, 33 of them dark.
        for (time, hours, dark, since) in [
            (Time::Today, 23.0, 13.0, None),
            (Time::Week, 55.0, 33.0, Some(on_the_tenth)),
            (Time::Month, 55.0, 33.0, Some(on_the_tenth)),
        ] {
            let page = asked(history.clone(), now, time).await?;
            assert_eq!(
                (page.since, &page.missing[..]),
                (since, &[][..]),
                "{page:?}"
            );
            assert!(is(page.used, hours * 0.4), "{page:?}");
            assert!(is(page.from_grid, dark * 0.4), "{page:?}");
            assert!(is(page.own, 1.0 - dark / hours), "{page:?}");
            let all = |column: &Column| column.sun + column.battery + column.grid;
            assert!(
                is(page.used, page.columns.iter().map(all).sum()),
                "{page:?}"
            );
        }
        let now = datetime!(2026-06-10 23:10 +2);
        let page = asked(history.clone(), now, Time::Today).await?;
        assert_eq!(page.since, Some(When::Hour(16)));
        assert!(is(page.used, 3.2) && is(page.sun, 4.0), "{page:?}");
        // Its first hour is not over yet.
        let now = datetime!(2026-06-10 15:50 +2);
        let page = asked(history, now, Time::Month).await?;
        assert_eq!((page.used, page.sun, page.from_grid), (None, None, None));
        Ok(())
    }

    /// Its numbers say nothing about how much has come: 0 would not be true.
    #[tokio::test]
    async fn a_counter_that_does_not_say_that_it_counts_is_not_known() -> TestResult {
        for class in [None, Some("measurement")] {
            let place = Place::new()?;
            let history = a_sunny_june(&place, &counter(class), datetime!(2026-06-01 00:00 +2))?;
            let now = datetime!(2026-06-12 22:10 +2);
            let page = asked(history, now, Time::Month).await?;
            assert_eq!((page.sun, page.used), (None, None));
            assert_eq!(page.missing, [page::Part::Sun]);
        }
        Ok(())
    }

    /// What `counter` says at a time, as a device writes it.
    type Said<'a> = (OffsetDateTime, &'a str);

    fn told(counter: &str, about: &Arc<Description>, says: &[Said<'_>]) -> Vec<Change> {
        let change = |(at, state): &Said<'_>| Change {
            entity_id: format!("sensor.{counter}").into(),
            at: millis(*at),
            value: Number::parse(state).map_or_else(|| Value::Word((*state).into()), Value::Number),
            description: Some(about.clone()),
        };
        says.iter().map(change).collect()
    }

    fn in_unit(unit: &str) -> Arc<Description> {
        Arc::new(Description {
            unit: Some(unit.into()),
            state_class: Some("total_increasing".into()),
            ..Description::default()
        })
    }

    fn known_until(
        place: &Place,
        changes: &[Change],
        now: OffsetDateTime,
    ) -> Result<Arc<History>, Box<dyn std::error::Error>> {
        let history = open(place, "Europe/Berlin")?;
        history.record(changes);
        history.save()?;
        history.know_until(millis(now));
        Ok(history)
    }

    /// The day of a house at the grid and with a roof, on the 12th of June. The grid
    /// gives half a kilowatt-hour an hour, and `roof` is what that counter says.
    fn a_day_with(
        place: &Place,
        roof: &[Change],
        now: OffsetDateTime,
    ) -> Result<Arc<History>, Box<dyn std::error::Error>> {
        let begin = datetime!(2026-06-08 00:00 +2);
        let mut changes = roof.to_vec();
        let mut at = begin;
        let mut half_hours = 0_i64;
        while at < now {
            for (id, digits) in [("in", 100_000 + 25 * half_hours), ("out", 500)] {
                changes.push(Change {
                    entity_id: format!("sensor.{id}").into(),
                    at: millis(at),
                    value: Value::Number(Number::decimal(digits, 2)),
                    description: Some(in_unit("kWh")),
                });
            }
            (at, half_hours) = (at + Duration::minutes(30), half_hours + 1);
        }
        changes.sort_by_key(|change| change.at);
        known_until(place, &changes, now)
    }

    /// 12345, for ten minutes 0, and 12346. The day has one kilowatt-hour and not
    /// twelve thousand, and so has the month.
    #[tokio::test]
    async fn a_counter_that_says_nothing_for_a_while_does_not_count_its_years() -> TestResult {
        let place = Place::new()?;
        let now = datetime!(2026-06-12 15:20 +2);
        let roof = told(
            "roof",
            &in_unit("kWh"),
            &[
                (datetime!(2026-06-08 00:00 +2), "12344"),
                (datetime!(2026-06-12 10:00 +2), "12345"),
                (datetime!(2026-06-12 14:10 +2), "0"),
                (datetime!(2026-06-12 14:20 +2), "12346"),
            ],
        );
        let history = a_day_with(&place, &roof, now)?;
        for time in Time::ALL {
            let page = asked(history.clone(), now, time).await?;
            assert!(is(page.sun, 2.0), "{page:?}");
        }
        Ok(())
    }

    /// Wh until the 10th, and kWh from then on.
    #[tokio::test]
    async fn each_hour_counts_in_the_unit_that_it_had() -> TestResult {
        let place = Place::new()?;
        let now = datetime!(2026-06-12 15:20 +2);
        let mut roof = told(
            "roof",
            &in_unit("Wh"),
            &[
                (datetime!(2026-06-08 00:00 +2), "12340000"),
                (datetime!(2026-06-09 12:00 +2), "12343500"),
            ],
        );
        roof.extend(told(
            "roof",
            &in_unit("kWh"),
            &[
                (datetime!(2026-06-10 12:00 +2), "12343.5"),
                (datetime!(2026-06-11 12:00 +2), "12345.5"),
            ],
        ));
        let page = asked(a_day_with(&place, &roof, now)?, now, Time::Week).await?;
        assert!(is(page.sun, 5.5), "{page:?}");
        Ok(())
    }

    /// The sun that nobody knows of is no reason to say that the house has taken
    /// less, nor that the grid is not known.
    #[tokio::test]
    async fn a_roof_that_falls_silent_by_day_is_named_and_nothing_is_added_up_after_it()
    -> TestResult {
        let place = Place::new()?;
        let mut says = vec![(datetime!(2026-06-08 00:00 +2), "100")];
        says.extend([
            (datetime!(2026-06-12 08:30 +2), "101"),
            (datetime!(2026-06-12 09:30 +2), "102"),
            (datetime!(2026-06-12 10:05 +2), "unavailable"),
        ]);
        let roof = told("roof", &in_unit("kWh"), &says);
        let late = datetime!(2026-06-12 13:20 +2);
        let history = a_day_with(&place, &roof, late)?;
        let page = asked(history.clone(), late, Time::Today).await?;
        assert_eq!(page.silent, [(page::Part::Sun, When::Hour(10))]);
        assert_eq!(page.missing, []);
        // Ten hours at the grid, and what the roof gave in them.
        assert!(is(page.sun, 2.0) && is(page.used, 7.0), "{page:?}");
        let week = asked(history, late, Time::Week).await?;
        let friday = When::Day {
            day: 12,
            weekday: 4,
        };
        assert_eq!(week.silent, [(page::Part::Sun, When::Hour(10))]);
        assert_eq!(week.columns[4].when, friday);
        Ok(())
    }

    /// An inverter that has no power from nine in the evening to six.
    #[tokio::test]
    async fn an_inverter_that_sleeps_is_known_all_night() -> TestResult {
        let place = Place::new()?;
        let night = datetime!(2026-06-12 02:20 +2);
        let mut roof = Vec::new();
        for day in 0..4_i64 {
            let on = |hour: i64| datetime!(2026-06-08 00:00 +2) + Duration::hours(day * 24 + hour);
            let says = [100 + 10 * day, 105 + 10 * day].map(|kwh| kwh.to_string());
            let [morning, noon] = &says;
            let day = [
                (on(6), &**morning),
                (on(12), &**noon),
                (on(21), "unavailable"),
            ];
            roof.extend(told("roof", &in_unit("kWh"), &day));
        }
        let history = a_day_with(&place, &roof, night)?;
        let page = asked(history.clone(), night, Time::Today).await?;
        assert_eq!((&page.missing[..], &page.silent[..]), (&[][..], &[][..]));
        // Five steps of the grid, and nothing from the roof.
        assert!(is(page.sun, 0.0) && is(page.used, 1.25), "{page:?}");
        let evening = datetime!(2026-06-11 23:20 +2);
        let page = asked(history, evening, Time::Today).await?;
        assert_eq!((&page.missing[..], &page.silent[..]), (&[][..], &[][..]));
        Ok(())
    }

    /// The Wi-Fi is off from ten to six, and the meter at the grid is silent with it.
    /// What the house takes meanwhile is not nothing: nobody knows it before the morning.
    #[tokio::test]
    async fn a_meter_at_the_grid_never_sleeps() -> TestResult {
        let begin = datetime!(2026-06-08 00:00 +2);
        let mut changes = told("out", &in_unit("kWh"), &[(begin, "5")]);
        changes.extend(told("roof", &in_unit("kWh"), &[(begin, "100")]));
        for day in 0..5_i64 {
            let on = |hour: i64| begin + Duration::hours(day * 24 + hour);
            let says = [500 + 10 * day, 508 + 10 * day].map(|kwh| kwh.to_string());
            let [morning, noon] = &says;
            let day = [
                (on(6), &**morning),
                (on(12), &**noon),
                (on(22), "unavailable"),
            ];
            changes.extend(told("in", &in_unit("kWh"), &day));
        }
        changes.sort_by_key(|change| change.at);
        let since_ten = [(page::Part::Grid, When::Hour(22))];
        for (now, used, missing, silent) in [
            (
                datetime!(2026-06-11 23:50 +2),
                Some(10.0),
                &[][..],
                &since_ten[..],
            ),
            (
                datetime!(2026-06-12 02:20 +2),
                None,
                &[page::Part::Grid][..],
                &[][..],
            ),
            (datetime!(2026-06-12 07:00 +2), Some(2.0), &[][..], &[][..]),
        ] {
            let place = Place::new()?;
            let until: Vec<Change> = changes
                .iter()
                .filter(|one| one.at <= millis(now))
                .cloned()
                .collect();
            let page = asked(known_until(&place, &until, now)?, now, Time::Today).await?;
            assert_eq!(
                (&page.missing[..], &page.silent[..]),
                (missing, silent),
                "{now}"
            );
            assert_eq!(page.used.is_some(), used.is_some(), "{page:?}");
            assert!(used.is_none_or(|used| is(page.used, used)), "{page:?}");
        }
        Ok(())
    }

    /// A battery that has counted nothing before was not there before. One that has
    /// counted for years was, and nobody knew it.
    #[tokio::test]
    async fn a_new_battery_does_not_cut_the_month_of_the_others() -> TestResult {
        let now = datetime!(2026-06-12 15:20 +2);
        for (begins_with, since) in [
            (["0.0", "2.5"], None),
            (
                ["310.0", "312.5"],
                Some(When::Day {
                    day: 10,
                    weekday: 2,
                }),
            ),
        ] {
            let place = Place::new()?;
            let mut changes = told(
                "roof",
                &in_unit("kWh"),
                &[(datetime!(2026-06-08 00:00 +2), "100")],
            );
            let says = [
                (datetime!(2026-06-10 10:00 +2), begins_with[0]),
                (datetime!(2026-06-11 12:00 +2), begins_with[1]),
            ];
            for id in ["battery_out", "battery_in"] {
                changes.extend(told(id, &in_unit("kWh"), &says));
            }
            let history = a_day_with(&place, &changes, now)?;
            let mut house = house();
            house.batteries = vec![Battery {
                given: Some("sensor.battery_out".to_owned()),
                taken: Some("sensor.battery_in".to_owned()),
                ..Battery::default()
            }];
            let memory = Memory::default();
            memory.counts_with(Some(house));
            memory.is_now(Some(history));
            let source = Energies::new(memory, clock("Europe/Berlin", now)?);
            let page = source.energies(Time::Week).await.ok_or("nothing")?;
            assert_eq!(page.since, since, "{page:?}");
            assert!(is(page.from_battery, 2.5), "{page:?}");
            assert_eq!(page.columns[0].grid > 0.0, since.is_none(), "{page:?}");
        }
        Ok(())
    }

    /// An inverter that counts each day anew begins at 0 as well. It was there before, and
    /// nobody knows what it has made.
    #[tokio::test]
    async fn a_counter_of_the_day_is_not_new_because_it_begins_at_nothing() -> TestResult {
        let place = Place::new()?;
        let roof = told(
            "roof",
            &in_unit("kWh"),
            &[
                (datetime!(2026-06-10 06:00 +2), "0"),
                (datetime!(2026-06-10 18:00 +2), "9"),
                (datetime!(2026-06-11 06:00 +2), "0"),
                (datetime!(2026-06-11 18:00 +2), "8"),
            ],
        );
        let now = datetime!(2026-06-12 02:20 +2);
        let page = asked(a_day_with(&place, &roof, now)?, now, Time::Week).await?;
        let on_the_tenth = When::Day {
            day: 10,
            weekday: 2,
        };
        assert_eq!(page.since, Some(on_the_tenth), "{page:?}");
        assert!(is(page.sun, 17.0), "{page:?}");
        Ok(())
    }

    /// It was away for a week. The home has known it before, so nobody has to wait for it.
    #[tokio::test]
    async fn a_counter_that_was_away_for_days_is_not_new_to_the_home() -> TestResult {
        let place = Place::new()?;
        let roof = told(
            "roof",
            &in_unit("kWh"),
            &[
                (datetime!(2026-06-02 06:00 +2), "100"),
                (datetime!(2026-06-03 06:00 +2), "unavailable"),
                (datetime!(2026-06-10 10:00 +2), "130"),
            ],
        );
        let now = datetime!(2026-06-12 15:20 +2);
        let page = asked(a_day_with(&place, &roof, now)?, now, Time::Week).await?;
        assert_eq!(page.since, None, "{page:?}");
        assert!(is(page.sun, 30.0) && page.columns[0].grid > 0.0, "{page:?}");
        Ok(())
    }

    /// Nothing adds up if one falls silent before the first hour is over. Then that one is
    /// not known, and what the others say is there.
    #[tokio::test]
    async fn who_falls_silent_at_once_is_alone_in_that() -> TestResult {
        let now = datetime!(2026-06-12 13:20 +2);
        let begin = datetime!(2026-06-08 00:00 +2);
        let at_night = datetime!(2026-06-12 00:30 +2);
        let on_the_ninth = datetime!(2026-06-09 12:00 +2);
        for (time, gone) in [(Time::Today, at_night), (Time::Week, on_the_ninth)] {
            let place = Place::new()?;
            let mut changes = told(
                "roof",
                &in_unit("kWh"),
                &[(begin, "100"), (gone, "unavailable")],
            );
            // The home knows the battery since the 10th, and all of them count from then on.
            let battery = (datetime!(2026-06-10 10:00 +2), "310");
            for id in ["battery_out", "battery_in"] {
                changes.extend(told(id, &in_unit("kWh"), &[battery]));
            }
            let mut house = house();
            house.batteries = vec![Battery {
                given: Some("sensor.battery_out".to_owned()),
                taken: Some("sensor.battery_in".to_owned()),
                ..Battery::default()
            }];
            let memory = Memory::default();
            memory.counts_with(Some(house));
            memory.is_now(Some(a_day_with(&place, &changes, now)?));
            let source = Energies::new(memory, clock("Europe/Berlin", now)?);
            let page = source.energies(time).await.ok_or("nothing")?;
            assert_eq!(page.missing, [page::Part::Sun], "{page:?}");
            assert_eq!((page.used, &page.silent[..]), (None, &[][..]));
            assert!(page.from_grid.is_some_and(|kwh| kwh > 6.0), "{page:?}");
        }
        Ok(())
    }

    /// Of two roofs that fall silent the page says the earlier time, once. A roof of which
    /// one counter is not known is not known, and nobody asks since when.
    #[test]
    fn a_part_that_is_silent_is_named_once() {
        let mut house = house();
        house.roofs.push(Roof {
            power: "sensor.power_2".to_owned(),
            energy: Some("sensor.roof_2".to_owned()),
        });
        let hour = |at: i64| When::Hour(u8::try_from(at / HOUR).unwrap_or(u8::MAX));
        let part = |at: i64| Stretch {
            start: at * HOUR,
            end: (at + 1) * HOUR,
            when: hour(at * HOUR),
        };
        let parts: Vec<Stretch> = (0..24).map(part).collect();
        let known = |(id, heard): (&str, Heard)| {
            let counter = Counter {
                steps: (0..8).map(|at| (at * HOUR, 1.0)).collect(),
                heard,
                begins: None,
            };
            (id.to_owned(), counter)
        };
        let all = [
            ("sensor.in", Heard::Now),
            ("sensor.out", Heard::Now),
            ("sensor.roof", Heard::Last(10 * HOUR)),
            ("sensor.roof_2", Heard::Last(8 * HOUR)),
        ];
        let mut counters: BTreeMap<String, Counter> = all.into_iter().map(known).collect();
        let page = shown(&counters, &house, &parts, hour);
        assert_eq!(page.silent, [(page::Part::Sun, When::Hour(8))]);
        assert_eq!(page.missing, []);
        counters.remove("sensor.roof_2");
        let page = shown(&counters, &house, &parts, hour);
        assert_eq!((page.silent, page.missing), (vec![], vec![page::Part::Sun]));
        // The car has its own time, whenever the others begin to count.
        house.roofs.clear();
        house.cars = vec![Car {
            power: "sensor.wallbox_power".to_owned(),
            energy: Some("sensor.wallbox".to_owned()),
        }];
        let wallbox = known(("sensor.wallbox", Heard::Last(3 * HOUR)));
        counters.extend([wallbox]);
        if let Some(grid) = counters.get_mut("sensor.in") {
            grid.begins = Some(5 * HOUR);
        }
        let page = shown(&counters, &house, &parts, hour);
        assert_eq!(page.silent, [(page::Part::Car, When::Hour(3))]);
        assert!(is(page.cars, 8.0) && is(page.from_grid, 2.0), "{page:?}");
    }

    /// The car is not needed to know what the house has taken.
    #[tokio::test]
    async fn a_wallbox_that_comes_later_cuts_nothing() -> TestResult {
        let place = Place::new()?;
        let now = datetime!(2026-06-12 15:20 +2);
        let begin = datetime!(2026-06-08 00:00 +2);
        let mut changes = told("roof", &in_unit("kWh"), &[(begin, "100")]);
        let says = [
            (datetime!(2026-06-10 10:00 +2), "900"),
            (datetime!(2026-06-11 12:00 +2), "907"),
        ];
        changes.extend(told("wallbox", &in_unit("kWh"), &says));
        let history = a_day_with(&place, &changes, now)?;
        let mut house = house();
        house.cars = vec![Car {
            power: "sensor.wallbox_power".to_owned(),
            energy: Some("sensor.wallbox".to_owned()),
        }];
        let memory = Memory::default();
        memory.counts_with(Some(house));
        memory.is_now(Some(history));
        let source = Energies::new(memory, clock("Europe/Berlin", now)?);
        let page = source.energies(Time::Week).await.ok_or("nothing")?;
        assert_eq!(page.since, None);
        assert!(is(page.cars, 7.0) && page.columns[0].grid > 0.0, "{page:?}");
        Ok(())
    }
}
