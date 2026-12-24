// SPDX-License-Identifier: Apache-2.0
//! Thermostats in the home.

use crate::hub::Hub;
use crate::interface::Interface;
use crate::support::{TestError, TestResult};
use cave_home_knx::Payload;
use cave_home_knx::dpt::dpt9;
use cave_home_knx::knxip::Transport;
use serde_json::json;

fn byte(value: u8) -> Payload {
    Payload::Bytes(vec![value])
}

fn degrees(value: f64) -> Result<Payload, cave_home_knx::KnxError> {
    Ok(Payload::Bytes(dpt9::encode(value)?.to_vec()))
}

/// A room with a temperature that is set directly and with modes.
async fn bath() -> Result<(Interface, Hub), TestError> {
    let interface = Interface::start(Transport::Udp).await?;
    for (address, value) in [
        ("6/0/1", degrees(20.48)?),
        ("6/0/3", degrees(21.0)?),
        ("6/0/5", byte(1)),
        ("6/0/7", byte(1)),
        ("6/0/8", byte(102)),
        ("6/0/9", degrees(45.0)?),
    ] {
        interface.knows(address, value)?;
    }
    interface.has_actuator("6/0/2", "6/0/3")?;
    interface.has_actuator("6/0/4", "6/0/5")?;
    interface.has_actuator("6/0/6", "6/0/7")?;
    let text = "
climate:
  name: Bath
  temperature_address: 6/0/1
  target_temperature_address: 6/0/2
  target_temperature_state_address: 6/0/3
  operation_mode_address: 6/0/4
  operation_mode_state_address: 6/0/5
  operation_modes: [comfort, economy, building_protection]
  controller_mode_address: 6/0/6
  controller_mode_state_address: 6/0/7
  controller_modes: [heat, cool, 'off']
  command_value_state_address: 6/0/8
  humidity_state_address: 6/0/9
  min_temp: 7
  max_temp: 28
  temperature_step: 0.5
";
    let hub = Hub::start(&interface, text).await?;
    hub.until_it_has("climate.bath", "current_humidity", json!(45.0))
        .await?;
    hub.until_it_has("climate.bath", "command_value", json!(40))
        .await?;
    hub.until_it_is("climate.bath", "heat").await?;
    hub.until_it_has("climate.bath", "preset_mode", json!("comfort"))
        .await?;
    Ok((interface, hub))
}

#[tokio::test]
async fn a_thermostat_with_modes() -> TestResult {
    let (interface, hub) = bath().await?;
    assert_eq!(
        hub.attributes("climate.bath"),
        json!({
            "hvac_modes": ["cool", "heat", "off"],
            "temperature_unit": "°C",
            "min_temp": 7.0,
            "max_temp": 28.0,
            "target_temp_step": 0.5,
            "preset_modes": ["comfort", "economy", "building_protection"],
            "current_temperature": 20.5,
            "temperature": 21.0,
            "current_humidity": 45.0,
            "hvac_action": "heating",
            "preset_mode": "comfort",
            "command_value": 40,
            "supported_features": 1 | 16 | 128 | 256,
        })
    );
    // What it says when it cannot measure is no temperature.
    interface.says("6/0/1", Payload::Bytes(vec![0x7f, 0xff]))?;
    interface.says("6/0/9", degrees(46.0)?)?;
    hub.until_it_has("climate.bath", "current_humidity", json!(46.0))
        .await?;
    let attributes = hub.attributes("climate.bath");
    assert_eq!(attributes["current_temperature"], 20.5);
    let warm = json!({ "temperature": 22.5 });
    hub.call("climate.set_temperature", "climate.bath", warm)
        .await?;
    let command = interface.command().await?;
    assert_eq!(command, ("6/0/2".to_owned(), degrees(22.5)?));
    hub.until_it_has("climate.bath", "temperature", json!(22.5))
        .await?;
    let away = json!({ "preset_mode": "economy" });
    hub.call("climate.set_preset_mode", "climate.bath", away)
        .await?;
    assert_eq!(interface.command().await?, ("6/0/4".to_owned(), byte(3)));
    hub.until_it_has("climate.bath", "preset_mode", json!("economy"))
        .await?;
    hub.call("climate.turn_off", "climate.bath", json!({}))
        .await?;
    assert_eq!(interface.command().await?, ("6/0/6".to_owned(), byte(6)));
    hub.until_it_is("climate.bath", "off").await?;
    assert_eq!(hub.attributes("climate.bath")["hvac_action"], "off");
    // It goes on as it was before.
    hub.call("climate.toggle", "climate.bath", json!({}))
        .await?;
    assert_eq!(interface.command().await?, ("6/0/6".to_owned(), byte(1)));
    hub.until_it_is("climate.bath", "heat").await?;
    interface.says("6/0/8", byte(0))?;
    hub.until_it_has("climate.bath", "hvac_action", json!("idle"))
        .await?;
    let cool = json!({ "hvac_mode": "cool" });
    hub.call("climate.set_hvac_mode", "climate.bath", cool)
        .await?;
    assert_eq!(interface.command().await?, ("6/0/6".to_owned(), byte(3)));
    hub.stop().await
}

#[tokio::test]
async fn what_a_thermostat_cannot_do_is_an_error() -> TestResult {
    let (interface, hub) = bath().await?;
    for (service, data, why) in [
        (
            "climate.set_temperature",
            json!({ "temperature": 28.5 }),
            "7 to 28",
        ),
        (
            "climate.set_temperature",
            json!({ "target_temp_low": 20, "target_temp_high": 21 }),
            "cannot do that",
        ),
        // One it has not.
        (
            "climate.set_temperature",
            json!({ "temperature": 20, "hvac_mode": "dry" }),
            "cannot do that",
        ),
        (
            "climate.set_hvac_mode",
            json!({ "hvac_mode": "dry" }),
            "`cool`, `heat`, `off`",
        ),
        (
            "climate.set_preset_mode",
            json!({ "preset_mode": "standby" }),
            "`comfort`, `economy`, `building_protection`",
        ),
        (
            "climate.set_preset_mode",
            json!({}),
            "needs a `preset_mode`",
        ),
    ] {
        let refusal = hub.refusal(service, "climate.bath", data).await?;
        assert!(refusal.contains(why), "{service}: {refusal}");
    }
    // Both at once, the mode first.
    let cool = json!({ "temperature": 20, "hvac_mode": "cool" });
    hub.call("climate.set_temperature", "climate.bath", cool)
        .await?;
    assert_eq!(interface.command().await?, ("6/0/6".to_owned(), byte(3)));
    let command = interface.command().await?;
    assert_eq!(command, ("6/0/2".to_owned(), degrees(20.0)?));
    hub.stop().await
}

/// A thermostat that is only told how far from its own temperature it is to be.
#[tokio::test]
async fn a_thermostat_with_a_shift() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    interface.knows("6/0/1", degrees(20.0)?)?;
    interface.knows("6/0/3", degrees(21.5)?)?;
    interface.has_actuator("6/0/4", "6/0/5")?;
    let text = "
climate:
  name: Office
  temperature_address: 6/0/1
  target_temperature_state_address: 6/0/3
  setpoint_shift_address: 6/0/4
  setpoint_shift_state_address: 6/0/5
  temperature_step: 0.5
  on_off_address: 6/0/6
  active_state_address: 6/0/7
";
    let hub = Hub::start(&interface, text).await?;
    hub.until_it_has("climate.office", "temperature", json!(21.5))
        .await?;
    // As long as it has not said its shift, nobody knows from where to count.
    let warm = json!({ "temperature": 23 });
    let refusal = hub.refusal("climate.set_temperature", "climate.office", warm.clone());
    let refusal = refusal.await?;
    assert!(
        refusal.ends_with(
            "climate.office: the thermostat has not said yet from which temperature it starts"
        ),
        "{refusal}"
    );
    // Three steps up: its own temperature is 20.
    interface.says("6/0/5", byte(3))?;
    hub.until_it_has("climate.office", "max_temp", json!(26.0))
        .await?;
    assert_eq!(hub.attributes("climate.office")["min_temp"], 14.0);
    assert_eq!(hub.state("climate.office").as_deref(), Some("unknown"));
    hub.call("climate.set_temperature", "climate.office", warm)
        .await?;
    assert_eq!(interface.command().await?, ("6/0/4".to_owned(), byte(6)));
    // Its temperature follows from that, so it is asked for it.
    interface.question("6/0/3").await?;
    interface.says("6/0/3", degrees(23.0)?)?;
    hub.until_it_has("climate.office", "temperature", json!(23.0))
        .await?;
    let cold = json!({ "temperature": 18.5 });
    hub.call("climate.set_temperature", "climate.office", cold)
        .await?;
    assert_eq!(interface.command().await?, ("6/0/4".to_owned(), byte(0xfd)));

    // On and off, and whether it heats at the moment.
    hub.call("climate.turn_on", "climate.office", json!({}))
        .await?;
    assert_eq!(
        interface.command().await?,
        ("6/0/6".to_owned(), Payload::Small(1))
    );
    hub.until_it_is("climate.office", "heat").await?;
    assert_eq!(
        hub.attributes("climate.office")["hvac_modes"],
        json!(["heat", "off"])
    );
    interface.says("6/0/7", Payload::Small(1))?;
    hub.until_it_has("climate.office", "hvac_action", json!("heating"))
        .await?;
    interface.says("6/0/7", Payload::Small(0))?;
    hub.until_it_has("climate.office", "hvac_action", json!("idle"))
        .await?;
    // It does that already, so there is nothing to say.
    let heat = json!({ "hvac_mode": "heat" });
    hub.call("climate.set_hvac_mode", "climate.office", heat)
        .await?;
    let off = json!({ "hvac_mode": "off" });
    hub.call("climate.set_hvac_mode", "climate.office", off)
        .await?;
    assert_eq!(
        interface.command().await?,
        ("6/0/6".to_owned(), Payload::Small(0))
    );
    hub.until_it_is("climate.office", "off").await?;
    hub.stop().await
}

/// Somebody turns it up by two degrees at the wall. It tells its new temperature and
/// then how far that is from its own, and nobody else can be asked.
#[tokio::test]
async fn a_thermostat_that_is_turned_at_the_wall() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "climate: {name: Office, temperature_address: 6/0/1, \
                target_temperature_state_address: 6/0/3, setpoint_shift_address: 6/0/4, \
                setpoint_shift_state_address: 6/0/5, temperature_step: 1}";
    let hub = Hub::start(&interface, text).await?;
    interface.says("6/0/3", degrees(20.0)?)?;
    interface.says("6/0/5", byte(0))?;
    hub.until_it_has("climate.office", "max_temp", json!(26.0))
        .await?;
    interface.says("6/0/3", degrees(22.0)?)?;
    interface.says("6/0/5", byte(2))?;
    hub.until_it_has("climate.office", "temperature", json!(22.0))
        .await?;
    hub.until_it_has("climate.office", "max_temp", json!(26.0))
        .await?;
    let warm = json!({ "temperature": 23 });
    hub.call("climate.set_temperature", "climate.office", warm)
        .await?;
    assert_eq!(interface.command().await?, ("6/0/4".to_owned(), byte(3)));
    hub.stop().await
}

/// One group for each mode, and the status byte many thermostats send.
#[tokio::test]
async fn a_thermostat_with_switches_for_its_modes() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    interface.knows("6/0/9", byte(0x21))?;
    let text = "
climate:
  name: Hall
  temperature_address: 6/0/1
  target_temperature_state_address: 6/0/3
  operation_mode_comfort_address: 6/0/4
  operation_mode_night_address: 6/0/5
  operation_mode_frost_protection_address: 6/0/6
  controller_status_state_address: 6/0/9
  heat_cool_address: 6/0/8
";
    let hub = Hub::start(&interface, text).await?;
    hub.until_it_has("climate.hall", "preset_mode", json!("comfort"))
        .await?;
    assert_eq!(hub.state("climate.hall").as_deref(), Some("heat"));
    assert_eq!(
        hub.attributes("climate.hall")["preset_modes"],
        json!(["comfort", "standby", "economy", "building_protection"])
    );
    let away = json!({ "preset_mode": "economy" });
    hub.call("climate.set_preset_mode", "climate.hall", away)
        .await?;
    for (address, value) in [("6/0/4", 0), ("6/0/5", 1), ("6/0/6", 0)] {
        let expected = (address.to_owned(), Payload::Small(value));
        assert_eq!(interface.command().await?, expected);
    }
    hub.until_it_has("climate.hall", "preset_mode", json!("economy"))
        .await?;
    // It cools and is in its standby: the status byte.
    interface.says("6/0/9", byte(0x02))?;
    hub.until_it_is("climate.hall", "cool").await?;
    assert_eq!(hub.attributes("climate.hall")["preset_mode"], "standby");
    let heat = json!({ "hvac_mode": "heat" });
    hub.call("climate.set_hvac_mode", "climate.hall", heat)
        .await?;
    assert_eq!(
        interface.command().await?,
        ("6/0/8".to_owned(), Payload::Small(1))
    );
    hub.until_it_is("climate.hall", "heat").await?;
    hub.stop().await
}
