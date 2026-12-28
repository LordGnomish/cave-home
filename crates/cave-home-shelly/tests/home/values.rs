// SPDX-License-Identifier: Apache-2.0
//! Values that a household has made in the app of its device.

use crate::modern::{Fault, Model, Modern};
use crate::support::{Hub, TestResult, impatient, settings};
use serde_json::{Value, json};
use std::time::Duration;

fn made(key: &str, name: &str, ui: &Value, more: &Value, value: &Value) -> Value {
    let mut config = json!({"name": name, "meta": {"ui": ui}});
    for (name, value) in more.as_object().into_iter().flatten() {
        config[name] = value.clone();
    }
    json!({"key": key, "config": config, "status": {"value": value}})
}

fn watering() -> Model {
    let mut model = Model::new("shelly1minig3", "S3SW-001X8EU", "00005E005361").called("Garden");
    let none = json!({});
    model.components = vec![
        made(
            "boolean:200",
            "Automatic",
            &json!({"view": "toggle"}),
            &none,
            &json!(false),
        ),
        made(
            "boolean:201",
            "Raining",
            &json!({"view": "label"}),
            &none,
            &json!(true),
        ),
        made(
            "number:200",
            "Minutes",
            &json!({"view": "slider", "unit": "min", "step": 5}),
            &json!({"min": 0, "max": 60}),
            &json!(15.0),
        ),
        made(
            "number:201",
            "Flow",
            &json!({"view": "label", "unit": "m3/min"}),
            &none,
            &json!(0.4),
        ),
        made(
            "enum:200",
            "Program",
            &json!({"view": "dropdown", "titles": {"short": "A little", "long": null}}),
            &json!({"options": ["short", "long"]}),
            &json!("short"),
        ),
        made(
            "text:200",
            "Note",
            &json!({"view": "field"}),
            &none,
            &json!("roses"),
        ),
        json!({
            "key": "button:200", "status": {},
            "config": {"name": "Water now", "meta": {"ui": {"view": "button"}}},
        }),
    ];
    model.page = 4;
    model
}

#[tokio::test]
async fn a_value_is_what_the_household_has_made_of_it() -> TestResult {
    let garden = Modern::plug_in(watering()).await?;
    let hub = Hub::with(vec![garden.told()?])?;
    hub.until_it_is("switch.garden_automatic", "off").await?;
    for (id, state) in [
        ("binary_sensor.garden_raining", "on"),
        ("number.garden_minutes", "15.0"),
        ("sensor.garden_flow", "0.4"),
        ("select.garden_program", "A little"),
        ("text.garden_note", "roses"),
    ] {
        assert_eq!(hub.state(id).as_deref(), Some(state), "{id}");
    }
    let shown = hub.attributes("number.garden_minutes");
    assert_eq!(
        (&shown["min"], &shown["max"], &shown["step"], &shown["mode"]),
        (&json!(0), &json!(60), &json!(5), &json!("slider"))
    );
    assert_eq!(
        hub.attribute("sensor.garden_flow", "unit_of_measurement"),
        json!("m³/min")
    );
    assert_eq!(
        hub.attribute("select.garden_program", "options"),
        json!(["A little", "long"])
    );
    let entity = hub.home.entities().get("switch.garden_automatic");
    let entity = entity.ok_or("no switch")?;
    assert_eq!(entity.unique_id, "00005E005361-boolean:200-boolean_generic");
    // They came in two pages.
    let offsets: Vec<Value> = garden
        .asked_for("Shelly.GetComponents")
        .iter()
        .map(|params| params["offset"].clone())
        .collect();
    assert_eq!(offsets, [json!(0), json!(4)]);

    hub.call("switch.turn_on", "switch.garden_automatic", json!({}))
        .await?;
    hub.until_it_is("switch.garden_automatic", "on").await?;
    assert_eq!(
        garden.asked_for("Boolean.Set"),
        [json!({"id": 200, "value": true})]
    );
    garden.changes("enum:200", json!({"value": "long"}));
    hub.until_it_is("select.garden_program", "long").await?;

    let (minutes, program) = ("number.garden_minutes", "select.garden_program");
    hub.call("number.set_value", minutes, json!({"value": 20}))
        .await?;
    hub.until_it_is(minutes, "20.0").await?;
    let option = json!({"option": "A little"});
    hub.call("select.select_option", program, option).await?;
    hub.until_it_is(program, "A little").await?;
    // Nobody knows when it was pressed last.
    let button = "button.garden_water_now";
    assert_eq!(hub.state(button).as_deref(), Some("unknown"));
    hub.call("button.press", button, json!({})).await?;
    assert_eq!(
        garden.asked_for("Button.Trigger"),
        [json!({"id": 200, "event": "single_push"})]
    );
    let note = "text.garden_note";
    let text = json!({"value": "tulips & roses"});
    hub.call("text.set_value", note, text).await?;
    hub.until_it_is(note, "tulips & roses").await?;
    assert_eq!(
        garden.asked_for("Enum.Set"),
        [json!({"id": 200, "value": "short"})]
    );
    hub.refused("number.set_value", minutes, json!({"value": 61}))
        .await?;
    let option = json!({"option": "short"});
    hub.refused("select.select_option", program, option).await?;
    hub.stop().await
}

#[tokio::test]
async fn a_value_that_somebody_deletes_is_gone() -> TestResult {
    let garden = Modern::plug_in(watering()).await?;
    let hub = Hub::with(vec![garden.told()?])?;
    hub.until_it_is("text.garden_note", "roses").await?;
    garden.is_set_up(|model| {
        model.components.pop();
        model.components.pop();
    });
    hub.until("the note is gone", |hub| {
        hub.home.entities().get("text.garden_note").is_none()
    })
    .await?;
    hub.until_it_is("select.garden_program", "A little").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_value_with_the_number_of_a_deleted_one_is_a_new_one() -> TestResult {
    let garden = Modern::plug_in(watering()).await?;
    let hub = Hub::with(vec![garden.told()?])?;
    let old = "switch.garden_automatic";
    hub.until_it_is(old, "off").await?;
    hub.home.entities().rename(old, Some("Watering"))?;
    garden.is_set_up(|model| {
        model.components.remove(0);
    });
    hub.until("the value is gone", |hub| hub.state(old).is_none())
        .await?;
    // The device gives the next one the first number that is free.
    let view = json!({"view": "toggle"});
    let pump = made("boolean:200", "Pump", &view, &json!({}), &json!(true));
    garden.is_set_up(|model| model.components.insert(0, pump));
    hub.until_it_is("switch.garden_pump", "on").await?;
    let state = hub.home.states().get("switch.garden_pump").ok_or("none")?;
    assert_eq!(state.name(), "Garden Pump");
    assert_eq!(hub.state(old), None);
    hub.stop().await
}

#[tokio::test]
async fn a_value_that_changes_in_silence_is_noticed() -> TestResult {
    let garden = Modern::plug_in(watering()).await?;
    let mut config = settings(vec![garden.told()?])?;
    config.pace.look = std::time::Duration::from_millis(50);
    let hub = Hub::set_up(config)?;
    hub.until_it_is("switch.garden_automatic", "off").await?;
    garden.with(|model| model.components[0]["status"]["value"] = json!(true));
    hub.until_it_is("switch.garden_automatic", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_is_busy_for_a_moment_keeps_its_values() -> TestResult {
    for code in [-103, -108, -114] {
        keeps_its_values(code).await?;
    }
    Ok(())
}

async fn keeps_its_values(code: i64) -> TestResult {
    let mut garden = Modern::plug_in(watering()).await?;
    let mut config = settings(vec![garden.told()?])?;
    config.pace = impatient();
    let hub = Hub::set_up(config)?;
    hub.until_it_is("text.garden_note", "roses").await?;
    let busy = move |model: &mut Model| {
        let fault = Fault::Error(code, "Resource unavailable");
        model
            .answers
            .insert("Shelly.GetComponents".to_owned(), fault);
    };
    garden.unplug().await;
    hub.until_it_is("text.garden_note", "unavailable").await?;
    garden.with(busy);
    garden.plug_in_again().await?;
    hub.until_it_is("update.garden_update", "off").await?;
    assert!(hub.home.entities().get("text.garden_note").is_some());
    // It is asked again, and nothing has to happen for that.
    garden.with(|model| {
        model.answers.clear();
        model.components[5]["status"]["value"] = json!("tulips");
    });
    hub.until_it_is("text.garden_note", "tulips").await?;

    // The same for a hub that has just been started.
    let mut hub = hub.restart().await?;
    garden.with(busy);
    let mut config = settings(vec![garden.told()?])?;
    config.pace = impatient();
    hub.look_after(config)?;
    hub.until_it_is("update.garden_update", "off").await?;
    assert!(hub.home.entities().get("text.garden_note").is_some());
    garden.with(|model| model.answers.clear());
    hub.until_it_is("text.garden_note", "tulips").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_knows_no_such_values_has_none() -> TestResult {
    for (code, message) in [
        (404, "No handler for Shelly.GetComponents"),
        (
            -114,
            "Method Shelly.GetComponents failed: Method not found!",
        ),
    ] {
        let garden = Modern::plug_in(watering()).await?;
        let mut hub = Hub::with(vec![garden.told()?])?;
        hub.until_it_is("text.garden_note", "roses").await?;
        hub.stop_adapter().await?;
        garden.with(|model| {
            let fault = Fault::Error(code, message);
            model
                .answers
                .insert("Shelly.GetComponents".to_owned(), fault);
        });
        hub.look_after(settings(vec![garden.told()?])?)?;
        hub.until("the note is gone", |hub| {
            hub.home.entities().get("text.garden_note").is_none()
        })
        .await?;
        hub.stop().await?;
    }
    Ok(())
}

/// A device with so many switches that its household has made.
fn many(count: usize) -> Model {
    let mut model = Model::new("shellyblugwg3", "S3GW-1DBT001", "00005E005362").called("Garden");
    let view = json!({"view": "toggle"});
    model.components = (0..count)
        .map(|number| {
            let (key, name) = (
                format!("boolean:{}", 200 + number),
                format!("Value {number}"),
            );
            made(&key, &name, &view, &json!({}), &json!(false))
        })
        .collect();
    model
}

/// Wait until the hub has read everything of a device again that is called
/// `name` now.
async fn is_read_again(hub: &Hub, name: &str) -> TestResult {
    let name = format!("{name} Update");
    let is_called = |hub: &Hub| {
        let state = hub.home.states().get("update.garden_update");
        state.is_some_and(|state| state.name() == name)
    };
    hub.until("the device has its new name", is_called).await
}

#[tokio::test]
async fn only_a_whole_list_says_what_is_gone() -> TestResult {
    let garden = Modern::plug_in(watering()).await?;
    let hub = Hub::with(vec![garden.told()?])?;
    let id = "switch.garden_automatic";
    hub.until_it_is(id, "off").await?;
    hub.home.entities().rename(id, Some("Watering"))?;
    let room = hub.home.areas().create("Terrace")?;
    hub.home.entities().set_area(id, Some(&room.id))?;
    // There are seven, and nothing is on the page; there is no page at all; it
    // does not say how many there are; every page is the one with the last four.
    let one = watering().components.remove(6);
    let last = watering().components.split_off(3);
    for (name, answer) in [
        (
            "One",
            json!({"components": [], "cfg_rev": 11, "offset": 0, "total": 7}),
        ),
        ("Two", json!({"cfg_rev": 11, "offset": 0, "total": 7})),
        (
            "Three",
            json!({"components": [one], "cfg_rev": 11, "offset": 0}),
        ),
        (
            "Four",
            json!({"components": last, "cfg_rev": 11, "offset": 0, "total": 7}),
        ),
    ] {
        garden.is_set_up(|model| {
            model.config["sys"]["device"]["name"] = json!(name);
            let fault = Fault::Says(answer);
            model
                .answers
                .insert("Shelly.GetComponents".to_owned(), fault);
        });
        is_read_again(&hub, name).await?;
        let entity = hub.home.entities().get(id).ok_or("it is gone")?;
        assert_eq!(entity.name.as_deref(), Some("Watering"), "{name}");
        assert_eq!(entity.area_id, Some(room.id.clone()), "{name}");
        assert_eq!(hub.state(id).as_deref(), Some("off"), "{name}");
    }
    // And a whole one does.
    garden.is_set_up(|model| {
        model.config["sys"]["device"]["name"] = json!("Five");
        model.answers.clear();
        model.components.remove(0);
    });
    is_read_again(&hub, "Five").await?;
    assert_eq!(hub.state(id), None);
    hub.stop().await
}

#[tokio::test]
async fn a_list_that_changes_while_it_is_read_is_not_whole() -> TestResult {
    let garden = Modern::plug_in(watering()).await?;
    let hub = Hub::with(vec![garden.told()?])?;
    let id = "select.garden_program";
    hub.until_it_is(id, "A little").await?;
    hub.home.entities().rename(id, Some("Roses"))?;
    let asked = garden.asked_for("Shelly.GetComponents").len();
    let slow = Fault::Slow(Duration::from_millis(100));
    garden.is_set_up(|model| {
        model.config["sys"]["device"]["name"] = json!("Terrace");
        model
            .answers
            .insert("Shelly.GetComponents".to_owned(), slow);
    });
    // Somebody deletes the first one after the first page: the one that was the
    // first of the second page is the last of the first page now.
    garden.is_asked("Shelly.GetComponents", asked + 1).await?;
    garden.with(|model| {
        model.components.remove(0);
        model.config["sys"]["cfg_rev"] = json!(13);
    });
    is_read_again(&hub, "Terrace").await?;
    let entity = hub.home.entities().get(id).ok_or("it is gone")?;
    assert_eq!(entity.name.as_deref(), Some("Roses"));
    hub.stop().await
}

#[tokio::test]
async fn a_list_that_breaks_off_is_not_whole() -> TestResult {
    let garden = Modern::plug_in(watering()).await?;
    let hub = Hub::with(vec![garden.told()?])?;
    let id = "text.garden_note";
    hub.until_it_is(id, "roses").await?;
    hub.home.entities().rename(id, Some("Roses"))?;
    let method = "Shelly.GetComponents".to_owned();
    let asked = garden.asked_for(&method).len();
    let slow = Fault::Slow(Duration::from_millis(100));
    garden.is_set_up(|model| {
        model.config["sys"]["device"]["name"] = json!("Terrace");
        model.answers.insert(method.clone(), slow);
    });
    // It has said the first page, and knows nothing of a second one.
    garden.is_asked(&method, asked + 1).await?;
    let nothing = Fault::Error(404, "No handler for Shelly.GetComponents");
    garden.with(|model| model.answers.insert(method, nothing));
    is_read_again(&hub, "Terrace").await?;
    let entity = hub.home.entities().get(id).ok_or("it is gone")?;
    assert_eq!(entity.name.as_deref(), Some("Roses"));
    hub.stop().await
}

#[tokio::test]
async fn a_device_may_have_a_hundred_values_and_more() -> TestResult {
    let garden = Modern::plug_in(many(130)).await?;
    let hub = Hub::with(vec![garden.told()?])?;
    hub.until_it_is("switch.garden_value_129", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_value_that_finds_no_room_is_not_gone() -> TestResult {
    let mut model = many(512);
    model.page = 100;
    let garden = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![garden.told()?])?;
    let id = "switch.garden_value_511";
    hub.until_it_is(id, "off").await?;
    hub.home.entities().rename(id, Some("Watering"))?;
    // One more than the hub knows of a device, in front of all others.
    let more = json!({"key": "bthomesensor:200", "config": {"name": null}, "status": {"value": 1}});
    garden.is_set_up(|model| {
        model.config["sys"]["device"]["name"] = json!("Terrace");
        model.components.insert(0, more);
    });
    is_read_again(&hub, "Terrace").await?;
    let entity = hub.home.entities().get(id).ok_or("it is gone")?;
    assert_eq!(entity.name.as_deref(), Some("Watering"));
    garden.is_set_up(|model| {
        model.config["sys"]["device"]["name"] = json!("Garden");
        model.components.remove(0);
    });
    is_read_again(&hub, "Garden").await?;
    assert_eq!(hub.state(id).as_deref(), Some("off"));
    hub.stop().await
}
