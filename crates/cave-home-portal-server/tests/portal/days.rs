// SPDX-License-Identifier: Apache-2.0
//! The page with what is in the calendars for the next days, with real
//! calendars.

use crate::serving::has_headers;
use crate::support::{Hub, Scratch, TestError, TestResult};
use cave_home_calendar::home::{CalendarConfig, Calendars, CalendarsConfig, Source};
use cave_home_portal::label::Lang;
use cave_home_portal::serving::PAGE_HEADERS;
use cave_home_portal::words;
use std::fs;
use std::path::Path;
use time::{Date, Duration};

/// `20270105`
fn day(date: Date) -> String {
    let month: u8 = date.month().into();
    format!("{}{month:02}{:02}", date.year(), date.day())
}

/// Write the calendar `id` with `events` into `folder`: the name and the lines
/// for when it is.
fn write(folder: &Path, id: &str, events: &[(&str, String)]) -> TestResult {
    let mut text = "BEGIN:VCALENDAR\r\n".to_owned();
    for (name, when) in events {
        text +=
            &format!("BEGIN:VEVENT\r\nUID:{name}\r\nSUMMARY:{name}\r\n{when}\r\nEND:VEVENT\r\n");
    }
    text += "END:VCALENDAR\r\n";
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
    let hub = Hub::start(folder.path()).await?;
    let today = hub.home.clock().now().date();
    let on = |days: i64| day(today + Duration::days(days));
    let whole = |days| format!("DTSTART;VALUE=DATE:{}", on(days));
    let family = [
        ("Today", whole(0)),
        ("Before", whole(-1)),
        (
            "Dentist",
            format!(
                "DTSTART:{0}T090000\r\nDTEND:{0}T093000\r\nLOCATION:Main street",
                on(3)
            ),
        ),
        ("Last", whole(13)),
        ("Too late", whole(14)),
    ];
    write(folder.path(), "family", &family)?;
    write(folder.path(), "bins", &[("Paper", whole(3))])?;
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
        "Today · ",
        ">Today<",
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
            .ok_or(format!("no {words}: {rest}"))?;
        rest = behind;
    }
    for name in ["Before", "Too late"] {
        assert!(!page.body.contains(name), "{name}");
    }
    calendars.stop().await;
    hub.stop().await
}

/// Whoever has one calendar knows which one it is.
#[tokio::test]
async fn one_calendar_alone_is_not_named() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let today = day(hub.home.clock().now().date());
    let when = format!("DTSTART;VALUE=DATE:{today}");
    write(folder.path(), "family", &[("Party", when)])?;
    let calendars = calendars(&hub, &[("family", "Family")]).await?;
    let page = hub.signed_in("en").await?.get("/days").await?.body;
    assert!(page.contains("Party"), "{page}");
    assert!(!page.contains("Family"), "{page}");
    calendars.stop().await;
    hub.stop().await
}

/// The others are there all the same.
#[tokio::test]
async fn a_calendar_that_nobody_can_read_is_named() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    write(folder.path(), "family", &[])?;
    let calendars = calendars(&hub, &[("family", "Family"), ("bins", "Bins")]).await?;
    let mut browser = hub.signed_in("en").await?;
    let page = browser.get("/days").await?.body;
    assert!(page.contains("Bins cannot be reached right now."), "{page}");
    assert!(!page.contains("Family"), "{page}");
    assert!(!page.contains(words::NOTHING_PLANNED.text(Lang::En)));
    calendars.stop().await;
    hub.stop().await
}

#[tokio::test]
async fn a_home_without_a_calendar_has_no_way_to_the_page() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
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
    let hub = Hub::start(folder.path()).await?;
    let answer = hub.browser("en").get("/days").await?;
    assert_eq!(answer.leads_to(), Some("/sign-in"), "{answer:?}");
    hub.stop().await
}
