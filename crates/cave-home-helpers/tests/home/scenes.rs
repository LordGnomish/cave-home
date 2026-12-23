// SPDX-License-Identifier: Apache-2.0
//! Scenes in a running home.

use crate::support::{Lived, TestResult, config, for_entity, until};
use cave_home_hub::command::{Color, Cover, Percent, TurnOff, TurnOn};
use cave_home_hub::{Attributes, BoxFuture, Command, Control, ControlError, Home, NewEntity};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// A lamp that does what it is asked for, and notes that it was asked.
struct Lamp {
    home: Home,
    id: Mutex<String>,
    asked: Mutex<Vec<String>>,
}

impl Control for Lamp {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let asked = format!("{command:?}");
            let state = if asked.starts_with("TurnOff") {
                "off"
            } else {
                "on"
            };
            self.asked.lock().push(state.to_owned());
            let id = self.id.lock().clone();
            let reported = self.home.report(&id, state, Attributes::new());
            reported.map_err(|error| ControlError::Unreachable(error.to_string()))
        })
    }
}

fn lamp(home: &Home, name: &str) -> Result<Arc<Lamp>, crate::support::TestError> {
    let lamp = Arc::new(Lamp {
        home: home.clone(),
        id: Mutex::default(),
        asked: Mutex::default(),
    });
    let entity = NewEntity {
        platform: "test".to_owned(),
        unique_id: name.to_owned(),
        domain: "light".to_owned(),
        name: name.to_owned(),
        device: None,
    };
    let id = home.add_entity(entity, Some(lamp.clone()))?;
    home.report(&id, "on", Attributes::new())?;
    *lamp.id.lock() = id;
    Ok(lamp)
}

const HOME: &str = r#"
input_boolean:
  film:
input_number:
  loud: {min: 0, max: 10}
timer:
  fan: {duration: 60}
scene:
  - name: Film
    entities:
      light.wall: off
      light.floor: on
      light.not_there: on
      sensor.outside: "5"
      input_boolean.film: on
      input_number.loud: {state: "7"}
      timer.fan: {state: active, duration: "0:02:00"}
"#;

#[tokio::test]
async fn a_scene_asks_the_devices_and_leaves_alone_what_is_right() -> TestResult {
    let lived = Lived::new(HOME)?;
    let (wall, floor) = (lamp(&lived.home, "Wall")?, lamp(&lived.home, "Floor")?);
    lived.rules(
        r#"
- alias: "Film"
  triggers:
    - trigger: state
      entity_id: input_boolean.film
      to: "off"
  actions:
    - action: scene.turn_on
      target: {entity_id: scene.film}
"#,
    )?;
    lived
        .call("scene.turn_on", for_entity("scene.film"))
        .await?;
    assert_eq!(lived.state("light.wall").as_deref(), Some("off"));
    assert_eq!(lived.state("input_number.loud").as_deref(), Some("7.0"));
    assert_eq!(lived.state("timer.fan").as_deref(), Some("active"));
    assert_eq!(lived.attribute("timer.fan", "duration"), json!("0:02:00"));
    assert_eq!(*wall.asked.lock(), ["off"]);
    assert_eq!(*floor.asked.lock(), Vec::<String>::new());
    // A second time nothing has to be done.
    lived
        .call("scene.turn_on", for_entity("scene.film"))
        .await?;
    assert_eq!(*wall.asked.lock(), ["off"]);
    // A rule turns it on as well.
    lived
        .call("light.turn_on", for_entity("light.wall"))
        .await?;
    lived
        .call("input_boolean.turn_off", for_entity("input_boolean.film"))
        .await?;
    lived.becomes("input_boolean.film", "on").await?;
    until("the wall is dark", || wall.asked.lock().len() == 3).await?;
    lived.stop().await
}

/// How it is now, for a while, and back.
#[tokio::test]
async fn a_scene_of_the_moment_brings_everything_back() -> TestResult {
    let lived = Lived::new(HOME)?;
    let wall = lamp(&lived.home, "Wall")?;
    let data = json!({"entity_id": "input_number.loud", "value": 3});
    lived.call("input_number.set_value", data).await?;
    let data = json!({
        "scene_id": "before",
        "snapshot_entities": ["light.wall", "input_number.loud", "light.not_there"],
    });
    lived.call("scene.create", data.clone()).await?;
    assert_eq!(lived.state("scene.before").as_deref(), Some("unknown"));
    let entities = json!(["input_number.loud", "light.wall"]);
    assert_eq!(lived.attribute("scene.before", "entity_id"), entities);

    let film = json!({"entities": {"light.wall": "off", "input_number.loud": "9"}});
    lived.call("scene.apply", film).await?;
    assert_eq!(lived.state("light.wall").as_deref(), Some("off"));
    // What is in no file is not lost with a new file.
    lived.helpers.reload(config(HOME)?)?;
    lived
        .call("scene.turn_on", for_entity("scene.before"))
        .await?;
    assert_eq!(*wall.asked.lock(), ["off", "on"]);
    assert_eq!(lived.state("input_number.loud").as_deref(), Some("3.0"));

    // The same name again is another scene, and one of a file stays.
    let empty = json!({"scene_id": "before", "entities": {"light.wall": "off"}});
    lived.call("scene.create", empty).await?;
    let entities = json!(["light.wall"]);
    assert_eq!(lived.attribute("scene.before", "entity_id"), entities);
    let film = json!({"scene_id": "film", "entities": {"light.wall": "off"}});
    lived.call("scene.create", film).await?;
    assert_eq!(
        lived
            .attribute("scene.film", "entity_id")
            .as_array()
            .map(Vec::len),
        Some(7)
    );

    let refused = lived.call("scene.delete", for_entity("scene.film")).await;
    let said = refused.err().map(|error| error.to_string());
    let expected = "scene.film: no service has made this scene, so none can delete it";
    assert_eq!(said.as_deref(), Some(expected));
    lived
        .call("scene.delete", for_entity("scene.before"))
        .await?;
    assert_eq!(lived.state("scene.before"), None);

    // One that is left ends with the home, and nobody writes down when it was
    // turned on.
    lived.call("scene.create", data).await?;
    let lived = lived.restart(HOME, Duration::ZERO).await?;
    assert_eq!(lived.state("scene.before"), None);
    let kept = std::fs::read_to_string(lived.scratch.path().join(cave_home_helpers::FILE_NAME))?;
    assert!(
        kept.contains("scene.film") && !kept.contains("before"),
        "{kept}"
    );
    lived.stop().await
}

#[tokio::test]
async fn a_call_that_makes_no_sense_is_refused() -> TestResult {
    let lived = Lived::new(HOME)?;
    for (service, data, said) in [
        (
            "scene.apply",
            json!({}),
            "scene.apply needs `entities`, each with a state",
        ),
        (
            "scene.create",
            json!({"scene_id": "a"}),
            "scene.create needs `entities` or `snapshot_entities`",
        ),
        (
            "scene.create",
            json!({"scene_id": "a", "entities": {"light.a": "on"}, "snapshot_entities": "light.a"}),
            "scene.create has `light.a` in `entities` and in `snapshot_entities`",
        ),
        (
            "scene.create",
            json!({"scene_id": "Not this", "entities": {"light.a": "on"}}),
            "scene.create takes small letters, digits and `_` for `scene_id`, not \"Not this\"",
        ),
    ] {
        let refused = lived.call(service, data).await.err();
        let refused = refused.map(|error| error.to_string());
        let expected = format!("service validation error: {said}");
        assert_eq!(refused, Some(expected));
    }
    lived.stop().await
}

/// The power fails while there is a scene that a service has made. Nobody
/// needs it after the start.
#[tokio::test]
async fn a_scene_of_the_moment_does_not_outlive_a_power_failure() -> TestResult {
    let lived = Lived::new(HOME)?;
    let data: Value = json!({"scene_id": "before", "snapshot_entities": ["input_number.loud"]});
    lived.call("scene.create", data).await?;
    let path = lived.home.file_path().to_owned();
    let is_written = || std::fs::read_to_string(&path).is_ok_and(|text| text.contains("made:"));
    until("the home has written it down", is_written).await?;
    let scratch = crate::support::Scratch::new()?;
    std::fs::copy(&path, scratch.path().join(cave_home_hub::FILE_NAME))?;
    let after = Lived::with(HOME, crate::support::monday(), scratch)?;
    assert_eq!(after.state("scene.before"), None);
    assert!(after.home.entities().get("scene.before").is_none());
    after.stop().await?;
    lived.stop().await
}

/// A device that only notes what it is asked for.
struct Notes(Arc<Mutex<Vec<Command>>>);

impl Control for Notes {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        self.0.lock().push(command);
        Box::pin(async { Ok(()) })
    }
}

/// Colours, the time a change takes and the position of a cover go to the
/// devices through the services of the home.
#[tokio::test]
async fn colours_and_positions_reach_the_devices() -> TestResult {
    let lived = Lived::new(
        "scene:\n  - name: Film\n    entities:\n      light.wall: {state: on, brightness: 51, \
         color_mode: xy, xy_color: [0.3, 0.4]}\n      light.floor: off\n      cover.blind: \
         {state: open, current_position: 30}\n",
    )?;
    let mut asked = Vec::new();
    for (domain, name, state, attributes) in [
        (
            "light",
            "wall",
            "off",
            json!({"supported_color_modes": ["xy"], "supported_features": 32}),
        ),
        (
            "light",
            "floor",
            "on",
            json!({"supported_color_modes": ["brightness"], "supported_features": 32}),
        ),
        (
            "cover",
            "blind",
            "closed",
            json!({"supported_features": 15, "current_position": 0}),
        ),
    ] {
        let notes = Arc::new(Mutex::default());
        let entity = NewEntity {
            platform: "test".to_owned(),
            unique_id: name.to_owned(),
            domain: domain.to_owned(),
            name: name.to_owned(),
            device: None,
        };
        let control = Arc::new(Notes(notes.clone()));
        let id = lived.home.add_entity(entity, Some(control))?;
        let attributes = serde_json::from_value(attributes)?;
        lived.home.report(&id, state, attributes)?;
        asked.push(notes);
    }
    let data = json!({"entity_id": "scene.film", "transition": 2});
    lived.call("scene.turn_on", data).await?;
    let transition = Some(Duration::from_secs(2));
    let wall = Command::TurnOn(TurnOn {
        brightness: std::num::NonZeroU8::new(51),
        color: Some(Color::Xy(0.3, 0.4)),
        transition,
        ..TurnOn::default()
    });
    assert_eq!(*asked[0].lock(), [wall]);
    let floor = Command::TurnOff(TurnOff {
        transition,
        ..TurnOff::default()
    });
    assert_eq!(*asked[1].lock(), [floor]);
    let half = Percent::new(30).ok_or("no percent")?;
    assert_eq!(*asked[2].lock(), [Command::Cover(Cover::Position(half))]);
    lived.stop().await
}

/// Devices have scenes as well, and the same service turns on both kinds.
#[tokio::test]
async fn the_scenes_of_devices_go_on_as_before() -> TestResult {
    let lived = Lived::new(HOME)?;
    let notes = Arc::new(Mutex::default());
    let entity = NewEntity {
        platform: "test".to_owned(),
        unique_id: "1".to_owned(),
        domain: "scene".to_owned(),
        name: "Sunset".to_owned(),
        device: None,
    };
    let control = Arc::new(Notes(notes.clone()));
    let sunset = lived.home.add_entity(entity, Some(control))?;
    let both = json!({"entity_id": [sunset, "scene.film"], "transition": 1});
    lived.call("scene.turn_on", both.clone()).await?;
    assert_eq!(
        *notes.lock(),
        [Command::Activate(Some(Duration::from_secs(1)))]
    );
    assert_eq!(lived.state("input_boolean.film").as_deref(), Some("on"));
    // Those that no service has made stay when all are deleted.
    lived
        .call("scene.delete", json!({"entity_id": "all"}))
        .await?;
    assert!(lived.state("scene.film").is_some() && lived.state(&sunset).is_some());
    // And without the helpers that of the device is still there.
    lived.helpers.stop().await?;
    let services = lived.home.services();
    services
        .call("scene", "turn_on", Some(both), None, false)
        .await?;
    assert_eq!(notes.lock().len(), 2);
    assert!(!services.has_service("scene", "delete"));
    lived.home.stop().await?;
    Ok(())
}
