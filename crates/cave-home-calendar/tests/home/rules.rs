// SPDX-License-Identifier: Apache-2.0
//! Rules of a household by its calendars.

use crate::support::{Rig, TestResult, minutes, text, until};
use cave_home_calendar::home::Calendars;
use serde_json::json;
use std::time::Duration;
use time::macros::datetime;

/// The evening before the bins are collected.
const EVENING: &str = "
- alias: Bins
  triggers:
    - trigger: calendar
      event: start
      entity_id: calendar.family
      offset: \"-05:00:00\"
  conditions:
    - \"{{ 'Paper' in trigger.calendar_event.summary }}\"
  actions:
    - action: light.turn_on
      target: { entity_id: light.lamp }
";

fn bins() -> String {
    text(
        "BEGIN:VEVENT
         SUMMARY:Paper
         DTSTART;VALUE=DATE:20270105
         RRULE:FREQ=WEEKLY
         EXDATE;VALUE=DATE:20270112
         END:VEVENT
         BEGIN:VEVENT
         SUMMARY:Glass
         DTSTART;VALUE=DATE:20270106
         END:VEVENT",
    )
}

/// At seven in the evening before, in the zone of the home, and on no other
/// evening.
#[tokio::test]
async fn the_evening_before_the_bins() -> TestResult {
    let start = datetime!(2027-01-04 15:00 UTC);
    let mut rig = Rig::with_file(start, "Europe/Istanbul", &bins(), EVENING).await?;
    let mut days = Vec::new();
    for _ in 0..(15 * 24 * 2) {
        rig.hands.pass(minutes(30));
        // Everybody has a look at the clock before it goes on.
        tokio::time::sleep(Duration::from_millis(4)).await;
        while let Ok((_, moment)) = rig.asked.try_recv() {
            days.push(format!(
                "{} {:02}:{:02}",
                moment.date(),
                moment.hour(),
                moment.minute()
            ));
        }
    }
    assert_eq!(days, ["2027-01-04 19:00", "2027-01-18 19:00"]);
    rig.stop().await?;
    Ok(())
}

/// What a rule finds in `trigger`.
#[tokio::test]
async fn what_a_rule_knows_of_the_event() -> TestResult {
    let calendar = text(
        "BEGIN:VEVENT
         UID:1@example.org
         SUMMARY:Choir
         LOCATION:School
         DTSTART;TZID=Europe/Berlin:20270104T190000
         DTEND;TZID=Europe/Berlin:20270104T203000
         RRULE:FREQ=WEEKLY
         END:VEVENT",
    );
    let rule = "
- alias: Choir
  triggers:
    - trigger: calendar.event_ended
      target: { entity_id: calendar.family }
  actions:
    - event: heard
      event_data:
        event: \"{{ trigger.calendar_event }}\"
        of: \"{{ trigger.entity_id }} {{ trigger.event }}\"
";
    let start = datetime!(2027-01-11 19:29:30 UTC);
    let rig = Rig::with_file(start, "Europe/Istanbul", &calendar, rule).await?;
    let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let list = heard.clone();
    let note = move |event: &cave_home_hub::Event| {
        if let Ok(mut list) = list.lock() {
            list.push(event.data.clone());
        }
    };
    let _listening = rig
        .home
        .bus()
        .async_listen_dyn("heard", std::sync::Arc::new(note));
    rig.hands.pass(Duration::from_secs(30));
    until(|| heard.lock().is_ok_and(|heard| !heard.is_empty())).await?;
    let first = heard.lock().ok().and_then(|heard| heard.first().cloned());
    assert_eq!(
        first,
        Some(json!({
            "event": {
                "start": "2027-01-11T21:00:00+03:00",
                "end": "2027-01-11T22:30:00+03:00",
                "summary": "Choir",
                "location": "School",
                "uid": "1@example.org",
                "recurrence_id": "20270111T190000",
                "rrule": "FREQ=WEEKLY",
                "all_day": false,
            },
            "of": "calendar.family end",
        }))
    );
    rig.stop().await?;
    Ok(())
}

/// The state is there when a rule by it begins: `on` at the start.
#[tokio::test]
async fn a_rule_by_the_state() -> TestResult {
    let rule = "
- triggers:
    - trigger: state
      entity_id: calendar.family
      to: \"on\"
  conditions:
    - condition: calendar.is_event_active
      target: { entity_id: calendar.family }
  actions:
    - action: light.turn_on
      target: { entity_id: light.lamp }
";
    let start = datetime!(2027-01-04 23:59 UTC);
    let mut rig = Rig::with_file(start, "UTC", &bins(), rule).await?;
    rig.hands.pass(minutes(1));
    rig.asked_at().await?;
    rig.stop().await?;
    Ok(())
}

/// The home starts again in the middle of an event: the calendar is on at once,
/// and the start of the event does not come a second time, but its end does.
#[tokio::test]
async fn a_restart_in_the_middle_of_an_event() -> TestResult {
    let rule = |event: &str| {
        format!(
            "
- alias: {event}
  triggers:
    - {{ trigger: calendar, event: {event}, entity_id: calendar.family }}
  actions:
    - {{ action: light.turn_on, target: {{ entity_id: light.lamp }} }}
"
        )
    };
    let rules = format!("{}{}", rule("start"), rule("end"));
    let start = datetime!(2027-01-04 23:59 UTC);
    let mut rig = Rig::with_file(start, "UTC", &bins(), &rules).await?;
    rig.hands.pass(minutes(1));
    assert_eq!(
        rig.asked_at().await?.date(),
        time::macros::date!(2027 - 01 - 05)
    );
    rig.until("calendar.family", "on", "Paper").await?;
    let scratch = rig.stop().await?;

    let noon = (datetime!(2027-01-05 12:00 UTC), "UTC");
    let config = crate::support::only(crate::support::family());
    let mut rig = Rig::new(scratch, noon, config, &rules).await?;
    assert_eq!(rig.state("calendar.family"), "on");
    for _ in 0..5 {
        rig.hands.pass(minutes(1));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(rig.asked.try_recv().is_err(), "it has begun long ago");
    // Midnight is the end of the one and the start of the other.
    rig.hands.pass(minutes(12 * 60 - 5));
    let (first, second) = (rig.asked_at().await?, rig.asked_at().await?);
    assert_eq!((first.day(), second.day()), (6, 6));
    rig.until("calendar.family", "on", "Glass").await?;
    rig.stop().await?;
    Ok(())
}

/// The calendars stop and start again while the rules stay.
#[tokio::test]
async fn calendars_that_come_back() -> TestResult {
    let start = datetime!(2027-01-04 15:50 UTC);
    let mut rig = Rig::with_file(start, "Europe/Istanbul", &bins(), EVENING).await?;
    rig.calendars.stop().await;
    assert_eq!(rig.state("calendar.family"), "unavailable");
    rig.hands.pass(minutes(1));
    let config = crate::support::only(crate::support::family());
    rig.calendars = Calendars::start(config, rig.home.clone()).await?;
    rig.hands.pass(minutes(9));
    let moment = rig.asked_at().await?;
    assert_eq!((moment.hour(), moment.minute()), (19, 0));
    rig.stop().await?;
    Ok(())
}
