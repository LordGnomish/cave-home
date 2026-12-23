// SPDX-License-Identifier: Apache-2.0
//! Meters that say when they began again, angles, hours at half past, and
//! attributes that have a history of their own.

use super::disk::TestDisk;
use super::model::{SMALL, START, settings};
use super::questions::change;
use super::support::TestResult;
use crate::store::history::History;
use crate::store::segment::{DAY, HOUR};
use crate::store::value::{Change, Description};
use crate::store::window::{Meter, Rule, Sum, windows_of};
use crate::store::zone::{Period, Zone};
use crate::store::{Settings, Statistics};
use std::sync::Arc;

pub type Opened = Result<History, Box<dyn std::error::Error>>;

pub fn home(disk: &TestDisk, zone: &str) -> Opened {
    let settings = Settings {
        zone: Zone::named(zone).ok_or("no such zone")?,
        ..settings()
    };
    Ok(History::on(Arc::new(disk.clone()), &settings, SMALL)?)
}

pub fn of_class(class: &str, change: Change) -> Change {
    let description = Description {
        state_class: Some(class.into()),
        ..Description::default()
    };
    Change {
        description: Some(Arc::new(description)),
        ..change
    }
}

pub fn days(history: &History, id: &str, to: i64) -> Vec<Statistics> {
    let days = history.statistics(&[id], START, to, Period::Day, &Zone::utc());
    days.into_iter().flat_map(|(_, days)| days).collect()
}

#[test]
fn a_meter_that_says_when_it_began_again_counts_from_there() -> TestResult {
    let id = "sensor.energy";
    let reset = "sensor.energy#last_reset";
    let history = home(&TestDisk::default(), "UTC")?;
    let say = |hour: i64, state: &str, since: Option<&str>| {
        let at = START + hour * HOUR;
        let mut changes = Vec::new();
        changes.extend(since.map(|since| change(reset, at, since)));
        changes.push(of_class("total", change(id, at, state)));
        history.record(&changes);
    };
    say(1, "5", Some("monday"));
    say(2, "7", None);
    // Backwards without beginning again.
    say(3, "6.5", None);
    // Again at 0, and it says more than before.
    say(4, "9", Some("tuesday"));
    // The next day, across midnight.
    say(26, "10", None);
    say(27, "3", Some("wednesday"));
    // The hub was off, and the meter has not begun again.
    history.break_off(START + 28 * HOUR);
    say(30, "4", Some("wednesday"));
    let now = START + 2 * DAY;
    history.know_until(now);
    for tidied in [false, true] {
        let growth: Vec<f64> = days(&history, id, now).iter().map(|d| d.growth).collect();
        let expected = [2.0 - 0.5 + 9.0, 1.0 + 3.0 + 1.0];
        let is_right = growth
            .iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 1e-9);
        assert!(growth.len() == 2 && is_right, "{tidied}: {growth:?}");
        history.tidy(START + 20 * DAY, true)?;
    }
    Ok(())
}

#[test]
fn north_is_between_350_and_10_degrees() -> TestResult {
    let id = "sensor.wind";
    let history = home(&TestDisk::default(), "UTC")?;
    let wind = |at, angle: &str| of_class("measurement_angle", change(id, at, angle));
    history.record(&[
        wind(START, "350"),
        wind(START + DAY / 2, "10"),
        // Three quarters from the east, one from the south.
        wind(START + DAY, "90"),
        wind(START + DAY + DAY * 3 / 4, "180"),
    ]);
    let now = START + 2 * DAY;
    history.know_until(now);
    for tidied in [false, true] {
        let days = days(&history, id, now);
        let off_north = (days[0].mean + 180.0) % 360.0 - 180.0;
        assert!(off_north.abs() < 0.05, "{tidied}: {}", days[0].mean);
        assert!((0.0..360.0).contains(&days[0].mean));
        // The direction of 3 parts to the east and 1 to the south.
        let expected = 90.0 + 1.0_f64.atan2(3.0).to_degrees();
        assert!(
            (days[1].mean - expected).abs() < 0.05,
            "{tidied}: {}",
            days[1].mean
        );
        assert!(days.iter().all(|day| day.growth.abs() < f64::EPSILON));
        let line = history.line(id, START, START + DAY, 3);
        let is_north = |mean: f64| !(11.0..=349.0).contains(&mean);
        let means = line.iter().filter_map(|p| p.value).map(|v| v.mean);
        assert!(
            means.clone().count() > 0 && means.clone().all(is_north),
            "{line:?}"
        );
        history.tidy(START + 20 * DAY, true)?;
    }
    Ok(())
}

#[test]
fn an_hour_begins_when_it_does_at_home() -> TestResult {
    let id = "sensor.bath";
    for (zone, off) in [
        ("Asia/Kolkata", 30),
        ("Asia/Kathmandu", 15),
        ("Europe/Istanbul", 0),
    ] {
        let home_zone = Zone::named(zone).ok_or("no such zone")?;
        let (midnight, _) = home_zone.around(START + DAY, Period::Day);
        let disk = TestDisk::default();
        let history = home(&disk, zone)?;
        // Another number exactly at each midnight.
        let changes = (0..5).map(|day| change(id, midnight + day * DAY, &(day * 10).to_string()));
        history.record(&changes.collect::<Vec<_>>());
        let now = midnight + 5 * DAY;
        history.know_until(now);
        for keeps in ["states", "averages"] {
            let days = history.statistics(&[id], midnight, now, Period::Day, &home_zone);
            let days = &days[0].1;
            assert_eq!(days.len(), 5, "{zone} {keeps}");
            for (day, found) in (0_i32..).zip(days) {
                let mean = f64::from(day * 10);
                assert!(
                    (found.mean - mean).abs() < 1e-9,
                    "{zone} {keeps}: {found:?}"
                );
                assert_eq!(found.known_for, DAY, "{zone} {keeps}");
            }
            let hours = history.statistics(&[id], midnight, now, Period::Hour, &home_zone);
            assert_eq!(hours[0].1.len(), 120, "{zone} {keeps}");
            let minute = hours[0].1[0].start.rem_euclid(HOUR) / 60_000;
            assert_eq!(minute, off, "{zone} {keeps}");
            // Long after, when only the hours are there.
            history.tidy(now + 40 * DAY, true)?;
            history.know_until(now);
        }
        assert!(disk.names().iter().all(|name| !name.starts_with("fivemin")));
        let found = history
            .state_at(id, midnight + DAY + 60_000)
            .ok_or("nothing")?;
        assert_eq!(
            (found.value.to_string(), found.is_average),
            ("10.00".to_owned(), true)
        );
    }
    Ok(())
}

#[test]
fn an_attribute_has_a_history_and_is_no_entity() -> TestResult {
    let history = home(&TestDisk::default(), "UTC")?;
    history.record(&[
        change("climate.bath", START, "off"),
        change("climate.bath", START + 5, "heat"),
        change("climate.bath#current_temperature", START, "19.5"),
        change("climate.bath#hvac_action", START, "idle"),
        change("climate.bath#hvac_action", START + 5, "heating"),
    ]);
    let now = START + DAY;
    history.know_until(now);
    for _ in 0..2 {
        let entities = history.entities();
        let ids: Vec<_> = entities.iter().map(|e| &*e.entity_id).collect();
        assert_eq!(ids, ["climate.bath"]);
        assert_eq!(
            history.attributes("climate.bath"),
            ["current_temperature", "hvac_action"].map(Arc::from)
        );
        assert!(history.attributes("climate.ba").is_empty());
        let events = history.events(&[], START, now, 10);
        let told: Vec<_> = events.iter().map(|e| (&*e.entity_id, &*e.state)).collect();
        assert_eq!(told, [("climate.bath", "heat")]);
        let found = history.state_at("climate.bath#current_temperature", now - 1);
        assert_eq!(found.map(|s| s.value.to_string()).as_deref(), Some("19.5"));
        history.tidy(START + 2 * DAY, true)?;
    }
    Ok(())
}

#[test]
fn angles_add_up_as_directions() {
    let rule = Rule::from(Meter::Angle);
    let states = [
        // First from two sides, and then for certain from one.
        change("a", 0, "0"),
        change("a", 50, "170"),
        change("a", 100, "300"),
    ];
    let states: Vec<_> = states
        .into_iter()
        .map(|c| crate::store::Entry {
            at: c.at,
            value: c.value,
        })
        .collect();
    let mut sum = Sum::new(Meter::Angle);
    for window in windows_of(None, &states, (0, 200), 100, &rule) {
        sum.add(&window);
    }
    let whole = windows_of(None, &states, (0, 200), 200, &rule);
    let (parts, whole) = (sum.mean().unwrap_or(-1.0), whole[0].mean.value());
    assert!((parts - whole).abs() < 0.05, "{parts} {whole}");
}

#[test]
fn saying_for_the_first_time_when_it_began_is_no_new_beginning() -> TestResult {
    let id = "sensor.energy";
    let history = home(&TestDisk::default(), "UTC")?;
    history.record(&[
        of_class("total", change(id, START, "100")),
        change("sensor.energy#last_reset", START + HOUR, "monday"),
        change(id, START + HOUR, "101"),
    ]);
    history.know_until(START + DAY);
    let days = days(&history, id, START + DAY);
    assert!((days[0].growth - 1.0).abs() < 1e-9, "{}", days[0].growth);
    Ok(())
}
