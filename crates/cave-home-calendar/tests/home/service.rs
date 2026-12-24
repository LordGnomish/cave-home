// SPDX-License-Identifier: Apache-2.0
//! The service `calendar.get_events`.

use crate::rules::Heard;
use crate::support::{Rig, TestError, TestResult, minutes, text, until};
use serde_json::{Value, json};
use std::collections::HashMap;
use time::macros::datetime;

async fn rig(rules: &str) -> Result<Rig, TestError> {
    let calendar = text(
        "BEGIN:VEVENT
         UID:1
         SUMMARY:Dentist
         LOCATION:Main street 5
         DESCRIPTION:Bring the card
         DTSTART:20270105T090000
         DTEND:20270105T093000
         END:VEVENT
         BEGIN:VEVENT
         SUMMARY:Paper
         DTSTART;VALUE=DATE:20270107
         RRULE:FREQ=DAILY
         END:VEVENT",
    );
    let start = datetime!(2027-01-05 5:00 UTC);
    Rig::with_file(start, "Europe/Istanbul", &calendar, rules).await
}

async fn ask(rig: &Rig, mut data: Value) -> Result<Value, String> {
    data["entity_id"] = json!("calendar.family");
    let services = rig.home.services();
    let answer = services
        .call("calendar", "get_events", Some(data), None, true)
        .await;
    let answer = answer.map_err(|error| error.to_string())?;
    Ok(answer.map_or(Value::Null, |answer| {
        answer["calendar.family"]["events"].clone()
    }))
}

fn names(events: &Value) -> Vec<&str> {
    let events = events.as_array().into_iter().flatten();
    events
        .filter_map(|event| event["summary"].as_str())
        .collect()
}

#[tokio::test]
async fn the_events_of_some_time() -> TestResult {
    let rig = rig("[]").await?;
    let answer = ask(&rig, json!({ "duration": { "days": 3 } })).await?;
    assert_eq!(
        answer,
        json!([
            {
                "start": "2027-01-05T09:00:00+03:00",
                "end": "2027-01-05T09:30:00+03:00",
                "summary": "Dentist",
                "location": "Main street 5",
                "description": "Bring the card",
            },
            { "start": "2027-01-07", "end": "2027-01-08", "summary": "Paper" },
            { "start": "2027-01-08", "end": "2027-01-09", "summary": "Paper" },
        ])
    );
    for (data, expected) in [
        (json!({ "end_date_time": "2027-01-05 09:00:00" }), 0),
        (json!({ "end_date_time": "2027-01-05 09:00:01" }), 1),
        // By the clock of the home, or by the one that is said.
        (
            json!({ "start_date_time": "2027-01-05 09:30:00", "duration": "24:00:00" }),
            0,
        ),
        (
            json!({ "start_date_time": "2027-01-05T09:29:59", "duration": 1 }),
            1,
        ),
        (
            json!({ "start_date_time": "2027-01-05T06:29:59+00:00", "duration": 1 }),
            1,
        ),
        (
            json!({ "start_date_time": "2027-01-05T06:30:00Z", "duration": 1 }),
            0,
        ),
        (
            json!({ "start_date_time": "2027-01-07", "end_date_time": "2027-01-10" }),
            3,
        ),
    ] {
        let answer = ask(&rig, data.clone()).await?;
        assert_eq!(names(&answer).len(), expected, "{data}: {answer}");
    }
    rig.stop().await?;
    Ok(())
}

#[tokio::test]
async fn questions_that_make_no_sense() -> TestResult {
    let rig = rig("[]").await?;
    for (data, expected) in [
        (json!({}), "needs an `end_date_time` or a `duration`"),
        (
            json!({ "end_date_time": "2027-01-06", "duration": 5 }),
            "takes either `end_date_time` or `duration`",
        ),
        (
            json!({ "duration": 0 }),
            "takes more than no time for `duration`",
        ),
        (
            json!({ "end_date_time": "tomorrow" }),
            "takes a day and a time like `2027-01-05 09:00:00` for `end_date_time`",
        ),
        (
            json!({ "end_date_time": "2027-01-04 09:00:00" }),
            "the `end_date_time` has to be behind the start",
        ),
        (
            json!({ "duration": { "days": 9000 } }),
            "there are more than 5000 events — ask for a shorter time",
        ),
        (json!({ "duration": 5, "color": "red" }), "color"),
    ] {
        let told = ask(&rig, data.clone()).await.err().unwrap_or_default();
        assert!(told.contains(expected), "{data}: {told}");
    }
    rig.stop().await?;
    Ok(())
}

/// A rule asks in the morning what the day brings.
#[tokio::test]
async fn a_rule_that_asks() -> TestResult {
    let rule = "
- triggers:
    - { trigger: event, event_type: morning }
  actions:
    - action: calendar.get_events
      target: { entity_id: calendar.family }
      data: { duration: { hours: 24 } }
      response_variable: day
    - if: \"{{ day['calendar.family'].events | map(attribute='summary') | list == ['Dentist'] }}\"
      then:
        - { action: light.turn_on, target: { entity_id: light.lamp } }
";
    let mut rig = rig(rule).await?;
    let (origin, context) = (
        cave_home_hub::EventOrigin::Local,
        cave_home_hub::Context::new(),
    );
    rig.home
        .bus()
        .fire_parts("morning", Value::Null, origin, context);
    rig.asked_at().await?;
    rig.stop().await?;
    Ok(())
}

/// The service goes with the calendars.
#[tokio::test]
async fn nobody_answers_after_the_stop() -> TestResult {
    let rig = rig("[]").await?;
    let calendars = rig.calendars.clone();
    calendars.stop().await;
    until(|| {
        rig.home
            .services()
            .services()
            .get("calendar")
            .is_none_or(HashMap::is_empty)
    })
    .await?;
    assert!(ask(&rig, json!({ "duration": 5 })).await.is_err());
    rig.stop().await?;
    Ok(())
}

/// Whether something is certain. What is cancelled is not there at all.
#[tokio::test]
async fn how_certain_an_event_is() -> TestResult {
    let mut lines = String::new();
    let kinds = [
        "",
        "STATUS:CONFIRMED",
        "STATUS:Tentative",
        "STATUS:CANCELLED",
        "STATUS:maybe",
    ];
    for (day, status) in (6..).zip(kinds) {
        let event =
            format!("BEGIN:VEVENT\nSUMMARY:a\nDTSTART:202701{day:02}\n{status}\nEND:VEVENT\n");
        lines += &event;
    }
    let rules = "
- triggers: { trigger: calendar, entity_id: calendar.family }
  mode: queued
  actions: { event: heard, event_data: { status: \"{{ trigger.calendar_event.status | default('none') }}\" } }
";
    let start = datetime!(2027-01-05 5:00 UTC);
    let rig = Rig::with_file(start, "UTC", &text(&lines), rules).await?;
    let events = ask(&rig, json!({ "duration": { "days": 30 } })).await?;
    let events = events.as_array().ok_or("no events")?;
    let status: Vec<&Value> = events.iter().map(|event| &event["status"]).collect();
    let none = &Value::Null;
    assert_eq!(
        status,
        [none, &json!("confirmed"), &json!("tentative"), none]
    );
    // A day passes when the rule has heard of the one before it, however long that takes.
    let heard = Heard::new(&rig, "heard");
    for count in [1, 2, 3, 3, 4] {
        rig.hands.pass(minutes(24 * 60));
        until(|| heard.all().len() >= count).await?;
    }
    let status: Vec<_> = heard
        .all()
        .iter()
        .map(|data| data["status"].clone())
        .collect();
    assert_eq!(status, ["none", "confirmed", "tentative", "none"]);
    rig.stop().await?;
    Ok(())
}

/// An answer has a limit as a whole, and not only by the number of its events.
#[tokio::test]
async fn an_answer_that_is_too_long() -> TestResult {
    let long = "a".repeat(16_000);
    let event = format!(
        "BEGIN:VEVENT\nSUMMARY:a\nDESCRIPTION:{long}\nDTSTART:20270105T000000\n\
         DURATION:P1D\nRRULE:FREQ=MINUTELY\nEND:VEVENT"
    );
    let start = datetime!(2027-01-07 5:00 UTC);
    let rig = Rig::with_file(start, "UTC", &text(&event), "[]").await?;
    let told = ask(&rig, json!({ "duration": 60 }))
        .await
        .err()
        .ok_or("it was answered")?;
    assert!(told.contains("ask for a shorter time"), "{told}");
    rig.stop().await?;
    Ok(())
}
