// SPDX-License-Identifier: Apache-2.0
//! The doorbell and the cameras, with the name and the password of an account.

use crate::console::{Fault, PROTECT};
use crate::house::{House, config, doorbell, picture, things, yard};
use crate::support::{Changes, TestResult, call, ids, shown, state, until, until_it_is};
use cave_home_unifi::home::{PictureError, Unifi, UnifiConfig};
use serde_json::{Value, json};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

const BELL: &str = "event.front_door_doorbell";
const PERSON: &str = "binary_sensor.front_door_person_detected";
const MOTION: &str = "binary_sensor.front_door_motion";
const CAMERA: &str = "camera.front_door";
const MODE: &str = "select.front_door_recording_mode";
const PRIVACY: &str = "switch.front_door_privacy_mode";

/// Only the cameras.
fn only(config: &mut UnifiConfig) {
    config.network = None;
    config.access = None;
}

async fn cameras() -> Result<House, crate::support::TestError> {
    let house = House::with(things(), only).await?;
    until_it_is(&house.home, CAMERA, "recording").await?;
    until_it_is(&house.home, "camera.yard", "idle").await?;
    Ok(house)
}

#[tokio::test]
async fn every_camera_is_there_with_what_it_can_do() -> TestResult {
    let house = cameras().await?;
    let home = &house.home;
    assert_eq!(
        ids(home),
        [
            "binary_sensor.front_door_animal_detected",
            MOTION,
            PERSON,
            "binary_sensor.front_door_vehicle_detected",
            "binary_sensor.yard_motion",
            CAMERA,
            "camera.yard",
            BELL,
            MODE,
            "select.yard_recording_mode",
            PRIVACY,
        ]
    );
    for (id, unique_id, state, attributes) in [
        (
            CAMERA,
            "00005E005311_0",
            "recording",
            json!({"brand": "Ubiquiti", "model_name": "Example Doorbell", "motion_detection": true}),
        ),
        (
            BELL,
            "00005E005311_doorbell",
            "unknown",
            json!({"device_class": "doorbell", "event_types": ["ring"], "event_type": null}),
        ),
        (
            MOTION,
            "00005E005311_motion",
            "off",
            json!({"device_class": "motion"}),
        ),
        (PERSON, "00005E005311_smart_obj_person", "off", json!({})),
        (
            MODE,
            "00005E005311_recording_mode",
            "always",
            json!({"options": ["adaptive", "always", "never", "schedule", "detections"]}),
        ),
        (PRIVACY, "00005E005311_privacy_mode", "off", json!({})),
        // It could recognise an animal, and is not to.
        (
            "binary_sensor.front_door_animal_detected",
            "00005E005311_smart_obj_animal",
            "unavailable",
            json!({}),
        ),
    ] {
        until_it_is(home, id, state).await?;
        let entity = home.entities().get(id).ok_or(id)?;
        assert_eq!(entity.platform, "unifiprotect");
        assert_eq!(entity.unique_id, unique_id);
        let mut found = shown(home, id);
        if let Some(found) = found.as_object_mut() {
            found.remove("friendly_name");
        }
        assert_eq!(found, attributes, "{id}");
    }
    let device = home
        .entities()
        .get(CAMERA)
        .and_then(|entity| entity.device_id);
    let device = device.and_then(|id| home.devices().get(&id));
    let device = device.ok_or("no device")?;
    assert_eq!(device.name.as_deref(), Some("Front door"));
    assert_eq!(device.sw_version.as_deref(), Some("4.1.2"));
    let mac = ("mac".to_owned(), "00:00:5e:00:53:11".to_owned());
    assert!(device.connections.contains(&mac));
    house.stop().await
}

#[tokio::test]
async fn somebody_rings() -> TestResult {
    let house = cameras().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let mut changes = Changes::of(home);
    let ring = json!({"type": "ring", "camera": "cam-door", "start": 1, "end": null});
    let looks = mind.asked("/proxy/protect/api/bootstrap").len();
    mind.protect("add", "event", "ring-1", &ring);
    until(home, "it has rung", || {
        shown(home, BELL)["event_id"] == "ring-1"
    })
    .await?;
    let first = state(home, BELL).ok_or("no state")?;
    // As Home Assistant writes it: 2026-12-23T10:00:00.123+00:00.
    assert_eq!(
        (first.len(), first.get(23..)),
        (29, Some("+00:00")),
        "{first}"
    );
    assert_eq!(shown(home, BELL)["event_type"], "ring");
    assert_eq!(
        mind.asked("/proxy/protect/api/bootstrap").len(),
        looks,
        "the console has said it by itself"
    );

    // The same ring once more, and its end, are no other ring. The state is
    // the time to the millisecond, so what is another one happens later.
    tokio::time::sleep(Duration::from_millis(20)).await;
    mind.protect("add", "event", "ring-1", &ring);
    mind.protect("update", "event", "ring-1", &json!({"end": 2}));
    tokio::time::sleep(Duration::from_millis(20)).await;
    mind.protect("add", "event", "ring-2", &ring);
    until(home, "it has rung again", || {
        shown(home, BELL)["event_id"] == "ring-2"
    })
    .await?;
    let rings = changes.so_far(BELL);
    assert_eq!((rings.len(), rings.first()), (2, Some(&first)));
    house.stop().await
}

#[tokio::test]
async fn a_person_is_seen_until_nobody_is_there_any_more() -> TestResult {
    let house = cameras().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let car = "binary_sensor.front_door_vehicle_detected";
    let mut changes = Changes::of(home);
    let event = |types: Value| {
        json!({"type": "smartDetectZone", "camera": "cam-door", "start": 1, "end": null,
            "score": 87, "smartDetectTypes": types})
    };
    // It does not know at first what it is.
    mind.protect("add", "event", "e1", &event(json!([])));
    mind.protect(
        "update",
        "event",
        "e1",
        &json!({"smartDetectTypes": ["person"]}),
    );
    until_it_is(home, PERSON, "on").await?;
    assert_eq!(shown(home, PERSON)["event_id"], "e1");
    mind.protect("add", "event", "e2", &event(json!(["person", "vehicle"])));
    mind.protect("update", "event", "e1", &json!({"end": 5}));
    until_it_is(home, car, "on").await?;
    assert_eq!(shown(home, car)["event_score"], 87);
    assert_eq!(state(home, PERSON).as_deref(), Some("on"));
    mind.protect("update", "event", "e2", &json!({"end": 6}));
    until_it_is(home, car, "off").await?;
    until_it_is(home, PERSON, "off").await?;
    assert_eq!(shown(home, PERSON)["event_id"], Value::Null);
    assert_eq!(changes.so_far(PERSON), ["on", "off"]);
    house.stop().await
}

/// It is over before the console tells of it.
#[tokio::test]
async fn something_short_is_seen_all_the_same() -> TestResult {
    let house = cameras().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let mut changes = Changes::of(home);
    let motion = json!({"type": "motion", "camera": "cam-door", "start": 1, "end": 2});
    mind.protect("add", "event", "m1", &motion);
    let ring = json!({"type": "ring", "camera": "cam-door", "start": 3});
    mind.protect("add", "event", "r1", &ring);
    until(home, "it has rung", || {
        shown(home, BELL)["event_id"] == "r1"
    })
    .await?;
    assert_eq!(changes.so_far(MOTION), ["on", "off"]);
    // Nothing is told about it any more, nor about what is unknown.
    mind.protect("update", "event", "m1", &json!({"end": 3}));
    mind.protect("update", "event", "unheard", &json!({"end": 3}));
    let ring = json!({"type": "ring", "camera": "cam-door", "start": 4});
    mind.protect("add", "event", "r2", &ring);
    until(home, "it has rung", || {
        shown(home, BELL)["event_id"] == "r2"
    })
    .await?;
    assert_eq!(changes.so_far(MOTION), ["on"; 0]);
    house.stop().await
}

#[tokio::test]
async fn a_camera_goes_and_comes_back_and_changes() -> TestResult {
    let house = cameras().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let says = |data: &Value| mind.protect("update", "camera", "cam-door", data);
    says(&json!({"isRecording": false}));
    until_it_is(home, CAMERA, "idle").await?;
    says(&json!({"state": "DISCONNECTED"}));
    for id in [CAMERA, BELL, PERSON, MOTION, MODE, PRIVACY] {
        until_it_is(home, id, "unavailable").await?;
    }
    says(&json!({"state": "CONNECTED", "isRecording": true, "name": "Garden gate"}));
    until_it_is(home, CAMERA, "recording").await?;
    until_it_is(home, PERSON, "off").await?;
    assert_eq!(shown(home, CAMERA)["friendly_name"], "Garden gate");
    until(home, "the bell has the new name as well", || {
        shown(home, BELL)["friendly_name"] == "Garden gate Doorbell"
    })
    .await?;
    // It is to recognise nobody any more, and an animal instead.
    says(&json!({"smartDetectSettings": {"objectTypes": ["animal"]}}));
    until_it_is(home, PERSON, "unavailable").await?;
    until_it_is(home, "binary_sensor.front_door_animal_detected", "off").await?;
    says(&json!({"recordingSettings": {"enableMotionDetection": false}}));
    until_it_is(home, MOTION, "unavailable").await?;
    assert_eq!(
        state(home, MODE).as_deref(),
        Some("always"),
        "the rest stays"
    );
    house.stop().await
}

/// Some cameras have a lens that can be taken off. The console says so among
/// what the camera can do.
#[tokio::test]
async fn a_camera_without_a_lens_gives_no_picture() -> TestResult {
    let house = cameras().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let lens = |lens: &str| {
        let data = json!({"featureFlags": {"lensType": lens}});
        mind.protect("update", "camera", "cam-door", &data);
    };
    lens("none");
    until_it_is(home, CAMERA, "unavailable").await?;
    // The rest of it is still there.
    assert_eq!(state(home, MODE).as_deref(), Some("always"));
    lens("wide");
    until_it_is(home, CAMERA, "recording").await?;
    house.stop().await
}

/// Somebody gives a camera away, and the console still knows it for a while.
#[tokio::test]
async fn a_camera_that_the_console_has_let_go_is_not_available() -> TestResult {
    let house = cameras().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let says = |data: &Value| mind.protect("update", "camera", "cam-yard", data);
    until_it_is(home, "binary_sensor.yard_motion", "off").await?;
    says(&json!({"isAdopted": false}));
    for id in [
        "camera.yard",
        "binary_sensor.yard_motion",
        "select.yard_recording_mode",
    ] {
        until_it_is(home, id, "unavailable").await?;
    }
    says(&json!({"isAdopted": true}));
    until_it_is(home, "camera.yard", "idle").await?;
    until_it_is(home, "binary_sensor.yard_motion", "off").await?;
    house.stop().await
}

#[tokio::test]
async fn a_new_camera_appears_and_one_that_was_taken_away_is_gone() -> TestResult {
    let house = cameras().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let mut new = yard();
    new["id"] = json!("cam-new");
    new["mac"] = json!("00005E005313");
    new["name"] = json!("Cellar");
    mind.things.lock().cameras.push(new.clone());
    mind.protect("add", "camera", "cam-new", &new);
    until_it_is(home, "camera.cellar", "idle").await?;
    mind.protect("remove", "camera", "cam-new", &json!({}));
    until(home, "it is gone", || {
        !ids(home).iter().any(|id| id.contains("cellar"))
    })
    .await?;
    // One of another console is none of ours.
    let mut other = yard();
    other["id"] = json!("cam-other");
    other["mac"] = json!("00005E005314");
    other["isAdoptedByOther"] = json!(true);
    other["name"] = json!("Neighbour");
    mind.things.lock().cameras.push(other);
    mind.hang_up(PROTECT);
    mind.is_asked("/proxy/protect/ws/updates", 2).await?;
    mind.protect(
        "update",
        "camera",
        "cam-yard",
        &json!({"isRecording": true}),
    );
    until_it_is(home, "camera.yard", "recording").await?;
    assert_eq!(state(home, "camera.neighbour"), None);
    house.stop().await
}

#[tokio::test]
async fn a_camera_can_go_by_the_settings_for_all_of_them() -> TestResult {
    let mut things = things();
    if let Some(camera) = things.cameras.first_mut() {
        camera["useGlobal"] = json!(true);
    }
    things.nvr["globalCameraSettings"] =
        json!({"recordingSettings": {"mode": "detections", "enableMotionDetection": true}});
    let house = House::with(things, only).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    until_it_is(home, MODE, "detections").await?;
    let refused = call(
        home,
        "select.select_option",
        MODE,
        json!({"option": "always"}),
    )
    .await;
    let refused = refused.err().ok_or("it was done")?.to_string();
    assert!(refused.contains("for all cameras"), "{refused}");
    let never = json!({"globalCameraSettings": {"recordingSettings": {"mode": "never"}}});
    mind.protect("update", "nvr", "nvr-1", &never);
    until_it_is(home, MODE, "never").await?;
    until_it_is(home, PERSON, "unavailable").await?;
    house.stop().await
}

/// So can what it recognises.
#[tokio::test]
async fn what_a_camera_recognises_can_be_set_for_all_of_them() -> TestResult {
    let car = "binary_sensor.front_door_vehicle_detected";
    let mut things = things();
    if let Some(camera) = things.cameras.first_mut() {
        camera["useGlobal"] = json!(true);
    }
    let shared = |kind: &str| json!({"globalCameraSettings": {"smartDetectSettings": {"objectTypes": [kind]}}});
    things.nvr["globalCameraSettings"] = shared("person")["globalCameraSettings"].clone();
    let house = House::with(things, only).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    until_it_is(home, PERSON, "off").await?;
    until_it_is(home, car, "unavailable").await?;
    mind.protect("update", "nvr", "nvr-1", &shared("vehicle"));
    until_it_is(home, car, "off").await?;
    until_it_is(home, PERSON, "unavailable").await?;
    // From now on it goes by its own settings.
    let own = json!({"useGlobal": false});
    mind.protect("update", "camera", "cam-door", &own);
    until_it_is(home, PERSON, "off").await?;
    assert_eq!(state(home, car).as_deref(), Some("off"));
    house.stop().await
}

#[tokio::test]
async fn the_household_says_when_a_camera_records() -> TestResult {
    let house = cameras().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let option = |option: &str| json!({"option": option});
    call(home, "select.select_option", MODE, option("detections")).await?;
    until_it_is(home, MODE, "detections").await?;
    let asked = mind
        .is_asked("/proxy/protect/api/cameras/cam-door", 1)
        .await?;
    assert_eq!(asked.method, "PATCH");
    assert_eq!(
        asked.body,
        json!({"recordingSettings": {"mode": "detections"}})
    );
    let wrong = call(home, "select.select_option", MODE, option("sometimes")).await;
    assert!(wrong.is_err());
    assert_eq!(mind.asked("/proxy/protect/api/cameras/cam-door").len(), 1);

    // The home shows what the console says, not what somebody wants.
    *mind.obeys.lock() = false;
    let mut changes = Changes::of(home);
    call(home, "select.select_option", MODE, option("always")).await?;
    mind.protect(
        "update",
        "camera",
        "cam-door",
        &json!({"isRecording": false}),
    );
    until_it_is(home, CAMERA, "idle").await?;
    assert_eq!(changes.so_far(MODE), ["always"; 0]);
    house.stop().await
}

/// The whole picture is covered, there is no sound and no recording, and
/// afterwards everything is as it was.
#[tokio::test]
async fn privacy_covers_a_camera_and_leaves_it_as_it_was() -> TestResult {
    let mut things = things();
    let window = json!({"id": 3, "name": "Neighbour's window", "color": "#000000",
        "points": [[0, 0], [0.1, 0], [0.1, 0.1]]});
    if let Some(camera) = things.cameras.first_mut() {
        camera["privacyZones"] = json!([window]);
        camera["recordingSettings"]["mode"] = json!("detections");
    }
    let house = House::with(things, only).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    until_it_is(home, PRIVACY, "off").await?;
    call(home, "switch.turn_on", PRIVACY, json!({})).await?;
    until_it_is(home, PRIVACY, "on").await?;
    until_it_is(home, MODE, "never").await?;
    until_it_is(home, PERSON, "unavailable").await?;
    let camera = |name: &str| {
        let things = mind.things.lock();
        things.cameras.first().map(|camera| camera[name].clone())
    };
    let zones = camera("privacyZones").ok_or("no camera")?;
    assert_eq!(zones[0], window);
    assert_eq!(zones[1]["id"], 4);
    assert_eq!(zones[1]["points"], json!([[0, 0], [1, 0], [1, 1], [0, 1]]));
    assert_eq!(camera("micVolume"), Some(json!(0)));
    let shown = shown(home, PRIVACY);
    assert_eq!(
        (&shown["prev_mic_level"], &shown["prev_record_mode"]),
        (&json!(80), &json!("detections"))
    );
    // Turning it on once more does not forget how it was.
    call(home, "switch.turn_on", PRIVACY, json!({})).await?;
    call(home, "switch.turn_off", PRIVACY, json!({})).await?;
    until_it_is(home, PRIVACY, "off").await?;
    until_it_is(home, MODE, "detections").await?;
    assert_eq!(camera("privacyZones"), Some(json!([window])));
    assert_eq!(camera("micVolume"), Some(json!(80)));
    house.stop().await
}

/// It goes by the settings for all cameras again, and not by those of its own
/// that nobody has used for long.
#[tokio::test]
async fn after_its_privacy_a_camera_goes_by_the_settings_for_all_again() -> TestResult {
    let mut things = things();
    if let Some(camera) = things.cameras.first_mut() {
        camera["useGlobal"] = json!(true);
        camera["recordingSettings"]["mode"] = json!("never");
    }
    things.nvr["globalCameraSettings"] =
        json!({"recordingSettings": {"mode": "always", "enableMotionDetection": true}});
    let house = House::with(things, only).await?;
    let home = &house.home;
    until_it_is(home, MODE, "always").await?;
    call(home, "switch.turn_on", PRIVACY, json!({})).await?;
    until_it_is(home, PRIVACY, "on").await?;
    until_it_is(home, MODE, "never").await?;
    call(home, "switch.turn_off", PRIVACY, json!({})).await?;
    until_it_is(home, PRIVACY, "off").await?;
    until_it_is(home, MODE, "always").await?;
    let camera = house.console.mind.things.lock().cameras.first().cloned();
    let camera = camera.ok_or("no camera")?;
    assert_eq!(camera["useGlobal"], true);
    assert_eq!(camera["recordingSettings"]["mode"], "never");
    house.stop().await
}

/// While the home looks at all cameras once more, the console says what has
/// changed. The answer is older than that.
#[tokio::test]
async fn an_old_answer_does_not_undo_what_was_said_after_it() -> TestResult {
    let mut things = things();
    let mut shared = yard();
    shared["id"] = json!("cam-gate");
    shared["mac"] = json!("00005E005315");
    shared["name"] = json!("Gate");
    shared["useGlobal"] = json!(true);
    things.cameras.push(shared);
    things.nvr["globalCameraSettings"] = json!({"recordingSettings": {"mode": "detections"}});
    let house = House::with(things, only).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let gates = "select.gate_recording_mode";
    until_it_is(home, CAMERA, "recording").await?;
    until_it_is(home, "camera.yard", "idle").await?;
    until_it_is(home, gates, "detections").await?;

    let mut new = yard();
    new["id"] = json!("cam-new");
    new["mac"] = json!("00005E005313");
    new["name"] = json!("Cellar");
    mind.things.lock().cameras.push(new);
    let everything = "/proxy/protect/api/bootstrap";
    let looks = mind.asked(everything).len();
    mind.fails(everything, Some(Fault::Late));
    let something = json!({"isRecording": false});
    mind.protect("update", "camera", "cam-new", &something);
    mind.is_asked(everything, looks + 1).await?;
    mind.protect("update", "camera", "cam-door", &something);
    mind.protect("remove", "camera", "cam-yard", &json!({}));
    let never = json!({"globalCameraSettings": {"recordingSettings": {"mode": "never"}}});
    mind.protect("update", "nvr", "nvr-1", &never);
    until_it_is(home, CAMERA, "idle").await?;
    until_it_is(home, gates, "never").await?;
    assert_eq!(state(home, "camera.yard"), None);

    let mut changes = Changes::of(home);
    mind.fails(everything, None);
    until_it_is(home, "camera.cellar", "idle").await?;
    assert_eq!(state(home, CAMERA).as_deref(), Some("idle"));
    assert_eq!(state(home, gates).as_deref(), Some("never"));
    assert_eq!(state(home, "camera.yard"), None);
    for id in [CAMERA, gates, "camera.yard"] {
        assert_eq!(changes.so_far(id), [""; 0], "{id}");
    }
    house.stop().await
}

/// Somebody deletes what the console has recorded while it still goes on.
#[tokio::test]
async fn an_event_that_is_taken_away_is_over() -> TestResult {
    let house = cameras().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let motion = json!({"type": "motion", "camera": "cam-door", "start": 1, "end": null});
    mind.protect("add", "event", "m1", &motion);
    until_it_is(home, MOTION, "on").await?;
    mind.protect("remove", "event", "m1", &json!({}));
    until_it_is(home, MOTION, "off").await?;
    house.stop().await
}

/// Somebody goes while the home does not listen. Nobody says so afterwards.
#[tokio::test]
async fn what_has_ended_in_a_gap_is_over() -> TestResult {
    let house = cameras().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let person = json!({"type": "smartDetectZone", "camera": "cam-door", "start": 1,
        "smartDetectTypes": ["person"]});
    mind.protect("add", "event", "e1", &person);
    let sees = "binary_sensor.front_door_person_detected";
    until_it_is(home, sees, "on").await?;
    mind.hang_up(PROTECT);
    until_it_is(home, sees, "off").await?;
    house.stop().await
}

/// The hub starts anew while the camera is covered. How it was before is known.
#[tokio::test]
async fn privacy_is_remembered_over_a_restart_of_the_hub() -> TestResult {
    let house = cameras().await?;
    call(&house.home, "switch.turn_on", PRIVACY, json!({})).await?;
    until_it_is(&house.home, PRIVACY, "on").await?;
    house.unifi.stop().await;
    house.home.stop().await?;
    let home = house.scratch.home()?;
    let mut settings = config(&house.scratch, &house.console);
    only(&mut settings);
    let unifi = Unifi::start(settings, &home)?;
    until_it_is(&home, PRIVACY, "on").await?;
    call(&home, "switch.turn_off", PRIVACY, json!({})).await?;
    until_it_is(&home, PRIVACY, "off").await?;
    let camera = house.console.mind.things.lock().cameras.first().cloned();
    let camera = camera.ok_or("no camera")?;
    assert_eq!(camera["micVolume"], 80);
    assert_eq!(camera["recordingSettings"]["mode"], "always");
    unifi.stop().await;
    home.stop().await?;
    house.console.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_picture_of_the_moment() -> TestResult {
    let house = cameras().await?;
    let pictures = house.unifi.pictures();
    let taken = pictures.take(CAMERA).await?;
    assert_eq!(taken.jpeg, picture());
    let asked = house
        .console
        .mind
        .is_asked("/proxy/protect/api/cameras/cam-door/snapshot", 1)
        .await?;
    assert!(asked.path.ends_with("?force=true"), "{}", asked.path);
    assert_eq!(
        pictures.take(BELL).await,
        Err(PictureError::NoCamera(BELL.to_owned()))
    );
    house.console.mind.things.lock().picture = b"{\"error\":\"asleep\"}".to_vec();
    assert_eq!(pictures.take(CAMERA).await, Err(PictureError::NoPicture));
    house.stop().await?;
    assert_eq!(pictures.take(CAMERA).await, Err(PictureError::NoAnswer));
    Ok(())
}

#[tokio::test]
async fn what_cannot_be_understood_changes_nothing() -> TestResult {
    let house = cameras().await?;
    let (home, mind) = (&house.home, &house.console.mind);
    let mut changes = Changes::of(home);
    for bytes in [
        vec![],
        vec![1; 7],
        vec![1, 1, 0, 0, 255, 255, 255, 255],
        vec![0; 64],
    ] {
        mind.says(PROTECT, &Message::binary(bytes));
    }
    mind.says(PROTECT, &Message::text("{\"type\":\"add\",\"item\":7}"));
    for (action, model, data) in [
        ("update", "camera", json!([1, 2])),
        ("update", "liveview", json!({"name": "x"})),
        ("add", "event", json!({"type": "ring"})),
        ("add", "event", json!({"type": "ring", "camera": 7})),
        (
            "add",
            "event",
            json!({"type": "somethingNew", "camera": "cam-door"}),
        ),
        ("update", "event", Value::Null),
    ] {
        mind.protect(action, model, "cam-door", &data);
    }
    // A camera that says nonsense is described anew.
    let mut whole = doorbell();
    whole["isRecording"] = json!(false);
    mind.protect(
        "update",
        "camera",
        "cam-yard",
        &json!({"isRecording": true}),
    );
    until_it_is(home, "camera.yard", "recording").await?;
    assert_eq!(changes.so_far(BELL), ["unknown"; 0]);
    assert_eq!(state(home, CAMERA).as_deref(), Some("recording"));
    house.stop().await
}
