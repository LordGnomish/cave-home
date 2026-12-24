// SPDX-License-Identifier: Apache-2.0
//! Several calendars as one: the homes of `tests/compared/groups.yaml`, and what
//! Home Assistant shows there (`tools/compare.py` of cave-home-groups).

use crate::support::{Rig, Scratch, TestError, TestResult, minutes, text, until, whole_day};
use cave_home_calendar::home::{CalendarConfig, CalendarsConfig, Source};
use serde_json::{Map, Value, json};
use std::time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::datetime;

/// `events` as a file has them.
fn written(events: &Value) -> String {
    let mut lines: Vec<String> = Vec::new();
    for event in events.as_array().into_iter().flatten() {
        lines.push("BEGIN:VEVENT".to_owned());
        for (name, field) in [("DTSTART", "start"), ("DTEND", "end")] {
            let when = event[field].as_str().unwrap_or_default();
            let when = when.replace("+00:00", "Z").replace(['-', ':'], "");
            let kind = if when.contains('T') {
                ""
            } else {
                ";VALUE=DATE"
            };
            lines.push(format!("{name}{kind}:{when}"));
        }
        for (name, field) in [
            ("SUMMARY", "summary"),
            ("LOCATION", "location"),
            ("DESCRIPTION", "description"),
        ] {
            if let Some(said) = event[field].as_str() {
                lines.push(format!("{name}:{said}"));
            }
        }
        lines.push("END:VEVENT".to_owned());
    }
    text(&lines.join("\n"))
}

/// The home of `case`: its calendars are files, and one that nobody has read yet
/// has none.
async fn home(case: &Value) -> Result<Rig, TestError> {
    let scratch = Scratch::new()?;
    let mut calendars = Vec::new();
    for (id, events) in case["calendars"].as_object().ok_or("no calendars")? {
        let file = format!("{id}.ics");
        if !events.is_null() {
            std::fs::write(scratch.path().join(&file), written(events))?;
        }
        calendars.push(CalendarConfig {
            id: id.clone(),
            name: id.clone(),
            source: Source::File(file.into()),
        });
    }
    for group in case["groups"].as_array().ok_or("no groups")? {
        let name = group["name"].as_str().ok_or("no name")?;
        calendars.push(CalendarConfig {
            id: name.to_lowercase().replace(' ', "_"),
            name: name.to_owned(),
            source: Source::Group(serde_json::from_value(group["entities"].clone())?),
        });
    }
    let at = OffsetDateTime::parse(case["at"].as_str().ok_or("no time")?, &Rfc3339)?;
    let zone = case["zone"].as_str().ok_or("no zone")?;
    Rig::new(scratch, (at, zone), CalendarsConfig { calendars }, "[]").await
}

/// What `entity_id` shows, in the words of the answers.
fn shown(rig: &Rig, entity_id: &str) -> Value {
    let Some(state) = rig.home.states().get(entity_id) else {
        return Value::Null;
    };
    let mut attributes: Map<String, Value> = state.attributes.into_iter().collect();
    if state.state == "unavailable" {
        // What the home remembers of one that is away is for the home to say.
        attributes.retain(|name, _| name == "friendly_name");
    }
    json!({"state": state.state, "attributes": attributes})
}

async fn answer(rig: &Rig, asks: &Value, entity_id: &str) -> Value {
    let mut data = asks.clone();
    data["entity_id"] = json!(entity_id);
    let services = rig.home.services();
    let answer = services.call("calendar", "get_events", Some(data), None, true);
    let answer = answer.await.ok().flatten();
    answer.map_or(Value::Null, |answer| answer[entity_id].clone())
}

#[tokio::test]
async fn groups_of_calendars_are_what_they_are_in_home_assistant() -> TestResult {
    let answers: Value = serde_json::from_str(include_str!("../compared/groups.json"))?;
    let cases = answers["cases"].as_object().ok_or("no cases")?;
    assert!(cases.len() > 3);
    for (name, one) in cases {
        let case = &one["case"];
        let rig = home(case).await?;
        let steps = case["steps"].as_array().into_iter().flatten();
        let steps = std::iter::once(&Value::Null).chain(steps);
        let there = one["shown"].as_array().ok_or("nothing shown")?;
        for (number, (step, there)) in steps.zip(there).enumerate() {
            if let Some(seconds) = step["pass"].as_u64() {
                rig.hands.pass(Duration::from_secs(seconds));
            }
            for (id, expected) in there["states"].as_object().ok_or("no states")? {
                let told = until(|| shown(&rig, id) == *expected).await;
                told.map_err(|_| {
                    let shown = shown(&rig, id);
                    format!("{name}, step {number}, {id}:\n  {shown}\n  {expected}")
                })?;
            }
            for (id, expected) in there["answers"].as_object().into_iter().flatten() {
                let ours = answer(&rig, &case["asks"], id).await;
                assert_eq!(ours, *expected, "{name}, {id}");
            }
        }
        rig.stop().await?;
    }
    Ok(())
}

/// A group is there as soon as one of its calendars is, and a rule for it hears of
/// the events of each.
#[tokio::test]
async fn a_rule_goes_by_a_group_of_calendars() -> TestResult {
    let scratch = Scratch::new()?;
    let file = |id: &str| CalendarConfig {
        id: id.to_owned(),
        name: id.to_owned(),
        source: Source::File(format!("{id}.ics").into()),
    };
    let both = CalendarConfig {
        id: "both".to_owned(),
        name: "Both".to_owned(),
        source: Source::Group(vec!["calendar.one".to_owned(), "calendar.two".to_owned()]),
    };
    let calendars = vec![both, file("one"), file("two")];
    let rule = "
- alias: In the morning
  triggers:
    - trigger: calendar
      event: start
      entity_id: calendar.both
  actions:
    - action: light.turn_on
      target: { entity_id: light.lamp }
";
    let start = (datetime!(2027-01-04 23:58 UTC), "UTC");
    let config = CalendarsConfig { calendars };
    let mut rig = Rig::new(scratch, start, config, rule).await?;
    assert_eq!(rig.state("calendar.both"), "unavailable");
    std::fs::write(
        rig.scratch.path().join("two.ics"),
        whole_day("20270106", "Paper"),
    )?;
    rig.hands.pass(Duration::from_secs(60));
    rig.until("calendar.both", "off", "Paper").await?;
    // In steps, so that nobody begins to wait behind the moment.
    for _ in 0..49 {
        rig.hands.pass(minutes(30));
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(rig.asked_at().await?.day(), 6);
    rig.until("calendar.both", "on", "Paper").await?;
    rig.stop().await?;
    Ok(())
}
