// SPDX-License-Identifier: Apache-2.0
//! The table of announcements, against what Home Assistant makes of them.
//!
//! `tests/data/announcements.json` has the announcements and what is said and
//! asked afterwards, `home_assistant.json` how Home Assistant shows each
//! thing after every step, and what it tells the device
//! (`ask_home_assistant.py`). Here the same goes through [`Devices`] and a real
//! home, without a broker.

use super::*;
use crate::entity::{Message, Way};
use cave_home_hub::{Clock, HomeConfig};
use cave_home_mqtt::broker::topic::topic_matches;
use cave_home_mqtt::packet::QoS;
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

#[derive(Deserialize)]
struct Case {
    name: String,
    component: String,
    topic: Option<String>,
    config: Option<Value>,
    payload: Option<String>,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    say: Option<(String, String, bool)>,
    call: Option<(String, Value)>,
    wait: Option<u64>,
}

/// How everything is after a step.
#[derive(Debug, Deserialize, PartialEq)]
struct Answer {
    entities: Vec<Shown>,
    /// The topic, the payload, `qos` and `retain` of each message, and for how many
    /// seconds it counts if the device has said that.
    told: Vec<Value>,
    error: Option<String>,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Shown {
    id: String,
    name: Option<String>,
    state: String,
    attributes: Value,
    /// The device it belongs to, as the home knows it.
    device: Option<Known>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct Known {
    identifiers: Vec<String>,
    connections: Vec<(String, String)>,
    name: Option<String>,
    manufacturer: Option<String>,
    model: Option<String>,
    hw_version: Option<String>,
    sw_version: Option<String>,
    serial_number: Option<String>,
    /// Whether it is in a room.
    area: bool,
    /// What the device is known by that this one is a part of.
    within: Option<Vec<String>>,
}

/// A folder of its own for a home, removed when the test is over.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Result<Self, TestError> {
        let name = format!("cave-home-mqtt-discovery-{}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    /// Its clocks are set as those of the Home Assistant that was asked.
    fn home(&self) -> Result<Home, TestError> {
        let config = HomeConfig {
            data_dir: self.0.clone(),
        };
        let clock = Clock::system().in_zone("America/Los_Angeles")?;
        Ok(Home::prepare(config)?.with_clock(clock).start())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The devices of a home, and a clock.
struct Room {
    home: Home,
    devices: Devices,
    now: Now,
    orders: mpsc::Receiver<Order>,
    runtime: tokio::runtime::Runtime,
}

impl Room {
    fn new(home: Home) -> Result<Self, TestError> {
        let (sender, orders) = mpsc::channel(1);
        let mut devices = Devices::new(home.clone(), "homeassistant".to_owned(), sender);
        devices.locks = Some(true);
        Ok(Self {
            orders,
            runtime: tokio::runtime::Builder::new_current_thread().build()?,
            devices,
            home,
            now: (Instant::now(), OffsetDateTime::now_utc()),
        })
    }

    fn say(&mut self, topic: &str, payload: &str, is_kept: bool) -> TestResult {
        self.devices
            .hear(topic, payload.as_bytes(), is_kept, self.now)?;
        Ok(())
    }

    fn wait(&mut self, time: Duration) -> TestResult {
        self.now.0 += time;
        self.now.1 += time;
        self.devices.pass(self.now)?;
        Ok(())
    }

    /// Call a service of the home.
    fn call(&mut self, service: &str, data: &Value) -> Result<Vec<Message>, String> {
        let Self {
            home,
            devices,
            now,
            orders,
            runtime,
        } = self;
        let (domain, service) = service.split_once('.').unwrap_or_default();
        let services = home.services();
        let mut messages = Vec::new();
        runtime.block_on(async {
            let call = services.call(domain, service, Some(data.clone()), None, false);
            tokio::pin!(call);
            loop {
                let order = tokio::select! {
                    biased;
                    done = &mut call => {
                        return done.map(|_| messages).map_err(|error| error.to_string());
                    }
                    Some(order) = orders.recv() => order,
                };
                let asked = devices.ask(order.number, &order.wish, *now);
                order.answer(asked.and_then(|asked| {
                    messages.extend(asked.messages);
                    devices
                        .was_told(asked.number, asked.then, now.0)
                        .map_err(|_| AskError::NotSupported)
                }));
            }
        })
    }

    fn device(&self, entity_id: &str) -> Option<Known> {
        let id = self.home.entities().get(entity_id)?.device_id?;
        let device = self.home.devices().get(&id)?;
        let identifiers = device.identifiers.into_iter().map(|(_, name)| name);
        Some(Known {
            identifiers: identifiers.collect(),
            connections: device.connections.into_iter().collect(),
            name: device.name,
            manufacturer: device.manufacturer,
            model: device.model,
            hw_version: device.hw_version,
            sw_version: device.sw_version,
            serial_number: device.serial_number,
            area: device.area_id.is_some(),
            within: device.via_device_id.and_then(|via| {
                let parent = self.home.devices().get(&via)?;
                Some(
                    parent
                        .identifiers
                        .into_iter()
                        .map(|(_, name)| name)
                        .collect(),
                )
            }),
        })
    }

    /// Everything in the home, in the form of Home Assistant.
    fn shown(&self) -> Vec<Shown> {
        let states = self.home.states().all(None);
        let today = self.now.1.to_string();
        let today = today.split(' ').next().unwrap_or_default();
        states
            .into_iter()
            .map(|state| {
                let mut attributes = state.attributes;
                let name = attributes.remove("friendly_name");
                let is_now = state.state.starts_with(today) && state.state.contains('.');
                Shown {
                    device: self.device(&state.entity_id),
                    id: state.entity_id,
                    name: name.and_then(|name| name.as_str().map(str::to_owned)),
                    state: if is_now {
                        "NOW".to_owned()
                    } else {
                        state.state
                    },
                    attributes: json!(attributes),
                }
            })
            .collect()
    }
}

/// `value` with every number as a floating-point one: 21 and 21.0 are the same
/// in JSON.
fn even(value: &Value) -> Value {
    match value {
        Value::Number(number) => json!(number.as_f64()),
        Value::Array(list) => list.iter().map(even).collect(),
        Value::Object(map) => map
            .iter()
            .map(|(name, value)| (name.clone(), even(value)))
            .collect(),
        other => other.clone(),
    }
}

/// The parts of `given` that are not as `expected`, in words.
fn differences(given: &Answer, expected: &Answer) -> Vec<String> {
    let mut found = Vec::new();
    if given.told != expected.told {
        found.push(format!("told {:?} and not {:?}", given.told, expected.told));
    }
    if given.error.is_some() != expected.error.is_some() {
        found.push(format!(
            "error {:?} and not {:?}",
            given.error, expected.error
        ));
    }
    let ids = |answer: &Answer| {
        let entities = answer.entities.iter();
        let ids =
            entities.map(|entity| format!("{} {:?} {}", entity.id, entity.name, entity.state));
        ids.collect::<Vec<_>>()
    };
    if ids(given) != ids(expected) {
        found.push(format!("{:?} and not {:?}", ids(given), ids(expected)));
        return found;
    }
    for (given, expected) in given.entities.iter().zip(&expected.entities) {
        if given.device != expected.device {
            found.push(format!("{:?} and not {:?}", given.device, expected.device));
        }
        // A home shows nothing more of what it cannot reach.
        if given.state != "unavailable" && even(&given.attributes) != even(&expected.attributes) {
            found.push(format!(
                "{} and not {}",
                given.attributes, expected.attributes
            ));
        }
    }
    found
}

/// What Home Assistant does otherwise, by the name of the case and the number
/// of the step, and why.
const OTHERWISE: [(&str, usize, &str); 29] = [
    ("again, json", 2, COLORLESS),
    ("again, json", 3, COLORLESS),
    ("again, json", 4, OLD_SCHEMA),
    ("again, template", 4, OLD_SCHEMA),
    ("device without a name", 0, NAMELESS),
    ("device with a page, 0", 0, NAMELESS),
    ("device with a page, 4", 0, NAMELESS),
    ("again, siren", 5, SILENT_SIREN),
    ("again, siren", 6, SILENT_SIREN),
    ("again, siren", 7, SILENT_SIREN),
    ("fan with a speed", 10, NO_SPEED),
    ("vacuum that can do everything", 7, NOTHING_DONE),
    ("vacuum that is told nothing", 1, NOTHING_DONE),
    ("scene without a word", 1, NOTHING_DONE),
    ("humidifier with modes", 6, NOTHING_DONE),
    ("water heater with a mode and a switch", 3, NOTHING_DONE),
    ("alarm with a code", 8, NOTHING_DONE),
    ("alarm with a code", 9, NOTHING_DONE),
    ("alarm with a word", 3, NOTHING_DONE),
    ("alarm with a code the device looks at", 2, NOTHING_DONE),
    ("water heater", 13, TOO_HOT),
    ("water heater with limits", 3, TOO_HOT),
    ("water heater with limits", 4, TOO_HOT),
    ("water heater at its limits", 2, TOO_HOT),
    ("device with a room and no id of its own", 0, WITHOUT_ID),
    ("sensor of radon in another unit", 0, OWN_UNIT),
    ("sensor of radon in another unit", 1, OWN_UNIT),
    ("sensor in atmospheres of the weather", 0, OWN_UNIT),
    ("sensor in atmospheres of the weather", 1, OWN_UNIT),
];

/// Here it is with the other things of its device.
const WITHOUT_ID: &str = "a thing that has no id of its own is shown without its device";

/// The household has not chosen another one, and the home knows none.
const OWN_UNIT: &str = "a sensor is shown in the unit of the region, and not in that of its device";

/// It has not stopped because it was announced again.
const SILENT_SIREN: &str = "a siren that is announced once more forgets whether it sounds";

/// The services of this home switch a fan off for that.
const NO_SPEED: &str = "a fan with a speed of 0 is told its speed";

/// Whoever asked for it is told that nothing happened, and why.
const NOTHING_DONE: &str = "a device is not asked for what it cannot do, and nobody is told";

/// The services of this home look at the limits of the device.
const TOO_HOT: &str = "water can be heated to more than the device takes";

/// The lamp has said its color, and has not changed.
const COLORLESS: &str = "a light that is announced once more forgets which color it shows";

/// Here it speaks the new one at once.
const OLD_SCHEMA: &str = "a light that changes its schema keeps the old one until the next start";

/// A name nobody in the household has given it, and nobody understands.
const NAMELESS: &str = "a device that does not say its name is called `MQTT`";

fn differ(case: &Case, answers: &[Answer], room: &mut Room) -> Result<Vec<String>, TestError> {
    let mut wrong = Vec::new();
    let default = format!("homeassistant/{}/thing/config", case.component);
    let topic = case.topic.clone().unwrap_or(default);
    let config = case.config.as_ref().map(Value::to_string);
    let payload = case.payload.clone().or(config).unwrap_or_default();
    room.say(&topic, &payload, false)?;
    let mut given = vec![Answer {
        entities: room.shown(),
        told: Vec::new(),
        error: None,
    }];
    for step in &case.steps {
        // The home is told slower than a table is read.
        room.wait(Duration::ZERO)?;
        let mut told = Vec::new();
        let mut error = None;
        if let Some((topic, payload, is_kept)) = &step.say {
            if *is_kept {
                room.devices.routes.ask_again();
            }
            room.say(topic, payload, *is_kept)?;
        }
        if let Some((service, data)) = &step.call {
            match room.call(service, data) {
                Ok(messages) => told = messages,
                Err(problem) => error = Some(problem),
            }
        }
        if let Some(seconds) = step.wait {
            room.wait(Duration::from_secs(seconds))?;
        }
        let qos = |qos| match qos {
            QoS::AtMostOnce => 0,
            QoS::AtLeastOnce => 1,
            QoS::ExactlyOnce => 2,
        };
        // What the home says of its own accord has a test of its own.
        let counts = payload.contains("msg_exp_int");
        let told = told.into_iter().map(|message| {
            let way = message.way;
            let mut told = vec![message.topic.into(), message.payload.into()];
            told.extend([qos(way.qos).into(), way.retain.into()]);
            let time = way.counts_for.filter(|_| counts);
            told.extend(time.map(|time| time.as_secs().into()));
            Value::Array(told)
        });
        given.push(Answer {
            entities: room.shown(),
            told: told.collect(),
            error,
        });
    }
    for (step, (given, expected)) in given.iter().zip(answers).enumerate() {
        // An error in a message is the device's; here it is only not used.
        let is_message = step > 0 && case.steps[step - 1].say.is_some();
        let expected = Answer {
            entities: expected
                .entities
                .iter()
                .map(|shown| copy(shown, &expected.entities))
                .collect(),
            told: expected.told.clone(),
            error: expected.error.clone().filter(|_| !is_message),
        };
        let known = OTHERWISE
            .iter()
            .any(|(name, number, _)| (*name, *number) == (&*case.name, step));
        let differences = differences(given, &expected);
        if differences.is_empty() == known {
            wrong.push(format!(
                "{} [{step}]: {}",
                case.name,
                differences.join("; ")
            ));
        }
    }
    Ok(wrong)
}

/// `shown` as this home can have it: it knows no device that has no things.
fn copy(shown: &Shown, all: &[Shown]) -> Shown {
    let mut device = shown.device.clone();
    if let Some(device) = &mut device {
        let of_all = || all.iter().filter_map(|shown| shown.device.as_ref());
        let is_known = |within: &Vec<String>| of_all().any(|known| known.identifiers == *within);
        device.within = device.within.take().filter(is_known);
    }
    Shown {
        id: shown.id.clone(),
        name: shown.name.clone(),
        state: shown.state.clone(),
        attributes: shown.attributes.clone(),
        device,
    }
}

#[test]
fn announcements_become_what_they_become_in_home_assistant() -> TestResult {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../../tests/data/announcements.json"))?;
    let answers: Vec<Vec<Answer>> =
        serde_json::from_str(include_str!("../../tests/data/home_assistant.json"))?;
    assert_eq!(cases.len(), answers.len());
    let folder = Folder::new("table")?;
    let mut wrong = Vec::new();
    for (case, answers) in cases.iter().zip(&answers) {
        assert_eq!(case.steps.len() + 1, answers.len(), "{}", case.name);
        let _ = std::fs::remove_file(folder.0.join(cave_home_hub::FILE_NAME));
        let mut room = Room::new(folder.home()?)?;
        wrong.extend(differ(case, answers, &mut room)?);
    }
    assert!(
        wrong.is_empty(),
        "{}\n{} are wrong",
        wrong.join("\n"),
        wrong.len()
    );
    assert!(topic_matches("a/+", "a/b") && cases.len() > 400);
    Ok(())
}

/// An announcement of a plug at `topic`, with more in it.
fn plug(room: &mut Room, name: &str, more: Value) -> TestResult {
    let mut says = json!({
        "command_topic": "set", "state_topic": "state", "name": name, "unique_id": name,
    });
    if let (Some(says), Value::Object(more)) = (says.as_object_mut(), more) {
        says.extend(more);
    }
    let topic = format!("homeassistant/switch/{name}/config");
    room.say(&topic, &says.to_string(), false)
}

#[test]
fn whoever_asks_for_what_a_device_does_not_do_is_told_so() -> TestResult {
    let folder = Folder::new("errors")?;
    let mut room = Room::new(folder.home()?)?;
    for (kind, says) in [
        (
            "alarm_control_panel",
            json!({"code": "1234", "state_topic": "s"}),
        ),
        (
            "humidifier",
            json!({"target_humidity_command_topic": "h", "modes": ["eco"], "mode_command_topic": "m"}),
        ),
        (
            "vacuum",
            json!({"supported_features": ["fan_speed", "start"], "set_fan_speed_topic": "v", "fan_speed_list": ["low"]}),
        ),
    ] {
        let mut says = says;
        says["name"] = json!("a");
        says["command_topic"] = json!("c");
        let topic = format!("homeassistant/{kind}/a/config");
        room.say(&topic, &says.to_string(), false)?;
    }
    let vacuum = json!({"name": "b", "state_topic": "s"}).to_string();
    room.say("homeassistant/vacuum/b/config", &vacuum, false)?;
    let mut asked = |service: &str, entity: &str, name: &str, value: &str| {
        let mut data = json!({ "entity_id": entity });
        if !name.is_empty() {
            data[name] = json!(value);
        }
        room.call(service, &data)
            .map(|told| told.len())
            .map_err(|why| why.rsplit(": ").next().unwrap_or_default().to_owned())
    };
    let alarm = "alarm_control_panel.a";
    let disarm = "alarm_control_panel.alarm_disarm";
    let wrong = Err("the code is not right".to_owned());
    assert_eq!(asked(disarm, alarm, "code", "4321"), wrong);
    assert_eq!(asked(disarm, alarm, "code", ""), wrong);
    assert_eq!(asked(disarm, alarm, "", ""), wrong);
    assert_eq!(asked(disarm, alarm, "code", "1234"), Ok(1));
    let other = Err("the device does not have this value".to_owned());
    let mode = "humidifier.set_mode";
    assert_eq!(asked(mode, "humidifier.a", "mode", "party"), other);
    assert_eq!(asked(mode, "humidifier.a", "mode", "eco"), Ok(1));
    let speed = "vacuum.set_fan_speed";
    assert_eq!(asked(speed, "vacuum.a", "fan_speed", "storm"), other);
    assert_eq!(asked(speed, "vacuum.a", "fan_speed", "low"), Ok(1));
    let water = json!({"name": "a", "temperature_command_topic": "t", "mode_command_topic": "m"});
    let heat = "water_heater.set_temperature";
    let warm = json!({"entity_id": "water_heater.a", "temperature": 50, "operation_mode": "party"});
    let deaf = Err("the device cannot do that".to_owned());
    assert_eq!(asked("vacuum.start", "vacuum.b", "", ""), deaf);
    let place = "homeassistant/water_heater/a/config";
    room.say(place, &water.to_string(), false)?;
    let told = room.call(heat, &warm).map(|told| told.len());
    assert!(told.is_err_and(|why| why.ends_with("does not have this value")));
    Ok(())
}

/// Home Assistant has the broker keep it for the device if that says so (`qos`,
/// `retain`), and a door could open when nobody stands in front of it any more.
#[test]
fn what_nobody_expects_later_counts_for_ten_seconds() -> TestResult {
    let folder = Folder::new("moment")?;
    let mut room = Room::new(folder.home()?)?;
    let cover = |class: &str| json!({ "device_class": class });
    let mower = json!({
        "start_mowing_command_topic": "c", "pause_command_topic": "c", "stop_command_topic": "c",
        "dock_command_topic": "c",
    });
    let opens = [
        ("lock", "unlock", json!({})),
        ("valve", "open_valve", json!({})),
        ("valve", "open_valve", json!({ "reports_position": true })),
        (
            "alarm_control_panel",
            "alarm_disarm",
            json!({ "state_topic": "s" }),
        ),
        ("cover", "open_cover", cover("garage")),
        ("cover", "close_cover", cover("gate")),
        ("cover", "open_cover", cover("door")),
        ("cover", "open_cover", cover("window")),
        // It can be a gate.
        ("cover", "open_cover", json!({})),
        // Its blades turn.
        ("lawn_mower", "start_mowing", mower.clone()),
    ];
    let others = [
        ("cover", "open_cover", cover("blind")),
        ("cover", "open_cover", cover("curtain")),
        ("cover", "open_cover", cover("shade")),
        ("cover", "close_cover", cover("shutter")),
        ("switch", "turn_on", json!({})),
        ("button", "press", json!({})),
        ("scene", "turn_on", json!({ "payload_on": "ON" })),
        ("lawn_mower", "pause", mower.clone()),
        ("lawn_mower", "stop", mower.clone()),
        ("lawn_mower", "dock", mower),
        // Water that runs on does more harm than a valve that closes late.
        ("valve", "close_valve", json!({})),
        ("valve", "close_valve", json!({ "reports_position": true })),
    ];
    let mut told = |kind: &str, service: &str, more: &Value, time: Option<u32>| {
        let mut says = json!({ "name": "a", "command_topic": "c", "qos": 2, "retain": true });
        if let (Some(says), Some(more)) = (says.as_object_mut(), more.as_object()) {
            says.extend(more.clone());
            says.extend(time.map(|time| ("message_expiry_interval".to_owned(), json!(time))));
        }
        room.say(
            &format!("homeassistant/{kind}/a/config"),
            &says.to_string(),
            false,
        )?;
        let whom = json!({ "entity_id": format!("{kind}.a") });
        let told = room.call(&format!("{kind}.{service}"), &whom)?;
        let [message] = &told[..] else {
            return Err(format!("{kind} was told {told:?}").into());
        };
        // No thing changes its announcement as often as that.
        room.wait(Duration::from_secs(1))?;
        Ok::<_, TestError>(message.way)
    };
    let as_it_says = Way {
        qos: QoS::ExactlyOnce,
        retain: true,
        counts_for: None,
        clears: false,
    };
    let ten_seconds = Way {
        qos: QoS::AtMostOnce,
        retain: false,
        counts_for: Some(Duration::from_secs(10)),
        clears: true,
    };
    // Whoever knows better how long it counts, says so.
    let an_hour = Way {
        counts_for: Some(Duration::from_secs(3600)),
        ..as_it_says
    };
    for (things, way) in [(&opens[..], ten_seconds), (&others[..], as_it_says)] {
        for (kind, service, more) in things {
            assert_eq!(told(kind, service, more, None)?, way, "{kind} {more}");
            assert_eq!(told(kind, service, more, Some(3600))?, an_hour, "{kind}");
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Trigger {
    config: Value,
    topic: String,
    says: Vec<String>,
    is_there: bool,
    answers: Vec<bool>,
}

#[test]
fn a_trigger_is_an_event_when_a_rule_would_begin_in_home_assistant() -> TestResult {
    let table: Vec<Trigger> = serde_json::from_str(include_str!("../../tests/data/triggers.json"))?;
    let folder = Folder::new("triggers")?;
    for trigger in &table {
        let config = trigger.config.to_string();
        let _ = std::fs::remove_file(folder.0.join(cave_home_hub::FILE_NAME));
        let mut room = Room::new(folder.home()?)?;
        room.say("homeassistant/device_automation/a/config", &config, false)?;
        let events = room.shown();
        // One that listens to every topic of this form is left out here.
        let is_there = trigger.is_there && !config.contains("+/remote");
        assert_eq!(events.len(), usize::from(is_there), "{config}");
        let Some(event) = events.first() else {
            continue;
        };
        assert_eq!(event.state, "unknown", "{config}");
        for (says, answer) in trigger.says.iter().zip(&trigger.answers) {
            // What happened before the hub listened begins nothing.
            room.say(&trigger.topic, says, true)?;
            let before = room.home.states().get(&event.id).ok_or("gone")?.state;
            room.wait(Duration::from_secs(2))?;
            room.say(&trigger.topic, says, false)?;
            let after = room.home.states().get(&event.id).ok_or("gone")?.state;
            assert_eq!(before != after, *answer, "{says} for {config}");
        }
    }
    assert!(table.len() > 20);
    Ok(())
}

/// A press on a button of a remote control, as a trigger.
fn press(kind: &str, button: &str) -> Value {
    json!({
        "automation_type": "trigger", "topic": "remote", "payload": format!("{button} {kind}"),
        "type": kind, "subtype": button, "device": { "identifiers": "r", "name": "Remote" },
    })
}

#[test]
fn each_trigger_of_a_device_is_an_event_of_its_own() -> TestResult {
    let folder = Folder::new("presses")?;
    let mut room = Room::new(folder.home()?)?;
    let place = |name: &str| format!("homeassistant/device_automation/r/{name}/config");
    let (short, long) = (
        press("short_press", "button_1"),
        press("long_press", "button_1"),
    );
    room.say(&place("a"), &short.to_string(), false)?;
    room.say(&place("b"), &long.to_string(), false)?;
    // The same one in another place.
    room.say(&place("c"), &short.to_string(), false)?;
    room.say("remote", "button_1 long_press", false)?;
    let shown = room.shown();
    let known: Vec<_> = shown
        .iter()
        .map(|event| (&*event.id, event.name.as_deref(), &*event.state))
        .collect();
    let long_id = "event.remote_button_1_long_press";
    let short_id = "event.remote_button_1_short_press";
    assert_eq!(
        known,
        [
            (long_id, Some("Remote Button 1 long press"), "NOW"),
            (short_id, Some("Remote Button 1 short press"), "unknown"),
        ]
    );
    assert_eq!(
        shown[0].attributes,
        json!({ "event_type": "long_press", "event_types": ["long_press"] })
    );
    assert_eq!(room.device(long_id), room.device(short_id));
    // It says a little more about itself, and has not been pressed again.
    let mut more = long;
    more["qos"] = json!(1);
    room.say(&place("b"), &more.to_string(), false)?;
    assert_eq!(room.shown()[0].state, "NOW");
    // It moves to an announcement of the whole device, and stays the same.
    room.say(&place("a"), r#"{"migrate_discovery": true}"#, false)?;
    let whole = json!({
        "device": { "identifiers": "r", "name": "Remote" }, "origin": { "name": "t" },
        "components": { "a": { "platform": "device_automation", "automation_type": "trigger",
            "topic": "remote", "type": "short_press", "subtype": "button_1" } },
    });
    room.say("homeassistant/device/r/config", &whole.to_string(), false)?;
    assert_eq!(room.shown().len(), 2);
    room.say(&place("b"), "", false)?;
    assert_eq!(room.shown().len(), 1);
    // After the next start it is there at once, and once.
    let (home, runtime) = (room.home, room.runtime);
    runtime.block_on(home.stop())?;
    let mut room = Room::new(folder.home()?)?;
    let states = |room: &Room| {
        let shown = room.shown().into_iter();
        shown
            .map(|event| (event.id, event.state))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        states(&room),
        [(short_id.to_owned(), "unavailable".to_owned())]
    );
    room.say(&place("a"), &short.to_string(), false)?;
    assert_eq!(states(&room), [(short_id.to_owned(), "unknown".to_owned())]);
    Ok(())
}

/// What a device says of itself in words has a length, as every state has.
#[test]
fn a_word_that_is_too_long_is_not_used() -> TestResult {
    let folder = Folder::new("words")?;
    let mut room = Room::new(folder.home()?)?;
    let long = "x".repeat(256);
    let page = format!("https://example.com/{}", "x".repeat(2048));
    let cases = [
        (
            "light",
            json!({"state_topic": "on", "effect_state_topic": "s", "effect_command_topic": "e", "effect_list": ["a"]}),
            "effect",
            ["a".to_owned(), long.clone()],
        ),
        (
            "fan",
            json!({"direction_state_topic": "s", "direction_command_topic": "d"}),
            "direction",
            ["forward".to_owned(), long.clone()],
        ),
        (
            "vacuum",
            json!({"state_topic": "s", "supported_features": ["fan_speed"]}),
            "fan_speed",
            [
                r#"{"fan_speed": "low"}"#.to_owned(),
                json!({ "fan_speed": long }).to_string(),
            ],
        ),
        (
            "update",
            json!({"state_topic": "s"}),
            "installed_version",
            ["1.0".to_owned(), long.clone()],
        ),
        (
            "update",
            json!({"latest_version_topic": "s"}),
            "latest_version",
            ["1.0".to_owned(), long.clone()],
        ),
        (
            "update",
            json!({"state_topic": "s"}),
            "title",
            [
                r#"{"title": "Lamp"}"#.to_owned(),
                json!({ "title": long }).to_string(),
            ],
        ),
        (
            "update",
            json!({"state_topic": "s"}),
            "release_url",
            [
                r#"{"release_url": "https://example.com/a"}"#.to_owned(),
                json!({ "release_url": page }).to_string(),
            ],
        ),
    ];
    for (kind, says, attribute, [short, long]) in cases {
        let mut says = says;
        says["name"] = json!("a");
        says["command_topic"] = json!("c");
        let topic = format!("homeassistant/{kind}/a/config");
        room.say(&topic, &says.to_string(), false)?;
        let known = |room: &Room| {
            let state = room.home.states().get(&format!("{kind}.a"));
            state.and_then(|state| state.attributes.get(attribute).cloned())
        };
        room.say("on", "ON", false)?;
        room.say("s", &short, false)?;
        room.wait(EACH)?;
        let before = known(&room);
        assert!(
            before.as_ref().is_some_and(|it| !it.is_null()),
            "{attribute}"
        );
        room.say("s", &long, false)?;
        room.wait(EACH)?;
        assert_eq!(known(&room), before, "{attribute}");
        room.say(&topic, "", false)?;
    }
    Ok(())
}

/// A place at which something was announced is forgotten with it.
#[test]
fn nothing_is_left_of_a_place_when_the_thing_has_gone() -> TestResult {
    let folder = Folder::new("places")?;
    let mut room = Room::new(folder.home()?)?;
    let part =
        json!({"platform": "switch", "command_topic": "c", "unique_id": "a", "state_topic": "s"});
    let whole = |part: &Value| {
        json!({
            "device": { "identifiers": "d" }, "origin": { "name": "t" }, "components": { "a": part },
        })
        .to_string()
    };
    let topic = "homeassistant/device/d/config";
    room.say(topic, &whole(&part), false)?;
    assert_eq!(room.devices.by_source.len(), 1);
    room.say(topic, &whole(&json!({"platform": "switch"})), false)?;
    assert_eq!(room.shown().len(), 0);
    assert_eq!(room.devices.by_source.len(), 0);
    room.say(topic, &whole(&part), false)?;
    room.devices.fails_at = Some("strange");
    room.say("s", "strange", false)?;
    assert_eq!(room.devices.by_source.len(), 0);
    Ok(())
}

#[test]
fn a_siren_sounds_on_when_it_is_announced_again() -> TestResult {
    let folder = Folder::new("siren")?;
    let mut room = Room::new(folder.home()?)?;
    let topic = "homeassistant/siren/a/config";
    let mut says = json!({"name": "a", "command_topic": "c", "state_topic": "s"});
    room.say(topic, &says.to_string(), false)?;
    room.say("s", r#"{"state": "ON", "duration": 9}"#, false)?;
    says["icon"] = json!("mdi:bell");
    room.say(topic, &says.to_string(), false)?;
    let siren = room.home.states().get("siren.a").ok_or("no siren")?;
    assert_eq!(siren.state, "on");
    assert_eq!(siren.attributes.get("duration"), Some(&json!(9)));
    Ok(())
}

#[test]
fn nothing_is_due_while_there_is_nothing_to_do() -> TestResult {
    let folder = Folder::new("quiet")?;
    let mut room = Room::new(folder.home()?)?;
    plug(&mut room, "a", json!({}))?;
    room.say("state", "ON", false)?;
    assert_eq!(room.devices.next_moment(), None);
    // More than the home is told at once: the rest is due later, once.
    for _ in 0..100 {
        room.say("state", "OFF", false)?;
        room.say("state", "ON", false)?;
    }
    room.say("state", "OFF", false)?;
    assert!(room.home.states().is_state("switch.a", "on"));
    assert_eq!(room.devices.next_moment(), Some(room.now.0 + EACH));
    room.wait(EACH)?;
    assert_eq!(room.devices.next_moment(), None);
    assert!(room.home.states().is_state("switch.a", "off"));
    // Something was added to the home. That is looked at once.
    room.devices.has_changed(room.now.0);
    room.devices.has_changed(room.now.0);
    assert_eq!(room.devices.next_moment(), Some(room.now.0 + SOON));
    room.wait(SOON)?;
    assert_eq!(room.devices.next_moment(), None);
    // It says something that ends, and is gone before.
    let topic = "homeassistant/binary_sensor/b/config";
    let motion = r#"{"state_topic": "b", "off_delay": 5, "expire_after": 9}"#;
    room.say(topic, motion, false)?;
    room.say("b", "ON", false)?;
    let five = Some(room.now.0 + Duration::from_secs(5));
    assert_eq!(room.devices.next_moment(), five);
    room.say(topic, "", false)?;
    assert_eq!(room.devices.next_moment(), None);
    Ok(())
}

#[test]
fn the_home_is_told_twenty_times_at_once_and_then_five_times_a_second() -> TestResult {
    let folder = Folder::new("often")?;
    let mut room = Room::new(folder.home()?)?;
    let sensor = r#"{"state_topic": "state", "name": "Loud"}"#;
    room.say("homeassistant/sensor/loud/config", sensor, false)?;
    room.wait(Duration::from_secs(60))?;
    for number in 1..=30 {
        room.say("state", &number.to_string(), false)?;
    }
    let shown = |room: &Room| Some(room.home.states().get("sensor.loud")?.state);
    assert_eq!(shown(&room).as_deref(), Some("20"));
    room.wait(EACH)?;
    assert_eq!(shown(&room).as_deref(), Some("30"));
    room.say("state", "31", false)?;
    assert_eq!(shown(&room).as_deref(), Some("30"));
    room.wait(EACH)?;
    assert_eq!(shown(&room).as_deref(), Some("31"));
    Ok(())
}

#[test]
fn a_device_has_its_limits_for_attributes_and_names() -> TestResult {
    let folder = Folder::new("attributes")?;
    let mut room = Room::new(folder.home()?)?;
    let long = "x".repeat(500);
    let device = json!({ "identifiers": "1", "name": format!("a\n{long}"), "model": long });
    plug(
        &mut room,
        "a",
        json!({ "json_attributes_topic": "more", "device": device }),
    )?;
    let devices = room.home.devices().list();
    let device = devices.first().ok_or("no device")?;
    let lengths = [&device.name, &device.model].map(|text| text.as_ref().map(String::len));
    assert_eq!(lengths, [Some(64), Some(64)]);
    let entities = room.home.entities().list();
    let id = entities.first().ok_or("no entity")?.entity_id.clone();
    let count = |room: &Room| {
        let state = room.home.states().get(&id);
        state.map_or(0, |state| state.attributes.len())
    };
    let own = count(&room);
    let many: Map<String, Value> = (0..1000).map(|n| (format!("a{n}"), json!(n))).collect();
    room.say("more", &json!(many).to_string(), false)?;
    assert_eq!(count(&room), own + 128);
    let large = json!({ "a": "x".repeat(10_000), "b": "x".repeat(10_000) });
    room.say("more", &large.to_string(), false)?;
    assert_eq!(count(&room), own + 1);
    // What counts is everything in them, also in a list and in a map.
    let long = "x".repeat(5000);
    let list = json!([long, long]);
    let map = json!({ long.clone(): long });
    let large = json!({ "a": list, "b": map, "c": 1 });
    room.say("more", &large.to_string(), false)?;
    assert_eq!(count(&room), own + 1);
    // A message that is too long is not looked at.
    room.say("state", "ON", false)?;
    room.say("state", &format!("OFF{}", " ".repeat(MAX_MESSAGE)), false)?;
    room.devices.hear("state", &[0xff, 0xfe], false, room.now)?;
    let long = format!(r#"{{"a": 1, "b": 2}}{}"#, " ".repeat(MAX_MESSAGE));
    room.say("more", &long, false)?;
    assert_eq!(count(&room), own + 1);
    room.say("more", &long[..MAX_MESSAGE], false)?;
    assert_eq!(count(&room), own + 2);
    assert!(room.home.states().is_state(&id, "on"));
    Ok(())
}

/// What the home knows from before has its place, also if nobody has announced
/// it again yet.
#[test]
fn a_home_has_so_many_things() -> TestResult {
    let folder = Folder::new("full")?;
    let mut room = Room::new(folder.home()?)?;
    let known = |number: usize| (("switch".to_owned(), format!("p{number}")), None);
    room.devices.remembered = (2..MAX_ENTITIES).map(known).collect();
    let add = |room: &mut Room, number: usize| plug(room, &format!("p{number}"), json!({}));
    // There is room for two.
    for number in [MAX_ENTITIES, MAX_ENTITIES + 1, MAX_ENTITIES + 2] {
        add(&mut room, number)?;
    }
    assert_eq!(room.devices.held.len(), 2);
    // One that is known takes no more of it.
    add(&mut room, 2)?;
    add(&mut room, 0)?;
    assert_eq!(room.devices.held.len(), 3);
    // One goes, and there is room for one.
    room.say("homeassistant/switch/p2/config", "", false)?;
    add(&mut room, 0)?;
    add(&mut room, 1)?;
    assert_eq!(room.devices.held.len(), 3);
    Ok(())
}

/// Only a thing with a device of its own needs room for one.
#[test]
fn a_home_has_so_many_devices() -> TestResult {
    let folder = Folder::new("devices")?;
    let mut room = Room::new(folder.home()?)?;
    let of = |id: &str| json!({ "device": { "identifiers": id } });
    plug(&mut room, "a", of("a"))?;
    for number in 1..MAX_DEVICES {
        let info = DeviceInfo::default();
        room.devices.count(Some(&number.to_string()), Some(&info));
    }
    plug(&mut room, "b", of("b"))?;
    assert_eq!(room.devices.held.len(), 1);
    plug(&mut room, "c", of("a"))?;
    plug(&mut room, "d", json!({}))?;
    assert_eq!(room.devices.held.len(), 3);
    Ok(())
}

/// A device in a device is one of them, however many things it has.
#[test]
fn a_device_in_a_device_needs_room_in_the_home() -> TestResult {
    let folder = Folder::new("devices-within")?;
    let mut room = Room::new(folder.home()?)?;
    let within = |id: &str| json!({ "device": { "identifiers": "box", "child_device": { "identifiers": id } } });
    plug(&mut room, "a", within("a"))?;
    for number in 3..MAX_DEVICES {
        let info = DeviceInfo::default();
        room.devices.count(Some(&number.to_string()), Some(&info));
    }
    plug(&mut room, "b", within("b"))?;
    plug(&mut room, "c", within("c"))?;
    plug(&mut room, "d", json!({ "device": { "identifiers": "d" } }))?;
    let ids =
        |room: &Room| -> Vec<String> { room.shown().into_iter().map(|shown| shown.id).collect() };
    assert_eq!(ids(&room), ["switch.a", "switch.b"]);
    // One more thing of the same, and one that changes to another device.
    plug(&mut room, "e", within("a"))?;
    plug(&mut room, "e", within("e"))?;
    assert_eq!(room.device("switch.e").ok_or("no e")?.identifiers, ["a"]);
    // The last thing of a device leaves room for another one.
    plug(&mut room, "b", within("a"))?;
    plug(&mut room, "c", within("c"))?;
    assert_eq!(ids(&room), ["switch.a", "switch.b", "switch.c", "switch.e"]);
    room.say("homeassistant/switch/c/config", "", false)?;
    plug(&mut room, "d", within("d"))?;
    assert_eq!(ids(&room), ["switch.a", "switch.b", "switch.d", "switch.e"]);
    Ok(())
}

/// Somebody has removed a plug, and another device has its id now.
#[test]
fn a_thing_speaks_only_for_itself() -> TestResult {
    let folder = Folder::new("removed")?;
    let mut room = Room::new(folder.home()?)?;
    plug(&mut room, "a", json!({}))?;
    room.home.remove_entity("switch.a")?;
    let other = room.home.add(
        NewEntity {
            platform: "other".to_owned(),
            unique_id: "1".to_owned(),
            domain: "switch".to_owned(),
            name: "a".to_owned(),
            device: None,
        },
        None,
    )?;
    assert_eq!(other.id().as_deref(), Some("switch.a"));
    room.say("state", "ON", false)?;
    assert!(room.home.states().is_state("switch.a", "unknown"));
    room.say("homeassistant/switch/a/config", "", false)?;
    assert_eq!(other.id().as_deref(), Some("switch.a"));
    Ok(())
}

/// A bridge that is known, and one that is not.
#[test]
fn a_device_is_reached_through_another_one() -> TestResult {
    let folder = Folder::new("bridge")?;
    let mut room = Room::new(folder.home()?)?;
    let device = |id: &str, via: &str| json!({ "device": { "identifiers": id, "name": id, "via_device": via } });
    plug(
        &mut room,
        "a",
        json!({ "device": { "identifiers": "bridge" } }),
    )?;
    plug(&mut room, "b", device("lamp", "bridge"))?;
    plug(&mut room, "c", device("other", "nobody"))?;
    let devices = room.home.devices().list();
    let find = |id: &str| {
        let is_it = |(_, name): &(String, String)| name == id;
        devices
            .iter()
            .find(|device| device.identifiers.iter().any(is_it))
    };
    let bridge = find("bridge").ok_or("no bridge")?;
    let lamp = find("lamp").ok_or("no lamp")?;
    assert_eq!(lamp.via_device_id.as_ref(), Some(&bridge.id));
    let other = find("other").ok_or("no other")?;
    assert_eq!(other.via_device_id, None);
    Ok(())
}

/// What an event has with it is kept in the home, so it has an end.
#[test]
fn an_event_has_a_size() -> TestResult {
    let folder = Folder::new("event")?;
    let mut room = Room::new(folder.home()?)?;
    let button = r#"{"state_topic": "state", "event_types": ["press"], "name": "Button"}"#;
    room.say("homeassistant/event/button/config", button, false)?;
    let press = |text: &str| json!({ "event_type": "press", "text": text }).to_string();
    room.say("state", &press(&"x".repeat(17 * 1024)), false)?;
    assert!(room.home.states().is_state("event.button", "unknown"));
    room.say("state", &press("x"), false)?;
    assert!(!room.home.states().is_state("event.button", "unknown"));
    Ok(())
}

/// What is empty has a weight as well.
#[test]
fn what_a_thing_keeps_has_a_weight() -> TestResult {
    let folder = Folder::new("weight")?;
    let mut room = Room::new(folder.home()?)?;
    plug(&mut room, "a", json!({ "json_attributes_topic": "more" }))?;
    let button = r#"{"state_topic": "press", "event_types": ["press"], "name": "Button"}"#;
    room.say("homeassistant/event/button/config", button, false)?;
    for (item, fits, is_too_much) in [
        (json!(""), 1900, 2100),
        (json!([]), 1900, 2100),
        (json!(null), 1900, 2100),
        (json!({}), 1900, 2100),
        (json!({ "b": "" }), 85, 100),
        (json!([[[""]]]), 480, 530),
        (json!("x".repeat(68)), 200, 700),
    ] {
        for (count, is_kept) in [(fits, true), (is_too_much, false)] {
            let list = vec![item.clone(); count];
            room.say("more", &json!({ "list": list }).to_string(), false)?;
            let plug = room.home.states().get("switch.a").ok_or("no plug")?;
            assert_eq!(
                plug.attributes.contains_key("list"),
                is_kept,
                "{item} {count}"
            );
            let press = json!({ "event_type": "press", "count": count, "list": list });
            room.say("press", &press.to_string(), false)?;
            let button = room.home.states().get("event.button").ok_or("no button")?;
            let is_there = button.attributes.get("count") == Some(&json!(count));
            assert_eq!(is_there, is_kept, "{item} {count}");
            room.wait(EACH)?;
        }
    }
    // The first ones that have room are used.
    let many: Map<String, Value> = (0..200).map(|at| (format!("{at:03}"), json!(1))).collect();
    room.say("more", &Value::Object(many).to_string(), false)?;
    let plug = room.home.states().get("switch.a").ok_or("no plug")?;
    assert!(plug.attributes.contains_key("127") && !plug.attributes.contains_key("128"));
    Ok(())
}

/// How a text has to look is said in few words.
#[test]
fn a_form_has_a_size() -> TestResult {
    let folder = Folder::new("form")?;
    let mut room = Room::new(folder.home()?)?;
    for (name, length, is_there) in [("a", 1024, true), ("b", 1025, false)] {
        let pattern = format!("[{}]", "a".repeat(length - 2));
        let says = json!({ "name": name, "command_topic": "c", "pattern": pattern });
        let place = format!("homeassistant/text/{name}/config");
        room.say(&place, &says.to_string(), false)?;
        let state = room.home.states().get(&format!("text.{name}"));
        assert_eq!(state.is_some(), is_there, "{length}");
    }
    Ok(())
}

/// Only a text is a password, and it stays one.
#[test]
fn only_a_text_is_a_password() -> TestResult {
    let folder = Folder::new("password")?;
    let mut room = Room::new(folder.home()?)?;
    let has = |room: &Room, id: &str, name: &str| {
        let state = room.home.states().get(id);
        state.and_then(|state| state.attributes.get(name).cloned())
    };
    plug(&mut room, "a", json!({ "json_attributes_topic": "more" }))?;
    let keypad = r#"{"state_topic": "press", "event_types": ["unlock"], "name": "Keypad"}"#;
    room.say("homeassistant/event/keypad/config", keypad, false)?;
    for (mode, expected) in [("eco", Some(json!("eco"))), ("password", None)] {
        room.say(
            "more",
            &json!({ "mode": mode, "b": mode }).to_string(),
            false,
        )?;
        assert_eq!(has(&room, "switch.a", "mode"), expected);
        assert_eq!(has(&room, "switch.a", "b"), Some(json!(mode)));
        let press = json!({ "event_type": "unlock", "mode": mode, "b": mode });
        room.say("press", &press.to_string(), false)?;
        assert_eq!(has(&room, "event.keypad", "mode"), expected);
        assert_eq!(has(&room, "event.keypad", "b"), Some(json!(mode)));
    }
    let mut text =
        json!({ "name": "Note", "state_topic": "note", "command_topic": "c", "mode": "password" });
    let place = "homeassistant/text/note/config";
    room.say(place, &text.to_string(), false)?;
    room.say("note", "1234", false)?;
    assert!(room.home.states().is_state("text.note", "1234"));
    text["icon"] = json!("mdi:lock");
    room.say(place, &text.to_string(), false)?;
    assert!(room.home.states().is_state("text.note", "1234"));
    text["mode"] = json!("text");
    room.say(place, &text.to_string(), false)?;
    assert!(room.home.states().is_state("text.note", "unknown"));
    room.say("note", "hello", false)?;
    text["max"] = json!(9);
    room.say(place, &text.to_string(), false)?;
    assert!(room.home.states().is_state("text.note", "hello"));
    Ok(())
}

/// A program that speaks for many devices says for all of them on one topic
/// that it is there.
#[test]
fn any_number_of_things_listens_to_one_topic() -> TestResult {
    let folder = Folder::new("listeners")?;
    let mut room = Room::new(folder.home()?)?;
    for number in 0..360 {
        let device = json!({ "identifiers": (number / 6).to_string() });
        let more = json!({ "device": device, "availability_topic": "bridge" });
        plug(&mut room, &format!("p{number}"), more)?;
    }
    room.say("bridge", "online", false)?;
    let states = room.home.states().all(None);
    assert_eq!(states.len(), 360);
    assert!(states.iter().all(|state| state.state == "unknown"));
    Ok(())
}

/// Every message is looked at for each wildcard.
#[test]
fn a_device_has_so_many_wildcards() -> TestResult {
    let folder = Folder::new("wildcards")?;
    let mut room = Room::new(folder.home()?)?;
    let with = |device: &str, topic: String| json!({ "device": { "identifiers": device }, "state_topic": topic });
    for number in 0..10 {
        let more = with("loud", format!("w{number}/+"));
        plug(&mut room, &format!("w{number}"), more)?;
    }
    assert_eq!(room.devices.held.len(), 8);
    plug(&mut room, "other", with("other", "x/+".to_owned()))?;
    plug(
        &mut room,
        "gateway",
        json!({ "state_topic": "+/+/gateway/sensor/+" }),
    )?;
    plug(&mut room, "all", json!({ "state_topic": "+/state" }))?;
    assert_eq!(room.devices.held.len(), 10);
    room.say("home/first/gateway/sensor/1", "ON", false)?;
    assert!(room.home.states().is_state("switch.gateway", "on"));
    Ok(())
}

/// Things that do not say which device they belong to leave room for others.
#[test]
fn a_home_has_so_many_things_without_a_device() -> TestResult {
    let folder = Folder::new("alone")?;
    let mut room = Room::new(folder.home()?)?;
    room.devices.alone = MAX_ENTITIES_WITHOUT_DEVICE - 1;
    plug(&mut room, "a", json!({}))?;
    plug(&mut room, "b", json!({}))?;
    plug(&mut room, "c", json!({ "device": { "identifiers": "c" } }))?;
    assert_eq!(room.devices.held.len(), 2);
    // It has a device from now on, and there is room for one.
    plug(&mut room, "a", json!({ "device": { "identifiers": "a" } }))?;
    plug(&mut room, "b", json!({}))?;
    assert_eq!(room.devices.held.len(), 3);
    assert_eq!(room.devices.families.len(), 2);
    Ok(())
}

#[test]
fn a_thing_that_changes_its_device_is_counted_there() -> TestResult {
    let folder = Folder::new("moves")?;
    let mut room = Room::new(folder.home()?)?;
    let of = |id: &str| json!({ "device": { "identifiers": id } });
    for number in 0..MAX_ENTITIES_OF_A_DEVICE {
        plug(&mut room, &format!("p{number}"), of("full"))?;
    }
    plug(&mut room, "other", of("other"))?;
    plug(&mut room, "other", of("full"))?;
    let count = |room: &Room, id: &str| {
        room.devices
            .families
            .get(&format!("mqtt {id}"))
            .map(|f| f.count)
    };
    assert_eq!(count(&room, "full"), Some(MAX_ENTITIES_OF_A_DEVICE));
    assert_eq!(count(&room, "other"), Some(1));
    plug(&mut room, "p1", of("other"))?;
    assert_eq!(count(&room, "full"), Some(MAX_ENTITIES_OF_A_DEVICE - 1));
    assert_eq!(count(&room, "other"), Some(2));
    Ok(())
}

/// The room a person has put the device in counts, and not the one it suggests.
#[test]
fn a_new_thing_is_called_after_the_room_of_its_device() -> TestResult {
    let folder = Folder::new("rooms")?;
    let device = json!({ "identifiers": "box", "name": "Box", "suggested_area": "Hall" });
    let mut inner = device.clone();
    inner["child_device"] = json!({ "identifiers": "socket", "name": "Socket" });
    let mut room = Room::new(folder.home()?)?;
    plug(&mut room, "a", json!({ "device": device }))?;
    let attic = room.home.areas().create("Attic")?;
    let known = room.home.devices().list().into_iter().next();
    let known = known.ok_or("no device")?;
    room.home.devices().set_area(&known.id, Some(&attic.id))?;
    plug(&mut room, "b", json!({ "device": device }))?;
    plug(&mut room, "c", json!({ "device": inner }))?;
    let ids = [
        "switch.attic_box_b",
        "switch.attic_box_socket_c",
        "switch.hall_box_a",
    ];
    let given: Vec<String> = room.shown().into_iter().map(|shown| shown.id).collect();
    assert_eq!(given, ids);
    let socket = room
        .device("switch.attic_box_socket_c")
        .ok_or("no socket")?;
    assert_eq!(socket.within, Some(vec!["box".to_owned()]));
    assert!(socket.area);
    // Out of every room, and after a restart they are called as before.
    room.home.devices().set_area(&known.id, None)?;
    plug(&mut room, "d", json!({ "device": device }))?;
    room.runtime.block_on(room.home.stop())?;
    let mut room = Room::new(folder.home()?)?;
    plug(&mut room, "c", json!({ "device": inner }))?;
    let given: Vec<String> = room.shown().into_iter().map(|shown| shown.id).collect();
    let [b, c, a] = ids;
    assert_eq!(given, [b, c, "switch.box_d", a]);
    let socket = room.device(c).ok_or("no socket")?;
    assert_eq!(socket.within, Some(vec!["box".to_owned()]));
    Ok(())
}

/// A heating that is announced again shows the same one temperature or two, as
/// long as it has both.
#[test]
fn a_heating_that_changes_shows_what_it_did() -> TestResult {
    let folder = Folder::new("heating")?;
    let mut room = Room::new(folder.home()?)?;
    let says = |modes: &[&str], step: f64| {
        json!({
            "name": "a", "mode_command_topic": "m", "temperature_command_topic": "t",
            "temperature_low_command_topic": "l", "temperature_high_command_topic": "h",
            "modes": modes, "temp_step": step,
        })
    };
    let place = "homeassistant/climate/a/config";
    let shown = |room: &Room| {
        let heating = room.home.states().get("climate.a")?;
        let of = |name: &str| heating.attributes.get(name).and_then(Value::as_f64);
        Some(["temperature", "target_temp_low", "target_temp_high"].map(of))
    };
    room.say(place, &says(&["heat", "heat_cool"], 1.0).to_string(), false)?;
    let both = json!({ "entity_id": "climate.a", "target_temp_low": 18, "target_temp_high": 23 });
    room.call("climate.set_temperature", &both)?;
    let range = Some([None, Some(18.0), Some(23.0)]);
    assert_eq!(shown(&room), range);
    room.say(place, &says(&["heat", "heat_cool"], 0.5).to_string(), false)?;
    assert_eq!(shown(&room), range);
    room.say(place, &says(&["heat"], 0.5).to_string(), false)?;
    assert_eq!(shown(&room), Some([Some(21.0), Some(18.0), Some(23.0)]));
    // Nobody has to look at the limits before.
    let number = *room.devices.held.keys().next().ok_or("no heating")?;
    for (target, is_taken) in [(6.9, false), (7.0, true), (35.0, true), (35.1, false)] {
        let wish = Wish::Temperature {
            target: Some(target),
            low: None,
            high: None,
            mode: None,
        };
        let asked = room.devices.ask(number, &wish, room.now);
        assert_eq!(asked.is_ok(), is_taken, "{target}");
    }
    Ok(())
}

/// The home knows no device that has no things.
#[test]
fn a_device_finds_the_one_it_is_in_when_that_has_come() -> TestResult {
    let folder = Folder::new("later")?;
    let mut room = Room::new(folder.home()?)?;
    let inner = json!({ "identifiers": "box", "child_device": { "identifiers": "socket" } });
    plug(&mut room, "a", json!({ "device": inner }))?;
    let within = |room: &Room| Some(room.device("switch.a")?.within);
    assert_eq!(within(&room), Some(None));
    plug(
        &mut room,
        "b",
        json!({ "device": { "identifiers": "box" } }),
    )?;
    plug(&mut room, "a", json!({ "device": inner, "name": "Lamp" }))?;
    assert_eq!(within(&room), Some(Some(vec!["box".to_owned()])));
    Ok(())
}

/// A device does not get more room for its things by being many devices.
#[test]
fn a_device_in_a_device_is_counted_with_it() -> TestResult {
    let folder = Folder::new("within")?;
    let mut room = Room::new(folder.home()?)?;
    let within = |id: &str| json!({ "device": { "identifiers": "full", "child_device": { "identifiers": id } } });
    for number in 0..MAX_ENTITIES_OF_A_DEVICE {
        plug(
            &mut room,
            &format!("p{number}"),
            within(&number.to_string()),
        )?;
    }
    assert_eq!(room.shown().len(), MAX_ENTITIES_OF_A_DEVICE);
    plug(&mut room, "other", within("other"))?;
    assert_eq!(room.shown().len(), MAX_ENTITIES_OF_A_DEVICE);
    assert_eq!(room.devices.families.len(), 1);
    Ok(())
}

/// The home keeps every name it has heard for a device, and every room.
#[test]
fn names_and_rooms_have_an_end() -> TestResult {
    let folder = Folder::new("names")?;
    let mut room = Room::new(folder.home()?)?;
    for number in 0..100 {
        let device = json!({ "identifiers": ["a", format!("a{number}")], "connections": [["x", format!("{number}")]] });
        plug(&mut room, "a", json!({ "device": device }))?;
        room.wait(EACH)?;
        let topic = format!("homeassistant/switch/b{number}/config");
        let id = format!("b{number}");
        let device = json!({ "identifiers": id, "suggested_area": format!("Room {number}") });
        plug(&mut room, &id, json!({ "device": device }))?;
        room.say(&topic, "", false)?;
    }
    let devices = room.home.devices().list();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].identifiers.len(), 8);
    assert_eq!(devices[0].connections.len(), 8);
    assert_eq!(room.home.areas().list().len(), MAX_ROOMS);
    // Also if several come at once.
    for names in [
        vec!["d", "d1"],
        vec!["d", "2", "3", "4", "5", "6", "7", "8"],
    ] {
        let device = json!({ "identifiers": names });
        plug(&mut room, "d", json!({ "device": device }))?;
    }
    let devices = room.home.devices().list();
    assert!(devices.iter().all(|device| device.identifiers.len() == 8));
    // One that is there can be suggested.
    let device = json!({ "identifiers": "c", "suggested_area": "room 5" });
    plug(&mut room, "c", json!({ "device": device }))?;
    assert!(room.device("switch.room_5_c").ok_or("no device")?.area);
    let long = "x".repeat(300);
    plug(&mut room, "long", json!({ "unique_id": long }))?;
    plug(
        &mut room,
        "long",
        json!({ "device": { "identifiers": long } }),
    )?;
    assert!(room.home.entities().get("switch.long").is_none());
    Ok(())
}

#[test]
fn a_thing_that_changes_all_the_time_does_so_five_times_a_second() -> TestResult {
    let folder = Folder::new("changes")?;
    let mut room = Room::new(folder.home()?)?;
    let called = |room: &Room| {
        let state = room.home.states().get("switch.a");
        state.and_then(|state| state.attributes.get("friendly_name").cloned())
    };
    plug(&mut room, "a", json!({}))?;
    for number in 1..=30 {
        plug(&mut room, "a", json!({ "name": format!("n{number}") }))?;
    }
    assert_eq!(called(&room), Some(json!("n20")));
    room.wait(EACH)?;
    assert_eq!(called(&room), Some(json!("n30")));
    assert_eq!(room.devices.next_moment(), None);
    // What it is already is not brought again.
    plug(&mut room, "a", json!({ "name": "other" }))?;
    plug(&mut room, "a", json!({ "name": "n30" }))?;
    room.wait(Duration::from_secs(1))?;
    assert_eq!(called(&room), Some(json!("n30")));
    // It goes while something waits.
    for number in 1..=30 {
        plug(&mut room, "a", json!({ "name": format!("n{number}") }))?;
    }
    room.say("homeassistant/switch/a/config", "", false)?;
    assert_eq!(room.devices.next_moment(), None);
    room.wait(Duration::from_secs(1))?;
    assert_eq!(called(&room), None);
    Ok(())
}

/// A part is taken back only by the device that has announced it.
#[test]
fn nobody_takes_back_what_another_one_has_announced() -> TestResult {
    let folder = Folder::new("back")?;
    let mut room = Room::new(folder.home()?)?;
    let says = |part: Value| json!({ "device": { "identifiers": "hall" }, "origin": { "name": "o" }, "components": { "a": part } });
    let part = json!({ "platform": "switch", "command_topic": "a", "unique_id": "a", "name": "A" });
    room.say(
        "homeassistant/device/x/config",
        &says(part).to_string(),
        false,
    )?;
    assert_eq!(room.home.entities().list().len(), 1);
    // The place of the part is `x a`, whoever names it.
    let gone = says(json!({ "platform": "switch" })).to_string();
    room.say("homeassistant/switch/x/a/config", "{\"~\": \"\"}", false)?;
    assert_eq!(room.home.entities().list().len(), 1);
    room.say("homeassistant/device/x/config", &gone, false)?;
    assert_eq!(room.home.entities().list().len(), 0);
    Ok(())
}

/// Something nobody has thought of is the matter of one thing.
#[test]
fn a_message_the_hub_fails_at_concerns_one_thing() -> TestResult {
    let folder = Folder::new("fails")?;
    let mut room = Room::new(folder.home()?)?;
    plug(&mut room, "a", json!({}))?;
    plug(&mut room, "b", json!({ "state_topic": "other" }))?;
    room.say("state", "ON", false)?;
    room.devices.fails_at = Some("strange");
    room.say("state", "strange", false)?;
    room.say("other", "ON", false)?;
    let is = |room: &Room, id: &str, state: &str| room.home.states().is_state(id, state);
    assert!(is(&room, "switch.a", "unavailable"));
    assert!(is(&room, "switch.b", "on"));
    room.say("state", "ON", false)?;
    assert!(is(&room, "switch.a", "unavailable"));
    // It introduces itself again.
    plug(&mut room, "a", json!({}))?;
    room.say("state", "ON", false)?;
    assert!(is(&room, "switch.a", "on"));
    Ok(())
}

/// Pieces of announcements, messages and templates, put together by chance.
#[test]
fn whatever_devices_say_the_hub_goes_on() -> TestResult {
    let folder = Folder::new("chance")?;
    let mut room = Room::new(folder.home()?)?;
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../../tests/data/announcements.json"))?;
    let words = [
        "",
        "None",
        "null",
        "[]",
        "{}",
        "ON",
        "-1",
        "1e999",
        "ä",
        "\u{0}",
        "255,0",
        "[[[",
        "\"",
        "2026-12-23T10:20:30+1ä2",
        "9999-12-31T23:59:59-01:00",
        "{\"state\":\"ON\",\"color\":{}}",
    ];
    let mut dice = 1_u64;
    let mut roll = |sides: usize| {
        dice = dice.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        usize::try_from(dice >> 40).unwrap_or(0) % sides
    };
    for round in 0..3000 {
        let case = &cases[roll(cases.len())];
        let Some(mut config) = case.config.clone() else {
            continue;
        };
        if let Some(fields) = config.as_object_mut() {
            let names: Vec<String> = fields.keys().cloned().collect();
            if let Some(name) = names.get(roll(names.len() + 2)) {
                fields.insert(name.clone(), json!(words[roll(words.len())]));
            }
        }
        let topic = format!("homeassistant/{}/thing/config", case.component);
        room.say(&topic, &config.to_string(), false)?;
        for step in &case.steps {
            if let Some((topic, _, _)) = &step.say {
                room.say(topic, words[roll(words.len())], round % 2 == 0)?;
            }
        }
        room.wait(Duration::from_secs(1))?;
    }
    assert!(
        room.devices
            .notes
            .said
            .values()
            .all(|why| *why != Problem::Failed.to_string())
    );
    Ok(())
}

#[test]
fn a_part_is_named_in_the_log_only_by_a_plain_name() {
    assert_eq!(named("t", "a-1_b.c"), "t a-1_b.c");
    assert_eq!(named("t", "a b"), "t");
    assert_eq!(named("t", "a\nb"), "t");
    assert_eq!(named("t", &"x".repeat(65)), "t");
}

/// One that the hub has failed at is known by its place all the same.
#[test]
fn a_thing_the_hub_fails_at_keeps_its_place() -> TestResult {
    let folder = Folder::new("fails-place")?;
    let mut room = Room::new(folder.home()?)?;
    plug(&mut room, "a", json!({ "unique_id": "same" }))?;
    room.devices.fails_at = Some("strange");
    room.say("state", "strange", false)?;
    room.devices.fails_at = None;
    plug(&mut room, "b", json!({ "unique_id": "same" }))?;
    let is = |room: &Room, state: &str| room.home.states().is_state("switch.a", state);
    assert!(is(&room, "unavailable"));
    plug(&mut room, "a", json!({ "unique_id": "same" }))?;
    assert!(is(&room, "unknown"));
    Ok(())
}

/// The states of `names`, each of which is a text at the topic `s`.
fn texts(room: &Room, names: &[&str]) -> Vec<String> {
    let states = room.home.states();
    let state = |name: &&str| states.get(&format!("text.{name}")).map(|state| state.state);
    names.iter().filter_map(state).collect()
}

/// A text of the device `device` that listens at `s`.
fn listen(room: &mut Room, device: &str, name: &str, more: Value) -> TestResult {
    let mut says = json!({
        "command_topic": "c", "state_topic": "s", "name": null, "unique_id": name,
        "default_entity_id": format!("text.{name}"), "device": { "identifiers": device },
    });
    if let (Some(says), Value::Object(more)) = (says.as_object_mut(), more) {
        says.extend(more);
    }
    let topic = format!("homeassistant/text/{device}/{name}/config");
    room.say(&topic, &says.to_string(), false)
}

/// What a message is worth has one limit in time for all who hear it. What takes
/// long is left out then, and whatever is quick hears it, whoever is first.
#[test]
fn a_message_takes_so_long_and_no_longer() -> TestResult {
    let folder = Folder::new("time")?;
    let mut room = Room::new(folder.home()?)?;
    for name in ["slow_1", "slow_2", "slow_3", "slow_4"] {
        listen(&mut room, "slow", name, json!({}))?;
    }
    listen(&mut room, "other", "quick", json!({}))?;
    let names = ["slow_1", "slow_2", "slow_3", "slow_4", "quick"];
    room.devices.takes = Some(("slow", LONGEST_FOR_A_MESSAGE / 2));
    // The first two have used up the time, and a third one of their device waits
    // for another message. The device beside them has used none.
    for word in ["one", "two"] {
        room.say("s", word, false)?;
        assert_eq!(
            texts(&room, &names),
            [word, word, "unknown", "unknown", word]
        );
    }
    // They are quick now, and it is known of two of them that they were not.
    room.devices.takes = None;
    room.say("s", "three", false)?;
    assert_eq!(texts(&room, &names), ["three"; 5]);
    Ok(())
}

/// Whatever is known to be quick hears a message, also when the others of its
/// device have used up the time.
#[test]
fn the_quick_part_of_a_slow_device_hears_everything() -> TestResult {
    let folder = Folder::new("quick")?;
    let mut room = Room::new(folder.home()?)?;
    for name in ["slow_1", "slow_2", "slow_3", "quick"] {
        listen(&mut room, "one", name, json!({}))?;
    }
    let names = ["slow_1", "slow_2", "slow_3", "quick"];
    room.say("s", "one", false)?;
    assert_eq!(texts(&room, &names), ["one"; 4]);
    room.devices.takes = Some(("slow", LONGEST_FOR_A_MESSAGE));
    // Nobody knows yet that the others are not quick any more.
    room.say("s", "two", false)?;
    assert_eq!(texts(&room, &names), ["two"; 4]);
    room.say("s", "three", false)?;
    assert_eq!(texts(&room, &names), ["three", "two", "two", "three"]);
    Ok(())
}

/// The same with things that do take long: as many as a device can have, each
/// with a template that looks for something in all of a list again and again.
#[test]
fn a_device_with_many_slow_parts_does_not_hold_up_the_others() -> TestResult {
    let folder = Folder::new("slow")?;
    let mut room = Room::new(folder.home()?)?;
    for number in 0..MAX_ENTITIES_OF_A_DEVICE {
        let name = format!("slow_{number}");
        let template = format!(
            "{{% for a in value_json %}}{{% if 'x' in value_json %}}{{% endif %}}{{% endfor %}}{number}"
        );
        listen(
            &mut room,
            "slow",
            &name,
            json!({ "value_template": template }),
        )?;
    }
    let quick = json!({ "value_template": "{{ value_json | length }}" });
    listen(&mut room, "other", "quick", quick)?;
    let message = Value::from(vec![1; 1000]).to_string();
    let begun = Instant::now();
    room.say("s", &message, false)?;
    let time = begun.elapsed();
    assert_eq!(texts(&room, &["slow_0", "quick"]), ["0", "1000"]);
    // One can have begun just before the end. The rest is for a slow computer.
    assert!(time < LONGEST_FOR_A_MESSAGE * 5, "{time:?}");
    Ok(())
}

/// More would be too long for one announcement.
const MOST_WORDS: usize = 5000;

/// What a choice of the device `device` between so many words says about itself. With
/// 3000 it takes a megabyte in the memory of the hub.
fn choice_of(device: &str, name: &str, words: usize) -> String {
    let words: Vec<String> = (0..words).map(|number| format!("{number:x}")).collect();
    let says = json!({
        "command_topic": "c", "options": words, "name": null, "unique_id": name,
        "default_entity_id": format!("select.{name}"), "device": { "identifiers": device },
    });
    says.to_string()
}

fn choice(room: &mut Room, device: &str, name: &str, words: usize) -> TestResult {
    let topic = format!("homeassistant/select/{device}/{name}/config");
    room.say(&topic, &choice_of(device, name, words), false)
}

/// How many words `entity_id` has to choose from.
fn words(room: &Room, entity_id: &str) -> usize {
    let state = room.home.states().get(entity_id);
    let options = state.and_then(|state| state.attributes.get("options").cloned());
    options
        .as_ref()
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

/// Fill a home with choices of many devices.
fn fill(room: &mut Room) -> TestResult {
    for number in 0..80 {
        choice(
            room,
            &format!("d{}", number / 8),
            &format!("c{number}"),
            3000,
        )?;
    }
    Ok(())
}

/// What all announcements take together has an end, and a device has a part of
/// it.
#[test]
fn there_is_room_for_so_many_bytes() -> TestResult {
    let folder = Folder::new("bytes")?;
    let mut room = Room::new(folder.home()?)?;
    for number in 0..40 {
        choice(&mut room, "one", &format!("a{number}"), 3000)?;
    }
    let of_one = room.shown().len();
    assert!((10..20).contains(&of_one), "{of_one}");
    fill(&mut room)?;
    let of_all = room.shown().len();
    assert!((50..70).contains(&of_all), "{of_all}");
    // A small one still has its place where a large one has none.
    plug(&mut room, "small", json!({}))?;
    assert!(room.home.states().get("switch.small").is_some());
    // What is there does not grow, and can become smaller. There is room then.
    choice(&mut room, "one", "a0", MOST_WORDS)?;
    assert_eq!(words(&room, "select.a0"), 3000);
    choice(&mut room, "one", "a0", 2)?;
    assert_eq!(words(&room, "select.a0"), 2);
    choice(&mut room, "one", "a39", 2500)?;
    assert_eq!(words(&room, "select.a39"), 2500);
    // Nor does one of another device come to it.
    choice(&mut room, "d0", "c0", 2)?;
    let says = choice_of("one", "c0", 2900);
    room.say("homeassistant/select/d0/c0/config", &says, false)?;
    assert_eq!(words(&room, "select.c0"), 2);
    Ok(())
}

/// The place at which something is announced can be as long as a topic, and the home
/// keeps it many times.
#[test]
fn a_long_place_takes_its_room() -> TestResult {
    let folder = Folder::new("bytes-place")?;
    let mut room = Room::new(folder.home()?)?;
    for number in 0..100 {
        let place = format!("{}{number}", "x".repeat(60_000));
        room.say(
            &format!("homeassistant/switch/{place}/config"),
            r#"{"command_topic":"c","name":"a"}"#,
            false,
        )?;
    }
    let shown = room.shown().len();
    assert!((10..20).contains(&shown), "{shown}");
    Ok(())
}

/// A change that has to wait takes its room as well.
#[test]
fn what_waits_has_no_more_room_than_the_rest() -> TestResult {
    let folder = Folder::new("bytes-waiting")?;
    let mut room = Room::new(folder.home()?)?;
    fill(&mut room)?;
    for words in 0..30 {
        choice(&mut room, "d0", "c0", 10 + words)?;
    }
    assert_eq!(words(&room, "select.c0"), 28);
    choice(&mut room, "d0", "c0", MOST_WORDS)?;
    room.wait(Duration::from_secs(60))?;
    assert_eq!(words(&room, "select.c0"), 39);
    // Nobody else has the room that one waits for.
    for words in [10, 11, 12, 2900] {
        for _ in 0..10 {
            choice(&mut room, "d0", "c0", words)?;
            choice(&mut room, "d0", "c0", words + 1)?;
        }
    }
    choice(&mut room, "late", "late", 2900)?;
    assert!(room.home.states().get("select.late").is_none());
    Ok(())
}

/// Whatever has filled the home since the start, those from before come back.
#[test]
fn there_is_room_for_what_the_home_knows() -> TestResult {
    let folder = Folder::new("bytes-known")?;
    let home = folder.home()?;
    let mut room = Room::new(home.clone())?;
    for number in 0..12 {
        choice(&mut room, "old", &format!("old{number}"), 3000)?;
    }
    assert_eq!(room.shown().len(), 12);
    // The adapter starts anew.
    let mut room = Room::new(home)?;
    fill(&mut room)?;
    let before = room.shown().len();
    for number in 0..12 {
        choice(&mut room, "old", &format!("old{number}"), 3001)?;
    }
    assert_eq!(words(&room, "select.old11"), 3001);
    assert_eq!(room.shown().len(), before);
    // There is more than new ones have room for. One can become smaller all the same.
    choice(&mut room, "old", "old11", 2)?;
    assert_eq!(words(&room, "select.old11"), 2);
    Ok(())
}
