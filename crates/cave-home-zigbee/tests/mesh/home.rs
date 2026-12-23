// SPDX-License-Identifier: Apache-2.0
//! The devices in the home: what the family sees of them, what it can ask of
//! them, and what the home does by itself when a button is pressed.

use crate::devices::Device;
use crate::stick::Stick;
use crate::support::{Scratch, TestError, TestResult, add, is_so, start, until, waiting};
use cave_home_automation::rules;
use cave_home_hub::{Home, HomeConfig, State};
use cave_home_zigbee::home::Zigbee;
use cave_home_zigbee::mesh::{Eui64, Mesh};
use serde_json::{Value, json};

const LAMP: u64 = 0x0200_0000_0000_00a1;
const PLUG: u64 = 0x0200_0000_0000_00a2;
const BUTTON: u64 = 0x0200_0000_0000_00a3;
const CLIMATE: u64 = 0x0200_0000_0000_00b1;
const SENSOR: u64 = 0x0200_0000_0000_00b2;
const ROOM: u64 = 0x0200_0000_0000_00b3;

/// A home with a stick in it.
struct House {
    stick: Stick,
    mesh: Mesh,
    home: Home,
    zigbee: Zigbee,
}

impl House {
    async fn new(scratch: &Scratch, devices: Vec<Device>) -> Result<Self, TestError> {
        Self::with(Stick::new(14).await?, scratch, devices).await
    }

    async fn with(
        stick: Stick,
        scratch: &Scratch,
        devices: Vec<Device>,
    ) -> Result<Self, TestError> {
        let mesh = start(&stick, scratch).await?;
        let home = Home::start(HomeConfig {
            data_dir: scratch.path().to_owned(),
        })?;
        let zigbee = Zigbee::start(home.clone(), mesh.clone());
        add(&stick, &mesh, devices).await?;
        Ok(Self {
            stick,
            mesh,
            home,
            zigbee,
        })
    }

    async fn stop(self) -> Result<Stick, TestError> {
        self.zigbee.stop().await;
        self.mesh.stop().await?;
        self.home.stop().await?;
        Ok(self.stick)
    }

    fn state(&self, entity: &str) -> Option<State> {
        self.home.states().get(entity)
    }

    async fn until_it_is(&self, entity: &str, state: &str) -> Result<State, TestError> {
        let found = until(entity, || {
            self.state(entity).filter(|found| found.state == state)
        });
        found.await.map_err(|error| {
            let now = self.state(entity).map(|state| state.state);
            format!("{error}: {state} expected, it is {now:?}").into()
        })
    }

    async fn until_it_has(&self, entity: &str, name: &str, value: &Value) -> TestResult {
        is_so(&format!("{entity} has {name} {value}"), || {
            self.state(entity)
                .is_some_and(|state| state.attributes.get(name) == Some(value))
        })
        .await
    }

    async fn call(&self, domain: &str, service: &str, data: Value) -> TestResult {
        let services = self.home.services();
        services
            .call(domain, service, Some(data), None, false)
            .await?;
        Ok(())
    }

    fn act(&self, address: u64, what: impl FnOnce(&mut Device) -> Vec<crate::devices::Said>) {
        self.stick.with(|world| {
            world.act(address, what);
        });
    }
}

#[tokio::test]
async fn a_lamp_is_switched_and_dimmed() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::lamp(LAMP)]).await?;
    let lamp = "light.colour_lamp";
    let state = house.until_it_is(lamp, "off").await?;
    assert_eq!(state.name(), "Colour lamp");
    assert_eq!(
        state.attributes["supported_color_modes"],
        json!(["color_temp", "xy"])
    );
    // A lamp that is off shows nothing.
    assert_eq!(state.attributes["brightness"], Value::Null);
    let known = house.home.devices().list();
    assert_eq!(known.len(), 1);
    assert_eq!(known[0].manufacturer.as_deref(), Some("Example"));
    assert_eq!(known[0].model.as_deref(), Some("Colour lamp"));

    house
        .call("light", "turn_on", json!({ "entity_id": lamp }))
        .await?;
    let state = house.until_it_is(lamp, "on").await?;
    assert_eq!(state.attributes["brightness"], json!(255));
    house
        .call(
            "light",
            "turn_on",
            json!({ "entity_id": lamp, "brightness": 128 }),
        )
        .await?;
    house.until_it_has(lamp, "brightness", &json!(128)).await?;
    // 128 of 255 is 127.5 of 254.
    let level = house
        .stick
        .with(|world| world.device(LAMP).value(11, 8, 0).map(<[u8]>::to_vec));
    assert_eq!(level, Some(vec![127]));
    // As dark as it can be is not off, which the lowest level would be (ZCL
    // revision 8, 3.10.2.1.2). The next one is 2.
    house
        .call(
            "light",
            "turn_on",
            json!({ "entity_id": lamp, "brightness": 1 }),
        )
        .await?;
    house.until_it_has(lamp, "brightness", &json!(2)).await?;
    house
        .call("light", "turn_off", json!({ "entity_id": lamp }))
        .await?;
    house.until_it_is(lamp, "off").await?;
    house.stop().await?;
    Ok(())
}

/// A lamp from the time before Zigbee 3.0 names another profile, and answers to
/// this one.
#[tokio::test]
async fn an_older_lamp_is_a_lamp_as_well() -> TestResult {
    let scratch = Scratch::new()?;
    let mut lamp = Device::plug(LAMP);
    lamp.endpoints[0].profile = 0xc05e;
    // On/Off light of Light Link; a plug would be 0x0010.
    lamp.endpoints[0].kind = 0x0000;
    let house = House::new(&scratch, vec![lamp]).await?;
    house.until_it_is("light.plug", "off").await?;
    house
        .call("light", "turn_on", json!({ "entity_id": "light.plug" }))
        .await?;
    house.until_it_is("light.plug", "on").await?;
    house.stop().await?;
    Ok(())
}

/// Its coldest white is warmer than its warmest, so neither is believed.
#[tokio::test]
async fn a_lamp_that_contradicts_itself_shines_all_the_same() -> TestResult {
    let scratch = Scratch::new()?;
    let mut device = Device::lamp(LAMP);
    for (attribute, mired) in [(0x400b, 500_u16), (0x400c, 153)] {
        let kept = device.attributes.get_mut(&(11, 0x300, attribute));
        kept.ok_or("no limit")?.1 = mired.to_le_bytes().to_vec();
    }
    let house = House::new(&scratch, vec![device]).await?;
    let lamp = "light.colour_lamp";
    house.until_it_is(lamp, "off").await?;
    let warm = json!({ "entity_id": lamp, "color_temp_kelvin": 2700 });
    house.call("zigbee", "set_light", warm).await?;
    house
        .until_it_has(lamp, "color_temp_kelvin", &json!(2702))
        .await?;
    house.stop().await?;
    Ok(())
}

/// Each number belongs to one sensor.
#[tokio::test]
async fn sensors_have_numbers_of_their_own() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::zone(SENSOR, 0x0015)]).await?;
    add(
        &house.stick,
        &house.mesh,
        vec![Device::zone(SENSOR + 1, 0x002a)],
    )
    .await?;
    let numbers = house
        .stick
        .with(|world| (world.device(SENSOR).zone, world.device(SENSOR + 1).zone));
    assert_eq!(numbers, (Some(0), Some(1)));
    house.stop().await?;
    Ok(())
}

/// The home has no command for colours yet, so there is a service for them.
#[tokio::test]
async fn a_lamp_gets_a_colour() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::lamp(LAMP), Device::plug(PLUG)]).await?;
    let lamp = "light.colour_lamp";
    let state = house.until_it_is(lamp, "off").await?;
    // 500 and 153 mired.
    assert_eq!(state.attributes["min_color_temp_kelvin"], json!(2000));
    assert_eq!(state.attributes["max_color_temp_kelvin"], json!(6535));

    let warm = json!({ "entity_id": lamp, "color_temp_kelvin": 2700, "brightness": 255 });
    house.call("zigbee", "set_light", warm).await?;
    // 370 mired are 2702 kelvin.
    house
        .until_it_has(lamp, "color_temp_kelvin", &json!(2702))
        .await?;
    house
        .until_it_has(lamp, "color_mode", &json!("color_temp"))
        .await?;
    assert_eq!(
        house.state(lamp).map(|state| state.state).as_deref(),
        Some("on")
    );
    // Warmer than it can be is as warm as it can be.
    let warmer = json!({ "entity_id": [lamp], "color_temp_kelvin": 1000 });
    house.call("zigbee", "set_light", warmer).await?;
    house
        .until_it_has(lamp, "color_temp_kelvin", &json!(2000))
        .await?;

    let red = json!({ "entity_id": lamp, "xy_color": [0.7, 0.3] });
    house.call("zigbee", "set_light", red).await?;
    house.until_it_has(lamp, "color_mode", &json!("xy")).await?;
    house
        .until_it_has(lamp, "xy_color", &json!([0.7, 0.3]))
        .await?;
    assert_eq!(
        house.state(lamp).ok_or("no lamp")?.attributes["color_temp_kelvin"],
        Value::Null
    );

    for wrong in [
        json!({ "entity_id": lamp }),
        json!({ "color_temp_kelvin": 2700 }),
        json!({ "entity_id": lamp, "xy_color": [2, 0] }),
        json!({ "entity_id": lamp, "xy_color": [0.1] }),
        json!({ "entity_id": lamp, "color_temp_kelvin": 0 }),
        json!({ "entity_id": lamp, "color_temp_kelvin": 2700, "xy_color": [0.1, 0.1] }),
        json!({ "entity_id": lamp, "color_temp_kelvin": 2700, "effect": "party" }),
        json!({ "entity_id": "switch.plug", "color_temp_kelvin": 2700 }),
        json!({ "entity_id": "light.nobody", "color_temp_kelvin": 2700 }),
    ] {
        let refused = house.call("zigbee", "set_light", wrong.clone()).await;
        assert!(refused.is_err(), "{wrong}");
    }
    let home = house.home.clone();
    house.zigbee.stop().await;
    assert!(!home.services().has_service("zigbee", "set_light"));
    house.mesh.stop().await?;
    home.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_plug_is_a_switch() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::plug(PLUG)]).await?;
    let plug = "switch.plug";
    house.until_it_is(plug, "off").await?;
    house
        .call("switch", "toggle", json!({ "entity_id": plug }))
        .await?;
    house.until_it_is(plug, "on").await?;
    // By hand at the plug.
    house.act(PLUG, |device| device.set(1, 6, 0, &[0]));
    house.until_it_is(plug, "off").await?;

    house.stick.with(|world| world.device(PLUG).listens = false);
    let refused = house
        .call("switch", "turn_on", json!({ "entity_id": plug }))
        .await;
    let error = refused.err().ok_or("it obeys without power")?.to_string();
    assert!(error.contains("does not answer"), "{error}");
    house.until_it_is(plug, "unavailable").await?;

    // It was on when the stick was pulled out, and somebody has switched it off
    // by hand meanwhile. That it was on is not said again: a rule could take
    // that for news.
    house.stick.with(|world| world.rejoin(PLUG));
    house.until_it_is(plug, "off").await?;
    house
        .call("switch", "turn_on", json!({ "entity_id": plug }))
        .await?;
    house.until_it_is(plug, "on").await?;
    house.stick.with(|world| world.plugged = false);
    house.until_it_is(plug, "unavailable").await?;
    let (sender, mut states) = tokio::sync::mpsc::unbounded_channel();
    let listener = move |event: &cave_home_hub::Event| {
        let state = event.data["new_state"]["state"].as_str().map(str::to_owned);
        // The test may be over.
        let _ = sender.send(state);
    };
    let _listening = house
        .home
        .bus()
        .async_listen_dyn("state_changed", std::sync::Arc::new(listener));
    house.stick.with(|world| {
        if let Some((_, state)) = world.device(PLUG).attributes.get_mut(&(1, 6, 0)) {
            *state = vec![0];
        }
        world.plugged = true;
    });
    house.until_it_is(plug, "off").await?;
    let mut said = Vec::new();
    while let Ok(state) = states.try_recv() {
        said.extend(state);
    }
    assert_eq!(said, ["unknown", "off"]);
    house.stop().await?;
    Ok(())
}

/// It has no reporting, so it is asked after each command.
#[tokio::test]
async fn a_plug_that_does_not_report_is_asked() -> TestResult {
    let scratch = Scratch::new()?;
    let plug = Device {
        reports: false,
        ..Device::plug(PLUG)
    };
    let house = House::new(&scratch, vec![plug]).await?;
    house.until_it_is("switch.plug", "off").await?;
    house
        .call("switch", "turn_on", json!({ "entity_id": "switch.plug" }))
        .await?;
    house.until_it_is("switch.plug", "on").await?;
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn sensors_tell_how_it_is_in_a_room() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::climate(CLIMATE)]).await?;
    for (entity, state, unit, class) in [
        ("sensor.climate_temperature", "21.5", "°C", "temperature"),
        ("sensor.climate_humidity", "45.6", "%", "humidity"),
        ("sensor.climate_illuminance", "100", "lx", "illuminance"),
        ("sensor.climate_battery", "90", "%", "battery"),
    ] {
        let found = house.until_it_is(entity, state).await?;
        assert_eq!(found.attributes["unit_of_measurement"], json!(unit));
        assert_eq!(found.attributes["device_class"], json!(class));
    }
    // All of them belong to one device.
    assert_eq!(house.home.devices().list().len(), 1);

    let set = |attribute: u16, bytes: [u8; 2]| {
        house.act(CLIMATE, |device| device.set(1, attribute, 0, &bytes));
    };
    set(0x402, (-505_i16).to_le_bytes());
    house
        .until_it_is("sensor.climate_temperature", "-5.05")
        .await?;
    // The value that says that there is none.
    set(0x402, 0x8000_u16.to_le_bytes());
    house
        .until_it_is("sensor.climate_temperature", "unknown")
        .await?;
    set(0x400, 0_u16.to_le_bytes());
    // Too dark to be measured.
    house.until_it_is("sensor.climate_illuminance", "0").await?;
    house.act(CLIMATE, |device| device.set(1, 1, 0x21, &[0xff]));
    house
        .until_it_is("sensor.climate_battery", "unknown")
        .await?;
    house.stop().await?;
    Ok(())
}

/// It sleeps when the stick is back. How warm it was says nothing about now,
/// but a battery is as it was.
#[tokio::test]
async fn a_battery_is_known_while_its_device_sleeps() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::climate(CLIMATE)]).await?;
    let battery = "sensor.climate_battery";
    house.until_it_is(battery, "90").await?;
    house
        .until_it_is("sensor.climate_temperature", "21.5")
        .await?;
    house.stick.with(|world| {
        world.device(CLIMATE).listens = false;
        world.plugged = false;
    });
    house.until_it_is(battery, "unavailable").await?;
    house.stick.with(|world| world.plugged = true);
    house.until_it_is(battery, "90").await?;
    house
        .until_it_is("sensor.climate_temperature", "unknown")
        .await?;
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn sensors_tell_that_something_has_happened() -> TestResult {
    for (kind, class) in [
        (0x0015, "opening"),
        (0x000d, "motion"),
        (0x0028, "smoke"),
        (0x002a, "moisture"),
        (0x002b, "carbon_monoxide"),
    ] {
        let scratch = Scratch::new()?;
        let house = House::new(&scratch, vec![Device::zone(SENSOR, kind)]).await?;
        let sensor = "binary_sensor.sensor";
        let state = house.until_it_is(sensor, "off").await?;
        assert_eq!(state.attributes["device_class"], json!(class));
        house.act(SENSOR, |device| device.alarm(0x0001));
        let state = house.until_it_is(sensor, "on").await?;
        assert_eq!(state.attributes["battery_low"], json!(false));
        // Closed again, and the battery is nearly empty.
        house.act(SENSOR, |device| device.alarm(0x0008));
        let state = house.until_it_is(sensor, "off").await?;
        assert_eq!(state.attributes["battery_low"], json!(true));
        house.stop().await?;
    }
    Ok(())
}

/// Some do not take the number they are given, and ask for one.
#[tokio::test]
async fn a_sensor_that_asks_for_its_number_gets_the_same() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::zone(SENSOR, 0x0015)]).await?;
    let number = house.stick.with(|world| world.device(SENSOR).zone.take());
    assert!(number.is_some());
    house.act(SENSOR, Device::ask_for_zone);
    is_so("it has its number", || {
        house.stick.with(|world| world.device(SENSOR).zone) == number
    })
    .await?;
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn somebody_is_in_the_room() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::occupancy(ROOM)]).await?;
    let room = "binary_sensor.occupancy";
    let state = house.until_it_is(room, "off").await?;
    assert_eq!(state.attributes["device_class"], json!("occupancy"));
    house.act(ROOM, |device| device.set(2, 0x406, 0, &[1]));
    house.until_it_is(room, "on").await?;
    house.act(ROOM, |device| device.set(2, 0x406, 0, &[0]));
    house.until_it_is(room, "off").await?;
    house.stop().await?;
    Ok(())
}

/// As a person writes it into `automations.yaml`.
const RULES: &str = r"
- id: hall
  alias: The button in the hall
  triggers:
    - trigger: event
      event_type: zigbee_event
      event_data:
        entity_id: event.button
        event_type: toggle
  actions:
    - action: light.toggle
      target:
        entity_id: light.colour_lamp
- id: dimmer
  alias: The button in the hall, held down
  triggers:
    - trigger: event
      event_type: zigbee_event
      event_data:
        entity_id: event.button
        event_type: move_down
  actions:
    - action: light.turn_on
      target:
        entity_id: light.colour_lamp
      data:
        brightness: 10
";

/// Milestone M2 (ROADMAP.md): devices pair, report, and are controllable via
/// the automation engine.
#[tokio::test]
async fn a_button_switches_a_lamp_by_a_rule() -> TestResult {
    let scratch = Scratch::new()?;
    let devices = vec![Device::lamp(LAMP), Device::button(BUTTON)];
    let house = House::new(&scratch, devices).await?;
    let read = rules::from_text(RULES).map_err(|problems| format!("{problems:?}"))?;
    for rule in read.rules {
        house.home.automations().add(rule.config)?;
    }
    let lamp = "light.colour_lamp";
    house.until_it_is(lamp, "off").await?;
    let before = house.until_it_is("event.button", "unknown").await?;
    assert_eq!(before.name(), "Button");
    house
        .until_it_has("event.button", "event_type", &Value::Null)
        .await?;
    house
        .until_it_has("event.button", "device_class", &json!("button"))
        .await?;

    house.act(BUTTON, |device| device.press(6, 2, &[]));
    house.until_it_is(lamp, "on").await?;
    let pressed = house.state("event.button").ok_or("no button")?;
    assert_eq!(pressed.attributes["event_type"], json!("toggle"));
    // The time it was pressed, as Home Assistant has it.
    assert!(pressed.state.ends_with("+00:00"), "{}", pressed.state);

    house.act(BUTTON, |device| device.press(8, 5, &[1, 50]));
    house.until_it_has(lamp, "brightness", &json!(10)).await?;

    // The same message once more: it was repeated on the way.
    house.act(BUTTON, |device| {
        let mut said = device.press(6, 2, &[]);
        said.extend(said.clone());
        said
    });
    house.until_it_is(lamp, "off").await?;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let commands = house
        .stick
        .with(|world| world.device(LAMP).commands.clone());
    assert_eq!(commands.len(), 3, "{commands:?}");
    house.stop().await?;
    Ok(())
}

/// Its battery is heard of for the first time long after that.
#[tokio::test]
async fn when_a_button_was_pressed_stays() -> TestResult {
    let scratch = Scratch::new()?;
    let mut button = Device::button(BUTTON);
    let battery = button.attributes.remove(&(1, 1, 0x21)).ok_or("none")?;
    let house = House::new(&scratch, vec![button]).await?;
    house.until_it_is("event.button", "unknown").await?;
    assert!(house.state("sensor.button_battery").is_none());
    house.act(BUTTON, |device| device.press(6, 1, &[]));
    house
        .until_it_has("event.button", "event_type", &json!("on"))
        .await?;
    let pressed = house.state("event.button").map(|state| state.state);
    house.act(BUTTON, |device| {
        device.attributes.insert((1, 1, 0x21), battery);
        device.report(1, 1, 0x21)
    });
    house.until_it_is("sensor.button_battery", "90").await?;
    assert_eq!(
        house.state("event.button").map(|state| state.state),
        pressed
    );
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn every_way_to_press_a_button_has_a_name() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::button(BUTTON)]).await?;
    house.until_it_is("event.button", "unknown").await?;
    for (cluster, command, payload, name) in [
        (6, 0, &[][..], "off"),
        (6, 1, &[], "on"),
        (6, 2, &[], "toggle"),
        (8, 1, &[0, 50], "move_up"),
        (8, 5, &[1, 50], "move_down"),
        (8, 2, &[0, 43, 5, 0], "step_up"),
        (8, 6, &[1, 43, 5, 0], "step_down"),
        (8, 3, &[], "stop"),
        (8, 7, &[], "stop"),
    ] {
        house.act(BUTTON, |device| device.press(cluster, command, payload));
        house
            .until_it_has("event.button", "event_type", &json!(name))
            .await?;
    }
    let state = house.state("event.button").ok_or("no button")?;
    let types = state.attributes["event_types"].as_array().map(Vec::len);
    assert!(types.is_some_and(|count| count >= 8));
    house.stop().await?;
    Ok(())
}

#[tokio::test]
async fn names_and_ids_stay_and_what_cannot_be_reached_says_so() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::lamp(LAMP), Device::plug(PLUG)]).await?;
    let lamp = "light.colour_lamp";
    house.until_it_is(lamp, "off").await?;
    house.home.entities().rename(lamp, Some("Reading lamp"))?;
    house.stick.with(|world| world.plugged = false);
    waiting(&house.mesh).await?;
    house.until_it_is(lamp, "unavailable").await?;
    house.until_it_is("switch.plug", "unavailable").await?;
    house.stick.with(|world| world.plugged = true);
    house.until_it_is(lamp, "off").await?;
    house.until_it_is("switch.plug", "off").await?;
    let stick = house.stop().await?;

    let house = House::with(stick, &scratch, Vec::new()).await?;
    let state = house.until_it_is(lamp, "off").await?;
    assert_eq!(state.name(), "Reading lamp");
    assert_eq!(house.home.entities().list().len(), 2);

    // Removed for good, in the network and in the home.
    house.mesh.remove(Eui64(PLUG)).await?;
    is_so("the plug is gone", || house.state("switch.plug").is_none()).await?;
    assert_eq!(house.home.devices().list().len(), 1);
    house.stop().await?;
    Ok(())
}

/// The home can go first.
#[tokio::test]
async fn a_home_that_has_stopped_is_left_alone() -> TestResult {
    let scratch = Scratch::new()?;
    let house = House::new(&scratch, vec![Device::plug(PLUG)]).await?;
    house.until_it_is("switch.plug", "off").await?;
    house.home.stop().await?;
    house.act(PLUG, |device| device.set(1, 6, 0, &[1]));
    house.zigbee.stop().await;
    house.mesh.stop().await?;
    Ok(())
}
