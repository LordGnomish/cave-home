// SPDX-License-Identifier: Apache-2.0
//! Groups over time: what rules hear, what stays after a restart, and messages.

use crate::support::{Lived, TestResult, read};
use cave_home_automation::service::service_handler;
use cave_home_groups::Config;
use cave_home_hub::{HassError, SupportsResponse};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, PoisonError};

const LAMPS: &str =
    "light: {platform: group, name: Lamps, entities: [light.a, light.b, light.c]}\n";

fn lamps(state: &str) -> Value {
    let lamp = json!({"state": state, "attributes": {"supported_color_modes": ["onoff"]}});
    json!({"light.a": lamp, "light.b": lamp, "light.c": lamp})
}

/// Ten lamps go on one after the other, and the group goes on once.
#[tokio::test]
async fn a_rule_sees_one_change_and_not_one_for_each_member() -> TestResult {
    let lived = Lived::new(LAMPS, &lamps("off"))?;
    let heard: Arc<Mutex<Vec<String>>> = Arc::default();
    let diary = heard.clone();
    let _listener = lived.home.bus().async_listen_dyn(
        "state_changed",
        Arc::new(move |event| {
            if event.data["entity_id"] == "light.lamps" {
                let state = event.data["new_state"]["state"].to_string();
                diary
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(state);
            }
        }),
    );
    let modes = json!({"supported_color_modes": ["onoff"], "color_mode": "onoff"});
    for state in ["on", "off"] {
        for id in ["light.a", "light.b", "light.c"] {
            lived.becomes(id, state, &modes)?;
        }
    }
    let heard = heard.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(heard, ["\"on\"", "\"off\""]);
    lived.stop().await
}

/// It keeps its id, its name and its room; one that is not in the file any more
/// goes, unless nobody could read that.
#[tokio::test]
async fn a_group_stays_as_long_as_it_is_in_the_file() -> TestResult {
    let lived = Lived::new(LAMPS, &lamps("on"))?;
    let hall = lived.home.areas().create("Hall")?;
    lived
        .home
        .entities()
        .rename("light.lamps", Some("Our lamps"))?;
    lived
        .home
        .entities()
        .set_area("light.lamps", Some(&hall.id))?;
    lived
        .call(
            "group.set",
            json!({"object_id": "x", "entities": "light.a"}),
        )
        .await?;
    assert_eq!(lived.state("group.x").as_deref(), Some("on"));

    let lived = lived.restart(LAMPS, &lamps("on")).await?;
    assert_eq!(lived.state("light.lamps").as_deref(), Some("on"));
    assert_eq!(
        lived.attribute("light.lamps", "friendly_name"),
        json!("Our lamps")
    );
    // What a service has made ends with the home.
    assert_eq!(lived.state("group.x"), None);
    lived.groups.stop();
    let state = lived
        .home
        .states()
        .get("light.lamps")
        .map(|state| state.state);
    assert_eq!(state.as_deref(), Some("unavailable"));
    assert!(!lived.home.services().has_service("group", "set"));

    let mut unread = Config::default();
    unread.is_not_read("light");
    let groups = cave_home_groups::Groups::start(unread, &lived.home)?;
    assert!(lived.home.entities().get("light.lamps").is_some());
    groups.stop();
    let groups = cave_home_groups::Groups::start(Config::default(), &lived.home)?;
    assert!(lived.home.entities().get("light.lamps").is_none());
    groups.stop();
    Ok(lived.home.stop().await?)
}

/// The members come later than the group: a bridge takes its time.
#[tokio::test]
async fn a_group_waits_for_its_members() -> TestResult {
    let lived = Lived::new(LAMPS, &json!({}))?;
    assert_eq!(lived.state("light.lamps").as_deref(), Some("unavailable"));
    lived.becomes(
        "light.b",
        "on",
        &json!({"supported_color_modes": ["onoff"]}),
    )?;
    assert_eq!(lived.state("light.lamps").as_deref(), Some("on"));
    lived.stop().await
}

#[tokio::test]
async fn a_group_cannot_be_set_into_itself() -> TestResult {
    let text = "group: {a: {entities: [group.b]}, b: {entities: [light.a]}}\n";
    let lived = Lived::new(text, &lamps("on"))?;
    let set = json!({"object_id": "b", "add_entities": ["group.a"]});
    let told = lived.call("group.set", set).await.err().unwrap_or_default();
    assert!(told.contains("`group.b` cannot be in itself"), "{told}");
    assert_eq!(lived.attribute("group.b", "entity_id"), json!(["light.a"]));
    lived.stop().await
}

/// The page asks before a garage, a gate or a door opens, and goes by the class.
/// A group with one in it is asked about in the same way.
#[tokio::test]
async fn a_group_that_opens_a_garage_says_so() -> TestResult {
    let text = "\
cover:
  - {platform: group, name: All, entities: [cover.blind, cover.garage]}
  - {platform: group, name: Said, device_class: gate, entities: [cover.garage]}
  - {platform: group, name: Around, entities: [cover.all]}
  - {platform: group, name: Blinds, entities: [cover.blind, cover.other]}
";
    let class = |class: &str| json!({"device_class": class, "supported_features": 3});
    let lived = Lived::new(text, &json!({}))?;
    lived.becomes("cover.blind", "closed", &class("shutter"))?;
    lived.becomes("cover.other", "closed", &json!({"supported_features": 3}))?;
    let shown = |id: &str| lived.attribute(id, "device_class");
    assert_eq!(shown("cover.all"), Value::Null);
    // It has told nobody yet how it is.
    lived.becomes("cover.garage", "unknown", &class("garage"))?;
    for (id, expected) in [
        ("cover.all", json!("garage")),
        ("cover.said", json!("gate")),
        ("cover.around", json!("garage")),
        ("cover.blinds", Value::Null),
    ] {
        assert_eq!(shown(id), expected, "{id}");
    }
    lived.stop().await
}

/// Two lamps in the kitchen, and one of them is called like the group.
#[tokio::test]
async fn a_group_can_have_the_name_of_a_member() -> TestResult {
    let text = "switch: {platform: group, name: Kitchen, entities: [switch.kitchen, switch.b]}\n";
    let lived = Lived::new(text, &json!({}))?;
    lived.becomes("switch.kitchen", "on", &json!({}))?;
    assert_eq!(lived.state("switch.kitchen_2").as_deref(), Some("on"));
    assert_eq!(
        lived.attribute("switch.kitchen_2", "friendly_name"),
        json!("Kitchen")
    );
    lived.stop().await
}

/// Two sums that are made of one another would grow for ever. The file does not
/// show that when one of them has kept its id with another name.
#[tokio::test]
async fn groups_that_are_in_one_another_are_left_out() -> TestResult {
    let text = |name: &str, member: &str| {
        format!(
            "\
sensor:
  - {{platform: group, type: sum, unique_id: one, name: {name}, entities: [{member}, sensor.x], \
             ignore_non_numeric: true}}
  - {{platform: group, type: sum, name: Other, entities: [sensor.one, sensor.x], \
             ignore_non_numeric: true}}
  - {{platform: group, type: sum, name: Third, entities: [sensor.x]}}
"
        )
    };
    let members = json!({"sensor.x": {"state": "1"}});
    let lived = Lived::new(&text("One", "sensor.y"), &members)?;
    assert_eq!(lived.state("sensor.other").as_deref(), Some("2.0"));
    let lived = lived
        .restart(&text("First", "sensor.other"), &members)
        .await?;
    lived.becomes("sensor.x", "2", &json!({}))?;
    let states = ["sensor.one", "sensor.other", "sensor.third"].map(|id| lived.state(id));
    let states = states.map(Option::unwrap_or_default);
    assert_eq!(states, ["unavailable", "unavailable", "2.0"]);
    lived.stop().await
}

/// Twenty in one another go on together. What is above them is left out, also if
/// nobody could see that in one of the files.
#[tokio::test]
async fn more_than_twenty_groups_in_one_another_are_left_out() -> TestResult {
    let lights = (1..=15).map(|number| {
        let inner = if number == 1 {
            "a".to_owned()
        } else {
            format!("l_{}", number - 1)
        };
        format!("  - {{platform: group, name: L {number}, entities: light.{inner}}}\n")
    });
    let old = (16..=24).map(|number| {
        let inner = if number == 16 { "light" } else { "group" };
        format!("  l_{number}: {{entities: {inner}.l_{}}}\n", number - 1)
    });
    let config = |text: String| read(&text).map_err(|told| told.join("\n"));
    let config = config(format!("light:\n{}", lights.collect::<String>()))?
        .and(config(format!("group:\n{}", old.collect::<String>()))?);
    let lived = Lived::new("", &lamps("off"))?;
    let groups = cave_home_groups::Groups::start(config, &lived.home)?;
    lived.becomes(
        "light.a",
        "on",
        &json!({"supported_color_modes": ["onoff"]}),
    )?;
    let states = [
        "light.l_15",
        "group.l_16",
        "group.l_20",
        "group.l_21",
        "group.l_24",
    ];
    let states = states.map(|id| lived.state(id).unwrap_or_default());
    assert_eq!(states, ["on", "on", "on", "unavailable", "unavailable"]);
    lived
        .call("light.turn_off", json!({"entity_id": "group.l_20"}))
        .await?;
    let asked = lived.diary.take();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].0, "light.a");

    // Neither on top of them nor between them.
    let told = "one of more than 20 groups in one another";
    for (group, inner) in [("top", "group.l_20"), ("l_16", "group.other")] {
        let other = json!({"object_id": "other", "entities": ["light.l_15"]});
        lived.call("group.set", other).await?;
        let before = lived.attribute(&format!("group.{group}"), "entity_id");
        let set = json!({"object_id": group, "add_entities": [inner]});
        let error = lived.call("group.set", set).await.err().unwrap_or_default();
        assert!(error.contains(told), "{error}");
        assert_eq!(
            lived.attribute(&format!("group.{group}"), "entity_id"),
            before
        );
    }
    groups.stop();
    lived.stop().await
}

/// A message for several people has what is written for each of them, and one who
/// is not there keeps nobody else from it.
#[tokio::test]
async fn a_message_goes_to_everybody() -> TestResult {
    let text = "\
notify:
  platform: group
  name: Everybody
  services:
    - {action: ada, data: {data: {priority: 5, tag: x}}}
    - {action: nobody}
    - {service: notify.ben}
";
    let config = read(text).map_err(|told| told.join("\n"))?;
    let lived = Lived::new("", &json!({}))?;
    let said: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    for name in ["ada", "ben"] {
        let said = said.clone();
        let handler = service_handler(move |call| {
            let told = (call.service.clone(), call.data);
            said.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(told);
            std::future::ready(Ok::<_, HassError>(None))
        });
        let services = lived.home.services();
        services.register("notify", name, handler, None, SupportsResponse::None);
    }
    let groups = cave_home_groups::Groups::start(config, &lived.home)?;
    let message = json!({"message": "Tea", "title": "", "data": {"tag": "y"}});
    lived.call("notify.everybody", message).await?;
    let mut all = said.lock().unwrap_or_else(PoisonError::into_inner).clone();
    all.sort_by(|one, other| one.0.cmp(&other.0));
    let to_ada = json!({"message": "Tea", "data": {"tag": "y", "priority": 5}});
    let to_ben = json!({"message": "Tea", "data": {"tag": "y"}});
    assert_eq!(
        all,
        [("ada".to_owned(), to_ada), ("ben".to_owned(), to_ben)]
    );
    assert!(
        lived
            .call("notify.everybody", json!({"title": "x"}))
            .await
            .is_err()
    );
    groups.stop();
    assert!(!lived.home.services().has_service("notify", "everybody"));
    lived.stop().await
}

/// Nobody knows where anybody is: a rule for when all have left must not run.
#[tokio::test]
async fn a_group_of_which_nothing_is_known_says_so() -> TestResult {
    let text = "\
group:
  family: {entities: [person.ada, person.ben]}
  house: {entities: [group.family]}
  doors: {entities: [lock.a, lock.b]}
  blinds: {entities: [cover.a, cover.b]}
  both: {entities: [person.ada, light.a]}
  lamps: {entities: [light.a]}
";
    let unknown = json!({"state": "unknown"});
    let away = json!({"state": "unavailable"});
    let members = json!({
        "person.ada": unknown, "person.ben": unknown, "lock.a": unknown, "lock.b": away,
        "cover.a": away, "cover.b": away, "light.a": unknown,
    });
    let lived = Lived::new(text, &members)?;
    let states = |ids: [&str; 6]| ids.map(|id| lived.state(id).unwrap_or_default());
    let all = [
        "group.family",
        "group.house",
        "group.doors",
        "group.blinds",
        "group.both",
        "group.lamps",
    ];
    assert_eq!(
        states(all),
        ["unknown", "unknown", "unknown", "unknown", "off", "unknown"]
    );
    // One is enough, and then the others count as away or closed.
    lived.becomes("person.ben", "not_home", &json!({}))?;
    lived.becomes("lock.b", "locked", &json!({}))?;
    lived.becomes("cover.b", "closed", &json!({}))?;
    assert_eq!(
        states(all),
        ["not_home", "not_home", "locked", "closed", "off", "unknown"]
    );
    lived.becomes("person.ada", "home", &json!({}))?;
    assert_eq!(lived.state("group.house").as_deref(), Some("home"));
    // And when nobody says anything any more, neither does the group.
    lived.becomes("person.ada", "unknown", &json!({}))?;
    lived.becomes("person.ben", "unavailable", &json!({}))?;
    assert_eq!(lived.state("group.family").as_deref(), Some("unknown"));
    assert_eq!(lived.state("group.house").as_deref(), Some("unknown"));
    lived.stop().await
}

/// Somebody who is followed and was not seen yet may be at home. Whoever is not
/// followed is never known and keeps nobody from leaving.
#[tokio::test]
async fn a_family_has_left_when_everybody_who_is_followed_has() -> TestResult {
    let text = "\
group:
  family: {entities: [person.ada, person.ben, person.eda]}
  phones: {entities: [device_tracker.ada, device_tracker.ben]}
  everybody: {all: true, entities: [person.ada, person.ben]}
  household: {entities: [person.ada, person.ben, input_boolean.guest]}
";
    let (known, followed) = (json!({}), json!({"device_trackers": ["device_tracker.x"]}));
    let unknown = json!({"state": "unknown", "attributes": followed});
    let members = json!({
        "person.ada": unknown, "person.ben": unknown, "person.eda": {"state": "unknown"},
        "device_tracker.ada": {"state": "unavailable"}, "input_boolean.guest": {"state": "off"},
    });
    let lived = Lived::new(text, &members)?;
    let states = || {
        ["family", "phones", "everybody", "household"]
            .map(|name| lived.state(&format!("group.{name}")).unwrap_or_default())
    };
    assert_eq!(states(), ["unknown"; 4]);
    lived.becomes("person.ada", "not_home", &followed)?;
    lived.becomes("device_tracker.ben", "not_home", &known)?;
    assert_eq!(states(), ["unknown"; 4]);
    lived.becomes("device_tracker.ada", "not_home", &known)?;
    lived.becomes("person.ben", "home", &followed)?;
    assert_eq!(states(), ["home", "not_home", "not_home", "on"]);
    lived.becomes("person.ben", "not_home", &followed)?;
    assert_eq!(states(), ["not_home", "not_home", "not_home", "off"]);
    lived.becomes("person.ben", "unknown", &followed)?;
    lived.becomes("person.ada", "home", &followed)?;
    assert_eq!(states(), ["home", "not_home", "unknown", "on"]);
    lived.stop().await
}

/// An action that is there already stays what it is.
#[tokio::test]
async fn a_group_for_messages_takes_no_name_from_another_action() -> TestResult {
    let text = "\
notify:
  - {platform: group, name: family, services: [{service: tablet}]}
  - {platform: group, name: others, services: [{service: family}]}
";
    let config = read(text).map_err(|told| told.join("\n"))?;
    let lived = Lived::new("", &json!({}))?;
    let said = Arc::new(Mutex::new(0));
    let count = said.clone();
    let handler = service_handler(move |_| {
        *count.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        std::future::ready(Ok::<_, HassError>(None))
    });
    let services = lived.home.services();
    services.register("notify", "family", handler, None, SupportsResponse::None);
    let groups = cave_home_groups::Groups::start(config, &lived.home)?;
    lived
        .call("notify.family", json!({"message": "Tea"}))
        .await?;
    lived
        .call("notify.others", json!({"message": "Tea"}))
        .await?;
    groups.stop();
    assert!(!services.has_service("notify", "others"));
    lived
        .call("notify.family", json!({"message": "Tea"}))
        .await?;
    assert_eq!(*said.lock().unwrap_or_else(PoisonError::into_inner), 3);
    lived.stop().await
}
