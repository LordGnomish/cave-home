// SPDX-License-Identifier: Apache-2.0
//! What a home still knows after a restart, and the file it is in.

use crate::support::{
    Scratch, TestError, TestResult, WAIT, attributes, device, entity, has_run, notes,
};
use cave_home_hub::{
    Attributes, AutomationConfig, Command, DeviceInfo, Event, FILE_NAME, Home, HomeConfig,
    HomeError, NewEntity, OwnEntity,
};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

/// A file of version 1 with everything that can be in it: a home that was
/// written by an earlier start.
const EVERYTHING: &str = r#"{
  "version": 1,
  "rooms": [
    { "id": "hall", "name": "Kitchen" },
    { "id": "kitchen", "name": "Hall" },
    { "id": "living_room_2", "name": "Büro" }
  ],
  "devices": [
    {
      "identifiers": [["test", "bridge"]],
      "platforms": ["test"],
      "entities": []
    },
    {
      "identifiers": [["test", "lamp"], ["test", "lamp-before"]],
      "connections": [["mac", "00:00:5e:00:53:01"]],
      "platforms": ["other", "test"],
      "name": "Tasmota",
      "given_name": "Reading lamp",
      "manufacturer": "Example",
      "model": "Bulb",
      "sw_version": "1.2",
      "hw_version": "3",
      "serial_number": "4711",
      "via": ["test", "bridge"],
      "room": "kitchen",
      "entities": [
        {
          "entity_id": "light.tasmota",
          "platform": "test",
          "unique_id": "lamp-1",
          "name": "Tasmota",
          "given_name": "Lamp",
          "room": "living_room_2"
        },
        {
          "entity_id": "sensor.tasmota_2",
          "platform": "other",
          "unique_id": "lamp-1",
          "name": "Лампа"
        }
      ]
    }
  ],
  "entities": [
    {
      "entity_id": "switch.radio",
      "platform": "test",
      "unique_id": "radio",
      "name": ""
    }
  ]
}
"#;

/// A file of version 2: it also says what has been taken out of the home.
const WITH_REMOVED: &str = r#"{
  "version": 2,
  "rooms": [
    { "id": "kitchen", "name": "Kitchen" }
  ],
  "devices": [],
  "entities": [],
  "removed": {
    "devices": [
      {
        "identifiers": [["test", "lamp"]],
        "connections": [["mac", "00:00:5e:00:53:01"]],
        "given_name": "Reading lamp",
        "room": "kitchen"
      }
    ],
    "entities": [
      {
        "entity_id": "light.tasmota",
        "platform": "test",
        "unique_id": "lamp-1",
        "given_name": "Lamp",
        "room": "kitchen"
      },
      {
        "entity_id": "switch.tasmota_2",
        "platform": "test",
        "unique_id": "lamp-2"
      }
    ]
  }
}
"#;

/// The light and the switch of the lamp that is in [`WITH_REMOVED`], called
/// something else than then.
fn both_of_the_lamp() -> [NewEntity; 2] {
    let lamp = DeviceInfo {
        connections: vec![("mac".to_owned(), "00:00:5e:00:53:01".to_owned())],
        ..device("lamp")
    };
    [("light", "lamp-1"), ("switch", "lamp-2")].map(|(domain, unique_id)| NewEntity {
        device: Some(lamp.clone()),
        ..entity(domain, unique_id, "Desk")
    })
}

/// Put `content` where the home in `data_dir` looks for its file.
fn write(data_dir: &Path, content: &str) -> std::io::Result<()> {
    let path = data_dir.join(FILE_NAME);
    fs::write(&path, content)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
}

/// The names of the files in `data_dir`.
fn files(data_dir: &Path) -> std::io::Result<Vec<String>> {
    fs::read_dir(data_dir)?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect()
}

/// A home does not start with the file there is. Returns why.
fn refused(scratch: &Scratch) -> Result<HomeError, TestError> {
    Home::start(scratch.config())
        .err()
        .ok_or_else(|| "the home has started".into())
}

#[tokio::test]
async fn names_rooms_and_ids_are_the_same_after_a_restart() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let kitchen = home.areas().create("Kitchen")?;
    let hall = home.areas().create("Hall")?;
    // The two change their names, and keep their ids.
    home.areas().rename(&kitchen.id, "Pantry")?;
    home.areas().rename(&hall.id, "Kitchen")?;
    home.areas().rename(&kitchen.id, "Hall")?;
    let mut lamp = entity("light", "lamp-1", "Tasmota");
    lamp.device = Some(DeviceInfo {
        name: Some("Tasmota".to_owned()),
        model: Some("Bulb".to_owned()),
        ..device("lamp")
    });
    let mut second = entity("light", "lamp-2", "Tasmota");
    second.device = Some(device("lamp"));
    let first = home.add_entity(lamp.clone(), None)?;
    let second = home.add_entity(second, None)?;
    home.entities().rename(&second, Some("Night light"))?;
    let device_id = home.devices().list()[0].id.clone();
    home.devices().rename(&device_id, Some("Bedside lamp"))?;
    home.devices().set_area(&device_id, Some(&kitchen.id))?;
    home.entities().set_area(&second, Some(&hall.id))?;
    let (areas, entities) = (home.areas().list(), home.entities().list());
    home.stop().await?;

    let home = scratch.home()?;
    assert_eq!(home.areas().list(), areas);
    let devices = home.devices().list();
    assert_eq!(devices.len(), 1, "{devices:#?}");
    assert_eq!(devices[0].display_name(), Some("Bedside lamp"));
    assert_eq!(devices[0].model.as_deref(), Some("Bulb"));
    assert_eq!(devices[0].area_id.as_ref(), Some(&kitchen.id));
    // All of it, but the ids of the devices, which each start gives anew.
    let mut again = home.entities().list();
    for entity in &mut again {
        assert_eq!(entity.device_id.as_ref(), Some(&devices[0].id));
        entity.device_id = Some(device_id.clone());
    }
    assert_eq!(again, entities);
    assert_eq!(
        home.entities().area_of(&first).ok_or("no room")?.name,
        "Hall"
    );
    assert_eq!(
        home.entities().area_of(&second).ok_or("no room")?.name,
        "Kitchen"
    );

    // The adapter finds its lamp under the same id, and a new one gets another.
    assert_eq!(home.add_entity(lamp, None)?, first);
    assert_eq!(
        home.add_entity(entity("light", "3", "Tasmota"), None)?,
        "light.tasmota_3"
    );
    Ok(())
}

/// An identifier belongs to one device, the one that had it first: with two
/// of them the file would be damaged.
#[tokio::test]
async fn an_adapter_that_takes_two_devices_for_one_does_no_harm() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let with_device = |unique_id: &str, info: DeviceInfo| NewEntity {
        device: Some(info),
        ..entity("light", unique_id, unique_id)
    };
    home.add_entity(with_device("a", device("a")), None)?;
    home.add_entity(with_device("b", device("b")), None)?;
    let both = DeviceInfo {
        identifiers: [device("b").identifiers, device("a").identifiers].concat(),
        connections: vec![("mac".to_owned(), "00:00:5e:00:53:01".to_owned())],
        // And behind itself.
        via_device: device("b").identifiers.pop(),
        ..DeviceInfo::default()
    };
    let id = home.add_entity(with_device("c", both.clone()), None)?;
    // The first of the two names the device. The connection is new.
    let of = |home: &Home, id: &str| {
        let device = home.entities().get(id)?.device_id?;
        home.devices().get(&device)
    };
    let found = of(&home, &id).ok_or("no device")?;
    assert_eq!(
        found.identifiers,
        device("b").identifiers.into_iter().collect()
    );
    assert_eq!(found.connections.len(), 1);
    assert_eq!(found.via_device_id, None);
    assert_eq!(home.devices().list().len(), 2);
    home.stop().await?;

    let home = scratch.home()?;
    assert_eq!(home.add_entity(with_device("c", both), None)?, id);
    let again = of(&home, &id).ok_or("no device")?;
    assert_eq!(again.identifiers, found.identifiers);
    assert_eq!(home.devices().list().len(), 2);
    Ok(())
}

/// Numbers that look like chance and are the same at each run (Marsaglia,
/// "Xorshift RNGs", 2003).
struct Chance(u64);

impl Chance {
    const fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// One of `things`.
    fn one<'a>(&mut self, things: &[&'a str]) -> &'a str {
        let count = u64::try_from(things.len()).unwrap_or(1);
        let index = usize::try_from(self.next() % count).unwrap_or(0);
        things[index]
    }

    /// One of `things` or none.
    fn maybe<'a>(&mut self, things: &[&'a str]) -> Option<&'a str> {
        (self.next() % 3 > 0).then(|| self.one(things))
    }
}

const NAMES: [&str; 9] = [
    "Kitchen",
    "kitchen",
    "Kitchen 2",
    "room0",
    "Küche",
    "Лампа",
    "",
    " x ",
    "\"\\\n",
];

/// Something an adapter or a person does. Whether the home lets them is not
/// the question here.
fn something_happens(home: &Home, chance: &mut Chance) {
    let identities = ["a", "b", "c", "d"];
    let identity = |of: Option<&str>| of.map(|id| ("test".to_owned(), id.to_owned()));
    let room = |chance: &mut Chance| {
        let rooms = home.areas().list();
        let ids: Vec<&str> = rooms.iter().map(|room| room.id.as_str()).collect();
        if ids.is_empty() {
            None
        } else {
            chance.maybe(&ids).map(str::to_owned)
        }
    };
    let entities = home.entities().list();
    let ids: Vec<&str> = entities
        .iter()
        .map(|entity| entity.entity_id.as_str())
        .collect();
    let devices = home.devices().list();
    match chance.next() % 8 {
        0..=2 => {
            let info = DeviceInfo {
                identifiers: (0..2)
                    .filter_map(|_| identity(chance.maybe(&identities)))
                    .collect(),
                connections: identity(chance.maybe(&identities)).into_iter().collect(),
                name: chance.maybe(&NAMES).map(str::to_owned),
                via_device: identity(chance.maybe(&identities)),
                suggested_area: chance.maybe(&NAMES).map(str::to_owned),
                ..DeviceInfo::default()
            };
            let new = NewEntity {
                platform: chance.one(&["one", "two"]).to_owned(),
                device: (chance.next() % 4 > 0).then_some(info),
                ..entity(
                    chance.one(&["light", "switch"]),
                    chance.one(&identities),
                    chance.one(&NAMES),
                )
            };
            let _ = home.add_entity(new, None);
        }
        3 => drop(home.areas().create(chance.one(&NAMES))),
        4 => {
            if let Some(id) = room(chance) {
                let _ = home.areas().rename(&id, chance.one(&NAMES));
            }
        }
        5 => {
            if let Some(id) = room(chance) {
                let _ = home.areas().remove(&id);
            }
        }
        6 if !ids.is_empty() => {
            let id = chance.one(&ids);
            let _ = home.entities().rename(id, chance.maybe(&NAMES));
            let _ = home.entities().set_area(id, room(chance).as_deref());
            if chance.next() % 2 == 0 {
                let _ = home.remove_entity(chance.one(&ids));
            }
            // An adapter takes out one of its own, and may add it again.
            if chance.next() % 2 == 0 {
                let own = home.own_entities(chance.one(&["one", "two"]));
                let _ = own.last().map(OwnEntity::remove);
            }
        }
        _ => {
            for device in devices {
                let _ = home.devices().rename(&device.id, chance.maybe(&NAMES));
                let _ = home.devices().set_area(&device.id, room(chance).as_deref());
            }
        }
    }
}

/// What a person sees of a home: rooms, devices, and entities with the device
/// they belong to. The ids of the devices are for one start.
fn all_of(home: &Home) -> Vec<String> {
    let devices = home.devices().list();
    let known_by = |id: &str| {
        let device = devices.iter().find(|device| device.id == id);
        device.map(|device| (device.identifiers.clone(), device.connections.clone()))
    };
    let rooms = home
        .areas()
        .list()
        .into_iter()
        .map(|room| format!("{room:?}"));
    let entities = home.entities().list().into_iter().map(|mut entity| {
        let device = entity.device_id.take().map(|id| known_by(&id));
        let name = home
            .states()
            .get(&entity.entity_id)
            .map(|state| state.name());
        format!("{entity:?} {device:?} {name:?}")
    });
    let mut seen: Vec<String> = devices
        .iter()
        .cloned()
        .map(|mut device| {
            let via = device.via_device_id.take().and_then(|id| known_by(&id));
            device.id.clear();
            format!("{device:?} {via:?}")
        })
        .collect();
    seen.sort();
    seen.extend(rooms);
    seen.extend(entities);
    seen
}

#[tokio::test]
async fn whatever_happens_the_next_start_knows_the_same_home() -> TestResult {
    for seed in 1..=60 {
        let scratch = Scratch::new()?;
        let mut chance = Chance(seed);
        for start in 0..4 {
            let home = scratch
                .home()
                .map_err(|error| format!("seed {seed}, start {start}: {error}"))?;
            for _ in 0..25 {
                something_happens(&home, &mut chance);
            }
            let before = all_of(&home);
            home.stop().await?;
            let home = scratch
                .home()
                .map_err(|error| format!("seed {seed}, start {start}: {error}"))?;
            assert_eq!(all_of(&home), before, "seed {seed}, start {start}");
            home.stop().await?;
        }
    }
    Ok(())
}

/// Home Assistant writes `unavailable` and the attribute `restored` for an
/// entity it knows and nobody has added yet (`write_unavailable_state`,
/// `helpers/entity_registry.py`).
#[tokio::test]
async fn an_entity_from_before_is_not_available_until_it_is_added_again() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let lamp = entity("light", "1", "Lamp");
    let id = home.add_entity(lamp.clone(), None)?;
    home.report(&id, "on", Attributes::new())?;
    home.stop().await?;

    let home = scratch.home()?;
    let state = home.states().get(&id).ok_or("no state")?;
    assert_eq!(state.state, "unavailable");
    let expected = [("friendly_name", json!("Lamp")), ("restored", json!(true))];
    assert_eq!(state.attributes, attributes(expected));
    // Nobody speaks for it yet.
    assert!(home.report(&id, "on", Attributes::new()).is_err());
    assert!(home.set_available(&id, true).is_err());

    // Its name can be changed, and it can be removed: the lamp is gone for good.
    home.entities().rename(&id, Some("Old lamp"))?;
    let state = home.states().get(&id).ok_or("no state")?;
    assert_eq!(
        (state.state.as_str(), state.name().as_str()),
        ("unavailable", "Old lamp")
    );
    assert_eq!(state.attributes["restored"], json!(true));

    home.add_entity(lamp, None)?;
    let state = home.states().get(&id).ok_or("no state")?;
    assert_eq!(state.state, "unknown");
    assert_eq!(
        state.attributes,
        attributes([("friendly_name", json!("Old lamp"))])
    );
    home.stop().await?;

    let home = scratch.home()?;
    home.remove_entity(&id)?;
    assert!(home.states().get(&id).is_none());
    home.stop().await?;
    assert_eq!(scratch.home()?.entities().list(), []);
    Ok(())
}

/// A lamp is off at the wall before the hub starts again and afterwards. Nothing
/// has happened to it, and a rule that says when it goes away says nothing. In
/// Home Assistant the first state of an entity is the one it has
/// (`add_to_platform_finish`, `helpers/entity.py`).
#[tokio::test]
async fn a_device_that_is_away_over_a_restart_has_not_changed() -> TestResult {
    let scratch = Scratch::new()?;
    let lamp = || entity("light", "1", "Lamp");
    let home = scratch.home()?;
    let own = home.add(lamp(), None)?;
    let looks = attributes([("effect_list", json!(["Candle"]))]);
    own.report("on", looks.clone())?;
    own.set_available(false)?;
    home.stop().await?;

    let home = scratch.home()?;
    let away: AutomationConfig = serde_json::from_value(json!({
        "id": "away",
        "triggers": [{ "platform": "state", "entity_id": "light.lamp", "to": "unavailable" }],
        "actions": [],
    }))?;
    home.automations().add(away)?;
    let (sender, heard) = channel();
    let hear = move |event: &Event| {
        let word = |name: &str| event.data[name]["state"].as_str().map(str::to_owned);
        // The rule has a state as well.
        if event.data["entity_id"] != "automation.away" {
            let _ = sender.send((word("old_state"), word("new_state")));
        }
    };
    let bus = home.bus();
    let _listening = bus.async_listen_dyn("state_changed", Arc::new(hear));
    let (control, mut asked) = notes();
    let own = home.add_unavailable(lamp(), control)?;
    let state = home.states().get("light.lamp").ok_or("it is not there")?;
    assert_eq!(state.state, "unavailable");
    assert_eq!(
        state.attributes.get("effect_list"),
        looks.get("effect_list")
    );
    // It is here again, and only its device is not.
    assert!(!state.attributes.contains_key("restored"));
    let on = || {
        let data = json!({ "entity_id": "light.lamp" });
        let services = home.services();
        services.call("light", "turn_on", Some(data), None, false)
    };
    on().await?;
    assert!(asked.try_recv().is_err());
    own.report("off", looks)?;
    on().await?;
    assert_eq!(asked.try_recv()?, Command::ON);
    // It was there, and its adapter adds it once more when it is not.
    home.add_unavailable(lamp(), None)?;
    home.add_unavailable(lamp(), None)?;
    // One that nobody knew yet.
    let new = home.add_unavailable(entity("light", "2", "New"), None)?;
    let new = new.id().ok_or("no id")?;
    assert!(home.states().is_state(&new, "unavailable"));
    let word = |word: &str| Some(word.to_owned());
    let heard: Vec<_> = heard.try_iter().collect();
    assert_eq!(
        heard,
        [
            (word("unavailable"), word("unavailable")),
            (word("unavailable"), word("off")),
            (word("off"), word("unavailable")),
            (None, word("unavailable")),
        ]
    );
    has_run(&home, "away", 1).await?;
    home.stop().await?;
    Ok(())
}

#[tokio::test]
async fn the_file_of_an_earlier_start_is_read_and_left_as_it_is() -> TestResult {
    let scratch = Scratch::new()?;
    write(scratch.path(), EVERYTHING)?;
    let home = scratch.home()?;
    let room = |id: &str| home.areas().get(id).map(|area| area.name);
    assert_eq!(room("hall").as_deref(), Some("Kitchen"));
    assert_eq!(room("kitchen").as_deref(), Some("Hall"));
    assert_eq!(room("living_room_2").as_deref(), Some("Büro"));

    let devices = home.devices().list();
    let bridge = devices
        .iter()
        .find(|device| device.name.is_none())
        .ok_or("no bridge")?;
    let lamp = devices
        .iter()
        .find(|device| device.name.is_some())
        .ok_or("no lamp")?;
    assert_eq!(devices.len(), 2);
    assert_eq!(lamp.via_device_id.as_ref(), Some(&bridge.id));
    assert_eq!(lamp.identifiers.len(), 2);
    assert_eq!(lamp.connections.len(), 1);
    assert_eq!(lamp.config_entries.len(), 2);
    assert_eq!(lamp.name.as_deref(), Some("Tasmota"));
    assert_eq!(lamp.name_by_user.as_deref(), Some("Reading lamp"));
    assert_eq!(lamp.manufacturer.as_deref(), Some("Example"));
    assert_eq!(lamp.model.as_deref(), Some("Bulb"));
    assert_eq!(lamp.sw_version.as_deref(), Some("1.2"));
    assert_eq!(lamp.hw_version.as_deref(), Some("3"));
    assert_eq!(lamp.serial_number.as_deref(), Some("4711"));
    assert_eq!(lamp.area_id.as_deref(), Some("kitchen"));

    let entities = home.entities().list();
    let ids: Vec<&str> = entities
        .iter()
        .map(|entity| entity.entity_id.as_str())
        .collect();
    assert_eq!(ids, ["light.tasmota", "sensor.tasmota_2", "switch.radio"]);
    assert_eq!(entities[0].device_id.as_ref(), Some(&lamp.id));
    assert_eq!(entities[0].name.as_deref(), Some("Lamp"));
    assert_eq!(entities[0].area_id.as_deref(), Some("living_room_2"));
    assert_eq!(entities[1].device_id.as_ref(), Some(&lamp.id));
    assert_eq!(entities[1].platform, "other");
    assert_eq!(entities[2].device_id, None);
    let name = |id| home.states().get(id).map(|state| state.name());
    assert_eq!(name("light.tasmota").as_deref(), Some("Lamp"));
    assert_eq!(name("sensor.tasmota_2").as_deref(), Some("Лампа"));
    assert_eq!(name("switch.radio").as_deref(), Some("radio"));

    // Nothing has changed, so nothing is written: not even in another form.
    let before = fs::metadata(scratch.path().join(FILE_NAME))?;
    home.stop().await?;
    let after = fs::metadata(scratch.path().join(FILE_NAME))?;
    assert_eq!(
        (after.ino(), after.mtime_nsec()),
        (before.ino(), before.mtime_nsec())
    );
    assert_eq!(
        fs::read_to_string(scratch.path().join(FILE_NAME))?,
        EVERYTHING
    );
    Ok(())
}

/// A person may have looked after the file: the lists are in another order,
/// everything is in one line, and there is a blank around a name.
#[tokio::test]
async fn a_file_that_says_the_same_in_another_way_is_left_as_it_is() -> TestResult {
    let mut content: Value = serde_json::from_str(EVERYTHING)?;
    for list in ["rooms", "devices"] {
        if let Some(list) = content[list].as_array_mut() {
            list.reverse();
        }
    }
    content["rooms"][0]["name"] = json!(" Büro ");
    let content = content.to_string();
    let scratch = Scratch::new()?;
    write(scratch.path(), &content)?;
    let home = scratch.home()?;
    assert_eq!(
        home.areas().get("living_room_2").ok_or("no room")?.name,
        "Büro"
    );
    assert_eq!(home.entities().list().len(), 3);
    home.stop().await?;
    assert_eq!(fs::read_to_string(scratch.path().join(FILE_NAME))?, content);
    Ok(())
}

/// The file is what the documentation of the crate says it is, and what the
/// program writes it can read.
#[tokio::test]
async fn a_change_is_written_in_the_form_the_file_was_read_in() -> TestResult {
    let scratch = Scratch::new()?;
    write(scratch.path(), EVERYTHING)?;
    let home = scratch.home()?;
    home.areas().rename("living_room_2", "Office")?;
    home.stop().await?;

    let mut expected: Value = serde_json::from_str(EVERYTHING)?;
    expected["rooms"][2]["name"] = json!("Office");
    let written = fs::read_to_string(scratch.path().join(FILE_NAME))?;
    assert_eq!(serde_json::from_str::<Value>(&written)?, expected);
    // For a person who looks into it: one thing to a line.
    assert!(written.lines().count() > 20, "{written}");
    assert_eq!(
        scratch
            .home()?
            .areas()
            .get("living_room_2")
            .ok_or("no room")?
            .name,
        "Office"
    );
    Ok(())
}

/// Whatever is in the file about a lamp that is not in the home, it gets back.
#[tokio::test]
async fn what_the_file_says_was_removed_comes_back_as_it_was() -> TestResult {
    let scratch = Scratch::new()?;
    write(scratch.path(), WITH_REMOVED)?;
    let home = scratch.home()?;
    assert_eq!(home.entities().list(), []);
    assert_eq!(home.devices().list(), []);
    assert!(home.states().all(None).is_empty());
    home.stop().await?;
    let path = scratch.path().join(FILE_NAME);
    assert_eq!(fs::read_to_string(&path)?, WITH_REMOVED);

    let home = scratch.home()?;
    for new in both_of_the_lamp() {
        home.add(new, None)?;
    }
    let devices = home.devices().list();
    assert_eq!(devices.len(), 1, "{devices:#?}");
    assert_eq!(devices[0].name_by_user.as_deref(), Some("Reading lamp"));
    assert_eq!(devices[0].area_id.as_deref(), Some("kitchen"));
    let entities = home.entities().list();
    let as_it_was: Vec<(&str, Option<&str>, Option<&str>)> = entities
        .iter()
        .map(|one| {
            let (name, room) = (one.name.as_deref(), one.area_id.as_deref());
            (&*one.entity_id, name, room)
        })
        .collect();
    let light = ("light.tasmota", Some("Lamp"), Some("kitchen"));
    assert_eq!(as_it_was, [light, ("switch.tasmota_2", None, None)]);
    Ok(())
}

/// The file says it in the form it is read in, for as long as something is
/// out of the home. Otherwise it is one of version 1, which a program from
/// before can read as well.
#[tokio::test]
async fn a_file_says_what_was_removed_until_it_is_back() -> TestResult {
    let scratch = Scratch::new()?;
    let version = || -> Result<Value, TestError> {
        let written = fs::read_to_string(scratch.path().join(FILE_NAME))?;
        Ok(serde_json::from_str::<Value>(&written)?["version"].clone())
    };
    let home = scratch.home()?;
    home.areas().create("Kitchen")?;
    let [mut light, mut switch] = both_of_the_lamp();
    light.name = "Tasmota".to_owned();
    switch.name = "Tasmota 2".to_owned();
    let light = home.add(light, None)?;
    let switch = home.add(switch, None)?;
    home.entities().rename("light.tasmota", Some("Lamp"))?;
    home.entities().set_area("light.tasmota", Some("kitchen"))?;
    let device = home.devices().list()[0].id.clone();
    home.devices().rename(&device, Some("Reading lamp"))?;
    home.devices().set_area(&device, Some("kitchen"))?;
    home.stop().await?;
    assert_eq!(version()?, json!(1));

    let home = scratch.home()?;
    for own in home.own_entities("test") {
        own.remove()?;
    }
    home.stop().await?;
    let written = fs::read_to_string(scratch.path().join(FILE_NAME))?;
    let expected: Value = serde_json::from_str(WITH_REMOVED)?;
    assert_eq!(serde_json::from_str::<Value>(&written)?, expected);

    let home = scratch.home()?;
    for new in both_of_the_lamp() {
        home.add(new, None)?;
    }
    home.stop().await?;
    assert_eq!(version()?, json!(1));
    drop((light, switch));
    Ok(())
}

/// A person has looked after the file. Nothing that is only remembered keeps a
/// home from starting: what makes no sense is left out when it is used.
#[tokio::test]
async fn something_remembered_that_cannot_be_is_no_damage() -> TestResult {
    let with = |from: &str, to: &str| {
        assert!(WITH_REMOVED.contains(from), "{from}");
        WITH_REMOVED.replace(from, to)
    };
    for (case, content, id) in [
        (
            "a room that is not there",
            with("\"room\": \"kitchen\"", "\"room\": \"cellar\""),
            "light.tasmota",
        ),
        (
            "an id that is none",
            with("light.tasmota", "light.The Lamp"),
            "light.the_lamp",
        ),
        (
            "an id without a domain",
            with("light.tasmota", "tasmota"),
            "light.desk",
        ),
        (
            "an id with nothing behind the dot",
            with("light.tasmota", "light."),
            "light.desk",
        ),
        (
            "an id with only signs behind the dot",
            with("light.tasmota", "light.?!"),
            "light.desk",
        ),
        (
            "one twice, of which the last counts",
            with("switch.tasmota_2", "light.night").replace("lamp-2", "lamp-1"),
            "light.night",
        ),
    ] {
        let scratch = Scratch::new()?;
        write(scratch.path(), &content)?;
        for start in 0..2 {
            let home = scratch
                .home()
                .map_err(|error| format!("{case}, start {start}: {error}"))?;
            let [light, _] = both_of_the_lamp();
            let light = home.add(light, None)?;
            assert_eq!(light.id().as_deref(), Some(id), "{case}, start {start}");
            home.stop().await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn the_file_is_for_its_owner_only() -> TestResult {
    let scratch = Scratch::new()?;
    // The folder is made if it is not there, for its owner only as well.
    let data_dir = scratch.path().join("home").join("data");
    let home = Home::start(HomeConfig {
        data_dir: data_dir.clone(),
    })?;
    home.areas().create("Kitchen")?;
    home.stop().await?;
    assert_eq!(files(&data_dir)?, [FILE_NAME]);
    let mode =
        |path: &Path| Ok::<_, std::io::Error>(fs::metadata(path)?.permissions().mode() & 0o777);
    assert_eq!(mode(&data_dir.join(FILE_NAME))?, 0o600);
    assert_eq!(mode(&data_dir)?, 0o700);
    Ok(())
}

#[tokio::test]
async fn a_file_that_others_may_read_becomes_private_again() -> TestResult {
    let scratch = Scratch::new()?;
    write(scratch.path(), EVERYTHING)?;
    let path = scratch.path().join(FILE_NAME);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
    let home = scratch.home()?;
    home.stop().await?;
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
    let written: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
    assert_eq!(written, serde_json::from_str::<Value>(EVERYTHING)?);
    Ok(())
}

#[tokio::test]
async fn a_new_home_has_no_file_until_it_knows_something() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    assert_eq!(home.areas().list(), []);
    assert_eq!(home.devices().list(), []);
    assert_eq!(home.entities().list(), []);
    home.stop().await?;
    assert_eq!(files(scratch.path())?, [] as [String; 0]);
    Ok(())
}

/// States are not kept, so a report is no reason to write; neither is
/// something that is as it was before.
#[tokio::test]
async fn nothing_is_written_when_nothing_has_changed() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut lamp = entity("light", "1", "Lamp");
    lamp.device = Some(device("lamp"));
    home.add_entity(lamp.clone(), None)?;
    let kitchen = home.areas().create("Kitchen")?;
    home.stop().await?;
    let path = scratch.path().join(FILE_NAME);
    let before = (fs::metadata(&path)?.ino(), fs::read(&path)?);

    let home = scratch.home()?;
    let id = home.add_entity(lamp, None)?;
    home.report(&id, "on", attributes([("brightness", json!(3))]))?;
    home.set_available(&id, false)?;
    home.entities().rename(&id, None)?;
    home.entities().set_area(&id, None)?;
    home.areas().rename(&kitchen.id, "Kitchen")?;
    home.stop().await?;
    assert_eq!((fs::metadata(&path)?.ino(), fs::read(&path)?), before);
    Ok(())
}

#[test]
fn a_change_is_on_the_disk_soon_and_without_a_stop() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let path = scratch.path().join(FILE_NAME);
    for name in ["Kitchen", "Hall"] {
        home.areas().create(name)?;
        let begun = Instant::now();
        while !fs::read_to_string(&path).is_ok_and(|text| text.contains(name)) {
            if begun.elapsed() > WAIT {
                return Err(format!("`{name}` is not in the file").into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    // Never a file in part, nor one that is left over.
    assert_eq!(files(scratch.path())?, [FILE_NAME]);
    Ok(())
}

#[tokio::test]
async fn what_an_interrupted_write_has_left_is_no_problem() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    home.areas().create("Kitchen")?;
    home.stop().await?;
    // The name a file has until it is whole.
    let unfinished = scratch.path().join(format!(".{FILE_NAME}.unfinished"));
    fs::write(&unfinished, "{ \"version\": 1, \"rooms\": [")?;

    let home = scratch.home()?;
    assert_eq!(home.areas().list().len(), 1);
    home.areas().create("Hall")?;
    home.stop().await?;
    assert_eq!(files(scratch.path())?, [FILE_NAME]);
    assert_eq!(scratch.home()?.areas().list().len(), 2);
    Ok(())
}

// ---- files a home does not start with ----------------------------------------------------

/// `EVERYTHING` with `from` replaced by `to`, which must be in it.
fn with(from: &str, to: &str) -> Result<String, TestError> {
    if !EVERYTHING.contains(from) {
        return Err(format!("`{from}` is not in the file").into());
    }
    Ok(EVERYTHING.replacen(from, to, 1))
}

/// Each of the files `cases` stops the start with a message that names it,
/// and is left as it is.
fn expect_damage<const N: usize>(cases: [(&str, String); N]) -> TestResult {
    for (case, content) in cases {
        let scratch = Scratch::new()?;
        write(scratch.path(), &content)?;
        let error = refused(&scratch).map_err(|error| format!("{case}: {error}"))?;
        assert!(
            matches!(error, HomeError::Damaged { .. }),
            "{case}: {error}"
        );
        // It says which file, and what a person can do.
        let message = error.to_string();
        let path = scratch.path().join(FILE_NAME);
        assert!(
            message.contains(&*path.to_string_lossy()),
            "{case}: {message}"
        );
        assert!(message.contains("delete the file"), "{case}: {message}");
        // The ids of the devices go with it, and automations go by those.
        assert!(
            message
                .ends_with("your automations may switch other devices until you have checked them"),
            "{case}: {message}"
        );
        assert_eq!(fs::read_to_string(&path)?, content, "{case}");
        assert_eq!(files(scratch.path())?, [FILE_NAME], "{case}");
    }
    Ok(())
}

#[test]
fn a_damaged_file_stops_the_start_and_is_left_alone() -> TestResult {
    let empty = r#"{"version":1,"rooms":[],"devices":[],"entities":[]}"#;
    expect_damage([
        ("nothing", String::new()),
        ("no JSON", "names and rooms".to_owned()),
        ("a half", EVERYTHING[..EVERYTHING.len() / 2].to_owned()),
        ("more after the end", format!("{EVERYTHING}}}")),
        ("another thing", "[]".to_owned()),
        ("no version", with("\"version\": 1,", "")?),
        ("version 0", with("\"version\": 1", "\"version\": 0")?),
        (
            "a version in words",
            with("\"version\": 1", "\"version\": \"1\"")?,
        ),
        ("no rooms", empty.replace(r#""rooms":[],"#, "")),
        (
            "an unknown field",
            with("\"rooms\"", "\"scenes\": [], \"rooms\"")?,
        ),
        (
            "an unknown field of a device",
            with("\"sw_version\"", "\"color\"")?,
        ),
        (
            "an unknown field of something that was removed",
            WITH_REMOVED.replace(
                "\"unique_id\": \"lamp-2\"",
                "\"unique_id\": \"\", \"icon\": \"\"",
            ),
        ),
    ])?;
    // The ones they were made from are whole.
    for whole in [EVERYTHING, WITH_REMOVED, empty] {
        let scratch = Scratch::new()?;
        write(scratch.path(), whole)?;
        scratch.home()?;
    }
    Ok(())
}

/// Somebody has written a name into the file, and a comma too many. The message says
/// where to look, if there is more than one line.
#[test]
fn a_mistake_in_the_file_is_said_with_its_line() -> TestResult {
    let hall = "\"name\": \"Hall\"";
    let beginning: Vec<&str> = EVERYTHING.lines().take(9).collect();
    for (content, line) in [
        (with(hall, &format!("{hall},"))?, Some(5)),
        // One behind the last field is found when the reader is past it.
        ("{\n\"version\": 1,\n}\n".to_owned(), Some(3)),
        (with("\"model\"", "\"colour\"")?, Some(21)),
        (beginning.join("\n"), Some(9)),
        (String::new(), None),
        ("{\"version\": 1,}\n".to_owned(), None),
        // Nothing is wrong with any line of this one.
        (with("\"id\": \"hall\"", "\"id\": \"kitchen\"")?, None),
    ] {
        let scratch = Scratch::new()?;
        write(scratch.path(), &content)?;
        let said = refused(&scratch)?.to_string();
        let there = line.map(|line| format!(" near line {line} — correct it there, "));
        let there = there.unwrap_or_else(|| " — ".to_owned());
        let expected = format!("are damaged{there}put a saved copy back, or delete the file");
        assert!(said.contains(&expected), "{content}: {said}");
    }
    Ok(())
}

#[test]
fn rooms_that_cannot_be_are_damage() -> TestResult {
    let (hall, kitchen) = ("\"id\": \"hall\"", "\"name\": \"Hall\"");
    expect_damage([
        ("two with one id", with(hall, "\"id\": \"kitchen\"")?),
        ("an id that is none", with(hall, "\"id\": \"The hall\"")?),
        ("no id", with(hall, "\"id\": \"\"")?),
        ("no name", with(kitchen, "\"name\": \"\"")?),
    ])
}

/// Which names are one has changed before and may change again. A file that was
/// all right does not become damaged by that.
#[tokio::test]
async fn rooms_with_one_name_in_the_file_are_as_they_were() -> TestResult {
    for (one, other) in [("Kat 1", "Kat1"), ("Hall", "HALL"), ("Büro", "Buro")] {
        let scratch = Scratch::new()?;
        let rooms = json!([{ "id": "first", "name": one }, { "id": "second", "name": other }]);
        let content = json!({ "version": 1, "rooms": rooms, "devices": [], "entities": [] });
        let content = content.to_string();
        write(scratch.path(), &content)?;
        let home = scratch.home()?;
        let names: Vec<_> = home.areas().list().into_iter().map(|r| r.name).collect();
        assert_eq!(names, [one, other]);
        home.stop().await?;
        assert_eq!(fs::read_to_string(scratch.path().join(FILE_NAME))?, content);
    }
    Ok(())
}

#[test]
fn devices_that_cannot_be_are_damage() -> TestResult {
    let bridge = "\"via\": [\"test\", \"bridge\"]";
    let lamp = "[\"test\", \"lamp-before\"]";
    expect_damage([
        (
            "one that nothing tells from others",
            with("[\"test\", \"bridge\"]", "")?,
        ),
        (
            "two with one identifier",
            with(lamp, "[\"test\", \"bridge\"]")?,
        ),
        (
            "one of no platform",
            with("\"platforms\": [\"test\"]", "\"platforms\": []")?,
        ),
        (
            "in a room that is not there",
            with("\"room\": \"kitchen\"", "\"room\": \"cellar\"")?,
        ),
        (
            "behind one that is not there",
            with(bridge, "\"via\": [\"test\", \"other\"]")?,
        ),
        (
            "behind itself",
            with(bridge, "\"via\": [\"test\", \"lamp\"]")?,
        ),
    ])
}

#[test]
fn entities_that_cannot_be_are_damage() -> TestResult {
    let radio = |id: &str| {
        with(
            "\"entity_id\": \"switch.radio\"",
            &format!("\"entity_id\": \"{id}\""),
        )
    };
    // One is in the file twice, or under two ids.
    let twice = |id: &str| -> Result<String, TestError> {
        let mut content: Value = serde_json::from_str(EVERYTHING)?;
        let radio = content["entities"][0].clone();
        let mut other = radio.clone();
        other["entity_id"] = json!(id);
        content["entities"] = json!([radio, other]);
        Ok(content.to_string())
    };
    expect_damage([
        ("an id without a domain", radio("radio")?),
        ("an id with capitals", radio("switch.Radio")?),
        ("an id with nothing behind the dot", radio("switch.")?),
        ("a domain that is none", radio("sw itch.radio")?),
        ("the id of another one", radio("light.tasmota")?),
        ("one twice", twice("switch.radio")?),
        ("one under two ids", twice("switch.other")?),
        (
            "no unique id",
            with("\"unique_id\": \"radio\"", "\"unique_id\": \"\"")?,
        ),
        (
            "in a room that is not there",
            with("\"room\": \"living_room_2\"", "\"room\": \"cellar\"")?,
        ),
    ])
}

#[test]
fn a_file_of_a_newer_version_stops_the_start_and_is_left_alone() -> TestResult {
    // Whatever such a file looks like.
    let newer = r#"{ "things": { "a": [1, null] }, "version": 4 }"#;
    for content in [
        newer.to_owned(),
        with("\"version\": 1", "\"version\": 4000000000000")?,
    ] {
        let scratch = Scratch::new()?;
        write(scratch.path(), &content)?;
        let error = refused(&scratch)?;
        assert!(matches!(error, HomeError::Newer { .. }), "{error}");
        let message = error.to_string();
        let path = scratch.path().join(FILE_NAME);
        assert!(message.contains(&*path.to_string_lossy()), "{message}");
        assert!(message.contains("newer version"), "{message}");
        assert_eq!(fs::read_to_string(&path)?, content);
    }
    Ok(())
}

#[test]
fn something_else_in_the_place_of_the_file_stops_the_start() -> TestResult {
    let scratch = Scratch::new()?;
    fs::create_dir(scratch.path().join(FILE_NAME))?;
    let error = refused(&scratch)?;
    assert!(matches!(error, HomeError::Damaged { .. }), "{error}");
    Ok(())
}

#[test]
fn a_data_folder_that_cannot_be_used_stops_the_start() -> TestResult {
    let scratch = Scratch::new()?;
    // A file is in the way.
    let file = scratch.path().join("file");
    fs::write(&file, "")?;
    for data_dir in [file.clone(), file.join("home")] {
        let error = Home::start(HomeConfig {
            data_dir: data_dir.clone(),
        })
        .err()
        .ok_or("the home has started")?;
        assert!(matches!(error, HomeError::Folder { .. }), "{error}");
        let message = error.to_string();
        assert!(message.contains(&*data_dir.to_string_lossy()), "{message}");
    }
    assert_eq!(fs::read_to_string(&file)?, "");
    Ok(())
}

/// The sentences are for the person at the hub (Charter §6.3).
#[test]
fn what_a_home_that_does_not_start_says_is_free_of_technical_words() -> TestResult {
    let scratch = Scratch::new()?;
    let path = scratch.path().join(FILE_NAME);
    write(scratch.path(), "")?;
    let damaged = refused(&scratch)?;
    write(scratch.path(), "{\"version\":9}")?;
    let newer = refused(&scratch)?;
    let folder = Home::start(HomeConfig {
        data_dir: path.clone(),
    });
    let folder = folder.err().ok_or("the home has started")?;
    for error in [damaged, newer, folder] {
        // But for the name of the file, which is what it is.
        let sentence = error
            .to_string()
            .replace(&*path.to_string_lossy(), "")
            .to_ascii_lowercase();
        for word in [
            "json", "registry", "entity", "entities", "area", "parse", "schema", "null", "config",
        ] {
            assert!(!sentence.contains(word), "`{word}` in: {sentence}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_stop_that_cannot_save_says_so() -> TestResult {
    let scratch = Scratch::new()?;
    let data_dir = scratch.path().join("home");
    let home = Home::start(HomeConfig {
        data_dir: data_dir.clone(),
    })?;
    // The folder is gone, and something else has its name.
    fs::remove_dir_all(&data_dir)?;
    fs::write(&data_dir, "")?;
    home.areas().create("Kitchen")?;
    let error = home.stop().await.err().ok_or("it was saved")?;
    assert!(matches!(error, HomeError::NotSaved { .. }), "{error}");
    let path = data_dir.join(FILE_NAME);
    assert!(
        error.to_string().contains(&*path.to_string_lossy()),
        "{error}"
    );
    Ok(())
}
