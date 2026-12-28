// SPDX-License-Identifier: Apache-2.0
//! A calendar that the home keeps itself, and `calendar.create_event`.

use crate::rules::Heard;
use crate::support::{Rig, Scratch, TestError, TestResult, minutes, state, until};
use cave_home_calendar::home::{CalendarConfig, Calendars, CalendarsConfig, Source};
use cave_home_hub::{Context, Event, EventOrigin};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use time::OffsetDateTime;
use time::macros::datetime;

/// A Tuesday, nine in the morning in Istanbul.
const START: OffsetDateTime = datetime!(2027-01-05 6:00 UTC);

fn ours() -> CalendarConfig {
    CalendarConfig {
        id: "ours".to_owned(),
        name: "Ours".to_owned(),
        source: Source::Own,
    }
}

/// `calendar.ours`, and `calendar.family` in a file.
fn both() -> CalendarsConfig {
    CalendarsConfig {
        calendars: vec![ours(), crate::support::family()],
    }
}

async fn rig(scratch: Scratch, rules: &str) -> Result<Rig, TestError> {
    Rig::new(scratch, (START, "Europe/Istanbul"), both(), rules).await
}

fn file(scratch: &Scratch) -> PathBuf {
    scratch.path().join("calendars/ours.ics")
}

async fn add_to(rig: &Rig, id: &str, mut event: Value) -> Result<(), String> {
    event["entity_id"] = json!(id);
    let services = rig.home.services();
    let added = services.call("calendar", "create_event", Some(event), None, false);
    added.await.map(drop).map_err(|error| error.to_string())
}

async fn add(rig: &Rig, event: Value) -> Result<(), String> {
    add_to(rig, "calendar.ours", event).await
}

/// The events of the next year.
async fn events(rig: &Rig) -> Result<Vec<Value>, TestError> {
    let asked = json!({ "entity_id": "calendar.ours", "duration": { "days": 400 } });
    let services = rig.home.services();
    let answer = services.call("calendar", "get_events", Some(asked), None, true);
    let answer = answer.await?.ok_or("no answer")?;
    let events = answer["calendar.ours"]["events"].as_array().cloned();
    Ok(events.ok_or("no events")?)
}

/// What a person writes is there at once, also in the file, and after a restart.
#[tokio::test]
async fn an_event_that_a_person_adds() -> TestResult {
    let rig = rig(Scratch::new()?, "[]").await?;
    // Nobody has written anything yet, and there is no file for that.
    assert_eq!(rig.state("calendar.ours"), "off");
    assert_eq!(
        rig.attribute("calendar.ours", "supported_features"),
        json!(1)
    );
    assert_eq!(
        rig.attribute("calendar.family", "supported_features"),
        Value::Null
    );
    assert!(!file(&rig.scratch).exists());
    add(
        &rig,
        json!({
            "summary": "Dentist; bring the card, please",
            "description": format!("First line\nEND:VEVENT\r\nBEGIN:VEVENT\\n\u{7}{}", "🦷".repeat(60)),
            "location": "Çarşı 5 🦷",
            "start_date_time": "2027-01-05 09:30:00",
            "end_date_time": "2027-01-05 10:15:00",
        }),
    )
    .await?;
    let expected = json!({
        "start": "2027-01-05T09:30:00+03:00",
        "end": "2027-01-05T10:15:00+03:00",
        "summary": "Dentist; bring the card, please",
        "description": format!("First line\nEND:VEVENT\nBEGIN:VEVENT\\n{}", "🦷".repeat(60)),
        "location": "Çarşı 5 🦷",
    });
    assert_eq!(events(&rig).await?, std::slice::from_ref(&expected));
    rig.until("calendar.ours", "off", "Dentist; bring the card, please")
        .await?;
    assert_eq!(
        rig.attribute("calendar.ours", "supported_features"),
        json!(1)
    );
    rig.hands.pass(minutes(30));
    rig.until("calendar.ours", "on", "Dentist; bring the card, please")
        .await?;
    let about = fs::metadata(file(&rig.scratch))?;
    assert_eq!(about.permissions().mode() & 0o777, 0o600);
    let text = fs::read_to_string(file(&rig.scratch))?;
    assert!(text.split("\r\n").all(|line| line.len() <= 75), "{text}");
    // Other programs are stricter than this one.
    assert!(
        text.contains("\r\nSUMMARY:Dentist\\; bring the card\\, please\r\n"),
        "{text}"
    );
    assert!(!file(&rig.scratch).with_extension("new").exists());
    let again = self::rig(rig.stop().await?, "[]").await?;
    assert_eq!(events(&again).await?, [expected]);
    again.stop().await?;
    Ok(())
}

/// The ways to say when, as in Home Assistant.
#[tokio::test]
async fn when_an_event_is() -> TestResult {
    let rig = rig(Scratch::new()?, "[]").await?;
    for (when, start, end) in [
        (
            json!({ "start_date": "2027-01-10", "end_date": "2027-01-12" }),
            "2027-01-10",
            "2027-01-12",
        ),
        (json!({ "in": { "days": 2 } }), "2027-01-07", "2027-01-08"),
        (
            json!({ "in": { "weeks": "2" } }),
            "2027-01-19",
            "2027-01-20",
        ),
        // By the clock of the home, wherever it was said.
        (
            json!({
                "start_date_time": "2027-02-01T09:00:00+01:00",
                "end_date_time": "2027-02-01T10:00:00+01:00",
            }),
            "2027-02-01T11:00:00+03:00",
            "2027-02-01T12:00:00+03:00",
        ),
    ] {
        let mut event = when.clone();
        event["summary"] = json!("x");
        add(&rig, event)
            .await
            .map_err(|error| format!("{when}: {error}"))?;
        let is_it = |event: &Value| event["start"] == start && event["end"] == end;
        assert!(events(&rig).await?.iter().any(is_it), "{when}: {start}");
    }
    assert_eq!(events(&rig).await?.len(), 4);
    rig.stop().await?;
    Ok(())
}

/// The hour that the clocks show twice: an event is in the one that was meant.
#[tokio::test]
async fn in_the_night_in_which_the_clocks_go_back() -> TestResult {
    let config = CalendarsConfig {
        calendars: vec![ours()],
    };
    let rig = Rig::new(Scratch::new()?, (START, "Europe/Berlin"), config, "[]").await?;
    for (start, end) in [
        ("2027-10-31T02:15:00+01:00", "2027-10-31T03:00:00+01:00"),
        ("2027-10-31T02:30:00+02:00", "2027-10-31T02:30:00+01:00"),
        ("2027-10-31T02:45:00+02:00", "2027-10-31T02:15:00+01:00"),
    ] {
        let event = json!({ "summary": "x", "start_date_time": start, "end_date_time": end });
        add(&rig, event).await?;
        let events = events(&rig).await?;
        let is_there = |event: &Value| event["start"] == start && event["end"] == end;
        assert!(events.iter().any(is_there), "{start} {end}: {events:?}");
    }
    rig.stop().await?;
    Ok(())
}

/// A rule that runs again and again does not fill the disk. The next day there is
/// room again.
#[tokio::test]
async fn a_rule_that_never_stops() -> TestResult {
    let rig = rig(Scratch::new()?, "[]").await?;
    let event = || json!({ "summary": "x", "in": { "days": 1 } });
    for _ in 0..500 {
        add(&rig, event()).await?;
    }
    let before = fs::read(file(&rig.scratch))?;
    let told = add(&rig, event()).await.err().ok_or("it was added")?;
    assert!(told.contains("500 events in one day"), "{told}");
    assert_eq!(fs::read(file(&rig.scratch))?, before);
    rig.hands.pass(minutes(24 * 60));
    add(&rig, event()).await?;
    rig.stop().await?;
    Ok(())
}

/// Nothing is added then, and the sentence says why.
#[tokio::test]
async fn events_that_make_no_sense() -> TestResult {
    let rig = rig(Scratch::new()?, "[]").await?;
    let nine = "2027-01-06 09:00:00";
    for (event, expected) in [
        (json!({ "in": { "days": 1 } }), "needs a `summary`"),
        (
            json!({ "summary": "x" }),
            "needs a `start_date_time`, a `start_date` or an `in`",
        ),
        (
            json!({ "summary": "x", "start_date_time": nine }),
            "needs an `end_date_time` as well",
        ),
        (
            json!({ "summary": "x", "start_date": "2027-01-06", "end_date_time": nine }),
            "needs an `end_date` as well",
        ),
        (
            json!({ "summary": "x", "start_date": "2027-01-06", "in": { "days": 1 } }),
            "takes either `start_date` or `in`",
        ),
        (
            json!({ "summary": "x", "start_date": "2027-01-06", "end_date": "2027-01-06" }),
            "the event has to end after it begins",
        ),
        (
            json!({ "summary": "x", "start_date_time": nine, "end_date_time": nine }),
            "the event has to end after it begins",
        ),
        (
            json!({ "summary": "x", "start_date_time": nine, "end_date_time": "2027-01-06T10:00:00Z" }),
            "says how far it is from Greenwich at one end only",
        ),
        (
            json!({ "summary": "x", "start_date": nine, "end_date": "2027-01-07" }),
            "takes a day like `2027-01-05` for `start_date`",
        ),
        (
            json!({ "summary": "x", "start_date": "tomorrow", "end_date": "2027-01-07" }),
            "takes a day like `2027-01-05` for `start_date`",
        ),
        (
            json!({ "summary": "x", "in": { "days": 1, "weeks": 1 } }),
            "takes `days` or `weeks`, and a whole number, for `in`",
        ),
        (
            json!({ "summary": "x", "in": { "days": -1 } }),
            "takes `days` or `weeks`, and a whole number, for `in`",
        ),
        (
            json!({ "summary": "x".repeat(16 * 1024 + 1), "in": { "days": 1 } }),
            "takes a shorter text for `summary`",
        ),
        (
            json!({ "summary": "x", "in": { "days": 1 }, "color": "red" }),
            "color",
        ),
    ] {
        let told = add(&rig, event.clone()).await.err();
        let told = told.ok_or_else(|| format!("{event} was added"))?;
        assert!(told.contains(expected), "{event}: {told}");
    }
    assert!(events(&rig).await?.is_empty() && !file(&rig.scratch).exists());
    rig.stop().await?;
    Ok(())
}

/// The home adds nothing to a calendar that somebody else keeps.
#[tokio::test]
async fn a_calendar_of_somebody_else() -> TestResult {
    let scratch = Scratch::new()?;
    let text = crate::support::whole_day("20270106", "Birthday");
    let family = scratch.path().join("family.ics");
    fs::write(&family, &text)?;
    let rig = rig(scratch, "[]").await?;
    let event = json!({ "summary": "x", "in": { "days": 1 } });
    assert!(add_to(&rig, "calendar.family", event).await.is_err());
    assert_eq!(fs::read_to_string(&family)?, text);
    rig.stop().await?;
    Ok(())
}

/// What was in the file stays as it is: what other programs have written, and what
/// this home does not know.
#[tokio::test]
async fn what_is_there_already_stays() -> TestResult {
    let before = "BEGIN:VCALENDAR\nX-WR-TIMEZONE:America/New_York\nX-NOTE:keep me\n\
                  BEGIN:VEVENT\nSUMMARY:Old\nDTSTART:20270106T090000\nDURATION:PT1H\n\
                  X-COLOR:red\nEND:VEVENT\nend:vcalendar\n\n";
    let scratch = Scratch::new()?;
    fs::create_dir(scratch.path().join("calendars"))?;
    fs::write(file(&scratch), before)?;
    let rig = rig(scratch, "[]").await?;
    let event = json!({
        "summary": "New",
        "start_date_time": "2027-01-07 09:00:00",
        "end_date_time": "2027-01-07 10:00:00",
    });
    add(&rig, event).await?;
    let after = fs::read_to_string(file(&rig.scratch))?;
    let (head, _) = before.split_once("end:vcalendar").ok_or("no end")?;
    assert!(
        after.starts_with(head) && after.ends_with("end:vcalendar\n\n"),
        "{after}"
    );
    let events = events(&rig).await?;
    let starts: Vec<&Value> = events.iter().map(|event| &event["start"]).collect();
    // The other one is by the clock of New York, and this one by that of the home.
    assert_eq!(
        starts,
        ["2027-01-06T17:00:00+03:00", "2027-01-07T09:00:00+03:00"]
    );
    rig.stop().await?;
    Ok(())
}

/// A file that cannot be read may have a year of a family in it. Nothing is
/// written over it.
#[tokio::test]
async fn a_file_that_cannot_be_read() -> TestResult {
    let scratch = Scratch::new()?;
    fs::create_dir(scratch.path().join("calendars"))?;
    let broken = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:Old\nDTSTART:20270106\n";
    fs::write(file(&scratch), broken)?;
    let rig = rig(scratch, "[]").await?;
    assert_eq!(rig.state("calendar.ours"), "unavailable");
    let event = || json!({ "summary": "x", "in": { "days": 1 } });
    // Nobody is asked for an entity that is not available.
    let _ = add(&rig, event()).await;
    assert_eq!(fs::read_to_string(file(&rig.scratch))?, broken);
    // It is right, and somebody spoils it later.
    fs::write(
        file(&rig.scratch),
        format!("{broken}END:VEVENT\nEND:VCALENDAR\n"),
    )?;
    rig.hands.pass(minutes(1));
    rig.until("calendar.ours", "off", "Old").await?;
    fs::write(file(&rig.scratch), broken)?;
    let told = add(&rig, event()).await.err().ok_or("it was added")?;
    assert!(
        told.contains("the file of this calendar cannot be read"),
        "{told}"
    );
    assert_eq!(fs::read_to_string(file(&rig.scratch))?, broken);
    rig.stop().await?;
    Ok(())
}

/// Everybody writes at the same moment, and nothing is lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_at_the_same_time() -> TestResult {
    let rig = rig(Scratch::new()?, "[]").await?;
    let mut tasks = tokio::task::JoinSet::new();
    for number in 0..40 {
        let home = rig.home.clone();
        tasks.spawn(async move {
            let event = json!({
                "entity_id": "calendar.ours", "summary": format!("{number}"),
                "in": { "days": number },
            });
            let services = home.services();
            let added = services.call("calendar", "create_event", Some(event), None, false);
            added.await.map(drop)
        });
    }
    while let Some(done) = tasks.join_next().await {
        done??;
    }
    assert_eq!(events(&rig).await?.len(), 40);
    let text = fs::read_to_string(file(&rig.scratch))?;
    let uids: std::collections::BTreeSet<&str> = text
        .lines()
        .filter(|line| line.starts_with("UID:"))
        .collect();
    assert_eq!(uids.len(), 40);
    rig.stop().await?;
    Ok(())
}

/// A rule writes something down, and another one goes by it.
#[tokio::test]
async fn rules_write_and_read() -> TestResult {
    let rules = "
- triggers: { trigger: event, event_type: filter_is_old }
  actions:
    - action: calendar.create_event
      target: { entity_id: calendar.ours }
      data: { summary: \"Change the filter\", in: { days: 1 } }
- triggers: { trigger: calendar, entity_id: calendar.ours }
  actions: { event: heard, event_data: { what: \"{{ trigger.calendar_event.summary }}\" } }
";
    let rig = rig(Scratch::new()?, rules).await?;
    let heard = Heard::new(&rig, "heard");
    let (origin, context) = (EventOrigin::Local, Context::default());
    let old = Event::new("filter_is_old".to_owned(), Value::Null, origin, context);
    rig.home.bus().fire(old);
    rig.until("calendar.ours", "off", "Change the filter")
        .await?;
    rig.hands.pass(minutes(15 * 60));
    until(|| heard.all() == [json!({ "what": "Change the filter" })]).await?;
    rig.stop().await?;
    Ok(())
}

/// Whoever takes the calendar out of the settings does not lose what is in it.
#[tokio::test]
async fn a_calendar_that_is_taken_out() -> TestResult {
    let rig = rig(Scratch::new()?, "[]").await?;
    add(&rig, json!({ "summary": "x", "in": { "days": 1 } })).await?;
    let scratch = rig.stop().await?;
    let only = CalendarsConfig {
        calendars: vec![crate::support::family()],
    };
    let rig = Rig::new(scratch, (START, "UTC"), only, "[]").await?;
    assert_eq!(state(&rig.home, "calendar.ours"), "none");
    rig.calendars.stop().await;
    Calendars::forget(&rig.home).await?;
    assert!(file(&rig.scratch).exists());
    let event = json!({ "entity_id": "calendar.ours", "summary": "y", "in": { "days": 1 } });
    let services = rig.home.services();
    let gone = services.call("calendar", "create_event", Some(event), None, false);
    assert!(gone.await.is_err(), "the service goes with the calendars");
    let rig = self::rig(rig.stop().await?, "[]").await?;
    assert_eq!(events(&rig).await?.len(), 1);
    rig.stop().await?;
    Ok(())
}
