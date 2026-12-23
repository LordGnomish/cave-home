// SPDX-License-Identifier: Apache-2.0
//! What templates give, compared with release 2026.5.2 of Home Assistant: the
//! templates are ours (`answers/templates.txt`), and the answers are what the
//! release gave to each of them (`answers/upstream.txt`, written by
//! `tests/tools/answers.py`).

use std::collections::BTreeMap;
use std::sync::Arc;

use cave_home_automation::clock::TestClock;
use cave_home_automation::template::Template;
use cave_home_automation::template::places::{Area, Device, Entity, Places};
use cave_home_automation::{InMemoryEventBus, StateMachine};
use serde_json::{Value, json};
use time::macros::datetime;

use crate::support::TestResult;

const TEMPLATES: &str = include_str!("answers/templates.txt");
const ANSWERS: &str = include_str!("answers/upstream.txt");

/// Two rooms, a lamp of two entities.
struct Rooms;

impl Places for Rooms {
    fn areas(&self) -> Vec<Area> {
        let area = |id: &str, name: &str| Area {
            id: id.into(),
            name: name.into(),
        };
        vec![
            area("kitchen", "Kitchen"),
            area("living_room", "Living room"),
        ]
    }

    fn devices(&self) -> Vec<Device> {
        let attributes = json!({"manufacturer": "Example", "model": "M1"});
        vec![Device {
            id: "0a1b2c".into(),
            name: Some("Lamp".into()),
            area_id: Some("kitchen".into()),
            attributes: attributes.as_object().cloned().unwrap_or_default(),
        }]
    }

    fn entities(&self) -> Vec<Entity> {
        let entity = |id: &str, device: Option<&str>, area: Option<&str>| Entity {
            entity_id: id.into(),
            device_id: device.map(str::to_owned),
            area_id: area.map(str::to_owned),
        };
        vec![
            entity("light.hall", Some("0a1b2c"), None),
            entity("light.stairs", None, Some("living_room")),
        ]
    }
}

/// The home that `tests/tools/answers.py` has asked.
fn home() -> Result<Arc<StateMachine>, Box<dyn std::error::Error>> {
    let clock = TestClock::at(datetime!(2026-01-14 17:00:10 UTC));
    let clock = clock.clock().in_zone("Europe/Berlin")?;
    let home = StateMachine::with_clock(Arc::new(InMemoryEventBus::new()), clock);
    home.set_places(Rooms);
    for (id, state, attributes) in [
        (
            "sensor.cellar",
            "71",
            json!({"unit_of_measurement": "%", "friendly_name": "Cellar air",
                   "deep": {"a": [1, 2]}}),
        ),
        (
            "sensor.attic",
            "-3.25",
            json!({"unit_of_measurement": "°C", "friendly_name": "Attic"}),
        ),
        ("sensor.lost", "unavailable", json!({})),
        (
            "sensor.bin",
            "2026-01-15T05:30:00+00:00",
            json!({"device_class": "timestamp"}),
        ),
        (
            "light.hall",
            "on",
            json!({"brightness": 128, "friendly_name": "Hall"}),
        ),
        ("light.stairs", "off", json!({"friendly_name": "Stairs"})),
        ("light.porch", "on", json!({})),
        (
            "group.lamps",
            "on",
            json!({"entity_id": ["light.hall", "light.stairs", "light.none"]}),
        ),
        ("input_text.words", "red, green,blue", json!({})),
    ] {
        let attributes: BTreeMap<String, Value> = serde_json::from_value(attributes)?;
        home.async_set(id, state, attributes, false, None)?;
    }
    Ok(Arc::new(home))
}

/// Whether two values are the same, the last digit of a number aside: the
/// reader of the answers reads them to the nearest but one.
fn is_same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => match (a.as_f64(), b.as_f64()) {
            (Some(x), Some(y)) if a.is_f64() && b.is_f64() => {
                (x - y).abs() <= y.abs() * f64::EPSILON
            }
            _ => a == b,
        },
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| is_same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(name, a)| b.get(name).is_some_and(|b| is_same(a, b)))
        }
        _ => a == b,
    }
}

/// Where the answer is another one: `(1, 2)` is a list here, and the names of
/// a block that comes from outside of a template stand in alphabetical order.
const DIFFERENT: [(&str, &str); 3] = [
    (
        "{{ [1] is list }} {{ 'a' is list }} {{ (1, 2) is list }}",
        r#""True False True""#,
    ),
    (
        "{{ block.items() | list }}",
        r#"[["a", {"c": [1, 2]}], ["b", 1]]"#,
    ),
    ("{{ block.keys() | list }}", r#"["a", "b"]"#),
];

#[tokio::test(start_paused = true)]
async fn a_template_gives_what_it_gives_in_the_release() -> TestResult {
    let home = home()?;
    let variables = json!({
        "none": null, "ten": 10, "half": 0.5, "word": "Abc dEf", "words": ["b", "A", "c"],
        "numbers": [3, 1.5, -2], "block": {"b": 1, "a": {"c": [1, 2]}}, "yes": true,
    });
    let mut others = Vec::new();
    let mut count = 0;
    for (template, expected) in TEMPLATES.lines().zip(ANSWERS.lines()) {
        if template.starts_with('#') {
            continue;
        }
        count += 1;
        let different = DIFFERENT.iter().find(|(other, _)| *other == template);
        let expected = different.map_or(expected, |(_, expected)| expected);
        let given = Template::new(template, home.clone()).render_value(&variables);
        let is_it = match &given {
            Ok(value) => serde_json::from_str(expected).is_ok_and(|e| is_same(&e, value)),
            Err(_) => expected == "!",
        };
        if !is_it {
            others.push(format!("{template}\n  is {given:?}\n  not {expected}"));
        }
    }
    assert!(others.is_empty(), "{}", others.join("\n"));
    assert_eq!(TEMPLATES.lines().count(), ANSWERS.lines().count());
    assert!(count > 280, "{count}");
    Ok(())
}
