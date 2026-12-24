// SPDX-License-Identifier: Apache-2.0
//! Somebody has taken a thing of the console out of the home, and its id is
//! free for something else.

use crate::house::{House, picture, things};
use crate::support::{Changes, TestResult, shown, state, until, until_it_is, within};
use cave_home_hub::{Attributes, NewEntity};
use cave_home_unifi::home::{PictureError, UnifiConfig};
use serde_json::json;

const LOCK: &str = "lock.street_door";
const BELL: &str = "event.street_door_doorbell";
const CAMERA: &str = "camera.front_door";

fn only_doors(config: &mut UnifiConfig) {
    config.network = None;
    config.protect = false;
}

fn only_cameras(config: &mut UnifiConfig) {
    config.network = None;
    config.access = None;
}

/// Something of another family.
fn other(domain: &str, name: &str) -> NewEntity {
    NewEntity {
        platform: "example".to_owned(),
        unique_id: name.to_owned(),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    }
}

/// The console speaks of its door, and not of the lock that has the id of it
/// now.
#[tokio::test]
async fn what_has_the_id_now_is_left_alone() -> TestResult {
    let house = House::with(things(), only_doors).await?;
    let (home, mind) = (house.home.clone(), house.console.mind.clone());
    until_it_is(&home, LOCK, "locked").await?;
    home.remove_entity(LOCK)?;
    let other = home.add(other("lock", "Street door"), None)?;
    assert_eq!(other.id().as_deref(), Some(LOCK));
    other.report("locked", Attributes::new())?;

    let mut changes = Changes::of(&home);
    mind.door("door-1", &json!({"lock": "unlocked"}));
    let ours = "lock.street_door_2";
    until_it_is(&home, ours, "unlocked").await?;
    within("the stop", house.unifi.stop()).await?;
    assert_eq!(state(&home, ours).as_deref(), Some("unavailable"));
    assert_eq!(state(&home, LOCK).as_deref(), Some("locked"));
    assert_eq!(changes.so_far(LOCK), [""; 0]);
    home.stop().await?;
    house.console.stop().await?;
    Ok(())
}

/// It is there again when the console speaks of it, as it is now. That somebody
/// has rung before is over.
#[tokio::test]
async fn what_comes_back_is_as_the_console_says() -> TestResult {
    let house = House::with(things(), only_doors).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    until_it_is(home, LOCK, "locked").await?;
    let ring = json!({"door_id": "door-1", "request_id": "call-1"});
    mind.access("access.hw.door_bell", &ring);
    until(home, "it has rung", || {
        shown(home, BELL)["event_type"] == "ring"
    })
    .await?;
    home.remove_entity(LOCK)?;
    home.remove_entity(BELL)?;
    mind.door("door-1", &json!({"lock": "locked"}));
    until_it_is(home, LOCK, "locked").await?;
    until_it_is(home, BELL, "unknown").await?;
    house.stop().await
}

/// Whoever asks for a picture gets one of that camera or none.
#[tokio::test]
async fn a_picture_is_of_the_camera_that_has_the_id() -> TestResult {
    let house = House::with(things(), only_cameras).await?;
    let (home, mind) = (&house.home, &house.console.mind);
    until_it_is(home, CAMERA, "recording").await?;
    let pictures = house.unifi.pictures();
    assert_eq!(pictures.take(CAMERA).await?.jpeg, picture());
    home.remove_entity(CAMERA)?;
    let other = home.add(other("camera", "Front door"), None)?;
    assert_eq!(other.id().as_deref(), Some(CAMERA));
    let none = Err(PictureError::NoCamera(CAMERA.to_owned()));
    assert_eq!(pictures.take(CAMERA).await, none);

    let changes = json!({"isRecording": false});
    mind.protect("update", "camera", "cam-door", &changes);
    let ours = "camera.front_door_2";
    until_it_is(home, ours, "idle").await?;
    assert_eq!(pictures.take(ours).await?.jpeg, picture());
    assert_eq!(pictures.take(CAMERA).await, none);
    house.stop().await
}
