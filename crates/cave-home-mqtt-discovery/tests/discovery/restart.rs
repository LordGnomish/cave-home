// SPDX-License-Identifier: Apache-2.0
//! The hub starts anew, and the broker hands out what it has kept in any
//! order.

use crate::support::{Hub, Scratch, TestError, TestResult, broker, lamp, place, plug_in};
use serde_json::{Value, json};
use std::sync::Arc;

/// Two things with one name, a lamp with a name of its own, and a sensor whose
/// device says what it is called in the home.
fn house() -> Vec<(String, Value)> {
    let plug = |id: &str| {
        json!({
            "command_topic": format!("{id}/set"), "state_topic": format!("{id}/state"),
            "name": "Plug", "unique_id": id,
        })
    };
    let meter = json!({
        "state_topic": "meter", "name": "Meter", "unique_id": "m",
        "default_entity_id": "sensor.power_of_the_house", "unit_of_measurement": "W",
    });
    vec![
        ("homeassistant/switch/one/config".to_owned(), plug("one")),
        ("homeassistant/switch/two/config".to_owned(), plug("two")),
        ("homeassistant/sensor/meter/config".to_owned(), meter),
        (place("reading"), lamp("reading")),
    ]
}

fn states() -> [(&'static str, Value); 5] {
    [
        ("one/state", json!("ON")),
        ("two/state", json!("OFF")),
        ("meter", json!(230)),
        ("reading/state", json!({ "state": "ON", "brightness": 9 })),
        ("reading/there", json!("online")),
    ]
}

/// `value` as a device writes it.
fn payload(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

/// A hub to which `house` was announced in this order before it was started.
async fn hub(
    scratch: &Scratch,
    house: &[(String, Value)],
    is_state_first: bool,
) -> Result<Hub, TestError> {
    let mut hub = Hub::without_adapter(scratch, Arc::new(broker()))?;
    let bridge = hub.device("bridge").await?;
    for turn in [is_state_first, !is_state_first] {
        if turn {
            for (topic, state) in states() {
                bridge.say_for_later(topic, payload(&state)).await?;
            }
        } else {
            for (topic, says) in house {
                bridge.say_for_later(topic, says).await?;
            }
        }
    }
    hub.listen().await?;
    let is_known = |hub: &Hub| {
        let states = ["unknown", "unavailable"];
        let known = hub.home.states().all(None);
        known.len() == 4 && known.iter().all(|state| !states.contains(&&*state.state))
    };
    hub.until("everything is there", is_known).await?;
    Ok(hub)
}

/// Every entity with its unique id, its name and its state.
fn shown(hub: &Hub) -> Vec<[String; 4]> {
    let entities = hub.home.entities().list().into_iter();
    entities
        .map(|entity| {
            let name = hub.attribute(&entity.entity_id, "friendly_name");
            let state = hub.state(&entity.entity_id).unwrap_or_default();
            [entity.entity_id, entity.unique_id, name.to_string(), state]
        })
        .collect()
}

#[tokio::test]
async fn everything_is_as_it_was_in_whatever_order_it_comes() -> TestResult {
    let scratch = Scratch::new()?;
    let mut house = house();
    let first = hub(&scratch, &house, false).await?;
    first
        .home
        .entities()
        .rename("switch.plug_2", Some("Second plug"))?;
    first.home.areas().create("Cellar")?;
    first
        .home
        .entities()
        .set_area("switch.plug_2", Some("cellar"))?;
    let before = shown(&first);
    let ids = first.ids();
    assert_eq!(
        ids,
        [
            "light.hall_reading",
            "sensor.power_of_the_house",
            "switch.plug",
            "switch.plug_2"
        ]
    );
    first.stop().await?;
    for turn in 0..house.len() {
        house.rotate_left(1);
        if turn % 2 == 1 {
            house.reverse();
        }
        let hub = hub(&scratch, &house, turn % 2 == 0).await?;
        assert_eq!(shown(&hub), before, "turn {turn}");
        let room = hub.home.entities().area_of("switch.plug_2");
        assert_eq!(room.map(|room| room.name).as_deref(), Some("Cellar"));
        hub.stop().await?;
    }
    Ok(())
}

/// Until it has introduced itself again, a lamp is known and not available.
#[tokio::test]
async fn a_lamp_that_is_away_during_the_restart_keeps_its_place() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    drop(plug_in(&hub, "reading").await?);
    hub.stop().await?;
    let hub = Hub::start(&scratch).await?;
    drop(plug_in(&hub, "kitchen").await?);
    assert_eq!(
        hub.state("light.hall_reading").as_deref(),
        Some("unavailable")
    );
    drop(plug_in(&hub, "reading").await?);
    assert_eq!(hub.ids(), ["light.hall_kitchen", "light.hall_reading"]);
    hub.stop().await
}

/// The adapter alone starts anew. The broker and the home go on.
#[tokio::test]
async fn the_adapter_can_be_started_again() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let mut lamp = plug_in(&hub, "reading").await?;
    hub.stop_listening().await?;
    assert_eq!(
        hub.state("light.hall_reading").as_deref(),
        Some("unavailable")
    );
    lamp.say_for_later("reading/state", json!({ "state": "ON" }))
        .await?;
    hub.listen().await?;
    hub.until_it_is("light.hall_reading", "on").await?;
    hub.call(
        "light.turn_off",
        json!({ "entity_id": "light.hall_reading" }),
    )
    .await?;
    assert_eq!(lamp.hear().await?.1, r#"{"state":"OFF"}"#);
    hub.stop().await
}
