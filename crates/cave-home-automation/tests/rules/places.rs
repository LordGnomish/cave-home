// SPDX-License-Identifier: Apache-2.0
//! Rules that name a room instead of what is in it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use cave_home_automation::template::places::{Area, Device, Entity, Places};
use serde_json::{Map, json};
use time::macros::datetime;

use crate::forms::read;
use crate::support::{Home, NOTHING, TestResult};

/// A home with a kitchen, in which there are the entities of this list, and
/// a device `oven` with the lamp `light.oven`.
#[derive(Clone, Default)]
pub struct Kitchen {
    there: Arc<Mutex<Vec<&'static str>>>,
    /// How often somebody has looked at everything there is.
    looks: Arc<AtomicUsize>,
}

impl Kitchen {
    pub fn has(&self, entity_ids: &[&'static str]) {
        *self.there.lock().unwrap_or_else(PoisonError::into_inner) = entity_ids.to_vec();
    }

    fn now(&self) -> Vec<&'static str> {
        let there = self.there.lock();
        there.unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Places for Kitchen {
    fn areas(&self) -> Vec<Area> {
        let (id, name) = ("kitchen".to_owned(), "Kitchen".to_owned());
        vec![Area { id, name }]
    }

    fn devices(&self) -> Vec<Device> {
        vec![Device {
            id: "oven".to_owned(),
            name: Some("Oven".to_owned()),
            area_id: Some("kitchen".to_owned()),
            attributes: Map::new(),
        }]
    }

    fn entity(&self, id: &str) -> Option<Entity> {
        self.all().into_iter().find(|entity| entity.entity_id == id)
    }

    fn entities(&self) -> Vec<Entity> {
        self.looks.fetch_add(1, Ordering::SeqCst);
        self.all()
    }
}

impl Kitchen {
    fn all(&self) -> Vec<Entity> {
        let there = self.now();
        let of_room = there.iter().map(|id| Entity {
            entity_id: (*id).to_owned(),
            device_id: None,
            area_id: Some("kitchen".to_owned()),
        });
        let oven = Entity {
            entity_id: "light.oven".to_owned(),
            device_id: Some("oven".to_owned()),
            area_id: None,
        };
        of_room.chain([oven]).collect()
    }
}

/// A home with the kitchen and a rule that `trigger` starts.
fn home(trigger: &str) -> Result<(Home, Kitchen), Box<dyn std::error::Error>> {
    let mut home = Home::at(
        datetime!(2021-06-01 21:00 UTC),
        "UTC",
        &["test.go", "test.words"],
    )?;
    let kitchen = Kitchen::default();
    home.states.set_places(kitchen.clone());
    let text = format!(
        "- alias: A\n  mode: parallel\n  triggers:\n    - {}\n  actions:\n    - action: test.go\n      \
         data: {{ id: \"{{{{ trigger.entity_id }}}}\" }}\n",
        trigger.replace('\n', "\n      ")
    );
    for rule in read(&text)?.rules {
        home.add(rule.config)?;
    }
    Ok((home, kitchen))
}

async fn started(home: &mut Home) -> Vec<String> {
    let calls = home.calls().await.into_iter();
    calls
        .map(|call| call.data["id"].as_str().unwrap_or_default().to_owned())
        .collect()
}

const TURNED_ON: &str = "trigger: light.turned_on\ntarget: { area_id: kitchen }";

/// What comes into the room later counts from then on, and what leaves it does
/// not any more.
#[tokio::test(start_paused = true)]
async fn a_room_is_what_is_in_it_at_the_moment() -> TestResult {
    let (mut home, kitchen) = home(TURNED_ON)?;
    let turn = |home: &Home, id: &str| {
        home.set(id, "off")?;
        home.set(id, "on")
    };
    turn(&home, "light.table")?;
    turn(&home, "light.oven")?;
    home.wait(1).await;
    assert_eq!(started(&mut home).await, ["light.oven"]);
    kitchen.has(&["light.table", "switch.fan"]);
    turn(&home, "light.table")?;
    turn(&home, "switch.fan")?;
    home.wait(1).await;
    assert_eq!(started(&mut home).await, ["light.table"]);
    kitchen.has(&[]);
    turn(&home, "light.table")?;
    home.wait(1).await;
    assert_eq!(started(&mut home).await, NOTHING);
    Ok(())
}

/// Everybody waits for the answer to a change, so a home with many devices is
/// not looked through for it: only what has changed is.
#[tokio::test(start_paused = true)]
async fn a_change_is_not_a_look_through_the_home() -> TestResult {
    let (mut home, kitchen) = home(TURNED_ON)?;
    kitchen.has(&["light.table"]);
    let before = kitchen.looks.load(Ordering::SeqCst);
    for id in ["light.table", "light.attic", "light.oven"] {
        home.set(id, "off")?;
        home.set(id, "on")?;
    }
    home.wait(1).await;
    assert_eq!(started(&mut home).await, ["light.table", "light.oven"]);
    assert_eq!(kitchen.looks.load(Ordering::SeqCst), before);
    Ok(())
}

/// Each of them lasts by itself.
#[tokio::test(start_paused = true)]
async fn what_is_in_a_room_lasts_by_itself() -> TestResult {
    let trigger = format!("{TURNED_ON}\noptions: {{ for: 10 }}");
    let (mut home, kitchen) = home(&trigger)?;
    kitchen.has(&["light.table", "light.sink", "light.shelf"]);
    for id in ["light.table", "light.sink", "light.shelf"] {
        home.set(id, "off")?;
        home.set(id, "on")?;
        home.wait(4).await;
    }
    // The second is turned off, the third leaves the room.
    home.set("light.sink", "off")?;
    kitchen.has(&["light.table", "light.sink"]);
    home.set("light.shelf", "off")?;
    home.set("light.shelf", "on")?;
    home.wait(20).await;
    assert_eq!(started(&mut home).await, ["light.table"]);
    // A rule that is turned off begins nothing, and forgets what has begun.
    home.set("light.sink", "on")?;
    home.wait(5).await;
    let ids: Vec<String> = home
        .engine
        .list()
        .into_iter()
        .map(|a| a.config.id)
        .collect();
    assert!(ids.iter().all(|id| home.engine.disable(id)));
    assert!(ids.iter().all(|id| home.engine.enable(id)));
    home.wait(20).await;
    assert_eq!(started(&mut home).await, NOTHING);
    Ok(())
}

/// The first lamp of a room and the last one, also in a condition.
#[tokio::test(start_paused = true)]
async fn the_first_and_the_last_of_a_room() -> TestResult {
    for (which, expected) in [("first", "light.table"), ("last", "light.oven")] {
        let trigger = format!("{TURNED_ON}\noptions: {{ behavior: {which} }}");
        let (mut home, kitchen) = home(&trigger)?;
        kitchen.has(&["light.table"]);
        home.set("light.oven", "off")?;
        home.set("light.table", "off")?;
        home.set("light.table", "on")?;
        home.set("light.oven", "on")?;
        home.wait(1).await;
        assert_eq!(started(&mut home).await, [expected], "{which}");
    }
    Ok(())
}

/// Who watches over the zones says on the bus that somebody has come or gone.
/// The template knows who it was and which zone.
#[tokio::test(start_paused = true)]
async fn a_zone_says_who_has_come() -> TestResult {
    let trigger = "trigger: zone\nentity_id: [person.a, person.b]\nzone: zone.school\nevent: leave";
    let (mut home, _) = home(trigger)?;
    let more = read(
        r#"
- alias: Words
  mode: queued
  triggers:
    - { trigger: zone, entity_id: person.a, zone: zone.school, event: leave, id: gone }
    - { trigger: zone, entity_id: person.b, zone: zone.school }
  actions:
    - action: test.words
      data: { id: "{{ trigger.id }} {{ trigger.event }} {{ trigger.zone.name }} {{ trigger.to_state.state }}" }
"#,
    )?;
    let heard = home.heard_calls();
    for rule in more.rules {
        home.add(rule.config)?;
    }
    home.set_with(
        "zone.school",
        "0",
        &[("friendly_name", "The school".into())],
    )?;
    home.set("person.a", "not_home")?;
    home.set("person.b", "The school")?;
    for (event, id, zone) in [
        ("zone_left", "person.a", "zone.school"),
        ("zone_left", "person.a", "zone.work"),
        ("zone_left", "person.c", "zone.school"),
        ("zone_entered", "person.b", "zone.school"),
    ] {
        home.send(event, json!({ "entity_id": id, "zone": zone }));
        home.wait(1).await;
    }
    let words = heard
        .calls()
        .into_iter()
        .filter(|(_, name, _)| name == "test.words");
    let words: Vec<String> = words
        .map(|(.., data)| data["id"].as_str().unwrap_or_default().to_owned())
        .collect();
    let expected = [
        "gone leave The school not_home",
        "1 enter The school The school",
    ];
    assert_eq!(words, expected);
    Ok(())
}
