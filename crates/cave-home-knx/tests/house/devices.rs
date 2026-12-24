// SPDX-License-Identifier: Apache-2.0
//! Lights, switches, sensors and scenes in the home.

use crate::hub::{Changes, Hub};
use crate::interface::Interface;
use crate::support::{TestError, TestResult};
use cave_home_knx::Payload;
use cave_home_knx::knxip::Transport;
use serde_json::json;

const ON: Payload = Payload::Small(1);
const OFF: Payload = Payload::Small(0);

fn byte(value: u8) -> Payload {
    Payload::Bytes(vec![value])
}

const LIGHTS: &str = "
light:
  - name: Kitchen
    address: 1/0/1
    state_address: 1/1/1
    brightness_address: 1/2/1
    brightness_state_address: 1/3/1
  - name: Cellar
    address: 1/0/2
";

/// A dimmer that tells what it does, and a lamp in the cellar that does not.
async fn lights(transport: Transport) -> Result<(Interface, Hub), TestError> {
    let interface = Interface::start(transport).await?;
    interface.has_actuator("1/0/1", "1/1/1")?;
    interface.has_actuator("1/2/1", "1/3/1")?;
    interface.knows("1/1/1", OFF)?;
    interface.knows("1/3/1", byte(0))?;
    let hub = Hub::start(&interface, LIGHTS).await?;
    hub.until_it_is("light.kitchen", "off").await?;
    Ok((interface, hub))
}

#[tokio::test]
async fn a_light_is_asked_switched_and_heard() -> TestResult {
    for transport in [Transport::Udp, Transport::Tcp] {
        let (interface, hub) = lights(transport).await?;
        let entity = hub.home.entities().get("light.kitchen").ok_or("no light")?;
        assert_eq!((&*entity.platform, &*entity.unique_id), ("knx", "1/0/1"));
        assert_eq!(
            hub.attributes("light.kitchen"),
            json!({
                "supported_color_modes": ["brightness"],
                "color_mode": null,
                "brightness": null,
            })
        );
        hub.call("light.turn_on", "light.kitchen", json!({}))
            .await?;
        assert_eq!(interface.command().await?, ("1/0/1".to_owned(), ON));
        hub.until_it_is("light.kitchen", "on").await?;
        let dim = json!({ "brightness": 128 });
        hub.call("light.turn_on", "light.kitchen", dim).await?;
        assert_eq!(interface.command().await?, ("1/2/1".to_owned(), byte(128)));
        hub.until_it_has("light.kitchen", "brightness", json!(128))
            .await?;
        assert_eq!(hub.attributes("light.kitchen")["color_mode"], "brightness");
        // Somebody at the wall, and the dimmer that tells it.
        interface.says("1/1/1", OFF)?;
        hub.until_it_is("light.kitchen", "off").await?;
        assert_eq!(hub.attributes("light.kitchen")["brightness"], json!(null));
        hub.call("light.toggle", "light.kitchen", json!({})).await?;
        assert_eq!(interface.command().await?, ("1/0/1".to_owned(), ON));
        hub.until_it_is("light.kitchen", "on").await?;
        hub.stop().await?;
        interface.is_free().await?;
        assert_eq!(interface.mistakes(), [""; 0]);
    }
    Ok(())
}

/// The home believes the lamp and not what it has asked for.
#[tokio::test]
async fn a_command_changes_nothing_until_the_lamp_says_so() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    interface.knows("1/1/1", OFF)?;
    let hub = Hub::start(&interface, LIGHTS).await?;
    hub.until_it_is("light.kitchen", "off").await?;
    let mut changes = Changes::of(&hub.home, "light.kitchen");
    interface.questions();
    hub.call("light.turn_on", "light.kitchen", json!({}))
        .await?;
    // It says nothing by itself, so it is asked. It is still off.
    interface.question("1/1/1").await?;
    // How bright it would be does not say that it is on.
    interface.says("1/3/1", byte(77))?;
    interface.says("1/0/2", ON)?;
    hub.until_it_is("light.cellar", "on").await?;
    assert_eq!(changes.so_far(), [""; 0]);
    interface.says("1/1/1", ON)?;
    hub.until_it_is("light.kitchen", "on").await?;
    assert_eq!(changes.so_far(), ["on"]);
    hub.stop().await
}

/// The switch at the wall speaks to the lamp, and the lamp says nothing by
/// itself: the hub asks it.
#[tokio::test]
async fn a_press_at_the_wall_is_looked_after() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    interface.knows("1/1/1", OFF)?;
    let hub = Hub::start(&interface, LIGHTS).await?;
    hub.until_it_is("light.kitchen", "off").await?;
    interface.knows("1/1/1", ON)?;
    interface.says("1/0/1", ON)?;
    hub.until_it_is("light.kitchen", "on").await?;
    hub.stop().await
}

/// A lamp without an address for its state is what is said to it.
#[tokio::test]
async fn a_lamp_that_tells_nothing_is_as_it_was_told() -> TestResult {
    let (interface, hub) = lights(Transport::Udp).await?;
    assert_eq!(hub.state("light.cellar").as_deref(), Some("unknown"));
    assert_eq!(
        hub.attributes("light.cellar"),
        json!({ "supported_color_modes": ["onoff"], "color_mode": null })
    );
    interface.says("1/0/2", ON)?;
    hub.until_it_is("light.cellar", "on").await?;
    assert_eq!(hub.attributes("light.cellar")["color_mode"], "onoff");
    hub.call("light.turn_off", "light.cellar", json!({}))
        .await?;
    assert_eq!(hub.state("light.cellar").as_deref(), Some("off"));
    // What nobody on the bus has taken did not happen.
    interface.behaves(|conduct| conduct.nobody_takes_it = true);
    let refusal = hub.refusal("light.turn_on", "light.cellar", json!({}));
    assert!(refusal.await?.contains("nothing on the KNX cable"));
    assert_eq!(hub.state("light.cellar").as_deref(), Some("off"));
    // It cannot be dimmed, so it goes on.
    interface.behaves(|conduct| conduct.nobody_takes_it = false);
    let dim = json!({ "brightness": 10 });
    hub.call("light.turn_on", "light.cellar", dim).await?;
    assert_eq!(hub.state("light.cellar").as_deref(), Some("on"));
    hub.stop().await
}

/// A dimmer without an address for on and off goes on with a brightness.
#[tokio::test]
async fn a_brightness_switches_a_dimmer_that_does_not_tell() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "light: {name: A, address: 1/0/1, brightness_address: 1/2/1}";
    let hub = Hub::start(&interface, text).await?;
    let dim = json!({ "brightness": 40 });
    hub.call("light.turn_on", "light.a", dim).await?;
    assert_eq!(hub.state("light.a").as_deref(), Some("on"));
    assert_eq!(hub.attributes("light.a")["brightness"], 40);
    interface.says("1/2/1", byte(0))?;
    hub.until_it_is("light.a", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_switch_can_be_the_other_way_round_and_answers() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "
switch:
  - {name: Coffee, address: 2/0/1, invert: true, respond_to_read: true, device_class: outlet}
  - {name: Pump, address: [2/0/2, 2/0/0], state_address: [2/1/2, 2/1/3]}
";
    let hub = Hub::start(&interface, text).await?;
    // Nobody knows yet, so there is no answer. The next one is heard first.
    interface.asks("2/0/1")?;
    hub.call("switch.turn_on", "switch.coffee", json!({}))
        .await?;
    assert_eq!(interface.command().await?, ("2/0/1".to_owned(), OFF));
    assert_eq!(hub.state("switch.coffee").as_deref(), Some("on"));
    assert_eq!(
        hub.attributes("switch.coffee"),
        json!({ "device_class": "outlet" })
    );
    interface.asks("2/0/1")?;
    assert_eq!(interface.command().await?, ("2/0/1".to_owned(), OFF));
    // Both of the addresses for the state are heard, and the one for all lamps
    // of the house has the pump asked.
    interface.says("2/1/3", ON)?;
    hub.until_it_is("switch.pump", "on").await?;
    // The pump is not to answer for itself: what comes next is the coffee.
    interface.asks("2/0/2")?;
    interface.asks("2/0/1")?;
    assert_eq!(interface.command().await?, ("2/0/1".to_owned(), OFF));
    interface.knows("2/1/2", OFF)?;
    interface.says("2/0/0", OFF)?;
    hub.until_it_is("switch.pump", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn sensors_say_what_they_measure() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    interface.knows("6/0/1", Payload::Bytes(vec![0x0c, 0x1a]))?;
    interface.knows("6/0/2", ON)?;
    let text = "
sensor:
  - {name: Outside, state_address: 6/0/1, type: temperature}
  - {name: Text, state_address: 6/0/3, type: latin_1, sync_state: false}
  - {name: Meter, state_address: 6/0/4, type: pulse_4_ucount, unit_of_measurement: kWh,
     device_class: energy, state_class: total_increasing}
binary_sensor:
  - {name: Window, state_address: 6/0/2, invert: true, device_class: window}
  - {name: Motion, state_address: 6/0/5, reset_after: 0.05}
";
    let hub = Hub::start(&interface, text).await?;
    hub.until_it_is("sensor.outside", "21.0").await?;
    assert_eq!(
        hub.attributes("sensor.outside"),
        json!({
            "unit_of_measurement": "°C",
            "device_class": "temperature",
            "state_class": "measurement",
            "source": "1.1.7",
        })
    );
    hub.until_it_is("binary_sensor.window", "off").await?;
    assert_eq!(
        hub.attributes("binary_sensor.window"),
        json!({ "device_class": "window", "source": "1.1.7" })
    );
    interface.says("6/0/1", Payload::Bytes(vec![0x8a, 0x24]))?;
    hub.until_it_is("sensor.outside", "-30.0").await?;
    assert_eq!(hub.state("sensor.text").as_deref(), Some("unknown"));
    let mut text = b"D\xf6ner".to_vec();
    text.resize(14, 0);
    interface.says("6/0/3", Payload::Bytes(text))?;
    hub.until_it_is("sensor.text", "Döner").await?;
    interface.says("6/0/4", Payload::Bytes(vec![0, 0, 1, 0]))?;
    hub.until_it_is("sensor.meter", "256").await?;
    let meter = hub.attributes("sensor.meter");
    assert_eq!(meter["state_class"], "total_increasing");
    assert_eq!(meter["unit_of_measurement"], "kWh");
    // What moves is over by itself.
    let mut changes = Changes::of(&hub.home, "binary_sensor.motion");
    interface.says("6/0/5", ON)?;
    hub.until_it_is("binary_sensor.motion", "off").await?;
    assert_eq!(changes.so_far(), ["on", "off"]);
    // The text was not to be asked for.
    assert!(!interface.questions().contains(&"6/0/3".to_owned()));
    let refusal = hub.refusal("switch.turn_on", "sensor.outside", json!({}));
    assert!(refusal.await.is_err());
    hub.stop().await
}

/// A value of another type than the file says changes nothing. A device that says
/// that it has none is another matter.
#[tokio::test]
async fn a_value_of_another_type_is_passed_over() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "sensor: {name: A, state_address: 6/0/1, type: temperature}";
    let hub = Hub::start(&interface, text).await?;
    interface.says("6/0/1", Payload::Bytes(vec![0x0c, 0x1a]))?;
    hub.until_it_is("sensor.a", "21.0").await?;
    let mut changes = Changes::of(&hub.home, "sensor.a");
    interface.says("6/0/1", ON)?;
    interface.says("6/0/1", byte(1))?;
    interface.says("6/0/1", Payload::Bytes(vec![0x7f, 0xff]))?;
    interface.says("6/0/1", Payload::Bytes(vec![0x0c, 0x4c]))?;
    hub.until_it_is("sensor.a", "22.0").await?;
    assert_eq!(changes.so_far(), ["unknown", "22.0"]);
    hub.stop().await
}

#[tokio::test]
async fn a_scene_is_called_from_both_sides() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "
scene:
  - {name: Dinner, address: 8/0/1, scene_number: 5}
  - {name: Night, address: 8/0/1, scene_number: 6}
";
    let hub = Hub::start(&interface, text).await?;
    assert_eq!(hub.state("scene.dinner").as_deref(), Some("unknown"));
    hub.call("scene.turn_on", "scene.dinner", json!({})).await?;
    assert_eq!(interface.command().await?, ("8/0/1".to_owned(), byte(4)));
    let called = hub.state("scene.dinner").unwrap_or_default();
    assert!(
        called.starts_with("20") && called.ends_with("+00:00"),
        "{called}"
    );
    assert_eq!(hub.state("scene.night").as_deref(), Some("unknown"));
    // Somebody has the devices learn the scene. That is not a call.
    interface.says("8/0/1", byte(0x85))?;
    interface.says("8/0/1", byte(4))?;
    hub.until("the scene once more", |hub| {
        hub.state("scene.dinner")
            .is_some_and(|state| state != called)
    })
    .await?;
    assert_eq!(hub.state("scene.night").as_deref(), Some("unknown"));
    // The bit between the number and the order to learn has no meaning.
    interface.says("8/0/1", byte(0x45))?;
    hub.until("the night", |hub| {
        hub.state("scene.night").as_deref() != Some("unknown")
    })
    .await?;
    hub.stop().await
}
