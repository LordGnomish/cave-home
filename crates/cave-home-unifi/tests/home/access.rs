// SPDX-License-Identifier: Apache-2.0
//! The doors.

use crate::console::{ACCESS, Mind};
use crate::house::{House, things};
use crate::support::{Changes, TestError, TestResult, call, ids, shown, state, until, until_it_is};
use cave_home_hub::Home;
use serde_json::{Value, json};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

const LOCK: &str = "lock.street_door";
const OPENING: &str = "binary_sensor.street_door_opening";
const ACCESSED: &str = "event.street_door_access";
const BELL: &str = "event.street_door_doorbell";

async fn doors() -> Result<House, TestError> {
    let house = House::with(things(), |config| {
        config.network = None;
        config.protect = false;
    })
    .await?;
    until_it_is(&house.home, LOCK, "locked").await?;
    until_it_is(&house.home, "lock.cellar_door", "locked").await?;
    Ok(house)
}

#[tokio::test]
async fn a_door_is_a_lock_with_a_sensor_and_a_bell() -> TestResult {
    let house = doors().await?;
    let home = &house.home;
    until_it_is(home, OPENING, "off").await?;
    until_it_is(home, BELL, "unknown").await?;
    // The cellar door has no sensor.
    assert_eq!(
        ids(home),
        [
            OPENING,
            "event.cellar_door_access",
            "event.cellar_door_doorbell",
            ACCESSED,
            BELL,
            "lock.cellar_door",
            LOCK,
        ]
    );
    for (id, unique_id, attributes) in [
        (LOCK, "door-1-lock", json!({"supported_features": 1})),
        (
            OPENING,
            "door-1-access_door_dps",
            json!({"device_class": "door"}),
        ),
        (
            ACCESSED,
            "door-1-access",
            json!({"event_types": ["access_granted", "access_denied"], "event_type": null}),
        ),
        (
            BELL,
            "door-1-doorbell",
            json!({"event_types": ["ring"], "event_type": null, "device_class": "doorbell"}),
        ),
    ] {
        let entity = home.entities().get(id).ok_or(id)?;
        assert_eq!(
            (entity.platform.as_str(), entity.unique_id.as_str()),
            ("unifi_access", unique_id)
        );
        let mut found = shown(home, id);
        if let Some(found) = found.as_object_mut() {
            found.remove("friendly_name");
        }
        assert_eq!(found, attributes, "{id}");
    }
    house.stop().await
}

#[tokio::test]
async fn a_door_is_opened_for_a_moment() -> TestResult {
    let house = doors().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    for (times, service) in [(1, "lock.unlock"), (2, "lock.open")] {
        call(home, service, LOCK, json!({})).await?;
        until_it_is(home, LOCK, "unlocked").await?;
        let asked = mind
            .is_asked("/api/v1/developer/doors/door-1/unlock", times)
            .await?;
        assert_eq!(asked.method, "PUT");
        mind.door("door-1", &json!({"dps": "open"}));
        until_it_is(home, OPENING, "on").await?;
        assert_eq!(state(home, LOCK).as_deref(), Some("unlocked"));
        mind.door("door-1", &json!({"lock": "locked", "dps": "close"}));
        until_it_is(home, LOCK, "locked").await?;
        until_it_is(home, OPENING, "off").await?;
    }
    assert_eq!(state(home, "lock.cellar_door").as_deref(), Some("locked"));

    // The home shows what the console says, not what somebody wants.
    *mind.obeys.lock() = false;
    let mut changes = Changes::of(home);
    call(home, "lock.unlock", LOCK, json!({})).await?;
    mind.door("door-1", &json!({"dps": "open"}));
    until_it_is(home, OPENING, "on").await?;
    assert_eq!(changes.so_far(LOCK), ["unlocked"; 0]);

    // One that is not there is left out.
    call(home, "lock.unlock", "lock.nowhere", json!({})).await?;
    let nobody = home.services().call("lock", "unlock", None, None, false);
    assert!(nobody.await.is_err());
    assert_eq!(mind.asked("/api/v1/developer/doors/door-2/unlock"), []);
    house.stop().await
}

/// A door without a hub can only be opened by hand.
#[tokio::test]
async fn a_door_that_cannot_be_opened_from_afar_is_not() -> TestResult {
    let mut things = things();
    if let Some(door) = things.doors.first_mut() {
        door["is_bind_hub"] = json!(false);
    }
    let house = House::with(things, |config| {
        config.network = None;
        config.protect = false;
    })
    .await?;
    let home = &house.home;
    until_it_is(home, LOCK, "locked").await?;
    assert_eq!(shown(home, LOCK)["supported_features"], 0);
    call(home, "lock.unlock", LOCK, json!({})).await?;
    let mind = &house.console.mind;
    assert_eq!(mind.asked("/api/v1/developer/doors/door-1/unlock"), []);
    house.stop().await
}

fn log(who: &str, result: &str) -> Value {
    json!({"_source": {
        "actor": {"display_name": who, "type": "user", "id": "p1"},
        "authentication": {"credential_provider": "NFC"},
        "event": {"result": result, "type": "access.door.unlock", "published": 1},
        "target": [
            {"type": "UAH", "id": "00005e005321", "display_name": "Reader"},
            {"type": "device_config", "id": "door_entry_method", "display_name": "entry"},
        ],
    }})
}

/// Wait until the home has heard everything that was said until now, and some
/// time has passed: what happens later has another time.
async fn comes_after(home: &Home, mind: &Mind, position: &str) -> TestResult {
    mind.door("door-1", &json!({"dps": position}));
    let wanted = if position == "open" { "on" } else { "off" };
    until_it_is(home, OPENING, wanted).await?;
    tokio::time::sleep(Duration::from_millis(20)).await;
    Ok(())
}

#[tokio::test]
async fn the_home_knows_who_came_in_and_who_did_not() -> TestResult {
    let house = doors().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let mut changes = Changes::of(home);
    mind.access("access.logs.add", &log("Mira", "ACCESS"));
    until(home, "Mira is in", || {
        shown(home, LOCK)["changed_by"] == "Mira"
    })
    .await?;
    let mut entry = shown(home, ACCESSED);
    if let Some(entry) = entry.as_object_mut() {
        entry.remove("friendly_name");
        entry.remove("event_types");
    }
    assert_eq!(
        entry,
        json!({"event_type": "access_granted", "actor": "Mira", "authentication": "NFC",
            "result": "ACCESS", "direction": "entry"})
    );
    // The same passage, told in the other way.
    let insight = |who: &str, result: &str| {
        json!({"result": result, "metadata": {
            "actor": {"display_name": who}, "authentication": {"display_name": "PIN"},
            "opened_direction": [{"display_name": "entry"}],
            "door": {"id": "door-1", "type": "door"},
        }})
    };
    comes_after(home, mind, "open").await?;
    mind.access("access.logs.insights.add", &insight("Mira", "ACCESS"));
    comes_after(home, mind, "close").await?;
    assert_eq!(changes.so_far(ACCESSED).len(), 1);
    mind.access("access.logs.insights.add", &insight("Somebody", "BLOCKED"));
    until(home, "somebody is not in", || {
        shown(home, ACCESSED)["event_type"] == "access_denied"
    })
    .await?;
    assert_eq!(shown(home, ACCESSED)["authentication"], "PIN");
    assert_eq!(shown(home, LOCK)["changed_by"], "Mira");
    assert_eq!(changes.so_far(ACCESSED).len(), 1);
    house.stop().await
}

#[tokio::test]
async fn somebody_rings_at_the_door() -> TestResult {
    let house = doors().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let mut changes = Changes::of(home);
    let has_rung = |times: usize, changes: &mut Changes| {
        assert_eq!(changes.so_far(BELL).len(), times);
    };
    // An intercom names its own id, and the door only by its name.
    let view = |device: &str, door: &str, call: &str| json!({"device_id": device, "door_name": door, "request_id": call, "reason_code": 0});
    mind.access("access.remote_view", &view("00005e005321", "", "call-1"));
    comes_after(home, mind, "open").await?;
    has_rung(1, &mut changes);
    mind.access(
        "access.hw.door_bell",
        &json!({"door_id": "door-1", "door_name": "Street door", "request_id": "call-1"}),
    );
    mind.access(
        "access.remote_view.change",
        &json!({"reason_code": 105, "remote_call_request_id": "call-1"}),
    );
    comes_after(home, mind, "close").await?;
    assert_eq!(shown(home, BELL)["event_type"], "ring");
    has_rung(0, &mut changes);

    mind.access(
        "access.remote_view",
        &view("unknown", "Street door", "call-2"),
    );
    mind.access("access.remote_view", &view("unknown", "Nowhere", "call-3"));
    comes_after(home, mind, "open").await?;
    has_rung(1, &mut changes);
    house.stop().await
}

#[tokio::test]
async fn a_hub_tells_of_its_doors_and_a_new_door_appears() -> TestResult {
    let house = doors().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let states = json!([{"location_id": "door-1", "lock": "unlocked", "dps": "open"},
        {"location_id": "door-2", "lock": "unlocked", "dps": ""}]);
    let hub = json!({"id": "hub-1", "location_states": states});
    mind.access("access.data.v2.device.update", &hub);
    until_it_is(home, LOCK, "unlocked").await?;
    until_it_is(home, "lock.cellar_door", "unlocked").await?;
    assert_eq!(state(home, "binary_sensor.cellar_door_opening"), None);

    let mut new = things().doors.remove(0);
    new["id"] = json!("door-3");
    new["name"] = json!("Garden door");
    mind.things.lock().doors.push(new);
    mind.door("door-3", &json!({"lock": "locked"}));
    until_it_is(home, "lock.garden_door", "locked").await?;
    house.stop().await
}

#[tokio::test]
async fn what_cannot_be_understood_changes_nothing() -> TestResult {
    let house = doors().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let mut changes = Changes::of(home);
    for text in [
        "Hello",
        "",
        "[]",
        "7",
        "{\"event\":7}",
        "{\"event\":\"access.logs.add\"}",
    ] {
        mind.says(ACCESS, &Message::text(text));
    }
    for (event, data) in [
        (
            "access.data.device.location_update_v2",
            json!({"id": "door-1", "state": 7}),
        ),
        (
            "access.data.device.location_update_v2",
            json!({"id": "door-1", "state": {"lock": "?"}}),
        ),
        (
            "access.data.v2.location.update",
            json!({"id": "f1", "location_type": "floor"}),
        ),
        ("access.logs.insights.add", json!({"metadata": []})),
        ("access.logs.add", log("Mira", "ACCESS")["_source"].clone()),
        ("access.something.new", json!({"id": "door-1"})),
    ] {
        mind.access(event, &data);
    }
    mind.door("door-1", &json!({"dps": "open"}));
    until_it_is(home, OPENING, "on").await?;
    assert_eq!(changes.so_far(LOCK), ["locked"; 0]);
    assert_eq!(changes.so_far(ACCESSED), ["unknown"; 0]);
    house.stop().await
}
