// SPDX-License-Identifier: Apache-2.0
//! The cameras with an API key: the interface that Ubiquiti documents.

use crate::console::{DEVICES, EVENTS, Things};
use crate::house::{House, picture, things, with_key};
use crate::support::{Changes, TestError, TestResult, ids, shown, state, until, until_it_is};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

const CAMERA: &str = "camera.front_door";
const PERSON: &str = "binary_sensor.front_door_person_detected";

/// A camera as this interface describes it.
fn camera(id: &str, mac: &str, name: &str, kind: &Value) -> Value {
    json!({
        "id": id, "modelKey": "camera", "state": "CONNECTED", "name": name, "type": kind,
        "mac": mac, "isMicEnabled": true, "micVolume": 80, "lcdMessage": {},
        "featureFlags": {"smartDetectTypes": ["person", "vehicle"], "hasMic": true},
        "smartDetectSettings": {"objectTypes": ["person"], "audioTypes": []},
    })
}

async fn cameras(kind: Value) -> Result<House, TestError> {
    let things = Things {
        cameras: vec![camera("cam-door", "00005E005311", "Front door", &kind)],
        ..things()
    };
    let house = House::with(things, |config| {
        with_key(config);
        config.access = None;
    })
    .await?;
    until_it_is(&house.home, CAMERA, "idle").await?;
    Ok(house)
}

fn says(house: &House, path: &str, action: &str, item: &Value) {
    let message = json!({"type": action, "item": item});
    let mind = &house.console.mind;
    mind.says(path, &Message::text(message.to_string()));
}

#[tokio::test]
async fn a_key_is_enough_to_see_who_is_there() -> TestResult {
    let house = cameras(json!("UVC Example Doorbell")).await?;
    let home = &house.home;
    until_it_is(home, "device_tracker.mira_s_phone", "home").await?;
    until_it_is(home, PERSON, "off").await?;
    // It does not say when it records, nor whether it is covered.
    let found = ids(home).into_iter();
    let found: Vec<_> = found.filter(|id| id.contains("front_door")).collect();
    assert_eq!(
        found,
        [
            "binary_sensor.front_door_motion",
            PERSON,
            "binary_sensor.front_door_vehicle_detected",
            CAMERA,
            "event.front_door_doorbell",
        ]
    );
    let event = |id: &str, more: Value| {
        let mut item = json!({"id": id, "modelKey": "event", "start": 1, "end": null,
            "device": "cam-door"});
        for (name, value) in more.as_object().into_iter().flatten() {
            item[name] = value.clone();
        }
        item
    };
    let person = json!({"type": "smartDetectZone", "smartDetectTypes": ["person"]});
    says(&house, EVENTS, "add", &event("e1", person.clone()));
    until_it_is(home, PERSON, "on").await?;
    let mut over = person;
    over["end"] = json!(9);
    says(&house, EVENTS, "update", &event("e1", over));
    until_it_is(home, PERSON, "off").await?;
    says(
        &house,
        EVENTS,
        "add",
        &event("e2", json!({"type": "motion"})),
    );
    until_it_is(home, "binary_sensor.front_door_motion", "on").await?;
    says(&house, EVENTS, "add", &event("e3", json!({"type": "ring"})));
    until(home, "it has rung", || {
        shown(home, "event.front_door_doorbell")["event_id"] == "e3"
    })
    .await?;

    let gone = json!({"id": "cam-door", "modelKey": "camera", "state": "DISCONNECTED"});
    says(&house, DEVICES, "update", &gone);
    until_it_is(home, CAMERA, "unavailable").await?;
    // About several things at once.
    let back = json!({"id": ["cam-door", "cam-x"], "modelKey": "camera", "state": "CONNECTED"});
    says(&house, DEVICES, "update", &back);
    until_it_is(home, CAMERA, "idle").await?;
    // It is still the same camera.
    says(&house, DEVICES, "update", &gone);
    until_it_is(home, CAMERA, "unavailable").await?;
    says(&house, DEVICES, "update", &back);
    until_it_is(home, CAMERA, "idle").await?;

    let taken = house.unifi.pictures().take(CAMERA).await?;
    assert_eq!(taken.jpeg, picture());
    assert_eq!(house.console.mind.asked("/api/auth/login"), []);
    house.stop().await
}

/// Something short is told in one message when it is over, and nothing before.
#[tokio::test]
async fn a_ring_that_is_told_when_it_is_over_is_heard() -> TestResult {
    let house = cameras(json!("UVC Example Doorbell")).await?;
    let home = &house.home;
    let bell = "event.front_door_doorbell";
    until_it_is(home, bell, "unknown").await?;
    let mut changes = Changes::of(home);
    let ring = |id: &str, end: Value| {
        json!({"id": id, "modelKey": "event", "type": "ring", "start": 1, "end": end,
            "device": "cam-door"})
    };
    // One that goes on has been told before, when nobody listened.
    says(&house, EVENTS, "update", &ring("before", Value::Null));
    says(&house, EVENTS, "update", &ring("r1", json!(2)));
    // It is still the same one.
    says(&house, EVENTS, "update", &ring("r1", json!(3)));
    until(home, "it has rung", || {
        shown(home, bell)["event_id"] == "r1"
    })
    .await?;
    says(&house, EVENTS, "add", &ring("r2", Value::Null));
    says(&house, EVENTS, "update", &ring("r2", json!(9)));
    until(home, "it has rung again", || {
        shown(home, bell)["event_id"] == "r2"
    })
    .await?;
    let gone = json!({"id": "cam-door", "modelKey": "camera", "state": "DISCONNECTED"});
    says(&house, DEVICES, "update", &gone);
    until_it_is(home, bell, "unavailable").await?;
    assert_eq!(changes.so_far(bell).len(), 3, "it rang twice, and is away");
    house.stop().await
}

/// This interface does not say which camera is a doorbell, if the console does
/// not tell its type. The first ring does.
#[tokio::test]
async fn a_camera_that_rings_is_a_doorbell() -> TestResult {
    let house = cameras(Value::Null).await?;
    let home = &house.home;
    let bell = "event.front_door_doorbell";
    assert_eq!(state(home, bell), None);
    let mut changes = Changes::of(home);
    let ring = json!({"id": "r1", "modelKey": "event", "type": "ring", "start": 1,
        "device": "cam-door"});
    says(&house, EVENTS, "add", &ring);
    until(home, "it has rung", || {
        shown(home, bell)["event_id"] == "r1"
    })
    .await?;
    assert_eq!(changes.so_far(bell).len(), 2, "it is new, and it rings");
    // From now on it is one, whether the console tells or not.
    let gone = json!({"id": "cam-door", "modelKey": "camera", "state": "DISCONNECTED"});
    says(&house, DEVICES, "update", &gone);
    until_it_is(home, bell, "unavailable").await?;
    house.stop().await
}
