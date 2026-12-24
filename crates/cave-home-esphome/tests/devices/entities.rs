// SPDX-License-Identifier: Apache-2.0
//! What a device does and tells, in the home: names, ids, states, attributes.

use crate::node::Setup;
use crate::support::{Hub, Scratch, TestResult, at};
use cave_home_esphome::adapter::Esphome;
use cave_home_esphome::messages::*;
use serde_json::json;

const MAC: &str = "00:00:5E:00:53:21";

fn station() -> Setup {
    Setup::new("weather-station", "Weather Station", MAC)
}

#[tokio::test]
async fn a_sensor_is_in_the_home_under_its_name() -> TestResult {
    let scratch = Scratch::new()?;
    let mut setup = station();
    setup.info.compilation_time = "Dec 1 2026".into();
    setup.info.manufacturer = "Example".into();
    setup.info.suggested_area = "Garden".into();
    let node = setup
        .with(&ListEntitiesSensorResponse {
            object_id: "temperature".into(),
            key: 1,
            name: "Temperature".into(),
            unit_of_measurement: "°C".into(),
            device_class: "temperature".into(),
            state_class: 1,
            icon: "mdi:thermometer".into(),
            accuracy_decimals: 1,
            ..ListEntitiesSensorResponse::default()
        })
        .being(&SensorStateResponse {
            key: 1,
            state: 21.1,
            ..SensorStateResponse::default()
        })
        .plug_in()
        .await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    let id = "sensor.weather_station_temperature";
    // As text, the number the device meant: it has sent 21.100000381.
    hub.until_it_is(id, "21.1").await?;
    assert_eq!(
        hub.attributes(id),
        json!({
            "device_class": "temperature",
            "icon": "mdi:thermometer",
            "state_class": "measurement",
            "unit_of_measurement": "°C",
        })
    );
    let name = hub.home.states().get(id).map(|state| state.name());
    assert_eq!(name.as_deref(), Some("Weather Station Temperature"));

    let entity = hub.home.entities().get(id).ok_or("no entity")?;
    assert_eq!(entity.platform, "esphome");
    assert_eq!(entity.unique_id, "00:00:5E:00:53:21-sensor-temperature");
    let [device] = &hub.home.devices().list()[..] else {
        return Err("there is one device".into());
    };
    assert_eq!(entity.device_id.as_ref(), Some(&device.id));
    assert_eq!(
        device.connections,
        [("mac".into(), "00:00:5e:00:53:21".into())].into()
    );
    assert_eq!(device.identifiers, [("esphome".into(), MAC.into())].into());
    assert_eq!(device.name.as_deref(), Some("Weather Station"));
    assert_eq!(device.manufacturer.as_deref(), Some("Example"));
    assert_eq!(device.model.as_deref(), Some("example board"));
    assert_eq!(device.sw_version.as_deref(), Some("2026.12.2 (Dec 1 2026)"));
    let area = hub.home.entities().area_of(id).map(|area| area.name);
    assert_eq!(area.as_deref(), Some("Garden"));

    node.says(&SensorStateResponse {
        key: 1,
        state: -7.0,
        ..SensorStateResponse::default()
    });
    hub.until_it_is(id, "-7.0").await?;
    // The sensor is broken, or has nothing to say yet.
    for state in [
        SensorStateResponse {
            key: 1,
            state: f32::NAN,
            ..SensorStateResponse::default()
        },
        SensorStateResponse {
            key: 1,
            state: 3.0,
            missing_state: true,
            device_id: 0,
        },
    ] {
        node.says(&state);
        hub.until_it_is(id, "unknown").await?;
        node.says(&SensorStateResponse {
            key: 1,
            state: 3.0,
            ..SensorStateResponse::default()
        });
        hub.until_it_is(id, "3.0").await?;
    }
    hub.stop().await
}

#[tokio::test]
async fn points_in_time_are_written_as_the_home_writes_them() -> TestResult {
    let scratch = Scratch::new()?;
    let text = |key, name: &str, class: &str| ListEntitiesTextSensorResponse {
        key,
        name: name.into(),
        object_id: name.to_lowercase(),
        device_class: class.into(),
        ..ListEntitiesTextSensorResponse::default()
    };
    let said = |key, state: &str| TextSensorStateResponse {
        key,
        state: state.into(),
        ..TextSensorStateResponse::default()
    };
    let node = station()
        .with(&text(1, "Note", ""))
        .with(&text(2, "Rain", "timestamp"))
        .with(&text(3, "Service", "date"))
        .with(&ListEntitiesSensorResponse {
            key: 4,
            object_id: "start".into(),
            name: "Start".into(),
            device_class: "timestamp".into(),
            ..ListEntitiesSensorResponse::default()
        })
        .with(&ListEntitiesSensorResponse {
            key: 5,
            object_id: "up".into(),
            name: "Up".into(),
            device_class: "uptime".into(),
            ..ListEntitiesSensorResponse::default()
        })
        .being(&SensorStateResponse {
            key: 5,
            state: 2048.0,
            ..SensorStateResponse::default()
        })
        .being(&said(1, "all well"))
        .being(&said(2, "2026-12-23T10:30:00+01:00"))
        .being(&said(3, "2027-03-01"))
        .being(&SensorStateResponse {
            key: 4,
            state: 1024.0,
            ..SensorStateResponse::default()
        })
        .plug_in()
        .await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is("sensor.weather_station_note", "all well")
        .await?;
    hub.until_it_is("sensor.weather_station_rain", "2026-12-23T09:30:00+00:00")
        .await?;
    hub.until_it_is("sensor.weather_station_service", "2027-03-01")
        .await?;
    hub.until_it_is("sensor.weather_station_start", "1970-01-01T00:17:04+00:00")
        .await?;
    hub.until_it_is("sensor.weather_station_up", "1970-01-01T00:34:08+00:00")
        .await?;
    let text = hub.home.entities().get("sensor.weather_station_note");
    let text = text.ok_or("no entity")?.unique_id;
    assert_eq!(text, "00:00:5E:00:53:21-text_sensor-note");
    for key in [2, 3] {
        node.says(&said(key, "soon"));
    }
    hub.until_it_is("sensor.weather_station_rain", "unknown")
        .await?;
    hub.until_it_is("sensor.weather_station_service", "unknown")
        .await?;
    node.says(&TextSensorStateResponse {
        missing_state: true,
        ..said(1, "all well")
    });
    hub.until_it_is("sensor.weather_station_note", "unknown")
        .await?;
    hub.stop().await
}

#[tokio::test]
async fn a_motion_sensor_and_one_that_says_whether_the_device_is_there() -> TestResult {
    let scratch = Scratch::new()?;
    let node = station()
        .with(&ListEntitiesBinarySensorResponse {
            key: 1,
            object_id: "motion".into(),
            name: "Motion".into(),
            device_class: "motion".into(),
            ..ListEntitiesBinarySensorResponse::default()
        })
        .with(&ListEntitiesBinarySensorResponse {
            key: 2,
            object_id: "status".into(),
            name: "Status".into(),
            // There is no such class.
            device_class: "wellbeing".into(),
            is_status_binary_sensor: true,
            ..ListEntitiesBinarySensorResponse::default()
        })
        .plug_in()
        .await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    let (motion, status) = (
        "binary_sensor.weather_station_motion",
        "binary_sensor.weather_station_status",
    );
    hub.until_it_is(status, "on").await?;
    assert_eq!(hub.state(motion).as_deref(), Some("unknown"));
    assert_eq!(hub.attributes(motion), json!({ "device_class": "motion" }));
    assert_eq!(hub.attributes(status), json!({}));
    let is = |state, missing_state| BinarySensorStateResponse {
        key: 1,
        state,
        missing_state,
        device_id: 0,
    };
    node.is_heard().await?;
    for (state, expected) in [
        (is(true, false), "on"),
        (is(false, false), "off"),
        (is(true, true), "unknown"),
    ] {
        node.says(&state);
        hub.until_it_is(motion, expected).await?;
    }
    node.unplug().await?;
    hub.until_it_is(motion, "unavailable").await?;
    hub.until_it_is(status, "off").await?;
    let home = hub.home.clone();
    hub.stop().await?;
    assert!(home.states().is_state(status, "unavailable"));
    Ok(())
}

/// The names of such a device are for people only: its ids come from what the
/// firmware calls it.
#[tokio::test]
async fn names_that_are_missing_come_from_the_device() -> TestResult {
    let scratch = Scratch::new()?;
    let mut setup = Setup::new("hall_plug-2", "", "00005e005322");
    setup.info.project_name = "example.plug".into();
    setup.info.project_version = "3".into();
    let switch = |key, name: &str| ListEntitiesSwitchResponse {
        key,
        name: name.into(),
        ..ListEntitiesSwitchResponse::default()
    };
    let node = setup
        .with(&switch(1, ""))
        .with(&switch(2, "Night light (left)"))
        .plug_in()
        .await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is("switch.hall_plug_2", "unknown").await?;
    hub.until_it_is("switch.hall_plug_2_night_light_left", "unknown")
        .await?;
    let unique_ids: Vec<_> = hub.home.entities().list();
    let unique_ids: Vec<_> = unique_ids.iter().map(|entity| &*entity.unique_id).collect();
    assert_eq!(
        unique_ids,
        [
            "00:00:5E:00:53:22-switch-hall_plug-2",
            "00:00:5E:00:53:22-switch-night_light__left_",
        ]
    );
    let device = hub.home.devices().list().remove(0);
    assert_eq!(device.name.as_deref(), Some("Hall Plug-2"));
    assert_eq!(device.manufacturer.as_deref(), Some("example"));
    assert_eq!(device.model.as_deref(), Some("plug"));
    assert_eq!(device.sw_version.as_deref(), Some("3 (ESPHome 2026.12.2)"));
    hub.stop().await
}

/// One board in the hall with the lock of the shed behind it.
#[tokio::test]
async fn a_device_behind_another_is_a_device_of_its_own() -> TestResult {
    let scratch = Scratch::new()?;
    let mut setup = station();
    setup.info.areas = vec![AreaInfo {
        area_id: 5,
        name: "Garden".into(),
    }];
    setup.info.devices = vec![
        SubDevice {
            device_id: 7,
            name: "Shed".into(),
            area_id: 5,
        },
        SubDevice {
            device_id: 8,
            name: String::new(),
            area_id: 0,
        },
    ];
    let door = |device_id, name: &str| ListEntitiesBinarySensorResponse {
        // The same thing of three devices can have the same key.
        key: 1,
        name: name.into(),
        object_id: "door".into(),
        device_class: "door".into(),
        device_id,
        ..ListEntitiesBinarySensorResponse::default()
    };
    let is = |device_id, state| BinarySensorStateResponse {
        key: 1,
        state,
        device_id,
        ..BinarySensorStateResponse::default()
    };
    let node = setup
        .with(&door(0, "Door"))
        .with(&door(7, "Door"))
        .with(&door(8, "Window"))
        .plug_in()
        .await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    node.is_heard().await?;
    node.says(&is(7, true));
    hub.until_it_is("binary_sensor.shed_door", "on").await?;
    node.says(&is(0, false));
    hub.until_it_is("binary_sensor.weather_station_door", "off")
        .await?;
    assert_eq!(hub.state("binary_sensor.shed_door").as_deref(), Some("on"));
    let unnamed = "binary_sensor.weather_station_window";
    assert_eq!(hub.state(unnamed).as_deref(), Some("unknown"));

    let entity = hub
        .home
        .entities()
        .get("binary_sensor.shed_door")
        .ok_or("no entity")?;
    assert_eq!(entity.unique_id, "00:00:5E:00:53:21-binary_sensor-door@7");
    let shed = entity.device_id.and_then(|id| hub.home.devices().get(&id));
    let shed = shed.ok_or("no device")?;
    assert_eq!(
        shed.identifiers,
        [("esphome".into(), format!("{MAC}_7"))].into()
    );
    let via = shed
        .via_device_id
        .and_then(|id| hub.home.devices().get(&id));
    assert_eq!(
        via.and_then(|via| via.name).as_deref(),
        Some("Weather Station")
    );
    let area = hub.home.entities().area_of("binary_sensor.shed_door");
    assert_eq!(area.map(|area| area.name).as_deref(), Some("Garden"));
    hub.stop().await
}

/// Whoever set up the device has hidden one thing, and another one is a camera.
#[tokio::test]
async fn what_is_hidden_or_unknown_is_left_out() -> TestResult {
    let scratch = Scratch::new()?;
    let mut setup = station().with(&ListEntitiesSwitchResponse {
        key: 1,
        object_id: "pump".into(),
        name: "Pump".into(),
        ..ListEntitiesSwitchResponse::default()
    });
    setup.things.push((43, Vec::new()));
    let node = setup
        .with(&ListEntitiesSwitchResponse {
            key: 2,
            object_id: "test".into(),
            name: "Test".into(),
            disabled_by_default: true,
            ..ListEntitiesSwitchResponse::default()
        })
        // Of a thing that nobody has heard of.
        .being(&SwitchStateResponse {
            key: 99,
            state: true,
            device_id: 0,
            missing_state: false,
        })
        .being(&SwitchStateResponse {
            key: 1,
            state: true,
            device_id: 0,
            missing_state: false,
        })
        .plug_in()
        .await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is("switch.weather_station_pump", "on").await?;
    assert_eq!(hub.ids(), ["switch.weather_station_pump"]);
    hub.stop().await
}

/// A name can have anything in it, and be as long as a message.
#[tokio::test]
async fn names_are_one_short_line() -> TestResult {
    let scratch = Scratch::new()?;
    let node = station()
        .with(&ListEntitiesSwitchResponse {
            key: 1,
            object_id: "pump".into(),
            name: format!(" Pump\n\u{1b}[31m  {}", "x".repeat(300)),
            ..ListEntitiesSwitchResponse::default()
        })
        .plug_in()
        .await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until("the pump", |hub| !hub.home.states().all(None).is_empty())
        .await?;
    let name = hub.home.states().all(None).remove(0).name();
    assert_eq!(
        name,
        format!("Weather Station Pump [31m {}", "x".repeat(110))
    );
    hub.stop().await
}

/// A person has removed something that the device still does. It is no trouble
/// for the rest, and back when the device introduces itself again.
#[tokio::test]
async fn what_a_person_removes_comes_back_with_the_device() -> TestResult {
    let scratch = Scratch::new()?;
    let switch = |key, name: &str| ListEntitiesSwitchResponse {
        key,
        name: name.into(),
        ..ListEntitiesSwitchResponse::default()
    };
    let is = |key, state| SwitchStateResponse {
        key,
        state,
        device_id: 0,
        missing_state: false,
    };
    let node = station()
        .with(&switch(1, "Pump"))
        .with(&switch(2, "Fountain"))
        .being(&is(1, true))
        .being(&is(2, true))
        .plug_in()
        .await?;
    let (pump, fountain) = (
        "switch.weather_station_pump",
        "switch.weather_station_fountain",
    );
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is(fountain, "on").await?;
    hub.home.remove_entity(pump)?;
    node.says(&is(1, false));
    node.says(&is(2, false));
    hub.until_it_is(fountain, "off").await?;
    assert_eq!(hub.ids(), [fountain]);
    let (setup, address) = node.unplug().await?;
    let _node = setup.plug_in_at(address).await?;
    hub.until_it_is(pump, "off").await?;
    hub.stop().await
}

/// The one thing that is off while the device sleeps is what says whether the
/// device is there.
#[tokio::test]
async fn a_device_that_sleeps_is_not_there() -> TestResult {
    let scratch = Scratch::new()?;
    let mut setup = station()
        .with(&ListEntitiesSwitchResponse {
            key: 1,
            name: "Pump".into(),
            ..ListEntitiesSwitchResponse::default()
        })
        .being(&SwitchStateResponse {
            key: 1,
            state: true,
            device_id: 0,
            missing_state: false,
        })
        .with(&ListEntitiesBinarySensorResponse {
            key: 2,
            name: "Status".into(),
            is_status_binary_sensor: true,
            ..ListEntitiesBinarySensorResponse::default()
        });
    setup.info.has_deep_sleep = true;
    let node = setup.plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    let (pump, status) = (
        "switch.weather_station_pump",
        "binary_sensor.weather_station_status",
    );
    hub.until_it_is(pump, "on").await?;
    hub.until_it_is(status, "on").await?;
    let (setup, address) = node.goes().await?;
    hub.until_it_is(status, "off").await?;
    assert_eq!(hub.state(pump).as_deref(), Some("on"));
    let _node = setup.plug_in_at(address).await?;
    hub.until_it_is(status, "on").await?;
    hub.stop().await
}

/// It slept, and somebody has set it up anew in the meantime: what it said then
/// was about something else.
#[tokio::test]
async fn a_device_that_is_another_one_after_a_sleep() -> TestResult {
    let scratch = Scratch::new()?;
    let level = ListEntitiesSensorResponse {
        key: 1,
        name: "Level".into(),
        unit_of_measurement: "cm".into(),
        ..ListEntitiesSensorResponse::default()
    };
    let mut setup = station().with(&level).being(&SensorStateResponse {
        key: 1,
        state: 80.0,
        ..SensorStateResponse::default()
    });
    setup.info.has_deep_sleep = true;
    let node = setup.plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    let id = "sensor.weather_station_level";
    hub.until_it_is(id, "80.0").await?;
    let (mut setup, address) = node.goes().await?;
    setup.states.clear();
    setup.things = vec![
        ListEntitiesSensorResponse {
            unit_of_measurement: "m".into(),
            ..level
        }
        .body(),
    ];
    let _node = setup.plug_in_at(address).await?;
    hub.until_it_is(id, "unknown").await?;
    assert_eq!(hub.attributes(id)["unit_of_measurement"], json!("m"));
    hub.stop().await
}

/// A person removes the plug of one device, and that of another one gets its
/// id. From then on the first device says nothing about it any more.
#[tokio::test]
async fn an_id_that_belongs_to_another_device_now() -> TestResult {
    let scratch = Scratch::new()?;
    let is = |key, state| SwitchStateResponse {
        key,
        state,
        device_id: 0,
        missing_state: false,
    };
    let relay = ListEntitiesSwitchResponse {
        key: 1,
        object_id: "relay".into(),
        ..ListEntitiesSwitchResponse::default()
    };
    let plug = |address: &str| {
        let setup = Setup::new("plug", "Plug", address);
        setup.with(&relay).being(&is(1, true))
    };
    let fan = ListEntitiesSwitchResponse {
        key: 2,
        object_id: "fan".into(),
        name: "Fan".into(),
        ..relay.clone()
    };
    let first = plug("00:00:5E:00:53:41").with(&fan).being(&is(2, true));
    let first = first.plug_in().await?;
    let second = plug("00:00:5E:00:53:42").plug_in().await?;
    let (id, fan) = ("switch.plug", "switch.plug_fan");
    let mut hub = Hub::start(&scratch, vec![at(&first)])?;
    hub.until_it_is(fan, "on").await?;
    hub.home.remove_entity(id)?;
    let other = Esphome::start(vec![at(&second)], hub.home.clone())?;
    hub.until_it_is(id, "on").await?;

    // When the home knows the last thing it said, it has heard the rest.
    first.says(&is(1, false));
    first.says(&is(2, false));
    hub.until_it_is(fan, "off").await?;
    assert_eq!(hub.state(id).as_deref(), Some("on"));
    let _unplugged = first.unplug().await?;
    hub.until_it_is(fan, "unavailable").await?;
    hub.stop_adapter().await?;
    assert_eq!(hub.state(id).as_deref(), Some("on"));

    second.says(&is(1, false));
    hub.until_it_is(id, "off").await?;
    other.stop().await;
    hub.stop().await
}

/// It has just started, and does not know yet whether the pump runs.
#[tokio::test]
async fn a_switch_that_does_not_know_how_it_is() -> TestResult {
    let scratch = Scratch::new()?;
    let is = |missing_state| SwitchStateResponse {
        key: 1,
        missing_state,
        ..SwitchStateResponse::default()
    };
    let pump = ListEntitiesSwitchResponse {
        key: 1,
        name: "Pump".into(),
        ..ListEntitiesSwitchResponse::default()
    };
    let node = station().with(&pump).being(&is(false)).plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    let id = "switch.weather_station_pump";
    hub.until_it_is(id, "off").await?;
    node.says(&is(true));
    hub.until_it_is(id, "unknown").await?;
    hub.stop().await
}

/// `Çatı` and `Şatı` are the same when only the letters from a to z count. The
/// second one gets an id with its whole name, and keeps it.
#[tokio::test]
async fn names_with_other_letters_are_told_apart() -> TestResult {
    let scratch = Scratch::new()?;
    let light = |key, name: &str| ListEntitiesSwitchResponse {
        key,
        name: name.into(),
        ..ListEntitiesSwitchResponse::default()
    };
    let is = |key, state| SwitchStateResponse {
        key,
        state,
        ..SwitchStateResponse::default()
    };
    let (roof, castle) = ("switch.weather_station_cati", "switch.weather_station_sati");
    let both = station()
        .with(&light(1, "Çatı"))
        .with(&light(2, "Şatı"))
        .being(&is(1, true))
        .being(&is(2, false));
    let node = both.plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    hub.until_it_is(roof, "on").await?;
    hub.until_it_is(castle, "off").await?;
    let unique_id = |id| hub.home.entities().get(id).map(|entity| entity.unique_id);
    let mac = "00:00:5E:00:53:21";
    assert_eq!(unique_id(roof), Some(format!("{mac}-switch-_at_")));
    assert_eq!(unique_id(castle), Some(format!("{mac}/0/switch/Şatı")));

    // The roof is not there any more, and the other one is who it was.
    let (_, address) = node.unplug().await?;
    let alone = station().with(&light(2, "Şatı")).being(&is(2, true));
    let node = alone.plug_in_at(address).await?;
    hub.until_it_is(castle, "on").await?;
    assert_eq!(unique_id(roof), None);
    assert_eq!(unique_id(castle), Some(format!("{mac}/0/switch/Şatı")));

    // That one goes in its turn.
    let (_, address) = node.unplug().await?;
    let roof_alone = station().with(&light(1, "Çatı")).being(&is(1, true));
    let _node = roof_alone.plug_in_at(address).await?;
    hub.until_it_is(roof, "on").await?;
    assert_eq!(unique_id(castle), None);
    hub.stop().await
}

/// The device gets another light with such a name, and lists it first. The roof is
/// the one it was all the same, whatever a person calls it, also after a start.
#[tokio::test]
async fn a_new_thing_does_not_get_the_id_of_an_old_one() -> TestResult {
    let light = |key, name: &str| ListEntitiesSwitchResponse {
        key,
        name: name.into(),
        ..ListEntitiesSwitchResponse::default()
    };
    let is = |key, state| SwitchStateResponse {
        key,
        state,
        ..SwitchStateResponse::default()
    };
    let (roof, castle) = ("switch.weather_station_cati", "switch.station_sati");
    for starts_again in [false, true] {
        let scratch = Scratch::new()?;
        let node = station().with(&light(1, "Çatı")).plug_in().await?;
        let entries = vec![at(&node)];
        let hub = Hub::start(&scratch, entries.clone())?;
        hub.until_it_is(roof, "unknown").await?;
        hub.home.entities().rename(roof, Some("Attic"))?;
        let (_, address) = node.unplug().await?;
        hub.until_it_is(roof, "unavailable").await?;
        let hub = if starts_again {
            hub.stop().await?;
            None
        } else {
            Some(hub)
        };

        // The device itself has another name now as well.
        let mut both = station().with(&light(2, "Şatı")).with(&light(1, "Çatı"));
        both.info.friendly_name = "Station".into();
        let _node = both
            .being(&is(1, true))
            .being(&is(2, false))
            .plug_in_at(address)
            .await?;
        let hub = match hub {
            Some(hub) => hub,
            None => Hub::start(&scratch, entries)?,
        };
        hub.until_it_is(roof, "on").await?;
        hub.until_it_is(castle, "off").await?;
        let name = hub.home.entities().get(roof).and_then(|entity| entity.name);
        assert_eq!(name.as_deref(), Some("Attic"));
        assert_eq!(hub.ids().len(), 2);
        hub.stop().await?;
    }
    Ok(())
}
