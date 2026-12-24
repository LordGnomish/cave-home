// SPDX-License-Identifier: Apache-2.0
//! A house with more than one bridge.

use super::bridge::TestBridge;
use super::house::{House, bridge_itself, connect, group, house, lamp, quick};
use super::support::{Scratch, TestError, TestResult, within};
use crate::home::pairing::FILE_NAME;
use crate::home::{HueStatus, PairedBridge, StoredError};
use cave_home_hub::{Home, HomeConfig};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::time::Duration;

const FIRST: &str = "00005e005301";
const SECOND: &str = "00005e005304";

/// A bridge with one lamp, called Desk, in `room`, whose button is pressed.
async fn second(room: &str) -> Result<TestBridge, TestError> {
    let mut known = vec![bridge_itself()];
    known.extend(lamp(11, "Desk"));
    known.extend(group("room", "r11", room, &["d11"]));
    known.push(json!({
        "id": "sc11", "type": "scene", "metadata": {"name": "Work"}, "speed": 0.5,
        "group": {"rid": "r11", "rtype": "room"}, "actions": [],
    }));
    let bridge = TestBridge::start(known).await?;
    bridge.behave(|manners| {
        manners.pressed = true;
        manners.config = Some(json!({"bridgeid": "00005EFFFE005304"}).to_string());
    });
    Ok(bridge)
}

async fn pair(folder: &Scratch, bridge: &TestBridge) -> Result<PairedBridge, TestError> {
    Ok(within(PairedBridge::pair(folder.path(), &bridge.host())).await??)
}

/// The ids of the bridges that are kept in `folder`, by the name of the file.
fn kept(folder: &Scratch) -> Result<BTreeMap<String, String>, TestError> {
    let mut kept = BTreeMap::new();
    for entry in fs::read_dir(folder.path())? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("hue-") && name.contains(".json") {
            let content: Value =
                serde_json::from_slice(&fs::read(entry.path())?).unwrap_or_default();
            let id = content["bridge_id"].as_str().unwrap_or_default();
            kept.insert(name, id.to_owned());
        }
    }
    Ok(kept)
}

fn files(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    let pairs = pairs.iter();
    pairs
        .map(|(name, id)| ((*name).to_owned(), (*id).to_owned()))
        .collect()
}

/// The home network has given all of them another address, and the home keeps
/// both at the same moment.
#[tokio::test]
async fn two_bridges_that_move_at_once_are_both_kept() -> TestResult {
    let folder = Scratch::new()?;
    let first = TestBridge::start(vec![bridge_itself()]).await?;
    first.behave(|manners| manners.pressed = true);
    let other = second("Study").await?;
    let mut one = pair(&folder, &first).await?;
    let mut two = pair(&folder, &other).await?;
    for number in 0..100 {
        one = one.at(format!("192.0.2.1:{}", 1000 + number));
        two = two.at(format!("192.0.2.2:{}", 1000 + number));
        let (one_kept, two_kept) = tokio::join!(
            one.keep_address(folder.path()),
            two.keep_address(folder.path())
        );
        one_kept?;
        two_kept?;
        let all: Result<Vec<_>, _> = PairedBridge::all(folder.path()).into_iter().collect();
        assert_eq!(all?, [one.clone(), two.clone()], "{number}");
    }
    // Nothing is left of the writing.
    assert_eq!(fs::read_dir(folder.path())?.count(), 2);
    Ok(())
}

/// The data folder was copied without its file, say.
#[tokio::test]
async fn a_bridge_that_nobody_has_forgotten_keeps_its_lamps() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    house
        .home
        .entities()
        .rename("light.lamp_1", Some("Reading"))?;
    let path = house.folder.path().join(FILE_NAME);
    let content = fs::read(&path)?;
    fs::remove_file(&path)?;
    house.is("light.lamp_1", "unavailable").await?;
    tokio::time::sleep(quick().look_again * 4).await;
    assert_eq!(house.state("light.lamp_1")?.name(), "Reading");
    within(house.devices.stop()).await?;
    let nobody = connect(&house.folder, &house.home, quick());
    assert!(nobody.is_err());

    fs::write(&path, &content)?;
    house.devices = connect(&house.folder, &house.home, quick())?;
    house.is("light.lamp_1", "off").await?;
    assert_eq!(house.state("light.lamp_1")?.name(), "Reading");

    // A person says that it is gone, by what is printed on it.
    within(house.devices.stop()).await?;
    fs::remove_file(&path)?;
    PairedBridge::forget_lost(house.folder.path(), "005301")?;
    house.devices = connect(&house.folder, &house.home, quick())?;
    house
        .until("no lamp is left", || house.state("light.lamp_1").is_err())
        .await?;
    house
        .until("that is done", || {
            !house
                .folder
                .path()
                .join("hue-bridge-005301.forgotten")
                .exists()
        })
        .await?;
    house.stop().await
}

/// How it is with each bridge.
fn states(house: &House) -> Vec<(String, HueStatus)> {
    let bridges = house.devices.bridges().into_iter();
    bridges
        .map(|bridge| (bridge.bridge_id, bridge.status))
        .collect()
}

#[tokio::test]
async fn each_bridge_has_a_file_and_the_first_one_stays_as_it_is() -> TestResult {
    let folder = Scratch::new()?;
    let first = TestBridge::start(vec![bridge_itself()]).await?;
    first.behave(|manners| manners.pressed = true);
    let other = second("Study").await?;
    let one = pair(&folder, &first).await?;
    let before = fs::read(folder.path().join(FILE_NAME))?;
    let two = pair(&folder, &other).await?;
    assert_eq!(fs::read(folder.path().join(FILE_NAME))?, before);
    let second_file = format!("hue-bridge-{SECOND}.json");
    let both = files(&[(FILE_NAME, FIRST), (&second_file, SECOND)]);
    assert_eq!(kept(&folder)?, both);
    let all: Result<Vec<_>, StoredError> = PairedBridge::all(folder.path()).into_iter().collect();
    assert_eq!(all?, [one, two.clone()]);

    // Whoever is paired again has a new key in the file that was there.
    for bridge in [&first, &other] {
        bridge.behave(|manners| manners.key = Some("another-key-of-the-test".to_owned()));
        pair(&folder, bridge).await?;
    }
    assert_eq!(kept(&folder)?, both);
    let two_again = PairedBridge::all(folder.path()).pop().ok_or("none")??;
    assert_ne!(two_again, two);

    // Somebody has copied its file. It is one bridge.
    let copy = folder.path().join("hue-bridge-copy.json");
    fs::copy(folder.path().join(&second_file), copy)?;
    assert_eq!(PairedBridge::all(folder.path()).len(), 2);
    two.forget(folder.path())?;
    assert_eq!(kept(&folder)?, files(&[(FILE_NAME, FIRST)]));
    // It is not there any more, and nothing else happens.
    two.forget(folder.path())?;
    assert_eq!(kept(&folder)?, files(&[(FILE_NAME, FIRST)]));

    // Whoever is paired again is not forgotten any more.
    let marker = folder.path().join(format!("hue-bridge-{SECOND}.forgotten"));
    assert!(marker.exists());
    // The file of the first one is free again.
    PairedBridge::load(folder.path())?.forget(folder.path())?;
    assert!(PairedBridge::all(folder.path()).is_empty());
    pair(&folder, &other).await?;
    assert_eq!(kept(&folder)?, files(&[(FILE_NAME, SECOND)]));
    assert!(!marker.exists());
    Ok(())
}

#[tokio::test]
async fn a_file_that_cannot_be_used_is_not_written_over() -> TestResult {
    let folder = Scratch::new()?;
    let other = second("Study").await?;
    let path = folder.path().join(FILE_NAME);
    // From a version to come: it is left to that.
    let newer = json!({"version": 2, "bridges": []}).to_string();
    fs::write(&path, &newer)?;
    pair(&folder, &other).await?;
    let second_file = format!("hue-bridge-{SECOND}.json");
    assert_eq!(fs::read_to_string(&path)?, newer);
    assert_eq!(kept(&folder)?[&second_file], SECOND);

    // A damaged one makes room, and is still there for whoever can mend it.
    fs::remove_file(folder.path().join(&second_file))?;
    fs::write(&path, "{ \"version\": 1")?;
    pair(&folder, &other).await?;
    let aside = folder.path().join("hue-bridge.json.damaged");
    assert_eq!(fs::read_to_string(aside)?, "{ \"version\": 1");
    assert_eq!(kept(&folder)?[FILE_NAME], SECOND);
    assert_eq!(PairedBridge::all(folder.path()).len(), 1);
    Ok(())
}

#[tokio::test]
async fn two_bridges_are_in_one_home() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    assert_eq!(states(&house), [(FIRST.to_owned(), HueStatus::Connected)]);
    // Somebody pairs another one while the home runs. It has a room that the
    // first one has as well.
    let mut other = second("Kitchen").await?;
    pair(&house.folder, &other).await?;
    house.is("light.desk", "off").await?;
    assert_eq!(house.room("light.desk").as_deref(), Some("Kitchen"));
    house.is("light.lamp_1", "off").await?;
    let both = [
        (FIRST.to_owned(), HueStatus::Connected),
        (SECOND.to_owned(), HueStatus::Connected),
    ];
    house
        .until("both are connected", || states(&house) == both)
        .await?;

    // Each lamp is asked by its own bridge, and so is a scene.
    let all = json!({"entity_id": ["light.desk", "light.lamp_1"]});
    house.light("turn_on", all).await?;
    house.is("light.desk", "on").await?;
    house.is("light.lamp_1", "on").await?;
    let services = house.home.services().clone();
    let work = json!({"entity_id": "scene.kitchen_work"});
    within(services.call("hue", "activate_scene", Some(work), None, false)).await??;
    let paths = |bridge: &TestBridge| -> Vec<String> {
        let commands = bridge.commands().into_iter();
        commands.map(|command| command.path).collect()
    };
    assert_eq!(paths(&house.bridge), ["/clip/v2/resource/light/l1"]);
    let of_the_other = [
        "/clip/v2/resource/light/l11",
        "/clip/v2/resource/scene/sc11",
    ];
    assert_eq!(paths(&other), of_the_other);

    // A new name for the room of one is none for that of the other.
    other.happens(
        "update",
        &json!([{"id": "r11", "type": "room", "metadata": {"name": "Study"}}]),
    )?;
    house
        .until("the desk is in the study", || {
            house.room("light.desk").as_deref() == Some("Study")
        })
        .await?;
    assert_eq!(house.room("light.lamp_1").as_deref(), Some("Kitchen"));

    // One of them is away, and the other one goes on.
    other.goes_away().await;
    house.is("light.desk", "unavailable").await?;
    house
        .light("turn_off", json!({"entity_id": "light.lamp_1"}))
        .await?;
    house.is("light.lamp_1", "off").await?;
    house.home.entities().rename("light.desk", Some("Work"))?;

    // It is still away after the next start. Nobody takes its lamps for gone.
    within(house.devices.stop()).await?;
    within(house.home.stop()).await??;
    let data_dir = house.folder.path().to_owned();
    house.home = Home::start(HomeConfig { data_dir })?;
    house.devices = connect(&house.folder, &house.home, quick())?;
    house.is("light.lamp_1", "off").await?;
    tokio::time::sleep(quick().look_again * 4).await;
    assert!(house.home.states().is_state("light.desk", "unavailable"));
    other.comes_back().await?;
    house.is("light.desk", "on").await?;
    assert_eq!(house.state("light.desk")?.name(), "Work");
    house.stop().await
}

#[tokio::test]
async fn a_bridge_that_is_forgotten_goes_with_its_lamps() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    let mut other = second("Study").await?;
    let paired = pair(&house.folder, &other).await?;
    house.is("light.desk", "off").await?;
    let first = PairedBridge::load(house.folder.path())?;
    // Also while the other one is away, whose lamps stay.
    other.goes_away().await;
    house.is("light.desk", "unavailable").await?;
    first.forget(house.folder.path())?;
    house
        .until("the lamp is gone", || house.state("light.lamp_1").is_err())
        .await?;
    other.comes_back().await?;
    house.is("light.desk", "off").await?;
    assert_eq!(states(&house), [(SECOND.to_owned(), HueStatus::Connected)]);
    house
        .light("turn_on", json!({"entity_id": "light.desk"}))
        .await?;
    house.is("light.desk", "on").await?;

    // It is forgotten while the home does not run: the next start sees to it.
    within(house.devices.stop()).await?;
    paired.forget(house.folder.path())?;
    house.devices = connect(&house.folder, &house.home, quick())?;
    house
        .until("no lamp is left", || {
            house.home.states().all(Some("light")).is_empty()
        })
        .await?;
    assert_eq!(states(&house), []);
    within(house.devices.stop()).await?;
    let nobody = connect(&house.folder, &house.home, quick());
    assert!(nobody.is_err());
    within(house.home.stop()).await??;
    Ok(())
}

#[tokio::test]
async fn a_bridge_that_is_paired_again_is_there_at_once() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    house.bridge.behave(|manners| {
        manners.key = Some("another-key-of-the-test".to_owned());
        manners.pressed = true;
    });
    house.bridge.comes_back().await?;
    house
        .until("the home knows", || house.status() == HueStatus::PairAgain)
        .await?;
    let other = second("Study").await?;
    pair(&house.folder, &other).await?;
    house.is("light.desk", "off").await?;
    pair(&house.folder, &house.bridge).await?;
    house.is("light.lamp_1", "off").await?;
    let both = [
        (FIRST.to_owned(), HueStatus::Connected),
        (SECOND.to_owned(), HueStatus::Connected),
    ];
    house
        .until("both are connected, in their order", || {
            states(&house) == both
        })
        .await?;
    house.stop().await
}

/// Nobody knows which lamps the bridge in it has.
#[tokio::test]
async fn nothing_is_removed_while_a_file_cannot_be_read() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    let other = second("Study").await?;
    pair(&house.folder, &other).await?;
    house.is("light.desk", "off").await?;
    let path = house
        .folder
        .path()
        .join(format!("hue-bridge-{SECOND}.json"));
    let good = fs::read(&path)?;
    // The home that runs has read it before, and goes on.
    fs::write(&path, "{")?;
    tokio::time::sleep(quick().look_again * 4).await;
    house
        .light("turn_on", json!({"entity_id": "light.desk"}))
        .await?;
    house.is("light.desk", "on").await?;

    // The next start does not know the bridge.
    within(house.devices.stop()).await?;
    house.devices = connect(&house.folder, &house.home, quick())?;
    house.is("light.lamp_1", "off").await?;
    tokio::time::sleep(quick().look_again * 4).await;
    assert!(house.home.states().is_state("light.desk", "unavailable"));
    fs::write(&path, good)?;
    house.is("light.desk", "on").await?;
    house.stop().await
}

#[tokio::test]
async fn a_bridge_says_whether_it_still_knows_the_home() -> TestResult {
    let folder = Scratch::new()?;
    let mut bridge = second("Study").await?;
    let paired = pair(&folder, &bridge).await?;
    assert_eq!(
        within(paired.is_known_at(&bridge.host())).await?,
        Some(true)
    );
    bridge.behave(|manners| manners.forgotten = true);
    assert_eq!(
        within(paired.is_known_at(&bridge.host())).await?,
        Some(false)
    );
    bridge.behave(|manners| manners.forgotten = false);
    // Without an answer nobody can say.
    bridge.goes_away().await;
    assert_eq!(within(paired.is_known_at(&bridge.host())).await?, None);
    bridge.is_replaced().await?;
    let limit = Duration::from_secs(30);
    let known = tokio::time::timeout(limit, paired.is_known_at(&bridge.host())).await?;
    assert_eq!(known, Some(false));
    Ok(())
}

/// Of two bridges, one has lost its file while the home did not run.
#[tokio::test]
async fn the_lamps_of_a_bridge_that_is_missing_stay_until_somebody_says_so() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    let other = second("Study").await?;
    pair(&house.folder, &other).await?;
    house.is("light.desk", "off").await?;
    within(house.devices.stop()).await?;
    fs::remove_file(
        house
            .folder
            .path()
            .join(format!("hue-bridge-{SECOND}.json")),
    )?;
    assert_eq!(PairedBridge::lost(house.folder.path()), [SECOND]);
    house.devices = connect(&house.folder, &house.home, quick())?;
    house.is("light.lamp_1", "off").await?;
    tokio::time::sleep(quick().look_again * 4).await;
    assert!(house.home.states().is_state("light.desk", "unavailable"));

    PairedBridge::forget_lost(house.folder.path(), SECOND)?;
    house
        .until("the lamp is gone", || house.state("light.desk").is_err())
        .await?;
    house.is("light.lamp_1", "off").await?;
    house
        .until("nobody misses it any more", || {
            PairedBridge::lost(house.folder.path()).is_empty()
        })
        .await?;
    house.stop().await
}

/// An earlier version has paired the bridge again after it was forgotten.
#[tokio::test]
async fn a_mark_beside_a_file_is_outdated() -> TestResult {
    let mut house = House::start(house(1, &["Kitchen"])).await?;
    PairedBridge::forget_lost(house.folder.path(), FIRST)?;
    let mark = house
        .folder
        .path()
        .join(format!("hue-bridge-{FIRST}.forgotten"));
    house.until("the mark is gone", || !mark.exists()).await?;
    house.is("light.lamp_1", "off").await?;
    // So it is a file that is missing, and nobody has said a word.
    fs::remove_file(house.folder.path().join(FILE_NAME))?;
    house.is("light.lamp_1", "unavailable").await?;
    tokio::time::sleep(quick().look_again * 4).await;
    assert!(house.state("light.lamp_1").is_ok());
    house.devices.stop().await;
    within(house.home.stop()).await??;
    house.bridge.goes_away().await;
    Ok(())
}
