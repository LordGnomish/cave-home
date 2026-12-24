// SPDX-License-Identifier: Apache-2.0
//! Rules by what is in a calendar.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use cave_home_automation::calendar::{CalendarEvent, Calendars, Said};
use cave_home_automation::clock::TestClock;
use serde_json::{Map, json};
use time::OffsetDateTime;
use time::macros::datetime;

use crate::forms::read;
use crate::support::{Home, NOTHING, TestResult};

type Row = (&'static str, OffsetDateTime, OffsetDateTime);

/// `calendar.family`, with the events of this list. `None` as long as nobody
/// has read it.
#[derive(Clone, Default)]
struct Family(Arc<Mutex<Option<Vec<Row>>>>);

impl Family {
    fn has(&self, rows: &[Row]) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(rows.to_vec());
    }
}

impl Calendars for Family {
    fn events(
        &self,
        entity_id: &str,
        from: OffsetDateTime,
        to: OffsetDateTime,
    ) -> Option<Vec<CalendarEvent>> {
        let rows = self.0.lock().map(|rows| rows.clone()).ok()?;
        let rows = rows.filter(|_| entity_id == "calendar.family")?;
        let rows = rows
            .into_iter()
            .filter(|(_, start, end)| *start < to && *end > from);
        let event = |(name, start, end): Row| CalendarEvent {
            start,
            end,
            said: Map::from_iter([("summary".to_owned(), json!(name))]).into(),
        };
        Some(rows.map(event).collect())
    }
}

const NINE: OffsetDateTime = datetime!(2027-01-05 9:00 UTC);
const TEN: OffsetDateTime = datetime!(2027-01-05 10:00 UTC);
const ELEVEN: OffsetDateTime = datetime!(2027-01-05 11:00 UTC);
const NOON: OffsetDateTime = datetime!(2027-01-05 12:00 UTC);

/// A home where it is nine, with the calendar and a rule that `trigger`
/// starts.
fn home(trigger: &str) -> Result<(Home, Family, TestClock), Box<dyn std::error::Error>> {
    let hands = TestClock::at(NINE);
    let mut home = Home::by(hands.clock(), &["test.go"])?;
    let family = Family::default();
    home.states.set_calendars(Some(Arc::new(family.clone())));
    home.set("calendar.family", "off")?;
    let text = format!(
        "- alias: A\n  mode: parallel\n  triggers:\n    - {}\n  actions:\n    - action: test.go\n      \
         data: {{ what: \"{{{{ trigger.calendar_event.summary }}}} {{{{ trigger.event }}}} \
         {{{{ trigger.entity_id }}}} {{{{ trigger.platform }}}} {{{{ trigger.offset }}}}\" }}\n",
        trigger.replace('\n', "\n      ")
    );
    for rule in read(&text)?.rules {
        home.add(rule.config)?;
    }
    Ok((home, family, hands))
}

async fn said(home: &mut Home) -> Vec<String> {
    let calls = home.calls().await.into_iter();
    calls
        .map(|call| call.data["what"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn shown(moment: OffsetDateTime) -> String {
    let (hour, minute, second) = moment.to_hms();
    format!("{hour:02}:{minute:02}:{second:02}")
}

const START: &str = "trigger: calendar\nentity_id: calendar.family";

/// The start of an event if nobody says anything else, or its end, and some
/// time before or after that: to the second.
#[tokio::test(start_paused = true)]
async fn the_start_and_the_end() -> TestResult {
    for (trigger, time, expected) in [
        (
            START,
            "10:00:00",
            "Choir start calendar.family calendar 0:00:00",
        ),
        (
            "trigger: calendar\nevent: end\nentity_id: calendar.family",
            "11:00:00",
            "Choir end calendar.family calendar 0:00:00",
        ),
        (
            "trigger: calendar\nevent: start\nentity_id: calendar.family\noffset: \"-00:25:10\"",
            "09:34:50",
            "Choir start calendar.family calendar -1 day, 23:34:50",
        ),
        (
            "platform: calendar\nevent: end\nentity_id: Calendar.Family\noffset: { minutes: 15 }",
            "11:15:00",
            "Choir end calendar.family calendar 0:15:00",
        ),
        (
            "trigger: calendar\noptions: { event: end, entity_id: calendar.family }",
            "11:00:00",
            "Choir end calendar.family calendar 0:00:00",
        ),
        (
            "trigger: calendar.event_started\ntarget: { entity_id: calendar.family }",
            "10:00:00",
            "Choir start calendar.family calendar.event_started 0:00:00",
        ),
        (
            "trigger: calendar.event_started\ntarget: { entity_id: calendar.family }\n\
             options: { offset: { minutes: -5 } }",
            "09:55:00",
            "Choir start calendar.family calendar.event_started -1 day, 23:55:00",
        ),
        (
            "trigger: calendar.event_started\ntarget: { entity_id: calendar.family }\n\
             options: { offset: { minutes: 5 } }",
            "10:05:00",
            "Choir start calendar.family calendar.event_started 0:05:00",
        ),
        // Rules from before 2026.12 have the direction in a field of its own.
        (
            "trigger: calendar.event_started\ntarget: { entity_id: calendar.family }\n\
             options: { offset: { minutes: 5 }, offset_type: before }",
            "09:55:00",
            "Choir start calendar.family calendar.event_started -1 day, 23:55:00",
        ),
        (
            "trigger: calendar.event_ended\ntarget: { entity_id: calendar.family }\n\
             options: { offset: \"00:05:00\", offset_type: after }",
            "11:05:00",
            "Choir end calendar.family calendar.event_ended 0:05:00",
        ),
    ] {
        let (mut home, family, _) = home(trigger)?;
        family.has(&[("Choir", TEN, ELEVEN)]);
        let heard = home.heard_calls();
        home.wait(4 * 3600).await;
        let calls = heard.calls();
        let times: Vec<String> = calls.iter().map(|(moment, ..)| shown(*moment)).collect();
        assert_eq!(times, [time], "{trigger}");
        assert_eq!(said(&mut home).await, [expected], "{trigger}");
    }
    Ok(())
}

/// What begins when the rule does counts, and what goes on already does not.
#[tokio::test(start_paused = true)]
async fn what_is_there_when_the_rule_begins() -> TestResult {
    let family = Family::default();
    family.has(&[
        ("before", NINE - Duration::from_secs(1), TEN),
        ("now", NINE, TEN),
    ]);
    let mut home = Home::by(TestClock::at(NINE).clock(), &["test.go"])?;
    home.states.set_calendars(Some(Arc::new(family)));
    let text = format!(
        "- triggers:\n    - {}\n  actions:\n    - action: test.go\n      data: {{ what: \"{{{{ \
         trigger.calendar_event.summary }}}}\" }}\n",
        START.replace('\n', "\n      ")
    );
    for rule in read(&text)?.rules {
        home.add(rule.config)?;
    }
    home.wait(1).await;
    assert_eq!(said(&mut home).await, ["now"]);
    home.wait(7200).await;
    assert_eq!(said(&mut home).await, NOTHING);
    Ok(())
}

/// Two at the same time are two starts, and one that is read again is none.
#[tokio::test(start_paused = true)]
async fn each_event_starts_the_rule_once() -> TestResult {
    let (mut home, family, _) = home(START)?;
    family.has(&[("a", TEN, ELEVEN), ("b", TEN, ELEVEN)]);
    home.wait(3601).await;
    let all = said(&mut home).await;
    assert_eq!(all.len(), 2, "{all:?}");
    family.has(&[("b", TEN, ELEVEN), ("a", TEN, ELEVEN), ("c", ELEVEN, NOON)]);
    home.wait(3499).await;
    assert_eq!(said(&mut home).await, NOTHING);
    home.wait(101).await;
    assert_eq!(said(&mut home).await.len(), 1);
    Ok(())
}

/// The one that has begun first does not always end first.
#[tokio::test(start_paused = true)]
async fn ends_in_their_own_order() -> TestResult {
    let (mut home, family, _) = home(&format!("{START}\nevent: end"))?;
    let later = ELEVEN + Duration::from_secs(30);
    family.has(&[
        ("long", TEN - Duration::from_secs(60), later),
        ("short", TEN, ELEVEN),
    ]);
    home.wait(7201).await;
    assert_eq!(
        said(&mut home).await,
        ["short end calendar.family calendar 0:00:00"]
    );
    home.wait(30).await;
    assert_eq!(
        said(&mut home).await,
        ["long end calendar.family calendar 0:00:00"]
    );
    Ok(())
}

/// Somebody changes the calendar while the rule waits. It is seen within a
/// minute, and nothing of that minute is lost.
#[tokio::test(start_paused = true)]
async fn a_calendar_that_changes() -> TestResult {
    let (mut home, family, _) = home(START)?;
    family.has(&[("moved", TEN, ELEVEN)]);
    home.wait(1800).await;
    family.has(&[
        ("moved", NOON, NOON + Duration::from_secs(60)),
        ("new", NINE + Duration::from_secs(1805), ELEVEN),
        ("too late", NINE + Duration::from_secs(1700), ELEVEN),
    ]);
    home.wait(60).await;
    assert_eq!(
        said(&mut home).await,
        ["new start calendar.family calendar 0:00:00"]
    );
    home.wait(3600).await;
    assert_eq!(said(&mut home).await, NOTHING);
    home.wait(6000).await;
    assert_eq!(said(&mut home).await.len(), 1);
    Ok(())
}

/// The rule was there before anybody has read the calendar. What begins in the
/// minute before counts.
#[tokio::test(start_paused = true)]
async fn a_calendar_that_comes_later() -> TestResult {
    let (mut home, family, _) = home(START)?;
    home.wait(3630).await;
    family.has(&[
        ("long ago", NINE + Duration::from_secs(600), ELEVEN),
        ("choir", TEN, ELEVEN),
    ]);
    home.wait(60).await;
    assert_eq!(
        said(&mut home).await,
        ["choir start calendar.family calendar 0:00:00"]
    );
    Ok(())
}

/// A clock that is put forward skips what is in between, but for the last
/// minute, and one that is put back does not bring anything twice, like every
/// other rule by the clock.
#[tokio::test(start_paused = true)]
async fn a_clock_that_is_set() -> TestResult {
    let (mut home, family, hands) = home(START)?;
    family.has(&[
        ("ten", TEN, ELEVEN),
        ("eleven", ELEVEN, NOON),
        ("noon", NOON, NOON + Duration::from_secs(60)),
    ]);
    home.wait(3700).await;
    assert_eq!(said(&mut home).await.len(), 1, "ten");
    hands.set(TEN - Duration::from_secs(300));
    // What nobody has heard of yet is still to come, though the clock has shown
    // that time before, and nobody has looked at it since.
    let early = TEN - Duration::from_secs(298);
    family.has(&[
        ("early", early, ELEVEN),
        ("ten", TEN, ELEVEN),
        ("eleven", ELEVEN, NOON),
        ("noon", NOON, NOON + Duration::from_secs(60)),
    ]);
    home.wait(700).await;
    assert_eq!(
        said(&mut home).await,
        ["early start calendar.family calendar 0:00:00"],
        "ten was there"
    );
    hands.set(NOON - Duration::from_secs(300));
    home.wait(90).await;
    assert_eq!(said(&mut home).await, NOTHING, "nobody was there at eleven");
    hands.set(NOON + Duration::from_secs(5));
    home.wait(90).await;
    assert_eq!(
        said(&mut home).await.len(),
        1,
        "a time server has put it right"
    );
    // By a day or more it was wrong until now.
    hands.set(TEN - Duration::from_secs(86_400));
    home.wait(90).await;
    hands.set(TEN - Duration::from_secs(300));
    home.wait(400).await;
    assert_eq!(said(&mut home).await.len(), 2, "early and ten");
    Ok(())
}

/// A rule that is turned off or taken away hears nothing.
#[tokio::test(start_paused = true)]
async fn a_rule_that_ends() -> TestResult {
    let (mut home, family, _) = home(START)?;
    family.has(&[("ten", TEN, ELEVEN), ("eleven", ELEVEN, NOON)]);
    assert!(home.engine.disable("A"));
    home.wait(3700).await;
    assert_eq!(said(&mut home).await, NOTHING);
    assert!(home.engine.enable("A"));
    home.remove_first();
    home.wait(7200).await;
    assert_eq!(said(&mut home).await, NOTHING);
    Ok(())
}

/// A step can wait for an event as well.
#[tokio::test(start_paused = true)]
async fn a_step_that_waits_for_an_event() -> TestResult {
    let family = Family::default();
    family.has(&[("Choir", TEN, ELEVEN)]);
    let mut home = Home::by(TestClock::at(NINE).clock(), &["test.go"])?;
    home.states.set_calendars(Some(Arc::new(family)));
    let text = "- triggers:\n    - { trigger: event, event_type: go }\n  actions:\n    - \
                wait_for_trigger:\n        - { trigger: calendar, event: end, entity_id: \
                calendar.family }\n    - action: test.go\n      data: { what: \"{{ \
                wait.trigger.calendar_event.summary }}\" }\n";
    for rule in read(text)?.rules {
        home.add(rule.config)?;
    }
    home.send("go", json!({}));
    home.wait(7000).await;
    assert_eq!(said(&mut home).await, NOTHING);
    home.wait(300).await;
    assert_eq!(said(&mut home).await, ["Choir"]);
    Ok(())
}

/// Something goes wrong at the start of one event, and then in the calendar
/// itself. The rule begins with the next event all the same.
#[tokio::test(start_paused = true)]
async fn what_goes_wrong_once_does_not_end_the_rule() -> TestResult {
    let (mut home, family, _hands) = home(START)?;
    family.has(&[("Choir", TEN, NOON), ("Lunch", TEN, NOON)]);
    let failed = AtomicBool::new(false);
    let listening = home.listen("automation_triggered", move |_| {
        assert!(failed.swap(true, Ordering::SeqCst), "on purpose");
    });
    home.wait(3_660).await;
    assert_eq!(
        said(&mut home).await,
        ["Lunch start calendar.family calendar 0:00:00"]
    );
    drop(listening);

    home.states.set_calendars(Some(Arc::new(Torn)));
    home.wait(120).await;
    family.has(&[("Tea", ELEVEN, NOON)]);
    home.states.set_calendars(Some(Arc::new(family)));
    home.wait(3_660).await;
    assert_eq!(
        said(&mut home).await,
        ["Tea start calendar.family calendar 0:00:00"]
    );
    Ok(())
}

/// A calendar in which nobody can read.
struct Torn;

impl Calendars for Torn {
    fn events(&self, id: &str, _: OffsetDateTime, _: OffsetDateTime) -> Option<Vec<CalendarEvent>> {
        assert!(id.is_empty(), "on purpose");
        None
    }
}

/// What an event says is asked when it begins, and that can go wrong as well.
#[tokio::test(start_paused = true)]
async fn an_event_that_cannot_say_what_it_is() -> TestResult {
    let (mut home, family, _hands) = home(START)?;
    home.states.set_calendars(Some(Arc::new(Mute)));
    home.wait(3_660).await;
    assert_eq!(said(&mut home).await, NOTHING);
    family.has(&[("Tea", ELEVEN, NOON)]);
    home.states.set_calendars(Some(Arc::new(family)));
    home.wait(3_660).await;
    assert_eq!(
        said(&mut home).await,
        ["Tea start calendar.family calendar 0:00:00"]
    );
    Ok(())
}

/// A calendar with an event at ten that says nothing.
struct Mute;

impl Calendars for Mute {
    fn events(&self, id: &str, _: OffsetDateTime, _: OffsetDateTime) -> Option<Vec<CalendarEvent>> {
        let id = id.to_owned();
        Some(vec![CalendarEvent {
            start: TEN,
            end: NOON,
            said: Said::new(move || {
                assert!(id.is_empty(), "on purpose");
                Map::new()
            }),
        }])
    }
}

/// Twelve hours are twelve hours that pass, also in the nights in which the
/// clocks are turned.
#[tokio::test(start_paused = true)]
async fn an_offset_in_a_night_in_which_clocks_are_turned() -> TestResult {
    for (begins, expected) in [
        // Summer time begins on that Sunday,
        (
            datetime!(2027-03-28 9:00 +2),
            datetime!(2027-03-27 20:00 +1),
        ),
        // and it ends on this one.
        (
            datetime!(2027-10-31 9:00 +1),
            datetime!(2027-10-30 22:00 +2),
        ),
    ] {
        let start = expected - Duration::from_secs(7200);
        let clock = TestClock::at(start).clock().in_zone("Europe/Berlin")?;
        let mut home = Home::by(clock, &["test.go"])?;
        let family = Family::default();
        family.has(&[("Choir", begins, begins + Duration::from_secs(3600))]);
        home.states.set_calendars(Some(Arc::new(family)));
        let trigger = format!("{START}\noffset: \"-12:00:00\"").replace('\n', "\n      ");
        let text = format!("- triggers:\n    - {trigger}\n  actions:\n    - action: test.go\n");
        for rule in read(&text)?.rules {
            home.add(rule.config)?;
        }
        let heard = home.heard_calls();
        home.wait(20 * 3600).await;
        let times: Vec<_> = heard.calls().iter().map(|(moment, ..)| *moment).collect();
        assert_eq!(times, [expected]);
    }
    Ok(())
}

/// A calendar whose answer takes some time.
struct Slow {
    asked: tokio::sync::mpsc::UnboundedSender<()>,
    go_on: Mutex<std::sync::mpsc::Receiver<()>>,
    /// Whether it was told to go on, and did not only lose its patience.
    was_told: Arc<Mutex<Option<bool>>>,
}

impl Calendars for Slow {
    fn events(&self, _: &str, _: OffsetDateTime, _: OffsetDateTime) -> Option<Vec<CalendarEvent>> {
        let _ = self.asked.send(());
        let go_on = self.go_on.lock().unwrap_or_else(PoisonError::into_inner);
        let told = go_on.recv_timeout(Duration::from_secs(20)).is_ok();
        drop(go_on);
        let mut was_told = self.was_told.lock().unwrap_or_else(PoisonError::into_inner);
        was_told.get_or_insert(told);
        drop(was_told);
        Some(Vec::new())
    }
}

/// Nobody else in the home waits until a calendar has answered.
#[tokio::test]
async fn a_calendar_that_takes_long() -> TestResult {
    let (asked, mut is_asked) = tokio::sync::mpsc::unbounded_channel();
    let (tell, go_on) = std::sync::mpsc::channel();
    let was_told = Arc::new(Mutex::new(None));
    let mut home = Home::by(TestClock::at(NINE).clock(), &["test.go"])?;
    home.states.set_calendars(Some(Arc::new(Slow {
        asked,
        go_on: Mutex::new(go_on),
        was_told: was_told.clone(),
    })));
    let trigger = START.replace('\n', "\n      ");
    let text = format!("- triggers:\n    - {trigger}\n  actions:\n    - action: test.go\n");
    for rule in read(&text)?.rules {
        home.add(rule.config)?;
    }
    is_asked.recv().await.ok_or("nobody has asked")?;
    tell.send(())?;
    let said = || *was_told.lock().unwrap_or_else(PoisonError::into_inner);
    while said().is_none() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(said(), Some(true));
    Ok(())
}

/// A calendar that fails at the first question.
struct Fails(Family, Mutex<bool>);

impl Calendars for Fails {
    fn events(
        &self,
        entity_id: &str,
        from: OffsetDateTime,
        to: OffsetDateTime,
    ) -> Option<Vec<CalendarEvent>> {
        let has_failed = std::mem::replace(
            &mut *self.1.lock().unwrap_or_else(PoisonError::into_inner),
            true,
        );
        assert!(has_failed, "the first question fails");
        self.0.events(entity_id, from, to)
    }
}

/// The rule is asked again a minute later.
#[tokio::test(start_paused = true)]
async fn a_calendar_that_fails_once() -> TestResult {
    let (mut home, family, _) = home(START)?;
    family.has(&[("Choir", TEN, ELEVEN)]);
    let fails = Fails(family, Mutex::new(false));
    home.states.set_calendars(Some(Arc::new(fails)));
    home.wait(3700).await;
    assert_eq!(said(&mut home).await.len(), 1);
    Ok(())
}
