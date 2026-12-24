// SPDX-License-Identifier: Apache-2.0
//! Values that a household has made in the app of its device.

use crate::modern::{Fault, Model, Modern};
use crate::support::{Hub, TestResult, impatient, settings};
use serde_json::{Value, json};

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
