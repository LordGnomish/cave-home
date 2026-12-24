// SPDX-License-Identifier: Apache-2.0
//! What a day and several days of a house were, against what Home Assistant makes
//! of the same states (`tests/data/ask_home_assistant.py`).

use cave_home_energy::report::{Flows, Measured, Part, Report, Slot, Use, to_kwh};
use cave_home_energy::{Battery, Car, EnergyConfig, Flow, Grid, Roof};
use cave_home_history::store::{Change, Description, History, Number, Period, Settings};
use cave_home_history::store::{Value as State, Zone};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// A folder of its own, which is removed when the test is over.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> std::io::Result<Self> {
        let name = format!("cave-home-energy-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder)?;
        Ok(Self(folder))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sensor(name: &str) -> String {
    format!("sensor.{name}")
}

fn grid() -> Grid {
    Grid {
        power: Flow {
            entity: "sensor.grid".to_owned(),
            inverted: false,
        },
        taken: Some(sensor("grid_in")),
        given: Some(sensor("grid_out")),
    }
}

fn roof(name: &str) -> Roof {
    Roof {
        power: format!("sensor.{name}_power"),
        energy: Some(sensor(name)),
    }
}

fn battery() -> Battery {
    Battery {
        power: Flow {
            entity: "sensor.battery".to_owned(),
            inverted: false,
        },
        given: Some(sensor("battery_out")),
        taken: Some(sensor("battery_in")),
        behind: None,
    }
}

fn house() -> EnergyConfig {
    EnergyConfig {
        grid: Some(grid()),
        roofs: vec![roof("roof_south"), roof("roof_north")],
        batteries: vec![battery()],
        ..EnergyConfig::default()
    }
}

fn answers() -> Result<Value, TestError> {
    Ok(serde_json::from_str(include_str!("data/energy.json"))?)
}

fn is_near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// The history in which what `case` says has happened.
fn history(case: &Value, folder: &Folder) -> Result<History, TestError> {
    let settings = Settings {
        keep_free: 0,
        zone: Zone::named("Europe/Berlin").ok_or("no such zone")?,
        ..Settings::default()
    };
    let history = History::open(&folder.0, &settings)?;
    let mut changes = Vec::new();
    for state in case["states"].as_array().ok_or("no states")? {
        let id = state[1].as_str().ok_or("no meter")?;
        let says = state[2].as_str().ok_or("no state")?;
        let about = &case["meters"][id];
        let text = |value: &Value| value.as_str().map(Arc::from);
        changes.push(Change {
            entity_id: id.into(),
            at: state[0].as_i64().ok_or("no time")?,
            value: Number::parse(says).map_or_else(|| State::Word(says.into()), State::Number),
            description: Some(Arc::new(Description {
                unit: text(&about[0]),
                state_class: text(&about[1]),
                ..Description::default()
            })),
        });
    }
    let last = changes.last().ok_or("nothing happens")?.at;
    history.record(&changes);
    history.save()?;
    history.know_until(last + 600_000);
    Ok(history)
}

/// What the meters have counted there.
fn measured(history: &History, from: i64, to: i64, period: Period) -> Measured {
    let config = house();
    let meters = config.meters();
    let ids: Vec<&str> = meters.iter().map(String::as_str).collect();
    let zone = Zone::named("Europe/Berlin").unwrap_or_else(Zone::utc);
    let mut measured = Measured::new();
    for (id, statistics) in history.statistics(&ids, from, to, period, &zone) {
        let about = history.described(&id, to);
        let unit = about.and_then(|about| about.unit.clone());
        let kwh = |growth| to_kwh(growth, unit.as_deref().unwrap_or_default());
        let rows = statistics.into_iter();
        let rows = rows.filter_map(|row| Some((row.start, kwh(row.growth)?)));
        measured.insert(id.to_string(), rows.collect());
    }
    measured
}

#[test]
fn a_day_and_several_days_are_what_home_assistant_says() -> TestResult {
    let answers = answers()?;
    let cases = answers["cases"].as_array().ok_or("no cases")?;
    let mut hours = Vec::new();
    for (number, case) in cases.iter().enumerate() {
        let folder = Folder::new(&format!("day-{number}"))?;
        let history = history(case, &folder)?;
        for asked in case["asked"].as_array().ok_or("nothing asked")? {
            let time = |name: &str| asked[name].as_i64().ok_or("no time");
            let period = match asked["period"].as_str() {
                Some("hour") => Period::Hour,
                _ => Period::Day,
            };
            let measured = measured(&history, time("from")?, time("to")?, period);
            let report = Report::of(&house(), &measured);
            assert_eq!(report.missing, []);
            let times = asked["sums"]["timestamps"].as_array().ok_or("no times")?;
            assert_eq!(report.slots.len(), times.len());
            if period == Period::Hour {
                hours.push(times.len());
            }
            for (slot, time) in report.slots.iter().zip(times) {
                assert_eq!(Some(slot.start), time.as_i64());
                let at = |of: &str, what: &str| {
                    let all = &asked[of][what];
                    all[slot.start.to_string()].as_f64().unwrap_or_default()
                };
                compare(slot, &at)?;
            }
            let of_all = |of: &str, what: &str| asked[of]["total"][what].as_f64().unwrap_or(-1.0);
            let all = Slot {
                start: 0,
                flows: report.flows,
                used: report.used.ok_or("nothing is known")?,
            };
            compare(&all, &of_all)?;
            let own = 1.0 - of_all("sums", "from_grid") / of_all("shares", "used_total");
            assert!(report.own().is_some_and(|share| is_near(share, own)));
        }
    }
    hours.sort_unstable();
    assert_eq!(hours, [23, 24, 24, 25]);
    Ok(())
}

fn compare(slot: &Slot, expected: &dyn Fn(&str, &str) -> f64) -> TestResult {
    let Slot { flows, used, .. } = slot;
    for (of, what, given) in [
        ("sums", "from_grid", flows.from_grid),
        ("sums", "to_grid", flows.to_grid),
        ("sums", "solar", flows.sun),
        ("sums", "from_battery", flows.from_battery),
        ("sums", "to_battery", flows.to_battery),
        ("shares", "used_total", used.total),
        ("shares", "used_solar", used.sun),
        ("shares", "used_battery", used.battery),
        ("shares", "used_grid", used.grid),
    ] {
        let expected = expected(of, what);
        if !is_near(given, expected) {
            let start = slot.start;
            return Err(format!("{what} at {start}: {given} and not {expected}").into());
        }
    }
    Ok(())
}

/// However much comes from where, and goes where.
#[test]
fn the_energy_of_an_hour_is_shared_out_as_there() -> TestResult {
    let answers = answers()?;
    let shares = answers["shares"].as_array().ok_or("no shares")?;
    assert_eq!(shares.len(), 300);
    for share in shares {
        let number = |list: usize, at: usize| share[list][at].as_f64().unwrap_or(f64::NAN);
        let used = Use::of(&Flows {
            from_grid: number(0, 0),
            to_grid: number(0, 1),
            sun: number(0, 2),
            to_battery: number(0, 3),
            from_battery: number(0, 4),
        });
        for (at, given) in [used.total, used.sun, used.battery, used.grid]
            .into_iter()
            .enumerate()
        {
            assert!(is_near(given, number(1, at)), "{share}: {used:?}");
        }
    }
    Ok(())
}

fn hours(all: &[(&str, &[f64])]) -> Measured {
    let rows = |amounts: &[f64]| (0..).zip(amounts.iter().copied()).collect();
    let row = |(name, amounts): &(&str, &[f64])| (format!("sensor.{name}"), rows(amounts));
    all.iter().map(row).collect()
}

/// Without one of its counters nobody knows what the house has taken, and
/// nothing is said about it. What is known is shown.
#[test]
fn a_part_that_is_not_known_is_named() {
    let all = [
        ("grid_in", &[1.0, 0.0][..]),
        ("grid_out", &[0.0, 1.0]),
        ("roof_south", &[0.0, 3.0]),
        ("roof_north", &[0.0, 0.0]),
        ("battery_out", &[0.5, 0.0]),
        ("battery_in", &[0.0, 1.0]),
    ];
    let report = Report::of(&house(), &hours(&all));
    assert_eq!(report.missing, []);
    assert!(report.used.is_some_and(|used| is_near(used.total, 2.5)));
    for (without, part) in [
        ("grid_in", Part::Grid),
        ("grid_out", Part::Grid),
        ("roof_north", Part::Roof),
        ("battery_in", Part::Battery),
    ] {
        let rest: Vec<_> = all
            .into_iter()
            .filter(|(name, _)| *name != without)
            .collect();
        let report = Report::of(&house(), &hours(&rest));
        assert_eq!(report.missing, [part]);
        assert_eq!((report.used, report.own()), (None, None));
        assert_eq!(report.slots, [] as [Slot; 0]);
        let is_known = |part| report.has(part);
        assert_eq!(is_known(Part::Grid), part != Part::Grid);
        assert_eq!(is_known(Part::Roof), part != Part::Roof);
    }
    // The household has not said which counter it is, or has no meter at all.
    let mut config = house();
    config.roofs[1].energy = None;
    assert_eq!(Report::of(&config, &hours(&all)).missing, [Part::Roof]);
    config.grid = None;
    let report = Report::of(&config, &hours(&all));
    assert_eq!(report.missing, [Part::Grid, Part::Roof]);
}

/// A part the house does not have is not missing.
#[test]
fn a_house_without_a_roof_takes_everything_from_the_grid() {
    let config = EnergyConfig {
        grid: Some(Grid {
            given: None,
            ..grid()
        }),
        ..EnergyConfig::default()
    };
    let report = Report::of(&config, &hours(&[("grid_in", &[1.0, 2.0])]));
    assert_eq!(report.missing, []);
    assert!(report.used.is_some_and(|used| is_near(used.grid, 3.0)));
    assert!(report.own().is_some_and(|own| is_near(own, 0.0)));
    assert!(!report.has(Part::Roof) && !report.has(Part::Battery));
    // Nothing has been taken: there is no share of nothing.
    let report = Report::of(&config, &hours(&[("grid_in", &[0.0])]));
    assert_eq!(report.own(), None);
}

/// With panels, energy can go to the grid, and somebody has to say how much.
#[test]
fn a_house_with_panels_needs_both_counters_of_the_grid() {
    let mut config = house();
    if let Some(grid) = &mut config.grid {
        grid.given = None;
    }
    let report = Report::of(&config, &hours(&[("grid_in", &[1.0])]));
    assert!(report.missing.contains(&Part::Grid));
}

/// What that inverter gives has the battery in it.
#[test]
fn a_battery_behind_the_inverter_is_counted_once() {
    let mut config = house();
    config.batteries[0].behind = Some(0);
    let report = Report::of(
        &config,
        &hours(&[
            ("grid_in", &[0.0, 0.0]),
            ("grid_out", &[0.0, 0.0]),
            // 3 from the sun, of which 1 goes into the battery and comes out later.
            ("roof_south", &[2.0, 1.0]),
            ("roof_north", &[0.0, 0.0]),
            ("battery_in", &[1.0, 0.0]),
            ("battery_out", &[0.0, 1.0]),
        ]),
    );
    assert!(is_near(report.flows.sun, 3.0), "{report:?}");
    let used = report.used.unwrap_or_default();
    let parts = [used.total, used.sun, used.battery, used.grid];
    let expected = [3.0, 2.0, 1.0, 0.0];
    let mut all = parts.into_iter().zip(expected);
    assert!(all.all(|(a, b)| is_near(a, b)), "{parts:?}");
    assert!(report.own().is_some_and(|own| is_near(own, 1.0)));
}

/// Without the counters of the battery nobody knows what the panels have made
/// either.
#[test]
fn a_roof_with_an_unknown_battery_behind_it_is_not_shown() {
    let mut config = house();
    config.batteries[0].behind = Some(0);
    let all = [
        ("grid_in", &[0.0][..]),
        ("grid_out", &[0.0]),
        ("roof_south", &[2.0]),
        ("roof_north", &[0.0]),
    ];
    let report = Report::of(&config, &hours(&all));
    assert_eq!(report.missing, [Part::Battery]);
    assert!(!report.has(Part::Roof));
    assert!(is_near(report.flows.sun, 0.0));
}

/// More has gone to the grid than there was.
#[test]
fn a_house_that_would_take_less_than_nothing_is_not_known() {
    let mut all = [
        ("grid_in", &[0.0][..]),
        ("grid_out", &[1.0]),
        ("roof_south", &[0.5]),
        ("roof_north", &[0.0]),
        ("battery_out", &[0.0]),
        ("battery_in", &[0.0]),
    ];
    let report = Report::of(&house(), &hours(&all));
    assert_eq!((report.used, report.own()), (None, None));
    assert_eq!(report.missing, [Part::Grid]);
    assert_eq!(report.slots, [] as [Slot; 0]);
    assert!(!report.has(Part::Grid));
    // The meters are not read in the same second.
    all[2].1 = &[0.95];
    let report = Report::of(&house(), &hours(&all));
    assert_eq!((report.used.is_some(), report.missing), (true, vec![]));
}

#[test]
fn a_car_is_a_part_of_what_the_house_takes() {
    let mut config = house();
    config.cars = vec![Car {
        power: "sensor.wallbox_power".to_owned(),
        energy: Some(sensor("wallbox")),
    }];
    let mut all = hours(&[
        ("grid_in", &[5.0]),
        ("grid_out", &[0.0]),
        ("roof_south", &[1.0]),
        ("roof_north", &[0.0]),
        ("battery_in", &[0.0]),
        ("battery_out", &[0.0]),
    ]);
    // The house is known without it.
    let report = Report::of(&config, &all);
    assert_eq!((&report.missing[..], report.cars), (&[Part::Car][..], None));
    assert!(report.used.is_some_and(|used| is_near(used.total, 6.0)));
    all.insert("sensor.wallbox".to_owned(), BTreeMap::from([(0, 4.0)]));
    let report = Report::of(&config, &all);
    assert!(report.cars.is_some_and(|cars| is_near(cars, 4.0)));
    assert!(report.used.is_some_and(|used| is_near(used.total, 6.0)));
}

/// The factors are those of `util/unit_conversion.py`.
#[test]
fn every_unit_of_energy_is_read() {
    for (unit, one) in [
        ("kWh", 1.0),
        ("Wh", 1e-3),
        ("mWh", 1e-6),
        ("MWh", 1e3),
        ("GWh", 1e6),
        ("TWh", 1e9),
        ("MJ", 1.0 / 3.6),
        ("GJ", 1e3 / 3.6),
        ("kJ", 1.0 / 3600.0),
        ("J", 1.0 / 3.6e6),
        ("kcal", 4.184 / 3600.0),
        ("thm", 105.4804 / 3.6),
    ] {
        let given = to_kwh(1.0, unit).unwrap_or_default();
        assert!((given / one - 1.0).abs() < 1e-9, "{unit}: {given}");
    }
    for no_energy in ["", "kW", "m³"] {
        assert_eq!(to_kwh(1.0, no_energy), None);
    }
}
