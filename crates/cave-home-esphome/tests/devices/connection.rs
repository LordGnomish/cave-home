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
    let scratch = Scratch::new()?;
    let node = plug().plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is(PLUG, "on").await?;
    let mut changes = Changes::of(&hub.home);
    let (setup, address) = node.unplug().await?;
    hub.until_it_is(PLUG, "unavailable").await?;
    // Nobody waits for it, and the home leaves it out.
    hub.call("switch.turn_off", PLUG, json!({})).await?;
    let mut node = setup.plug_in_at(address).await?;
    hub.until_it_is(PLUG, "on").await?;
    assert_eq!(changes.so_far(PLUG), ["unavailable", "unknown", "on"]);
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
        line.contains("write `replaces: 00:00:5E:00:53:28` for it and start your home again"),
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
    assert!(line.contains("at another address already"), "{line}");
    third.stop().await;
    hub.stop().await
}

/// The router has given two devices the address of the other one. Both are the
/// same as before.
#[tokio::test]
async fn two_devices_swap_their_addresses() -> TestResult {
    let scratch = Scratch::new()?;
    let device = |name: &str, mac: &str| {
        let switch = ListEntitiesSwitchResponse {
            key: 1,
            ..ListEntitiesSwitchResponse::default()
        };
        Setup::new(name, name, mac).with(&switch)
    };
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
