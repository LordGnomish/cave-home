// SPDX-License-Identifier: Apache-2.0
//! Buttons, selections, numbers and scenes (`components/{button,select,number,
//! scene}/__init__.py` of Home Assistant 2026.5.2).

use crate::support::{OneDevice, TestResult};
use cave_home_hub::command::Command;
use serde_json::{Value, json};
use std::time::Duration;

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
