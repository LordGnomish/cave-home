// SPDX-License-Identifier: Apache-2.0
//! The scenes of the Hue app in the home.

use super::house::{House, group, house};
use super::support::{TestError, TestResult, within};
use crate::home::shown::written;
use cave_home_automation::rules;
use serde_json::{Value, json};
use std::time::Duration;
use time::OffsetDateTime;

const RELAX: &str = "scene.kitchen_relax";

/// Two scenes of the kitchen, one of a zone, one that goes with the day, and
/// one of a room that is not there.
fn with_scenes() -> Vec<Value> {
    let mut known = house(2, &["Kitchen"]);
    known.extend(group("zone", "z1", "Downstairs", &["l1"]));
    let scene = |id: &str, name: &str, room: &str, more: Value| {
        let mut scene = json!({
            "id": id, "type": "scene", "metadata": {"name": name}, "speed": 0.5,
            "group": {"rid": room, "rtype": "room"}, "status": {"active": "inactive"},
            "actions": [], "auto_dynamic": false,
        });
        for (name, value) in more.as_object().into_iter().flatten() {
            scene[name] = value.clone();
        }
        scene
    };
    let action = json!([
        {"target": {"rid": "l1", "rtype": "light"}, "action": {"on": {"on": true}}},
        {"target": {"rid": "l2", "rtype": "light"}, "action": {"dimming": {"brightness": 40.0}}},
    ]);
    let color = json!({"color": {"xy": {"x": 0.5, "y": 0.4}}, "dimming": {"brightness": 60.0}});
    let palette = json!({
        "color": [color, color], "color_temperature": [], "dimming": [{"brightness": 60.0}],
    });
    known.extend([
        scene("sc1", "Relax", "r1", json!({ "actions": action })),
        scene("sc2", "Aurora", "r1", json!({ "palette": palette })),
        scene("sc3", "Relax", "z1", json!({})),
        scene("sc4", "Lost", "r7", json!({})),
        json!({
            "id": "ss1", "type": "smart_scene", "metadata": {"name": "Natural light"},
            "group": {"rid": "r1", "rtype": "room"}, "state": "inactive",
            "week_timeslots": [
                {"recurrence": ["monday"], "timeslots": [
                    {"start_time": {"kind": "sunrise"}, "target": {"rid": "sc1", "rtype": "scene"}},
                ]},
                {"recurrence": ["tuesday", "friday"], "timeslots": [
                    {"start_time": {"kind": "sunrise"}, "target": {"rid": "sc1", "rtype": "scene"}},
                    {"start_time": {"kind": "sunset"}, "target": {"rid": "sc2", "rtype": "scene"}},
                ]},
            ],
        }),
    ]);
    known
}

async fn call(house: &House, service: &str, data: Value) -> TestResult {
    let (domain, service) = service.split_once('.').ok_or("no service")?;
    let services = house.home.services().clone();
    within(services.call(domain, service, Some(data), None, false)).await??;
    Ok(())
}

/// What the bridge was asked for by a call of `service`.
async fn asked(
    house: &House,
    service: &str,
    data: Value,
) -> Result<Vec<(String, Value)>, TestError> {
    let before = house.bridge.commands().len();
    call(house, service, data).await?;
    let commands = house.bridge.commands().split_off(before).into_iter();
    let path = |path: &str| path.trim_start_matches("/clip/v2/resource/").to_owned();
    Ok(commands
        .map(|command| (path(&command.path), command.body))
        .collect())
}

#[tokio::test]
async fn the_scenes_of_a_room_are_in_the_home() -> TestResult {
    let house = House::start(with_scenes()).await?;
    let scenes = house.home.states().all(Some("scene"));
    let ids: Vec<&str> = scenes
        .iter()
        .map(|scene| scene.entity_id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "scene.downstairs_relax",
            "scene.kitchen_aurora",
            "scene.kitchen_natural_light",
            RELAX,
        ]
    );
    assert_eq!(house.state(RELAX)?.state, "unknown");
    assert_eq!(house.room(RELAX).as_deref(), Some("Kitchen"));
    assert_eq!(house.room("scene.downstairs_relax"), None);
    let shown = |id: &str| -> Result<Value, TestError> { Ok(json!(house.state(id)?.attributes)) };
    assert_eq!(
        shown(RELAX)?,
        json!({
            "friendly_name": "Kitchen Relax", "group_name": "Kitchen", "group_type": "room",
            "name": "Relax", "speed": 0.5, "brightness": 102, "is_dynamic": false,
        })
    );
    assert_eq!(
        shown("scene.kitchen_aurora")?,
        json!({
            "friendly_name": "Kitchen Aurora", "group_name": "Kitchen", "group_type": "room",
            "name": "Aurora", "speed": 0.5, "brightness": 153, "is_dynamic": true,
        })
    );
    assert_eq!(
        shown("scene.kitchen_natural_light")?,
        json!({
            "friendly_name": "Kitchen Natural light", "group_name": "Kitchen",
            "group_type": "room", "name": "Natural light", "is_active": false,
        })
    );
    house.stop().await
}

#[tokio::test]
async fn a_scene_that_goes_with_the_day_says_where_it_is() -> TestResult {
    let house = House::start(with_scenes()).await?;
    let now = json!({"timeslot_id": 1, "weekday": "friday"});
    house.bridge.happens(
        "update",
        &json!([{"id": "ss1", "type": "smart_scene", "state": "active", "active_timeslot": now}]),
    )?;
    let id = "scene.kitchen_natural_light";
    house
        .until("it is active", || {
            house
                .attribute(id, "is_active")
                .is_ok_and(|is| is == json!(true))
        })
        .await?;
    assert_eq!(house.attribute(id, "active_timeslot_id")?, json!(1));
    assert_eq!(
        house.attribute(id, "active_timeslot_name")?,
        json!("friday")
    );
    assert_eq!(house.attribute(id, "active_scene")?, json!("Aurora"));
    assert_eq!(
        asked(&house, "scene.turn_on", json!({ "entity_id": id })).await?,
        [(
            "smart_scene/ss1".to_owned(),
            json!({"recall": {"action": "activate"}})
        )]
    );
    house.stop().await
}

#[tokio::test]
async fn a_scene_is_chosen() -> TestResult {
    let house = House::start(with_scenes()).await?;
    let scene = |body: Value| vec![("scene/sc1".to_owned(), body)];
    assert_eq!(
        asked(&house, "scene.turn_on", json!({ "entity_id": RELAX })).await?,
        scene(json!({"recall": {"action": "active"}}))
    );
    house
        .until("the home knows when", || {
            house
                .state(RELAX)
                .is_ok_and(|scene| scene.state.starts_with("20"))
        })
        .await?;
    assert_eq!(house.attribute(RELAX, "name")?, json!("Relax"));
    assert_eq!(house.state("scene.kitchen_aurora")?.state, "unknown");
    assert_eq!(
        asked(
            &house,
            "scene.turn_on",
            json!({"entity_id": [RELAX], "transition": 1.25})
        )
        .await?,
        scene(json!({"recall": {"action": "active", "duration": 1200}}))
    );
    // With all that Hue has for it.
    let data = json!({
        "entity_id": RELAX, "dynamic": true, "speed": 80, "brightness": 51, "transition": 4,
    });
    let mut both = scene(json!({"speed": 0.8}));
    both.extend(scene(json!({
        "recall": {
            "action": "dynamic_palette", "duration": 4000, "dimming": {"brightness": 20.0},
        },
    })));
    assert_eq!(asked(&house, "hue.activate_scene", data).await?, both);
    // All of a room.
    let kitchen = house.home.areas().list();
    let kitchen = kitchen.first().ok_or("there is no room")?;
    let all = asked(&house, "scene.turn_on", json!({"area_id": kitchen.id})).await?;
    let paths: Vec<&str> = all.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["scene/sc2", "smart_scene/ss1", "scene/sc1"]);
    house.stop().await
}

/// The bridge says when a scene was chosen last, in the Hue app too.
#[tokio::test]
async fn a_scene_that_was_chosen_in_the_app_says_when() -> TestResult {
    let house = House::start(with_scenes()).await?;
    let status = json!({"active": "static", "last_recall": "2099-12-23T09:30:00.120Z"});
    house.bridge.happens(
        "update",
        &json!([{"id": "sc1", "type": "scene", "status": status}]),
    )?;
    house.is(RELAX, "2099-12-23T09:30:00.120+00:00").await?;
    house.stop().await
}

#[tokio::test]
async fn a_call_that_is_none_is_refused_and_a_scene_that_is_not_there_left_out() -> TestResult {
    let mut house = House::start(with_scenes()).await?;
    for (service, data, why) in [
        ("scene.turn_on", json!({}), "needs an `entity_id`"),
        (
            "scene.turn_on",
            json!({"entity_id": RELAX, "dynamic": true}),
            "does not take `dynamic`",
        ),
        (
            "scene.turn_on",
            json!({"entity_id": "Relax"}),
            "no entity id",
        ),
        (
            "hue.activate_scene",
            json!({"entity_id": RELAX, "speed": 101}),
            "`speed`",
        ),
        (
            "hue.activate_scene",
            json!({"entity_id": RELAX, "brightness": 0}),
            "`brightness`",
        ),
        (
            "hue.activate_scene",
            json!({"entity_id": RELAX, "transition": -1}),
            "`transition`",
        ),
    ] {
        let refused = call(&house, service, data).await.err().ok_or(why)?;
        assert!(refused.to_string().contains(why), "{refused}");
    }
    call(
        &house,
        "scene.turn_on",
        json!({"entity_id": "scene.nothing"}),
    )
    .await?;
    assert!(house.bridge.commands().is_empty());

    let gone = json!([{"id": "sc1", "type": "scene"}]);
    house.bridge.happens("delete", &gone)?;
    house
        .until("it is gone", || house.state(RELAX).is_err())
        .await?;
    house.bridge.goes_away().await;
    house.is("scene.kitchen_aurora", "unavailable").await?;
    call(&house, "scene.turn_on", json!({"entity_id": "all"})).await?;
    assert!(house.bridge.commands().is_empty());

    // The service of the bridge goes with the lamps, and that of the home stays.
    within(house.devices.stop()).await?;
    assert!(house.home.services().has_service("scene", "turn_on"));
    assert!(!house.home.services().has_service("hue", "activate_scene"));
    within(house.home.stop()).await??;
    Ok(())
}

#[tokio::test]
async fn a_rule_chooses_a_scene() -> TestResult {
    let mut known = with_scenes();
    known.extend(super::house::sensors());
    let house = House::start(known).await?;
    let text = "
- alias: Relax at the door
  triggers:
    - trigger: state
      entity_id: binary_sensor.front_door_opening
      to: 'on'
  actions:
    - action: scene.turn_on
      target:
        entity_id: scene.kitchen_relax
";
    let file = rules::from_text(text).map_err(|found| format!("{found:?}"))?;
    for rule in file.rules {
        house.home.automations().add(rule.config)?;
    }
    let open = json!({"changed": "2026-12-23T10:00:00Z", "state": "no_contact"});
    house.bridge.happens(
        "update",
        &json!([{"id": "contact", "type": "contact", "contact_report": open}]),
    )?;
    house
        .until("the scene is chosen", || {
            let commands = house.bridge.commands();
            commands
                .iter()
                .any(|command| command.path.ends_with("/scene/sc1"))
        })
        .await?;
    house.stop().await
}

/// The time of the bridge, so many `milliseconds` ahead of that of the home.
fn by_the_bridge(milliseconds: i64) -> String {
    let time = OffsetDateTime::now_utc() + time::Duration::milliseconds(milliseconds);
    written(time).replace("+00:00", "Z")
}

/// The home knows it from its own command and from the bridge, whichever comes
/// first and whatever clock is ahead.
#[tokio::test]
async fn one_choice_of_a_scene_is_one_change() -> TestResult {
    let house = House::start(with_scenes()).await?;
    let text = "
- alias: Whenever it is chosen
  triggers:
    - trigger: state
      entity_id: scene.kitchen_relax
  actions:
    - action: light.toggle
      target:
        entity_id: light.lamp_2
";
    let file = rules::from_text(text).map_err(|found| format!("{found:?}"))?;
    for rule in file.rules {
        house.home.automations().add(rule.config)?;
    }
    let runs = || {
        let rules = house.home.automations().list();
        rules.first().map_or(0, |rule| rule.run_count)
    };
    let mut times = 0;
    // What the bridge says comes before its answer, and long after it.
    for (is_soon, ahead) in [(true, 200), (true, -200), (false, 200), (false, -200)] {
        let recalled = by_the_bridge(ahead);
        house.bridge.behave(|manners| {
            manners.recalled = is_soon.then(|| recalled.clone());
        });
        call(&house, "scene.turn_on", json!({ "entity_id": RELAX })).await?;
        times += 1;
        house.until("the rule runs", || runs() == times).await?;
        if !is_soon {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let status = json!({"active": "static", "last_recall": recalled});
            house.bridge.happens(
                "update",
                &json!([{"id": "sc1", "type": "scene", "status": status}]),
            )?;
        }
        // Whatever comes of it is there before this is.
        let is_on = times % 2 == 1;
        house.bridge.happens(
            "update",
            &json!([{"id": "l1", "type": "light", "on": {"on": is_on}}]),
        )?;
        let state = if is_on { "on" } else { "off" };
        house.is("light.lamp_1", state).await?;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(runs(), times, "{is_soon} {ahead}");
    }

    // Later on somebody chooses it in the Hue app.
    let status = json!({"active": "static", "last_recall": by_the_bridge(60_000)});
    house.bridge.happens(
        "update",
        &json!([{"id": "sc1", "type": "scene", "status": status}]),
    )?;
    house.until("the rule runs", || runs() == times + 1).await?;
    house.stop().await
}

/// The scenes of a room are together as one thing to choose from.
#[tokio::test]
async fn a_room_says_which_scene_it_is_in_and_takes_another_one() -> TestResult {
    let house = House::start(with_scenes()).await?;
    let id = "select.kitchen_scene";
    assert_eq!(house.state(id)?.name(), "Kitchen Scene");
    assert_eq!(house.state(id)?.state, "unknown");
    let options = json!(["Aurora", "Natural light", "Relax"]);
    assert_eq!(house.attribute(id, "options")?, options);
    assert_eq!(
        house.attribute("select.downstairs_scene", "options")?,
        json!(["Relax"])
    );
    let choose = |option: &str| json!({"entity_id": id, "option": option});
    assert_eq!(
        asked(&house, "select.select_option", choose("Relax")).await?,
        [(
            "scene/sc1".to_owned(),
            json!({"recall": {"action": "active"}})
        )]
    );
    // It is the same as choosing the scene itself.
    house
        .until("the scene says when", || {
            !house.home.states().is_state(RELAX, "unknown")
        })
        .await?;
    let status = |active: &str| json!({ "active": active });
    house.bridge.happens(
        "update",
        &json!([{"id": "sc1", "type": "scene", "status": status("static")}]),
    )?;
    house.is(id, "Relax").await?;
    assert_eq!(
        asked(&house, "select.select_option", choose("Natural light")).await?,
        [(
            "smart_scene/ss1".to_owned(),
            json!({"recall": {"action": "activate"}})
        )]
    );
    // It stays that one while it shows another one of the day.
    house.bridge.happens(
        "update",
        &json!([
            {"id": "ss1", "type": "smart_scene", "state": "active"},
            {"id": "sc1", "type": "scene", "status": status("inactive")},
            {"id": "sc2", "type": "scene", "status": status("static")},
        ]),
    )?;
    house.is(id, "Natural light").await?;
    // A new name in the app is one here.
    house.bridge.happens(
        "update",
        &json!([{"id": "sc2", "type": "scene", "metadata": {"name": "Relax"}}]),
    )?;
    house
        .until("two of them have one name", || {
            house
                .attribute(id, "options")
                .is_ok_and(|options| options == json!(["Natural light", "Relax", "Relax (2)"]))
        })
        .await?;
    assert_eq!(
        asked(&house, "select.select_option", choose("Relax (2)")).await?,
        [(
            "scene/sc2".to_owned(),
            json!({"recall": {"action": "active"}})
        )]
    );
    house.stop().await
}
