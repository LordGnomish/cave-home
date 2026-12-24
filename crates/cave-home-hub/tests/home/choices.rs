// SPDX-License-Identifier: Apache-2.0
//! Buttons, selections, numbers, scenes, texts, dates and times
//! (`components/{button,select,number,scene,text,date,time,datetime}/
//! __init__.py` of Home Assistant 2026.5.2).

use crate::support::{OneDevice, TestResult};
use cave_home_hub::Clock;
use cave_home_hub::command::{
    Alarm, Climate, Command, Cover, Fan, Humidifier, Install, LawnMower, Lock, MediaPlayer, Siren,
    Vacuum, Valve, WaterHeater,
};
use serde_json::{Value, json};
use std::time::Duration;
use time::macros::{date, datetime, time};

#[tokio::test]
async fn a_button_is_pressed() -> TestResult {
    let mut bell = OneDevice::new("button")?;
    // Also before it has said anything.
    let command = bell.asks("press", &json!({})).await?;
    assert_eq!(command, Command::Press);
    let said = bell.refuses("press", &json!({ "times": 2 })).await?;
    assert!(said.contains("does not take `times`"), "{said}");
    Ok(())
}

#[tokio::test]
async fn a_scene_of_a_device_is_activated() -> TestResult {
    let mut evening = OneDevice::new("scene")?;
    for (data, expected) in [
        (json!({}), None),
        (
            json!({ "transition": 2.5 }),
            Some(Duration::from_millis(2500)),
        ),
        (json!({ "transition": -1 }), Some(Duration::ZERO)),
        (
            json!({ "transition": 9999 }),
            Some(Duration::from_secs(6553)),
        ),
    ] {
        let command = evening.asks("turn_on", &data).await?;
        assert_eq!(command, Command::Activate(expected), "{data}");
    }
    let said = evening
        .refuses("turn_on", &json!({ "transition": "slow" }))
        .await?;
    assert!(said.contains("a number for `transition`"), "{said}");
    Ok(())
}

#[tokio::test]
async fn an_option_is_chosen_by_its_name_or_its_place() -> TestResult {
    let mut program = OneDevice::new("select")?;
    let options = json!({ "options": ["wool", "cotton", "40"] });
    let (once, round) = (json!({ "cycle": false }), json!({ "cycle": true }));
    let nothing = json!({});
    for (now, service, data, expected) in [
        (
            "wool",
            "select_option",
            json!({ "option": "cotton" }),
            "cotton",
        ),
        ("wool", "select_option", json!({ "option": 40 }), "40"),
        ("wool", "select_first", nothing.clone(), "wool"),
        ("wool", "select_last", nothing.clone(), "40"),
        ("wool", "select_next", nothing.clone(), "cotton"),
        ("40", "select_next", nothing.clone(), "wool"),
        ("40", "select_next", round.clone(), "wool"),
        ("40", "select_next", once.clone(), "40"),
        ("cotton", "select_previous", nothing.clone(), "wool"),
        ("wool", "select_previous", nothing.clone(), "40"),
        ("wool", "select_previous", round, "40"),
        ("wool", "select_previous", once.clone(), "wool"),
        // Nobody knows which one it is.
        ("unknown", "select_next", nothing.clone(), "wool"),
        ("unknown", "select_previous", once, "40"),
    ] {
        program.says(now, &options)?;
        let command = program.asks(service, &data).await?;
        let expected = Command::Select(expected.to_owned());
        assert_eq!(command, expected, "{service} {data} from {now}");
    }
    for (looks, service, data, why) in [
        (
            &options,
            "select_option",
            json!({ "option": "Wool" }),
            "`wool`, `cotton`, `40` for `option`",
        ),
        (
            &options,
            "select_option",
            nothing.clone(),
            "needs a `option`",
        ),
        (
            &options,
            "select_next",
            json!({ "cycle": "yes" }),
            "`true` or `false` for `cycle`",
        ),
        (
            &nothing,
            "select_option",
            json!({ "option": "wool" }),
            "the device has no `options`",
        ),
        (
            &nothing,
            "select_next",
            nothing.clone(),
            "the device has no `options`",
        ),
        (
            &json!({ "options": [] }),
            "select_first",
            nothing.clone(),
            "the device has no `options`",
        ),
    ] {
        program.says("wool", looks)?;
        let said = program.refuses(service, &data).await?;
        assert!(said.contains(why), "{service} {data}: {said}");
    }
    Ok(())
}

#[tokio::test]
async fn a_number_is_set_within_its_limits() -> TestResult {
    let mut volume = OneDevice::new("number")?;
    let limits = json!({ "min": -10, "max": 0.5, "step": 0.5 });
    // Without limits of its own it goes from 0 to 100.
    for (looks, good, bad, why) in [
        (limits, [-10.0, 0.5], [-10.1, 0.6], "takes -10 to 0.5"),
        (json!({}), [0.0, 100.0], [-0.1, 100.1], "takes 0 to 100"),
    ] {
        volume.says("0", &looks)?;
        for value in good {
            let command = volume.asks("set_value", &json!({ "value": value })).await?;
            assert_eq!(command, Command::Number(value));
        }
        for value in bad {
            let said = volume
                .refuses("set_value", &json!({ "value": value }))
                .await?;
            assert!(said.contains(why), "{value}: {said}");
        }
    }
    let command = volume.asks("set_value", &json!({ "value": "7.5" })).await?;
    assert_eq!(command, Command::Number(7.5));
    for (data, why) in [
        (json!({}), "needs a `value`"),
        (json!({ "value": "much" }), "a number for `value`"),
    ] {
        let said = volume.refuses("set_value", &data).await?;
        assert!(said.contains(why), "{data}: {said}");
    }
    Ok(())
}

/// What a person switches with one word is found by the general services, and
/// what only knows other words is not.
#[tokio::test]
async fn the_general_services_find_them() -> TestResult {
    for (domain, looks, service, expected) in [
        ("scene", json!({}), "turn_on", Some(Command::Activate(None))),
        ("scene", json!({}), "turn_off", None),
        ("button", json!({}), "turn_on", None),
        ("select", json!({}), "toggle", None),
    ] {
        let mut thing = OneDevice::new(domain)?;
        thing.says("unknown", &looks)?;
        let data: Option<Value> = Some(json!({ "entity_id": thing.id }));
        let services = thing.home.services().clone();
        let answer = services.call("homeassistant", service, data, None, false);
        answer.await?;
        assert_eq!(thing.asked.try_recv().ok(), expected, "{domain} {service}");
    }
    Ok(())
}

/// How long it is counts in letters, and not in bytes.
#[tokio::test]
async fn a_text_is_set_if_it_fits() -> TestResult {
    let mut sign = OneDevice::new("text")?;
    let (long, too_long) = ("ı".repeat(255), "ı".repeat(256));
    let four_to_six = json!({ "min": 4, "max": 6, "pattern": "[a-zışğ]+$" });
    for (looks, good, bad, why) in [
        (
            json!({}),
            ["", long.as_str()],
            [too_long.as_str()],
            "the device takes 0 to 255 characters for `value`",
        ),
        // No state is longer.
        (
            json!({ "max": 300 }),
            ["", long.as_str()],
            [too_long.as_str()],
            "the device takes 0 to 255 characters for `value`",
        ),
        (
            four_to_six.clone(),
            ["ışık", "lambaş"],
            ["ışı"],
            "the device takes 4 to 6 characters for `value`",
        ),
        (
            four_to_six,
            ["kapı", "ışığım"],
            ["LAMBA"],
            "the device takes a text of the form `[a-zışğ]+$` for `value`",
        ),
        (
            json!({ "pattern": "(" }),
            ["", ""],
            ["a"],
            "the `pattern` of the device cannot be read",
        ),
    ] {
        sign.says("", &looks)?;
        let is_readable = looks["pattern"] != json!("(");
        for value in good.into_iter().filter(|_| is_readable) {
            let command = sign.asks("set_value", &json!({ "value": value })).await?;
            assert_eq!(command, Command::Text(value.to_owned()));
        }
        for value in bad {
            let said = sign
                .refuses("set_value", &json!({ "value": value }))
                .await?;
            assert!(said.contains(why), "{value}: {said}");
        }
    }
    sign.says("", &json!({}))?;
    let command = sign.asks("set_value", &json!({ "value": 12 })).await?;
    assert_eq!(command, Command::Text("12".to_owned()));
    for (data, why) in [
        (json!({}), "needs a `value`"),
        (json!({ "value": ["a"] }), "a text for `value`"),
    ] {
        let said = sign.refuses("set_value", &data).await?;
        assert!(said.contains(why), "{data}: {said}");
    }
    Ok(())
}

/// It may be the password of the guests' network. Every other command shows what
/// it asks for.
#[test]
fn a_text_is_not_printed_with_its_command() {
    let text = Command::Text("tulip".to_owned());
    assert_eq!(format!("{text:?}"), "Text(..)");
    let latest = Install {
        version: None,
        backup: true,
    };
    let evening = datetime!(2026-12-24 18:30 UTC);
    for (command, expected) in [
        (
            Command::OFF,
            "TurnOff(TurnOff { transition: None, flash: None })",
        ),
        (Command::Cover(Cover::Close), "Cover(Close)"),
        (
            Command::CoverAtSpeed(Cover::Open, "slow".to_owned()),
            "CoverAtSpeed(Open, \"slow\")",
        ),
        (Command::Climate(Climate::Off), "Climate(Off)"),
        (Command::Lock(Lock::Open, None), "Lock(Open, None)"),
        (Command::Fan(Fan::Off), "Fan(Off)"),
        (Command::Press, "Press"),
        (Command::Select("Eco".to_owned()), "Select(\"Eco\")"),
        (Command::Number(21.5), "Number(21.5)"),
        (Command::Activate(None), "Activate(None)"),
        (Command::Valve(Valve::Close), "Valve(Close)"),
        (Command::Siren(Siren::Off), "Siren(Off)"),
        (Command::Vacuum(Vacuum::Locate), "Vacuum(Locate)"),
        (Command::LawnMower(LawnMower::Dock), "LawnMower(Dock)"),
        (Command::MediaPlayer(MediaPlayer::Next), "MediaPlayer(Next)"),
        (Command::Humidifier(Humidifier::On), "Humidifier(On)"),
        (Command::WaterHeater(WaterHeater::On), "WaterHeater(On)"),
        (Command::Alarm(Alarm::ArmHome, None), "Alarm(ArmHome, None)"),
        (Command::Date(date!(2026 - 12 - 24)), "Date(2026-12-24)"),
        (Command::Time(time!(18:30)), "Time(18:30:00.0)"),
        (
            Command::DateTime(evening),
            "DateTime(2026-12-24 18:30:00.0 +00:00:00)",
        ),
        (
            Command::Install(latest),
            "Install(Install { version: None, backup: true })",
        ),
    ] {
        assert_eq!(format!("{command:?}"), expected);
    }
    let on = format!("{:?}", Command::ON);
    assert!(on.starts_with("TurnOn(TurnOn { brightness: None"), "{on}");
}

#[tokio::test]
async fn a_date_and_a_time_are_set() -> TestResult {
    let mut holiday = OneDevice::new("date")?;
    let command = holiday
        .asks("set_value", &json!({ "date": "2028-02-29" }))
        .await?;
    assert_eq!(command, Command::Date(date!(2028 - 02 - 29)));
    for wrong in [
        "2027-02-29",
        "2027-13-01",
        "29.2.2028",
        "2028-2",
        "28-02-29",
        "2028-02-+9",
        "",
        "soon",
    ] {
        let said = holiday
            .refuses("set_value", &json!({ "date": wrong }))
            .await?;
        assert!(
            said.contains("a date like `2026-12-24` for `date`"),
            "{said}"
        );
    }
    let mut alarm = OneDevice::new("time")?;
    for (given, expected) in [
        ("07:30", time!(7:30)),
        ("7:5:9", time!(7:05:09)),
        ("23:59:59", time!(23:59:59)),
    ] {
        let command = alarm.asks("set_value", &json!({ "time": given })).await?;
        assert_eq!(command, Command::Time(expected), "{given}");
    }
    for wrong in [
        json!("24:00"),
        json!("7"),
        json!("7:60"),
        json!("7:30:00.5"),
        json!(730),
        json!(null),
    ] {
        let said = alarm
            .refuses("set_value", &json!({ "time": wrong }))
            .await?;
        assert!(said.contains("a time like `07:30` for `time`"), "{said}");
    }
    Ok(())
}

/// In Berlin somebody turns the clock on 29 March 2026 from two to three, and on
/// 25 October from three to two.
#[tokio::test]
async fn a_date_with_a_time_is_what_the_clock_of_the_home_shows() -> TestResult {
    let clock = Clock::system().in_zone("Europe/Berlin")?;
    let mut reminder = OneDevice::by(clock, "datetime")?;
    for (given, expected) in [
        ("2026-12-24 07:30", datetime!(2026-12-24 07:30 +1)),
        ("2026-07-01T07:30:15", datetime!(2026-07-01 07:30:15 +2)),
        ("2026-12-24", datetime!(2026-12-24 00:00 +1)),
        // As a template writes it, and as a program does.
        (
            "2026-12-24 07:30:15.250000+01:00",
            datetime!(2026-12-24 07:30:15 +1),
        ),
        ("2026-07-01T05:30:00Z", datetime!(2026-07-01 07:30 +2)),
        ("2026-12-24 08:30:00+0200", datetime!(2026-12-24 07:30 +1)),
        ("2026-12-24 08:30+02", datetime!(2026-12-24 07:30 +1)),
        ("2026-12-24T01:00:00-05:30", datetime!(2026-12-24 07:30 +1)),
        ("2026-03-29 01:59", datetime!(2026-03-29 01:59 +1)),
        ("2026-03-29 03:00", datetime!(2026-03-29 03:00 +2)),
        ("2026-10-25 01:59", datetime!(2026-10-25 01:59 +2)),
        ("2026-10-25 03:00", datetime!(2026-10-25 03:00 +1)),
        // It never shows this, and that twice.
        ("2026-03-29 02:30", datetime!(2026-03-29 03:30 +2)),
        ("2026-10-25 02:30", datetime!(2026-10-25 02:30 +2)),
    ] {
        let command = reminder
            .asks("set_value", &json!({ "datetime": given }))
            .await?;
        let Command::DateTime(moment) = command else {
            return Err(format!("{command:?}").into());
        };
        // Two moments are the same whatever a clock shows.
        assert_eq!(moment, expected, "{given}");
        assert_eq!(moment.offset(), expected.offset(), "{given}");
    }
    for wrong in [
        json!("07:30"),
        json!("2026-12-24 24:00"),
        json!("2026-012-24 07:30"),
        json!("2026-12-024 07:30"),
        json!("2026-12-24 07:30:00.a"),
        json!("2026-12-24 07:30.5"),
        json!("2026-12-24 07:30+1:00"),
        json!("2026-12-24 07:30 soon"),
        json!("2026-12-24 07:30+25:00"),
        json!("2026-12-24 07:30Zulu"),
        json!("tomorrow 07:30"),
        json!(1_798_094_400),
    ] {
        let said = reminder
            .refuses("set_value", &json!({ "datetime": wrong }))
            .await?;
        let why = "a date and a time like `2026-12-24 07:30` for `datetime`";
        assert!(said.contains(why), "{wrong}: {said}");
    }
    Ok(())
}
