// SPDX-License-Identifier: Apache-2.0
//! Values that a household has made in the app of its device.

use crate::modern::{Model, Modern};
use crate::support::{Hub, TestResult, settings};
use cave_home_hub::ControlError;
use cave_home_shelly::Setting;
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

    let adapter = hub.adapter.as_ref().ok_or("no adapter")?;
    for (id, setting, state) in [
        ("number.garden_minutes", Setting::Number(20.0), "20.0"),
        (
            "select.garden_program",
            Setting::Option("A little".to_owned()),
            "A little",
        ),
        (
            "text.garden_note",
            Setting::Text("tulips & roses".to_owned()),
            "tulips & roses",
        ),
    ] {
        adapter.set(id, setting).await?;
        hub.until_it_is(id, state).await?;
    }
    assert_eq!(
        garden.asked_for("Enum.Set"),
        [json!({"id": 200, "value": "short"})]
    );
    for (id, setting) in [
        ("number.garden_minutes", Setting::Number(61.0)),
        ("select.garden_program", Setting::Option("short".to_owned())),
        ("text.garden_note", Setting::Number(1.0)),
    ] {
        let answer = adapter.set(id, setting).await;
        assert_eq!(answer, Err(ControlError::NotSupported), "{id}");
    }
    hub.stop().await
}

#[tokio::test]
async fn a_value_that_somebody_deletes_is_gone() -> TestResult {
    let garden = Modern::plug_in(watering()).await?;
    let hub = Hub::with(vec![garden.told()?])?;
    hub.until_it_is("text.garden_note", "roses").await?;
    garden.is_set_up(|model| {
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
