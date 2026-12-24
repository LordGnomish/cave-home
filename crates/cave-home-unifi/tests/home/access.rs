// SPDX-License-Identifier: Apache-2.0
//! The doors.

use crate::console::{ACCESS, Fault, Mind};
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

/// Somebody goes to bed and has the home lock all doors. They are locked, so
/// that is as it was wanted.
#[tokio::test]
async fn to_lock_what_is_locked_is_no_mistake() -> TestResult {
    let house = doors().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    for whom in ["all", LOCK] {
        call(home, "lock.lock", whom, json!({})).await?;
    }
    assert_eq!(mind.asked("/api/v1/developer/doors/"), []);
    // One that is open cannot be locked from afar, and nobody is to think so.
    mind.door("door-1", &json!({"lock": "unlocked"}));
    until_it_is(home, LOCK, "unlocked").await?;
    let refused = call(home, "lock.lock", LOCK, json!({})).await;
    let refused = refused.err().ok_or("it was locked")?.to_string();
    assert!(refused.contains("locks by itself"), "{refused}");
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
    let refused = call(home, "lock.unlock", LOCK, json!({})).await;
    let refused = refused.err().ok_or("it was opened")?.to_string();
    assert!(refused.contains("cannot do that"), "{refused}");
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

/// The same in the other kind of message.
fn insight(who: &str, result: &str) -> Value {
    json!({"result": result, "metadata": {
        "actor": {"display_name": who}, "authentication": {"display_name": "PIN"},
        "opened_direction": [{"display_name": "entry"}],
        "door": {"id": "door-1", "type": "door"},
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

/// Jonas comes right behind Mira, and the second message about her comes after
/// the first one about him. The console says when each of them came.
#[tokio::test]
async fn a_passage_is_told_once_also_when_two_come_one_after_the_other() -> TestResult {
    let house = doors().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let mut changes = Changes::of(home);
    let (miras, jonass) = (1_701_087_091_000_u64, 1_701_087_092_000_u64);
    let first = |who: &str, time: u64| {
        let mut message = insight(who, "ACCESS");
        message["published"] = json!(time);
        mind.access("access.logs.insights.add", &message);
    };
    let second = |who: &str, time: u64| {
        let mut message = log(who, "ACCESS");
        message["_source"]["event"]["published"] = json!(time);
        mind.access("access.logs.add", &message);
    };
    first("Mira", miras);
    comes_after(home, mind, "open").await?;
    first("Jonas", jonass);
    comes_after(home, mind, "close").await?;
    second("Mira", miras);
    comes_after(home, mind, "open").await?;
    second("Jonas", jonass);
    comes_after(home, mind, "close").await?;
    assert_eq!(changes.so_far(ACCESSED).len(), 2);
    assert_eq!(shown(home, LOCK)["changed_by"], "Jonas");
    // He goes back for his bag. That is another passage.
    second("Jonas", jonass + 1500);
    comes_after(home, mind, "open").await?;
    assert_eq!(changes.so_far(ACCESSED).len(), 1);
    house.stop().await
}

async fn is_in(home: &Home, who: &str) -> TestResult {
    until(home, who, || shown(home, LOCK)["changed_by"] == who).await
}

/// A hub that has only one door gives its own address for that door.
#[tokio::test]
async fn a_hub_that_calls_itself_the_door_is_at_its_door() -> TestResult {
    let house = doors().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let hub = "00005e005321";
    let mut message = insight("Mira", "ACCESS");
    message["metadata"]["door"]["id"] = json!(hub);
    mind.access_of(hub, "access.logs.insights.add", &message);
    is_in(home, "Mira").await?;
    let mut message = log("Jonas", "ACCESS");
    message["_source"]["target"] = json!([
        {"type": "device_config", "id": "door_entry_method", "display_name": "entry"},
        {"type": "door", "id": hub, "display_name": "Street door"},
    ]);
    mind.access_of(hub, "access.logs.add", &message);
    is_in(home, "Jonas").await?;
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

/// While the home looks at all doors once more, the console says what has
/// changed. The answer is older than that.
#[tokio::test]
async fn an_old_answer_does_not_undo_what_was_said_after_it() -> TestResult {
    let house = doors().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    until_it_is(home, OPENING, "off").await?;
    let mut new = things().doors.remove(0);
    new["id"] = json!("door-3");
    new["name"] = json!("Garden door");
    mind.things.lock().doors.push(new);
    let list = "/api/v1/developer/doors";
    let looks = mind.asked(list).len();
    mind.fails(list, Some(Fault::Late));
    let says = |id: &str, state: Value| {
        let event = "access.data.device.location_update_v2";
        mind.access(event, &json!({"id": id, "state": state}));
    };
    says("door-3", json!({"lock": "locked"}));
    mind.is_asked(list, looks + 1).await?;
    says("door-1", json!({"lock": "unlocked", "dps": "open"}));
    let states = json!([{"location_id": "door-2", "lock": "unlocked"}]);
    let hub = json!({"id": "hub-1", "location_states": states});
    mind.access("access.data.v2.device.update", &hub);
    until_it_is(home, LOCK, "unlocked").await?;
    until_it_is(home, OPENING, "on").await?;
    until_it_is(home, "lock.cellar_door", "unlocked").await?;

    let mut changes = Changes::of(home);
    mind.fails(list, None);
    until_it_is(home, "lock.garden_door", "locked").await?;
    assert_eq!(state(home, LOCK).as_deref(), Some("unlocked"));
    assert_eq!(state(home, OPENING).as_deref(), Some("on"));
    for id in [LOCK, OPENING, "lock.cellar_door"] {
        assert_eq!(changes.so_far(id), [""; 0], "{id}");
    }
    house.stop().await
}

/// What was said before the look is older than the answer.
#[tokio::test]
async fn what_was_said_before_does_not_undo_a_new_answer() -> TestResult {
    let house = doors().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let state = json!({"lock": "unlocked"});
    let event = "access.data.device.location_update_v2";
    mind.access(event, &json!({"id": "door-1", "state": state}));
    until_it_is(home, LOCK, "unlocked").await?;
    // In the list it is locked, and that is not said.
    mind.door("door-9", &json!({"lock": "locked"}));
    until_it_is(home, LOCK, "locked").await?;
    house.stop().await
}

/// More than the home wants to keep while it waits for the answer. It asks
/// again instead.
#[tokio::test]
async fn an_answer_that_is_too_old_is_asked_for_again() -> TestResult {
    let house = doors().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let list = "/api/v1/developer/doors";
    let looks = mind.asked(list).len();
    mind.fails(list, Some(Fault::Late));
    mind.door("door-9", &json!({"lock": "locked"}));
    mind.is_asked(list, looks + 1).await?;
    for _ in 0..2 {
        mind.says(ACCESS, &Message::text(" ".repeat(3 * 1024 * 1024)));
    }
    mind.access(
        "access.data.device.location_update_v2",
        &json!({"id": "door-1", "state": {"lock": "unlocked"}}),
    );
    until_it_is(home, LOCK, "unlocked").await?;
    let mut changes = Changes::of(home);
    mind.fails(list, None);
    if let Some(door) = mind.things.lock().doors.first_mut() {
        door["door_lock_relay_status"] = json!("unlock");
        door["door_position_status"] = json!("open");
    }
    until_it_is(home, OPENING, "on").await?;
    assert_eq!(mind.asked(list).len(), looks + 2);
    assert_eq!(changes.so_far(LOCK), [""; 0]);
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
