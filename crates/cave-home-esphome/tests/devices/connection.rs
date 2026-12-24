// SPDX-License-Identifier: Apache-2.0
//! The connection: with a key, gone and back, asleep, shared with others, and
//! its end.

use crate::node::{Node, Setup};
use crate::support::{
    Changes, Hub, Log, Scratch, TestError, TestResult, a_moment, at, with_key, within,
};
use cave_home_esphome::adapter::{DeviceConfig, Esphome, StartError};
use cave_home_esphome::messages::*;
use cave_home_hub::{Home, HomeConfig};
use serde_json::json;

const KEY: [u8; 32] = [3; 32];
const PLUG: &str = "switch.plug";

fn plug() -> Setup {
    Setup::new("plug", "Plug", "00:00:5E:00:53:28")
        .with(&ListEntitiesSwitchResponse {
            key: 1,
            object_id: "plug".into(),
            ..Default::default()
        })
        .being(&is(true))
}

const fn is(state: bool) -> SwitchStateResponse {
    SwitchStateResponse {
        key: 1,
        state,
        device_id: 0,
        missing_state: false,
    }
}

async fn is_told(node: &mut Node, state: bool) -> TestResult {
    let expected = SwitchCommandRequest {
        key: 1,
        state,
        device_id: 0,
    };
    assert_eq!(node.is_told::<SwitchCommandRequest>().await?, expected);
    Ok(())
}

#[tokio::test]
async fn a_device_with_a_key_is_switched() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let mut node = plug().with_key(KEY).plug_in().await?;
    let hub = Hub::start(&scratch, vec![with_key(&node, KEY)])?;
    hub.until_it_is(PLUG, "on").await?;
    for on in [false, true, false] {
        let service = if on {
            "switch.turn_on"
        } else {
            "switch.turn_off"
        };
        hub.call(service, PLUG, json!({})).await?;
        is_told(&mut node, on).await?;
        hub.until_it_is(PLUG, if on { "on" } else { "off" }).await?;
    }
    node.says(&is(true));
    hub.until_it_is(PLUG, "on").await?;
    hub.stop().await?;
    assert_eq!(log.lines(), [""; 0]);
    Ok(())
}

/// The other hub hears of everything this one does, and the other way round.
#[tokio::test]
async fn two_hubs_at_one_device() -> TestResult {
    let (scratch, other_scratch) = (Scratch::new()?, Scratch::new()?);
    let mut node = plug().with_key(KEY).plug_in().await?;
    let hub = Hub::start(&scratch, vec![with_key(&node, KEY)])?;
    let other = Hub::start(&other_scratch, vec![with_key(&node, KEY)])?;
    hub.until_it_is(PLUG, "on").await?;
    other.until_it_is(PLUG, "on").await?;
    hub.call("switch.turn_off", PLUG, json!({})).await?;
    is_told(&mut node, false).await?;
    other.until_it_is(PLUG, "off").await?;
    other.call("switch.toggle", PLUG, json!({})).await?;
    is_told(&mut node, true).await?;
    hub.until_it_is(PLUG, "on").await?;
    // One of them goes, and the device is still there for the other.
    other.stop().await?;
    node.says(&is(false));
    hub.until_it_is(PLUG, "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_device_without_power_is_not_available() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let node = plug().plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is(PLUG, "on").await?;
    let mut changes = Changes::of(&hub.home);
    let (setup, address) = node.unplug().await?;
    hub.until_it_is(PLUG, "unavailable").await?;
    // Nobody waits for it, and the home leaves it out.
    hub.call("switch.turn_off", PLUG, json!({})).await?;
    let gone = log.line(1).await?;
    let mut node = setup.plug_in_at(address).await?;
    hub.until_it_is(PLUG, "on").await?;
    assert_eq!(changes.so_far(PLUG), ["unavailable", "unknown", "on"]);
    let back = "the device at `127.0.0.1` answers now";
    assert_eq!(log.line(2).await?, back);
    assert_eq!(log.warnings(), [gone.as_str(), back]);
    // What was wanted while it was away is over.
    hub.call("switch.toggle", PLUG, json!({})).await?;
    is_told(&mut node, false).await?;
    assert_eq!(node.commands_left(), 0);
    hub.stop().await
}

/// It measures, says so, and sleeps for minutes.
#[tokio::test]
async fn a_device_that_sleeps_is_still_there() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let mut setup = plug();
    setup.info.has_deep_sleep = true;
    let node = setup.plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is(PLUG, "on").await?;
    let mut changes = Changes::of(&hub.home);
    let (mut setup, address) = node.goes().await?;
    // It takes a moment until the hub knows, and nothing shows when it does.
    let refused = within("the sleep", async {
        loop {
            match hub.refused("switch.turn_off", PLUG, json!({})).await {
                Ok(refused) if refused.contains("asleep") => return refused,
                _ => a_moment().await,
            }
        }
    })
    .await?;
    assert_eq!(
        refused,
        "switch.plug: the device cannot be reached: it is asleep and wakes up by itself"
    );
    assert_eq!(hub.state(PLUG).as_deref(), Some("on"));
    setup.states = vec![is(false).body()];
    let node = setup.plug_in_at(address).await?;
    hub.until_it_is(PLUG, "off").await?;
    assert_eq!(changes.so_far(PLUG), ["off"]);
    // This time it had no time to say goodbye.
    node.unplug().await?;
    hub.until_it_is(PLUG, "unavailable").await?;
    hub.stop().await?;
    assert_eq!(log.lines(), [""; 0]);
    Ok(())
}

/// The plug is a lamp now, and has a sensor. What a person has called the
/// device stays, and the rest is gone.
#[tokio::test]
async fn a_device_that_is_set_up_anew_is_followed() -> TestResult {
    let scratch = Scratch::new()?;
    let node = plug()
        .with(&ListEntitiesSensorResponse {
            key: 2,
            object_id: "power".into(),
            name: "Power".into(),
            ..ListEntitiesSensorResponse::default()
        })
        .plug_in()
        .await?;
    // Another device, which is not touched.
    let other = Setup::new("other", "Other", "00:00:5E:00:53:29")
        .with(&ListEntitiesSwitchResponse {
            key: 1,
            ..Default::default()
        })
        .plug_in()
        .await?;
    let hub = Hub::start(&scratch, vec![at(&node), at(&other)])?;
    hub.until_it_is(PLUG, "on").await?;
    hub.until_it_is("switch.other", "unknown").await?;
    hub.home
        .entities()
        .rename("sensor.plug_power", Some("Usage"))?;
    let (mut setup, address) = node.goes().await?;
    setup.things.remove(0);
    let setup = setup
        .with(&ListEntitiesLightResponse {
            key: 1,
            object_id: "plug".into(),
            supported_color_modes: vec![1],
            ..ListEntitiesLightResponse::default()
        })
        .being(&LightStateResponse {
            key: 1,
            state: true,
            ..Default::default()
        })
        .being(&SensorStateResponse {
            key: 2,
            state: 4.5,
            ..Default::default()
        });
    let _node = setup.plug_in_at(address).await?;
    hub.until_it_is("light.plug", "on").await?;
    hub.until_it_is("sensor.plug_power", "4.5").await?;
    assert_eq!(
        hub.ids(),
        ["light.plug", "sensor.plug_power", "switch.other"]
    );
    let usage = hub
        .home
        .states()
        .get("sensor.plug_power")
        .map(|state| state.name());
    assert_eq!(usage.as_deref(), Some("Usage"));
    hub.stop().await
}

/// The router has given the address to another device. The home does not take
/// it for the first one, nor for a new one.
#[tokio::test]
async fn another_device_at_the_same_address_is_left_alone() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let node = plug().plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is(PLUG, "on").await?;
    let (mut setup, address) = node.unplug().await?;
    setup.info.mac_address = "00:00:5E:00:53:2A".into();
    let _node = setup.plug_in_at(address).await?;
    let line = within("the line", async {
        loop {
            let lines = log.lines();
            let line = lines
                .iter()
                .find(|line| line.contains("is another one than before"));
            if let Some(line) = line {
                return line.clone();
            }
            a_moment().await;
        }
    })
    .await?;
    assert!(
        line.contains(
            "write `mac: 00:00:5E:00:53:2A` and `replaces: 00:00:5E:00:53:28` for it and start \
             your home again"
        ),
        "{line}"
    );
    assert_eq!(hub.state(PLUG).as_deref(), Some("unavailable"));
    assert_eq!(hub.ids(), [PLUG]);
    hub.stop().await
}

/// After a restart of the hub everything has its id, and is not available until
/// the device is there.
#[tokio::test]
async fn the_hub_restarts() -> TestResult {
    let scratch = Scratch::new()?;
    let node = plug().plug_in().await?;
    let config = at(&node);
    let hub = Hub::start(&scratch, vec![config.clone()])?;
    hub.until_it_is(PLUG, "on").await?;
    let home = hub.home.clone();
    hub.stop().await?;
    assert!(home.states().is_state(PLUG, "unavailable"));
    drop(home);
    let (mut setup, address) = node.unplug().await?;
    let hub = Hub::start(&scratch, vec![config])?;
    assert_eq!(hub.state(PLUG).as_deref(), Some("unavailable"));
    setup.info.friendly_name = "Kettle".into();
    let _node = setup.plug_in_at(address).await?;
    hub.until_it_is(PLUG, "on").await?;
    assert_eq!(hub.ids(), [PLUG]);
    let name = hub.home.states().get(PLUG).map(|state| state.name());
    assert_eq!(name.as_deref(), Some("Kettle"));
    hub.stop().await
}

/// The device knows at once that the hub has gone, and nothing of the adapter
/// is left, in whatever order things end.
#[tokio::test]
async fn the_end_in_every_order() -> TestResult {
    let scratch = Scratch::new()?;
    let node = plug().with_key(KEY).plug_in().await?;
    let start = || -> Result<Hub, TestError> { Hub::start(&scratch, vec![with_key(&node, KEY)]) };
    let is_alone = async || {
        within("the end of the connection", async {
            while node.listeners() > 0 {
                a_moment().await;
            }
        })
        .await
    };
    let hub = start()?;
    hub.until_it_is(PLUG, "on").await?;
    hub.stop().await?;
    assert_eq!(node.listeners(), 0);

    // The home first. The adapter notices with the next word of the device.
    let mut hub = start()?;
    hub.until_it_is(PLUG, "on").await?;
    within("the stop of the home", hub.home.stop()).await??;
    node.says(&is(false));
    is_alone().await?;
    hub.stop_adapter().await?;

    // Nobody stops the adapter.
    let mut hub = start()?;
    hub.until_it_is(PLUG, "off").await?;
    drop(hub.adapter.take());
    is_alone().await?;
    hub.until_it_is(PLUG, "unavailable").await?;
    hub.stop().await
}

/// Nobody waits long for a device that is just connecting.
#[tokio::test]
async fn a_stop_while_a_device_says_nothing() -> TestResult {
    let scratch = Scratch::new()?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let mut config = DeviceConfig::new(address.ip().to_string());
    config.port = address.port();
    let hub = Hub::start(&scratch, vec![config])?;
    let _connection = within("the connection", listener.accept()).await??;
    let began = std::time::Instant::now();
    hub.stop().await?;
    assert!(began.elapsed().as_secs() < 30, "{:?}", began.elapsed());
    Ok(())
}

#[test]
fn settings_that_cannot_be_right() -> TestResult {
    let scratch = Scratch::new()?;
    let home = Home::start(HomeConfig {
        data_dir: scratch.path().to_owned(),
    })?;
    let start = |devices: &[&str]| {
        let devices = devices.iter().copied().map(DeviceConfig::new).collect();
        Esphome::start(devices, home.clone()).err()
    };
    assert_eq!(start(&["garage.example.com"]), Some(StartError::NoRuntime));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let _inside = runtime.enter();
    assert_eq!(start(&[" "]), Some(StartError::NoHost));
    let twice = start(&["garage.example.com", "GARAGE.example.com"]);
    assert_eq!(twice, Some(StartError::Twice("GARAGE.example.com".into())));
    Ok(())
}

/// Somebody has copied the address with a blank behind it.
#[tokio::test]
async fn an_address_with_a_blank() -> TestResult {
    let scratch = Scratch::new()?;
    let node = Setup::new("plug", "Plug", "00:00:5E:00:53:43");
    let node = node.with(&ListEntitiesSwitchResponse {
        key: 1,
        ..ListEntitiesSwitchResponse::default()
    });
    let node = node.plug_in().await?;
    let mut config = at(&node);
    config.host = " 127.0.0.1 ".into();
    let hub = Hub::start(&scratch, vec![config.clone()])?;
    hub.until_it_is("switch.plug", "unknown").await?;
    let twice = Esphome::start(vec![at(&node), config], hub.home.clone());
    assert_eq!(twice.err(), Some(StartError::Twice("127.0.0.1".into())));
    hub.stop().await
}

/// The board is broken, and another one does its work. Everything keeps its id,
/// its name and its room, also after another start.
#[tokio::test]
async fn a_device_that_stands_in_for_another_one() -> TestResult {
    let scratch = Scratch::new()?;
    let switch = |name: &str| ListEntitiesSwitchResponse {
        key: 1,
        name: name.into(),
        ..ListEntitiesSwitchResponse::default()
    };
    let old = Setup::new("plug", "Plug", "00:00:5E:00:53:51").with(&switch("Pump"));
    let new = Setup::new("plug", "Plug", "00:00:5E:00:53:52").with(&switch("Pump"));
    let node = old.plug_in().await?;
    let id = "switch.plug_pump";
    let mut hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is(id, "unknown").await?;
    hub.stop_adapter().await?;
    node.unplug().await?;

    // Nobody has said yet that it is instead of the old one.
    let mut node = new.plug_in().await?;
    let mut config = at(&node);
    let first = Esphome::start(vec![config.clone()], hub.home.clone())?;
    hub.until_it_is("switch.plug_pump_2", "unknown").await?;
    first.stop().await;
    let all = hub.home.entities().get(id).ok_or("it is gone")?;

    config.mac = Some("00:00:5E:00:53:52".parse()?);
    config.replaces = Some("00:00:5E:00:53:51".parse()?);
    let second = Esphome::start(vec![config.clone()], hub.home.clone())?;
    hub.until_it_is(id, "unknown").await?;
    assert_eq!(hub.ids(), [id]);
    let now = hub.home.entities().get(id).ok_or("it is gone")?;
    assert_eq!(now.unique_id, all.unique_id);
    assert_eq!(now.device_id, all.device_id);
    assert_eq!(hub.home.devices().list().len(), 1);
    hub.call("switch.turn_on", id, serde_json::json!({}))
        .await?;
    assert!(node.is_told::<SwitchCommandRequest>().await?.state);
    second.stop().await;

    // The old one is there as well: both cannot be the same thing.
    let old = Setup::new("plug", "Plug", "00:00:5E:00:53:51").with(&switch("Pump"));
    let old = old.plug_in().await?;
    let (log, _listening) = Log::new();
    let third = Esphome::start(vec![config, at(&old)], hub.home.clone())?;
    let line = log.line(1).await?;
    assert!(line.contains("given another address for"), "{line}");
    third.stop().await;
    hub.stop().await
}

/// The router has given two devices the address of the other one. Both are the
/// same as before.
#[tokio::test]
async fn two_devices_swap_their_addresses() -> TestResult {
    let scratch = Scratch::new()?;
    let one = device("pump", "00:00:5E:00:53:53").plug_in().await?;
    let two = device("fan", "00:00:5E:00:53:54").plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&one), at(&two)])?;
    let (pump, fan) = ("switch.pump", "switch.fan");
    hub.until_it_is(pump, "unknown").await?;
    hub.until_it_is(fan, "unknown").await?;
    let ids = hub.ids();
    let ((one, first), (two, second)) = (one.unplug().await?, two.unplug().await?);
    hub.until_it_is(pump, "unavailable").await?;
    hub.until_it_is(fan, "unavailable").await?;
    let mut one = one.plug_in_at(second).await?;
    let mut two = two.plug_in_at(first).await?;
    hub.until_it_is(pump, "unknown").await?;
    hub.until_it_is(fan, "unknown").await?;
    assert_eq!(hub.ids(), ids);
    for (id, node) in [(pump, &mut one), (fan, &mut two)] {
        hub.call("switch.turn_on", id, serde_json::json!({}))
            .await?;
        assert!(node.is_told::<SwitchCommandRequest>().await?.state, "{id}");
        hub.until_it_is(id, "on").await?;
    }
    hub.stop().await
}

/// A device with one switch, which has the same number on each of them.
fn device(name: &str, mac: &str) -> Setup {
    let switch = ListEntitiesSwitchResponse {
        key: 1,
        ..ListEntitiesSwitchResponse::default()
    };
    Setup::new(name, name, mac).with(&switch)
}

const VALVE: &str = "00:00:5E:00:53:61";
const FAN: &str = "00:00:5E:00:53:62";

/// Two devices that the home has reached, both without power now, and where
/// they were.
async fn reached(
    hub: &Hub,
    one: Node,
    two: Node,
) -> Result<[(Setup, std::net::SocketAddr); 2], TestError> {
    one.is_heard().await?;
    two.is_heard().await?;
    let both = [one.unplug().await?, two.unplug().await?];
    let is_away = |hub: &Hub| {
        let mut ids = hub.ids().into_iter();
        ids.all(|id| hub.state(&id).as_deref() == Some("unavailable"))
    };
    hub.until("both are away", is_away).await?;
    Ok(both)
}

/// The valve sleeps, and the router gives its address to the fan. An order for
/// the valve goes to the valve or fails.
#[tokio::test]
async fn an_order_is_for_the_device_it_names() -> TestResult {
    let scratch = Scratch::new()?;
    let mut valve = device("valve", VALVE).being(&is(false));
    valve.info.has_deep_sleep = true;
    let (valve, fan) = (valve.plug_in().await?, device("fan", FAN).plug_in().await?);
    let hub = Hub::start(&scratch, vec![at(&valve), at(&fan)])?;
    hub.until_it_is("switch.valve", "off").await?;
    hub.until_it_is("switch.fan", "unknown").await?;
    let (fan, other) = fan.unplug().await?;
    let (valve, address) = valve.goes().await?;
    hub.until_it_is("switch.fan", "unavailable").await?;
    let mut fan = fan.plug_in_at(address).await?;
    hub.until_it_is("switch.fan", "unknown").await?;

    let on = serde_json::json!({});
    assert_eq!(hub.state("switch.valve").as_deref(), Some("off"));
    let refused = hub
        .refused("switch.turn_on", "switch.valve", on.clone())
        .await?;
    assert!(refused.contains("it is asleep"), "{refused}");
    assert_eq!(fan.commands_left(), 0);
    hub.call("switch.turn_on", "switch.fan", on.clone()).await?;
    assert!(fan.is_told::<SwitchCommandRequest>().await?.state);

    // It wakes up at the other address.
    let mut valve = valve.plug_in_at(other).await?;
    valve.is_heard().await?;
    hub.call("switch.turn_on", "switch.valve", on).await?;
    assert!(valve.is_told::<SwitchCommandRequest>().await?.state);
    assert_eq!(fan.commands_left(), 0);
    hub.stop().await
}

/// Nobody looks for the valve any more when the adapter has stopped.
#[tokio::test]
async fn a_device_whose_address_has_gone_is_away_after_the_stop() -> TestResult {
    let scratch = Scratch::new()?;
    let mut valve = device("valve", VALVE).being(&is(false));
    valve.info.has_deep_sleep = true;
    let (valve, fan) = (valve.plug_in().await?, device("fan", FAN).plug_in().await?);
    let mut hub = Hub::start(&scratch, vec![at(&valve), at(&fan)])?;
    hub.until_it_is("switch.valve", "off").await?;
    hub.until_it_is("switch.fan", "unknown").await?;
    let (fan, _) = fan.unplug().await?;
    let (_, address) = valve.goes().await?;
    hub.until_it_is("switch.fan", "unavailable").await?;
    let _fan = fan.plug_in_at(address).await?;
    hub.until_it_is("switch.fan", "unknown").await?;
    hub.stop_adapter().await?;
    assert_eq!(hub.state("switch.valve").as_deref(), Some("unavailable"));
    hub.stop().await
}

/// Only the board that a person has named stands in for the old one, whoever is
/// at its address when the home starts.
#[tokio::test]
async fn another_device_does_not_stand_in_for_the_old_one() -> TestResult {
    let old = "00:00:5E:00:53:63".parse()?;
    // With the address of the new one, and without it.
    for (mac, line) in [
        (
            Some("00:00:5E:00:53:64".parse()?),
            "has another MAC address",
        ),
        (None, ""),
    ] {
        let (log, _listening) = Log::new();
        let scratch = Scratch::new()?;
        let fan = device("fan", FAN).plug_in().await?;
        let hub = Hub::start(&scratch, vec![at(&fan)])?;
        hub.until_it_is("switch.fan", "unknown").await?;
        let known = hub.home.entities().get("switch.fan");
        let config = DeviceConfig {
            mac,
            replaces: Some(old),
            ..at(&fan)
        };
        let mut hub = hub;
        hub.stop_adapter().await?;
        let second = Esphome::start(vec![config], hub.home.clone())?;
        if line.is_empty() {
            hub.until_it_is("switch.fan", "unknown").await?;
        } else {
            let said = log.line(1).await?;
            assert!(said.contains(line), "{said}");
        }
        assert_eq!(hub.ids(), ["switch.fan"]);
        assert_eq!(hub.home.entities().get("switch.fan"), known);
        second.stop().await;
        hub.stop().await?;
    }
    Ok(())
}

/// The heater is named by its own entry. The other entry does not take it in,
/// also if the two have swapped their addresses.
#[tokio::test]
async fn a_device_with_an_entry_of_its_own_belongs_to_that() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let (heater, old) = ("00:00:5E:00:53:65", "00:00:5E:00:53:66");
    let one = device("heater", heater).plug_in().await?;
    let two = device("fan", FAN).plug_in().await?;
    let named = DeviceConfig {
        mac: Some(heater.parse()?),
        replaces: Some(old.parse()?),
        ..at(&one)
    };
    let hub = Hub::start(&scratch, vec![named, at(&two)])?;
    hub.until_it_is("switch.heater", "unknown").await?;
    hub.until_it_is("switch.fan", "unknown").await?;
    let [(one, _), (_, second)] = reached(&hub, one, two).await?;
    let one = one.plug_in_at(second).await?;
    within("the line", async {
        while !log
            .lines()
            .iter()
            .any(|line| line.contains("given another address for"))
        {
            a_moment().await;
        }
    })
    .await?;
    assert_eq!(hub.ids().len(), 2, "{:?}", hub.ids());
    assert_eq!(one.listeners(), 0);
    hub.stop().await
}

/// A device that has been reached with its key is not taken in without one.
#[tokio::test]
async fn a_key_is_not_given_up_with_an_exchange() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let key = [7; 32];
    let one = device("valve", VALVE).with_key(key).plug_in().await?;
    let two = device("fan", FAN).plug_in().await?;
    let hub = Hub::start(&scratch, vec![with_key(&one, key), at(&two)])?;
    hub.until_it_is("switch.valve", "unknown").await?;
    hub.until_it_is("switch.fan", "unknown").await?;
    let [_, (_, second)] = reached(&hub, one, two).await?;
    let without = device("valve", VALVE).plug_in_at(second).await?;
    within("the line", async {
        while !log
            .lines()
            .iter()
            .any(|line| line.contains("had a key when"))
        {
            a_moment().await;
        }
    })
    .await?;
    assert_eq!(without.listeners(), 0);
    assert_eq!(hub.state("switch.valve").as_deref(), Some("unavailable"));
    hub.stop().await
}

/// Without a MAC address or a name in its settings nobody can tell whom a
/// password is for, so it stays with the device that was there first.
#[tokio::test]
async fn a_password_stays_with_its_device() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let one = device("valve", VALVE).plug_in().await?;
    let two = device("fan", FAN).plug_in().await?;
    let with_password = DeviceConfig {
        password: Some("open please".to_owned().into()),
        ..at(&one)
    };
    let hub = Hub::start(&scratch, vec![with_password, at(&two)])?;
    hub.until_it_is("switch.valve", "unknown").await?;
    hub.until_it_is("switch.fan", "unknown").await?;
    let [(_, first), (two, _)] = reached(&hub, one, two).await?;
    let two = two.plug_in_at(first).await?;
    within("the line", async {
        while !log
            .lines()
            .iter()
            .any(|line| line.contains("is another one than before"))
        {
            a_moment().await;
        }
    })
    .await?;
    assert_eq!(two.listeners(), 0);
    hub.stop().await
}

/// Wait until a line of the log has `text` in it.
async fn says(log: &Log, text: &str) -> Result<String, TestError> {
    within(text, async {
        loop {
            let found = log.lines().into_iter().find(|line| line.contains(text));
            if let Some(line) = found {
                return line;
            }
            a_moment().await;
        }
    })
    .await
}

/// Each of the two has a key of its own. They are found again all the same, and
/// nobody has to touch the settings.
#[tokio::test]
async fn two_devices_with_their_keys_swap_their_addresses() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let one = device("valve", VALVE).with_key([1; 32]).plug_in().await?;
    let two = device("fan", FAN).with_key([2; 32]).plug_in().await?;
    let entries = vec![with_key(&one, [1; 32]), with_key(&two, [2; 32])];
    let hub = Hub::start_again(&scratch, entries.clone())?;
    hub.until_it_is("switch.valve", "unknown").await?;
    hub.until_it_is("switch.fan", "unknown").await?;
    let [(one, first), (two, second)] = reached(&hub, one, two).await?;
    let on = || serde_json::json!({});
    let mut one = one.plug_in_at(second).await?;
    let mut two = two.plug_in_at(first).await?;
    hub.until_it_is("switch.valve", "unknown").await?;
    hub.until_it_is("switch.fan", "unknown").await?;
    hub.call("switch.turn_on", "switch.valve", on()).await?;
    assert!(one.is_told::<SwitchCommandRequest>().await?.state);
    hub.call("switch.turn_on", "switch.fan", on()).await?;
    assert!(two.is_told::<SwitchCommandRequest>().await?.state);
    assert!(!log.lines().iter().any(|line| line.contains("key")));
    hub.stop().await?;

    // Also after a start, with the settings as they were.
    let hub = Hub::start_again(&scratch, entries)?;
    one.is_heard().await?;
    two.is_heard().await?;
    hub.until_it_is("switch.valve", "on").await?;
    hub.until_it_is("switch.fan", "on").await?;
    assert_eq!(hub.ids(), ["switch.fan", "switch.valve"]);
    hub.stop().await
}

/// It says the address of the valve and does not have its key, but that of the
/// entry it is at.
#[tokio::test]
async fn a_device_without_the_right_key_stays_out() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let one = device("valve", VALVE).with_key([1; 32]).plug_in().await?;
    let two = device("fan", FAN).with_key([2; 32]).plug_in().await?;
    let entries = vec![with_key(&one, [1; 32]), with_key(&two, [2; 32])];
    let hub = Hub::start(&scratch, entries)?;
    hub.until_it_is("switch.valve", "unknown").await?;
    hub.until_it_is("switch.fan", "unknown").await?;
    let [_, (_, second)] = reached(&hub, one, two).await?;
    let other = device("valve", VALVE).with_key([2; 32]);
    let other = other.plug_in_at(second).await?;
    says(&log, "has another key").await?;
    assert_eq!(other.listeners(), 0);
    assert_eq!(hub.state("switch.valve").as_deref(), Some("unavailable"));
    hub.stop().await
}

/// A board breaks, and the next one breaks as well. The home knows the device by
/// the first one all the time, and says so.
#[tokio::test]
async fn a_board_is_replaced_twice() -> TestResult {
    let scratch = Scratch::new()?;
    let [a, b, c] = [
        "00:00:5E:00:53:71",
        "00:00:5E:00:53:72",
        "00:00:5E:00:53:73",
    ];
    let node = device("pump", a).plug_in().await?;
    let mut config = at(&node);
    let mut hub = Hub::start_again(&scratch, vec![config.clone()])?;
    hub.until_it_is("switch.pump", "unknown").await?;
    let known = hub.home.entities().get("switch.pump");
    let (_, address) = node.unplug().await?;
    hub.stop_adapter().await?;
    for (before, now) in [(a, b), (b, c)] {
        // The home was off when it was replaced.
        let node = device("pump", now).plug_in_at(address).await?;
        let (log, _listening) = Log::new();
        let devices = vec![config.clone()];
        let adapter = Esphome::start_in(scratch.path(), devices, hub.home.clone())?;
        let line = says(&log, "if you have replaced").await?;
        let advice = format!("write `mac: {now}` and `replaces: {a}` for it");
        assert!(line.contains(&advice), "{before}: {line}");
        assert_eq!(hub.state("switch.pump").as_deref(), Some("unavailable"));
        adapter.stop().await;

        config.mac = Some(now.parse()?);
        config.replaces = Some(a.parse()?);
        let devices = vec![config.clone()];
        let adapter = Esphome::start_in(scratch.path(), devices, hub.home.clone())?;
        hub.until_it_is("switch.pump", "unknown").await?;
        assert_eq!(hub.home.entities().get("switch.pump"), known);
        assert_eq!(hub.ids(), ["switch.pump"]);
        adapter.stop().await;
        node.unplug().await?;
    }
    hub.stop().await
}

/// It is a new device, and is to have names of its own.
#[tokio::test]
async fn a_new_device_at_an_old_address() -> TestResult {
    let scratch = Scratch::new()?;
    let node = device("fan", FAN).plug_in().await?;
    let mut config = at(&node);
    let hub = Hub::start_again(&scratch, vec![config.clone()])?;
    hub.until_it_is("switch.fan", "unknown").await?;
    let (_, address) = node.unplug().await?;
    hub.stop().await?;
    let _node = device("valve", VALVE).plug_in_at(address).await?;
    config.mac = Some(VALVE.parse()?);
    let hub = Hub::start_again(&scratch, vec![config])?;
    hub.until_it_is("switch.valve", "unknown").await?;
    assert_eq!(hub.state("switch.fan").as_deref(), Some("unavailable"));
    hub.stop().await
}

/// The valve had a key before the start, and its entry is gone. Somebody has to
/// say that it is right without one.
#[tokio::test]
async fn a_key_is_remembered_after_a_start() -> TestResult {
    let scratch = Scratch::new()?;
    let node = device("valve", VALVE).with_key([1; 32]).plug_in().await?;
    let entry = with_key(&node, [1; 32]);
    let hub = Hub::start_again(&scratch, vec![entry.clone()])?;
    hub.until_it_is("switch.valve", "unknown").await?;
    hub.stop().await?;
    let (_, address) = node.unplug().await?;

    let (log, _listening) = Log::new();
    let without = device("valve", VALVE).plug_in().await?;
    let mut config = at(&without);
    let hub = Hub::start_again(&scratch, vec![config.clone()])?;
    let line = says(&log, "had a key when").await?;
    assert!(line.contains(&format!("write `mac: {VALVE}`")), "{line}");
    assert_eq!(without.listeners(), 0);
    hub.stop().await?;
    config.mac = Some(VALVE.parse()?);
    let hub = Hub::start_again(&scratch, vec![config])?;
    hub.until_it_is("switch.valve", "unknown").await?;
    hub.stop().await?;
    without.unplug().await?;

    // In its own entry somebody has taken the key away on purpose, or has given
    // it another one.
    for key in [None, Some([9; 32])] {
        let mut setup = device("valve", VALVE);
        setup.key = key;
        let node = setup.plug_in_at(address).await?;
        let config = DeviceConfig {
            key: key.map(Into::into),
            ..entry.clone()
        };
        let hub = Hub::start_again(&scratch, vec![config])?;
        hub.until_it_is("switch.valve", "unknown").await?;
        hub.stop().await?;
        node.unplug().await?;
    }
    Ok(())
}

/// Two devices have the same key, as with one line in `secrets.yaml` for both, and
/// the valve gets one of its own: in the device and in the settings. The home has
/// written down the old one, which is still that of the fan.
async fn the_valve_gets_a_key_of_its_own(with_mac: bool) -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let one = device("valve", VALVE).with_key([1; 32]).plug_in().await?;
    let two = device("fan", FAN).with_key([1; 32]).plug_in().await?;
    let mut entries = [with_key(&one, [1; 32]), with_key(&two, [1; 32])];
    if with_mac {
        entries[0].mac = Some(VALVE.parse()?);
        entries[1].mac = Some(FAN.parse()?);
    }
    let hub = Hub::start_again(&scratch, entries.to_vec())?;
    hub.until_it_is("switch.valve", "unknown").await?;
    hub.until_it_is("switch.fan", "unknown").await?;
    hub.stop().await?;

    let (_, address) = one.unplug().await?;
    let one = device("valve", VALVE).with_key([9; 32]);
    let _one = one.plug_in_at(address).await?;
    entries[0].key = Some([9; 32].into());
    // The second time it is the new one that is written down.
    for _ in 0..2 {
        let hub = Hub::start_again(&scratch, entries.to_vec())?;
        hub.until_it_is("switch.valve", "unknown").await?;
        hub.until_it_is("switch.fan", "unknown").await?;
        hub.stop().await?;
    }
    assert!(log.lines().is_empty(), "{:?}", log.lines());
    Ok(())
}

#[tokio::test]
async fn one_of_two_with_the_same_key_gets_a_new_one() -> TestResult {
    the_valve_gets_a_key_of_its_own(false).await
}

#[tokio::test]
async fn one_of_two_with_the_same_key_and_its_address_gets_a_new_one() -> TestResult {
    the_valve_gets_a_key_of_its_own(true).await
}

/// Each of them is made anew with the key of the other one, and the settings say so.
#[tokio::test]
async fn two_boards_change_their_keys() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let one = device("valve", VALVE).with_key([1; 32]).plug_in().await?;
    let two = device("fan", FAN).with_key([2; 32]).plug_in().await?;
    let mut entries = [with_key(&one, [1; 32]), with_key(&two, [2; 32])];
    let hub = Hub::start_again(&scratch, entries.to_vec())?;
    hub.until_it_is("switch.valve", "unknown").await?;
    hub.until_it_is("switch.fan", "unknown").await?;
    hub.stop().await?;

    let (_, first) = one.unplug().await?;
    let (_, second) = two.unplug().await?;
    let one = device("valve", VALVE).with_key([2; 32]);
    let two = device("fan", FAN).with_key([1; 32]);
    let _one = one.plug_in_at(first).await?;
    let _two = two.plug_in_at(second).await?;
    entries[0].key = Some([2; 32].into());
    entries[1].key = Some([1; 32].into());
    for _ in 0..2 {
        let hub = Hub::start_again(&scratch, entries.to_vec())?;
        hub.until_it_is("switch.valve", "unknown").await?;
        hub.until_it_is("switch.fan", "unknown").await?;
        hub.stop().await?;
    }
    assert!(log.lines().is_empty(), "{:?}", log.lines());
    Ok(())
}
