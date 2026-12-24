// SPDX-License-Identifier: Apache-2.0
//! What Home Assistant says of the same resources. `home_assistant/ask.py` has
//! asked it, and says how to ask again.

use super::support::{TestError, TestResult};
use crate::home::Language;
use crate::home::light::{Look, Now};
use crate::home::view::{Thing, View};
use crate::v2::state::Resources;
use cave_home_hub::command::{Color, TurnOn};
use serde_json::{Value, json};
use std::num::NonZeroU8;
use std::time::Duration;

/// The cases of the kind `kind`, each with the answer to it.
fn replayed(kind: &str) -> Result<Vec<(Value, Value)>, TestError> {
    let read = |text: &str| -> Result<Vec<Value>, TestError> {
        let mut all: Value = serde_json::from_str(text)?;
        Ok(serde_json::from_value(all[kind].take())?)
    };
    let cases = read(include_str!("home_assistant/cases.json"))?;
    let answers = read(include_str!("home_assistant/answers.json"))?;
    assert_eq!(cases.len(), answers.len());
    assert_ne!(cases, [json!(null); 0]);
    Ok(cases.into_iter().zip(answers).collect())
}

fn view_of(case: &Value) -> Result<View, TestError> {
    let known = Resources::from_list(serde_json::from_value(case["resources"].clone())?);
    Ok(View::of(&known, Language::English))
}

/// The things of `view` that are of the domain `domain`.
fn of<'v>(view: &'v View, domain: &'v str) -> impl Iterator<Item = &'v Thing> {
    view.things
        .iter()
        .filter(move |thing| thing.domain == domain)
}

/// What the home asks a lamp for when it is asked for `wanted` there.
fn order(wanted: &Value) -> Result<TurnOn, TestError> {
    let kelvin = wanted["color_temp_kelvin"].as_u64();
    let xy = wanted["xy_color"][0]
        .as_f64()
        .zip(wanted["xy_color"][1].as_f64());
    let brightness = wanted["brightness"]
        .as_u64()
        .map(u8::try_from)
        .transpose()?;
    Ok(TurnOn {
        brightness: brightness.and_then(NonZeroU8::new),
        color: match kelvin {
            Some(kelvin) => Some(Color::Kelvin(u32::try_from(kelvin)?)),
            None => xy.map(|(x, y)| Color::Xy(x, y)),
        },
        transition: wanted["transition"].as_f64().map(Duration::from_secs_f64),
        effect: wanted["effect"].as_str().map(str::to_owned),
        ..TurnOn::default()
    })
}

/// The same numbers are the same, `100` and `100.0` too, and those that differ
/// in the last digit because of the order in which they were calculated.
fn plain(value: &Value) -> Value {
    match value {
        Value::Number(number) => {
            let number = number.as_f64().unwrap_or(f64::NAN);
            json!(format!("{number:.9}"))
        }
        Value::Array(list) => list.iter().map(plain).collect(),
        Value::Object(fields) => {
            let fields = fields.iter();
            fields
                .map(|(name, value)| (name.clone(), plain(value)))
                .collect()
        }
        other => other.clone(),
    }
}

#[test]
fn a_lamp_is_shown_and_asked_as_in_home_assistant() -> TestResult {
    for (case, answer) in replayed("lights")? {
        let list: Vec<Value> = serde_json::from_value(case["resources"].clone())?;
        let light = list.iter().find(|one| one["type"] == json!("light"));
        let light = light.ok_or("no light")?;
        let look = Look::of(light).ok_or("no look")?;
        let shown = json!(look.attributes());
        let mut expected = answer["shown"].clone();
        if light["color_temperature"]["mirek"].is_null() && expected["color_mode"] == "color_temp" {
            // Home Assistant says 5800 K of a white that the bridge does not
            // tell (`FALLBACK_KELVIN`). Here nobody knows it.
            assert_eq!(expected["color_temp_kelvin"], json!(5800));
            for name in ["color_temp_kelvin", "hs_color", "rgb_color", "xy_color"] {
                expected[name] = Value::Null;
            }
        }
        assert_eq!(plain(&shown), plain(&expected), "{light}");
        let mut now = Now::default();
        now.see(&look);
        let wanted = case["wanted"].as_array().into_iter().flatten();
        let asked = answer["asked"].as_array().into_iter().flatten();
        for (wanted, asked) in wanted.zip(asked) {
            let body = look.can.turn_on(&order(wanted)?, &now);
            let body = body.map_err(|error| format!("{wanted}: {error}"))?;
            assert_eq!(plain(&body), plain(asked), "{wanted} for {light}");
        }
    }
    Ok(())
}

#[test]
fn a_room_is_shown_as_in_home_assistant() -> TestResult {
    for (case, answer) in replayed("groups")? {
        let view = view_of(&case)?;
        let room = of(&view, "light").find(|thing| thing.id == "g");
        let room = json!(room.ok_or("no room")?.attributes);
        for (name, value) in answer.as_object().ok_or("no answer")? {
            assert_eq!(plain(&room[name]), plain(value), "{name} of {case}");
        }
    }
    Ok(())
}

#[test]
fn a_sensor_says_what_it_says_in_home_assistant() -> TestResult {
    for (case, answer) in replayed("sensors")? {
        let view = view_of(&case)?;
        for (id, value) in answer.as_object().ok_or("no answer")? {
            let sensor = view.things.iter().find(|thing| {
                thing.id == *id && ["binary_sensor", "sensor"].contains(&thing.domain)
            });
            let sensor = sensor.ok_or_else(|| format!("no {id}"))?;
            let state = match value {
                Value::Null => "unknown".to_owned(),
                Value::Bool(is_on) => if *is_on { "on" } else { "off" }.to_owned(),
                other => other.to_string(),
            };
            assert_eq!(sensor.state.as_ref(), Some(&state), "{id}");
        }
    }
    Ok(())
}

#[test]
fn the_same_can_be_switched_off_as_in_home_assistant() -> TestResult {
    for (case, answer) in replayed("switches")? {
        let view = view_of(&case)?;
        let answer = answer.as_object().ok_or("no answer")?;
        let ids: Vec<&String> = of(&view, "switch").map(|thing| &thing.id).collect();
        assert_eq!(ids.len(), answer.len(), "{ids:?}");
        for (id, expected) in answer {
            let switch = of(&view, "switch").find(|thing| thing.id == *id);
            let switch = switch.ok_or_else(|| format!("no {id}"))?;
            let state = if expected["is_on"] == json!(true) {
                "on"
            } else {
                "off"
            };
            assert_eq!(switch.state.as_deref(), Some(state), "{id}");
            let switched = switch.switched.ok_or("nothing to switch")?;
            let asked = [true, false].map(|is_on| {
                let path = format!("clip/v2/resource/{}/{id}", switched.kind);
                json!([path, switched.body(is_on)])
            });
            assert_eq!(json!(asked), expected["asked"], "{id}");
        }
    }
    Ok(())
}

#[test]
fn a_room_has_its_scenes_to_choose_from_as_in_home_assistant() -> TestResult {
    for (case, answer) in replayed("selects")? {
        let view = view_of(&case)?;
        for (id, expected) in answer.as_object().ok_or("no answer")? {
            let choice = of(&view, "select").find(|thing| thing.owner == *id);
            // Where there is nothing to choose, nobody is offered a choice here.
            let Some(choice) = choice else {
                assert_eq!(expected["options"], json!([]), "{id}");
                continue;
            };
            assert_eq!(json!(choice.id), expected["unique_id"]);
            assert_eq!(choice.attributes["options"], expected["options"]);
            let option = expected["option"].as_str().unwrap_or("unknown");
            assert_eq!(choice.state.as_deref(), Some(option), "{id}");
            let asked: Vec<&str> = expected["asked"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|asked| asked[0].as_str()?.rsplit('/').next())
                .collect();
            let scenes: Vec<&str> = choice.choices.iter().map(|(_, id)| id.as_str()).collect();
            assert_eq!(scenes, asked, "{id}");
        }
    }
    Ok(())
}
