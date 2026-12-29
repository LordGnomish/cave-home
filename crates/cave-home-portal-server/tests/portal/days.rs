// SPDX-License-Identifier: Apache-2.0
//! The page with what is in the calendars for the next days, with real
//! calendars.

use crate::serving::has_headers;
use crate::support::{Hub, Scratch, TestError, TestResult};
use cave_home_automation::event_bus::{EVENT_CALL_SERVICE, Event};
use cave_home_calendar::home::{CalendarConfig, Calendars, CalendarsConfig, Source};
use cave_home_hub::TestClock;
use cave_home_portal::label::Lang;
use cave_home_portal::serving::PAGE_HEADERS;
use cave_home_portal::words;
use serde_json::json;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::channel;
use time::macros::datetime;

/// The home of `folder` on 24 December 2026, at nine in the morning in Berlin.
async fn hub_in(folder: &Scratch) -> Result<Hub, TestError> {
    let hands = TestClock::at(datetime!(2026-12-24 08:00 UTC));
    let clock = hands.clock().in_zone("Europe/Berlin")?;
    Hub::start_by(clock, folder.path()).await
}

/// `DTSTART` of something that is there all day.
fn whole(day: &str) -> String {
    format!("DTSTART;VALUE=DATE:{day}")
}

/// Write the calendar `id` with `events` into `folder`: the name of each, and
/// the lines for when it is.
fn write(folder: &Path, id: &str, events: &[(&str, String)]) -> TestResult {
    let events = events.iter().map(|(name, when)| {
        format!("BEGIN:VEVENT\r\nUID:{name}\r\nSUMMARY:{name}\r\n{when}\r\nEND:VEVENT\r\n")
    });
    let events: Vec<_> = events.collect();
    let text = format!("BEGIN:VCALENDAR\r\n{}END:VCALENDAR\r\n", events.concat());
    Ok(fs::write(folder.join(format!("{id}.ics")), text)?)
}

/// The calendars of `hub`: the id and the name of each, and the file `<id>.ics`
/// for it.
async fn calendars(hub: &Hub, all: &[(&str, &str)]) -> Result<Calendars, TestError> {
    let calendars = all.iter().map(|(id, name)| CalendarConfig {
        id: (*id).to_owned(),
        name: (*name).to_owned(),
        source: Source::File(format!("{id}.ics").into()),
    });
    let config = CalendarsConfig {
        calendars: calendars.collect(),
    };
    Ok(Calendars::start(config, hub.home.clone()).await?)
}

#[tokio::test]
async fn somebody_sees_what_is_in_the_calendars() -> TestResult {
    let folder = Scratch::new()?;
    let hub = hub_in(&folder).await?;
    let dentist = "DTSTART:20261227T090000\r\nDTEND:20261227T093000\r\nLOCATION:Main street";
    let family = [
        ("Lunch", whole("20261224")),
        ("Before", whole("20261223")),
        // It was over before the page was opened.
        (
            "Breakfast",
            "DTSTART:20261224T080000\r\nDTEND:20261224T083000".to_owned(),
        ),
        ("Dentist", dentist.to_owned()),
        ("Last", "DTSTART:20270106T200000".to_owned()),
        ("Too late", whole("20270107")),
    ];
    write(folder.path(), "family", &family)?;
    write(folder.path(), "bins", &[("Paper", whole("20261227"))])?;
    let calendars = calendars(&hub, &[("family", "Family"), ("bins", "Bins")]).await?;
    let mut browser = hub.signed_in("en").await?;

    let home = browser.get("/").await?.body;
    assert!(home.contains("href=\"/days\""), "{home}");
    let page = browser.get("/days").await?;
    assert_eq!(page.status, 200);
    has_headers(&page, PAGE_HEADERS);
    let mut rest = &*page.body;
    // All day first, and then by the time.
    let expected = [
        "Today · Thursday, 24 December",
        ">Lunch<",
        "Family",
        ">Paper<",
        "Bins",
        ">Dentist<",
        "9:00 – 9:30",
        "Main street",
        "Family",
        ">Last<",
    ];
    for words in expected {
        let (_, behind) = rest
            .split_once(words)
            .ok_or_else(|| format!("no {words}: {rest}"))?;
        rest = behind;
    }
    for name in ["Before", "Breakfast", "Too late"] {
        assert!(!page.body.contains(name), "{name}");
    }
    calendars.stop().await;
    hub.stop().await
}

/// Whoever has one calendar knows which one it is.
#[tokio::test]
async fn one_calendar_alone_is_not_named() -> TestResult {
    let folder = Scratch::new()?;
    let hub = hub_in(&folder).await?;
    write(folder.path(), "family", &[("Party", whole("20261224"))])?;
    let calendars = calendars(&hub, &[("family", "Family")]).await?;
    let page = hub.signed_in("en").await?.get("/days").await?.body;
    assert!(page.contains("Party"), "{page}");
    assert!(!page.contains("Family"), "{page}");
    calendars.stop().await;
    hub.stop().await
}

/// What is in a group is in its calendars, and they are there themselves.
#[tokio::test]
async fn a_group_says_nothing_a_second_time() -> TestResult {
    let folder = Scratch::new()?;
    let hub = hub_in(&folder).await?;
    write(folder.path(), "family", &[("Party", whole("20261224"))])?;
    let one = |name: &str, source| CalendarConfig {
        id: name.to_lowercase(),
        name: name.to_owned(),
        source,
    };
    let config = CalendarsConfig {
        calendars: vec![
            one("Family", Source::File("family.ics".into())),
            one(
                "Everything",
                Source::Group(vec!["calendar.family".to_owned()]),
            ),
        ],
    };
    let calendars = Calendars::start(config, hub.home.clone()).await?;
    assert!(hub.home.states().is_state("calendar.everything", "on"));
    let page = hub.signed_in("en").await?.get("/days").await?.body;
    assert_eq!(page.matches("Party").count(), 1, "{page}");
    // There is one calendar, so nobody has to know which one it is.
    for name in ["Family", "Everything"] {
        assert!(!page.contains(name), "{name}: {page}");
    }
    calendars.stop().await;
    hub.stop().await
}

/// The others are there all the same.
#[tokio::test]
async fn a_calendar_that_nobody_can_read_is_named() -> TestResult {
    let folder = Scratch::new()?;
    let hub = hub_in(&folder).await?;
    write(folder.path(), "family", &[])?;
    let calendars = calendars(&hub, &[("family", "Family"), ("bins", "Bins")]).await?;
    let mut browser = hub.signed_in("en").await?;
    let (sender, asked) = channel();
    let note = move |event: &Event| {
        let _ = sender.send(event.data["service_data"]["entity_id"].clone());
    };
    let bus = hub.home.bus();
    let _listening = bus.async_listen_dyn(EVENT_CALL_SERVICE, Arc::new(note));
    let page = browser.get("/days").await?.body;
    // The log would have a line for one that nobody has read, at every visit.
    let asked: Vec<_> = asked.try_iter().collect();
    assert_eq!(asked, [json!(["calendar.family"])]);
    assert!(
        page.contains("<bdi>Bins</bdi> cannot be reached right now."),
        "{page}"
    );
    assert!(!page.contains("Family"), "{page}");
    assert!(!page.contains(words::NOTHING_PLANNED.text(Lang::En)));
    calendars.stop().await;
    hub.stop().await
}

#[tokio::test]
async fn a_home_without_a_calendar_has_no_way_to_the_page() -> TestResult {
    let folder = Scratch::new()?;
    let hub = hub_in(&folder).await?;
    let mut browser = hub.signed_in("en").await?;
    assert!(!browser.get("/").await?.body.contains("/days"));
    // Somebody has kept the address.
    let page = browser.get("/days").await?;
    assert_eq!(page.status, 200);
    assert!(page.body.contains(words::NOTHING_PLANNED.text(Lang::En)));
    hub.stop().await
}

/// What a family does is for the family.
#[tokio::test]
async fn the_page_is_for_somebody_who_is_signed_in() -> TestResult {
    let folder = Scratch::new()?;
    let hub = hub_in(&folder).await?;
    let answer = hub.browser("en").get("/days").await?;
    assert_eq!(answer.leads_to(), Some("/sign-in"), "{answer:?}");
    hub.stop().await
}
