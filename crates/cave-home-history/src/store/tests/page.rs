// SPDX-License-Identifier: Apache-2.0
//! What a page shows of one entity, in one answer.

use super::disk::TestDisk;
use super::model::{SMALL, START, settings};
use super::questions::change;
use super::support::{Dice, TestResult};
use crate::store::history::History;
use crate::store::segment::{DAY, HOUR};
use crate::store::value::{Change, Description};
use crate::store::{Settings, Span, Zone};
use serde_json::{Value as Json, json};
use std::sync::Arc;

const MINUTE: i64 = 60_000;

fn home() -> Result<History, Box<dyn std::error::Error>> {
    let settings = Settings {
        zone: Zone::named("Europe/Istanbul").ok_or("no such zone")?,
        ..settings()
    };
    Ok(History::on(
        Arc::new(TestDisk::default()),
        &settings,
        SMALL,
    )?)
}

fn about(change: Change, name: &str, unit: &str, class: &str) -> Change {
    let description = Description {
        name: Some(name.into()),
        unit: (!unit.is_empty()).then(|| unit.into()),
        device_class: None,
        state_class: Some(class.into()),
    };
    Change {
        description: Some(Arc::new(description)),
        ..change
    }
}

fn json(
    history: &History,
    id: &str,
    span: Span,
    now: i64,
) -> Result<Json, Box<dyn std::error::Error>> {
    let page = history.page(id, span, now).ok_or("no page")?;
    Ok(serde_json::from_str(&page.to_json())?)
}

#[test]
fn a_thermostat_has_a_line_for_each_of_its_numbers() -> TestResult {
    let history = home()?;
    let id = "climate.bath";
    let now = START + 2 * DAY;
    let at = |minutes: i64| now - minutes * MINUTE;
    history.record(&[
        about(change(id, at(500), "heat"), "Bath", "", ""),
        about(
            change("climate.bath#temperature", at(500), "21"),
            "Bath",
            "°C",
            "",
        ),
        about(
            change("climate.bath#current_temperature", at(500), "19.5"),
            "Bath",
            "°C",
            "",
        ),
        change("climate.bath#current_temperature", at(300), "20.5"),
        change("climate.bath#current_temperature", at(200), "unavailable"),
        change("climate.bath#current_temperature", at(100), "20.75"),
        change(id, at(60), "off"),
    ]);
    history.know_until(now);
    let from = now - 6 * HOUR;
    let page = json(&history, id, Span::Hours, now)?;
    let expected = json!({
        "entity_id": "climate.bath",
        "name": "Bath",
        "from": from,
        "to": now,
        "series": [
            {
                "attribute": null, "unit": null, "step": 0, "line": [], "amounts": [],
                "stretches": [
                    {"from": from, "to": at(60), "state": "heat"},
                    {"from": at(60), "to": now, "state": "off"},
                ],
                "is_cut": false,
            },
            {
                "attribute": "current_temperature", "unit": "°C", "step": 0,
                "line": [
                    [from, 19.5, 19.5, 19.5],
                    [at(300), 20.5, 20.5, 20.5],
                    [at(200)],
                    [at(100), 20.75, 20.75, 20.75],
                ],
                "amounts": [], "stretches": [], "is_cut": false,
            },
            {
                "attribute": "temperature", "unit": "°C", "step": 0,
                "line": [[from, 21.0, 21.0, 21.0]],
                "amounts": [], "stretches": [], "is_cut": false,
            },
        ],
        "last_change": {"at": at(60), "state": "off"},
        "last_active": null,
    });
    assert_eq!(page, expected);
    assert_eq!(history.page("climate.none", Span::Day, now), None);
    // An attribute alone is no page.
    assert_eq!(
        history.page("climate.bath#temperature", Span::Day, now),
        None
    );
    Ok(())
}

#[test]
fn a_door_says_when_it_was_open_last_and_for_how_long() -> TestResult {
    let history = home()?;
    let id = "binary_sensor.door";
    let now = START + 40 * DAY;
    history.record(&[
        change(id, START, "off"),
        change(id, START + DAY, "on"),
        change(id, START + DAY + HOUR, "off"),
        change(id, now - 5 * HOUR, "unavailable"),
        change(id, now - 4 * HOUR, "off"),
        change(id, now - 3 * HOUR, ""),
        change(id, now - 2 * HOUR, "off"),
        change(id, now - HOUR, "off"),
    ]);
    history.know_until(now);
    for _ in 0..2 {
        let page = json(&history, id, Span::Day, now)?;
        assert_eq!(page["last_active"], json!(START + DAY));
        assert_eq!(
            page["last_change"],
            json!({"at": START + DAY + HOUR, "state": "off"})
        );
        let stretches = json!([
            {"from": now - DAY, "to": now - 5 * HOUR, "state": "off"},
            {"from": now - 5 * HOUR, "to": now - 4 * HOUR, "state": "unavailable"},
            {"from": now - 4 * HOUR, "to": now - 3 * HOUR, "state": "off"},
            {"from": now - 2 * HOUR, "to": now, "state": "off"},
        ]);
        assert_eq!(page["series"][0]["stretches"], stretches);
        history.tidy(now, true)?;
    }
    Ok(())
}

#[test]
fn a_meter_has_amounts_for_the_days_of_the_home() -> TestResult {
    let history = home()?;
    let id = "sensor.energy";
    let zone = Zone::named("Europe/Istanbul").ok_or("no such zone")?;
    let now = START + 20 * DAY + 5 * HOUR;
    let states = (0..=20 * 24 + 5).map(|hour: i64| {
        let state = format!("{hour}.5");
        about(
            change(id, START + hour * HOUR, &state),
            "Meter",
            "kWh",
            "total_increasing",
        )
    });
    history.record(&states.collect::<Vec<_>>());
    history.know_until(now);
    let page = history.page(id, Span::Week, now).ok_or("no page")?;
    let amounts = &page.series[0].amounts;
    assert_eq!(amounts.len(), 8);
    let (midnight, end) = zone.around(now - 3 * DAY, crate::store::Period::Day);
    let found = amounts.iter().find(|amount| amount.from == midnight);
    let found = found.ok_or("no such day")?;
    assert_eq!((found.to, found.growth), (end, 24.0));
    // The first is a whole day too, although the line begins later.
    assert!(amounts[0].from < page.from && (amounts[0].growth - 24.0).abs() < 1e-9);
    let page = history.page(id, Span::Day, now).ok_or("no page")?;
    assert!(
        page.series[0]
            .amounts
            .iter()
            .all(|amount| amount.to - amount.from == HOUR)
    );
    Ok(())
}

#[test]
fn a_page_has_an_end_however_much_happened() -> TestResult {
    let history = home()?;
    let mut dice = Dice::new(1);
    let mut changes = Vec::new();
    for minute in 0..40 * 24 * 60 {
        let at = START + minute * MINUTE;
        changes.push(change(
            "light.disco",
            at,
            if minute % 2 == 0 { "on" } else { "off" },
        ));
        if minute % 3 == 0 {
            changes.push(change("sensor.wild", at, &dice.below(1_000).to_string()));
        }
    }
    let now = START + 40 * DAY;
    for some in changes.chunks(5_000) {
        history.record(some);
        history.save()?;
        history.tidy(some[some.len() - 1].at, true)?;
    }
    history.know_until(now);
    for span in [Span::Hours, Span::Day, Span::Week, Span::Month, Span::Year] {
        for id in ["light.disco", "sensor.wild"] {
            let page = history.page(id, span, now).ok_or("no page")?;
            let series = &page.series[0];
            assert!(series.line.len() <= 300 && series.stretches.len() <= 200);
            assert!(page.to_json().len() < 30_000, "{}", page.to_json().len());
            if id == "light.disco" {
                assert_eq!(
                    series.is_cut,
                    span != Span::Hours || series.stretches.len() == 200
                );
                // The latest of them, without a gap.
                assert_eq!(series.stretches.last().map(|s| s.to), Some(now));
                assert!(
                    series
                        .stretches
                        .windows(2)
                        .all(|two| two[0].to == two[1].from)
                );
            } else {
                assert!(series.line.len() > 30 && (span == Span::Hours || series.step > 0));
                assert!(series.stretches.is_empty());
            }
        }
    }
    Ok(())
}

#[test]
fn a_span_has_a_name() {
    for (name, span) in [
        ("hours", Span::Hours),
        ("day", Span::Day),
        ("week", Span::Week),
        ("month", Span::Month),
        ("year", Span::Year),
    ] {
        assert_eq!(name.parse(), Ok(span));
    }
    assert!("decade".parse::<Span>().is_err());
}
