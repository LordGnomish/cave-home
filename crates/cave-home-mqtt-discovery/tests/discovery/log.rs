// SPDX-License-Identifier: Apache-2.0
//! What a person has to know and only the log can say: one line each time it
//! begins, with the topic and the reason, and nothing else a device has said.

use crate::origin::known;
use crate::support::{
    Device, Hub, Scratch, TestError, TestResult, broker, lamp, place, plug_in, within,
};
use cave_home_mqtt_discovery::Settings;
use serde_json::{Value, json};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::Notify;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, set_default};
use tracing::{Event, Level, Metadata, Subscriber};

/// What the adapter writes into the log.
#[derive(Clone, Default)]
pub struct Log {
    lines: Arc<Mutex<Vec<String>>>,
    /// How important the last line was.
    level: Arc<Mutex<Option<Level>>>,
    news: Arc<Notify>,
}

impl Log {
    /// The log of this thread, for as long as the guard lives. A test has one
    /// thread, and the adapter runs on it.
    pub fn new() -> (Self, DefaultGuard) {
        let log = Self::default();
        let guard = set_default(log.clone());
        (log, guard)
    }

    /// Wait until there are `count` lines, and take them.
    pub async fn take(&self, count: usize) -> Result<Vec<String>, TestError> {
        let lines = || self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        within("lines in the log", async {
            while lines().len() < count {
                self.news.notified().await;
            }
        })
        .await?;
        let taken = std::mem::take(&mut *lines());
        assert_eq!(taken.len(), count, "{taken:?}");
        Ok(taken)
    }
}

impl Subscriber for Log {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == "cave_home_mqtt_discovery" && *metadata.level() <= Level::INFO
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        struct Text(String);
        impl Visit for Text {
            fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut text = Text(String::new());
        event.record(&mut text);
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.push(text.0);
        let mut level = self.level.lock().unwrap_or_else(PoisonError::into_inner);
        *level = Some(*event.metadata().level());
        drop(level);
        drop(lines);
        self.news.notify_one();
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

/// The line for the device at `topic`. Most need an update of the device, and what
/// else there is to do stands in `reason`.
pub fn line(topic: &str, reason: &str) -> String {
    let step = if reason.contains(" — ") {
        ""
    } else {
        " — look for an update of the device"
    };
    format!(
        "the device at `{topic}` cannot be shown in your home as it introduces itself: {reason}{step}"
    )
}

#[tokio::test]
async fn every_reason_is_said_once_with_its_topic() -> TestResult {
    let scratch = Scratch::new()?;
    let (log, _guard) = Log::new();
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("house").await?;
    let secret = "do not say this";
    let with = |name: &str, value: Value| {
        let mut says = json!({ "command_topic": "a", "name": secret });
        says[name] = value;
        says.to_string()
    };
    let wrong = [
        ("switch", "{".to_owned(), "what it says about itself cannot be read"),
        ("switch", format!("{{\"a\": \"{}\"}}", "x".repeat(40_000)), "it says more about itself than the hub reads"),
        ("camera", with("name", json!("x")), "your home has nothing of this kind yet — look for an update of your home"),
        ("switch", json!({ "name": secret }).to_string(), "it does not say its `command_topic`"),
        ("switch", with("qos", json!(secret)), "nobody can use what it says for `qos`"),
        ("switch", with("command_template", json!("{{ value")), "there is a mistake in its template `command_template`"),
        ("switch", with("command_template", json!("{{ states('x') }}")), "its template `command_template` asks for something your hub does not have — look for an update of your home"),
        ("switch", with("command_template", json!(format!("{{{{ value }}}}{}", "x".repeat(5000)))), "its template `command_template` is too large"),
        ("number", json!({ "command_topic": "a", "min": 5, "max": 1 }).to_string(), "its `min` does not go together with its `max`"),
        ("switch", with("device", json!({ "name": secret })), "its device has neither an identifier nor a connection"),
        ("switch", with("state_topic", json!("#")), "it wants to hear everything your devices say"),
        ("device", json!({ "device": { "identifiers": "1" }, "origin": { "name": "t" }, "components": {}, "name": secret }).to_string(), "it says something for all its parts that only one part can say"),
    ];
    for (number, (component, says, reason)) in wrong.iter().enumerate() {
        let topic = format!("homeassistant/{component}/t{number}/config");
        // A device often says the same again.
        for _ in 0..3 {
            device.say(&topic, says).await?;
        }
        assert_eq!(log.take(1).await?, [line(&topic, reason)]);
    }
    assert_eq!(hub.ids(), [] as [&str; 0]);
    hub.stop().await
}

/// The garage has a sign-in that nobody else has, and a lamp says something about it.
#[tokio::test]
async fn a_thing_with_topics_of_somebody_else_is_named() -> TestResult {
    let scratch = Scratch::new()?;
    let (log, _guard) = Log::new();
    let mut hub = Hub::without_adapter(&scratch, Arc::new(broker()))?;
    let owner = |topic: &str| topic.starts_with("garage/").then(|| "garage".to_owned());
    let owners = cave_home_mqtt_discovery::Owners::new(owner);
    hub.listen_with(Settings {
        owners,
        ..Settings::default()
    })
    .await?;
    let device = hub.device("porch").await?;
    let there = json!({ "topic": "garage/there" });
    for (name, value) in [
        ("command_topic", json!("garage/set")),
        ("availability", json!([there])),
        ("availability", there.clone()),
    ] {
        let mut says = json!({ "command_topic": "porch/set", "name": "Porch" });
        says[name] = value;
        let topic = format!("homeassistant/switch/{name}/config");
        device.say(&topic, says).await?;
        let expected = line(
            &topic,
            "it names topics of another device, and one of the two has a sign-in of its own — \
             have the device called the same in all of its topics, or give it the sign-in that \
             all others share",
        );
        assert_eq!(log.take(1).await?, [expected]);
        device.say(&topic, "").await?;
    }
    assert_eq!(hub.ids(), [""; 0]);
    hub.stop().await
}

/// No lock that somebody has was ever recorded, so one is in the home only when
/// somebody asks for it.
#[tokio::test]
async fn a_lock_is_left_out_unless_somebody_asks_for_it() -> TestResult {
    let scratch = Scratch::new()?;
    let (log, _guard) = Log::new();
    let mut hub = Hub::without_adapter(&scratch, Arc::new(broker()))?;
    hub.listen_with(Settings::default()).await?;
    let device = hub.device("door").await?;
    let topic = "homeassistant/lock/door/config";
    let says = json!({ "command_topic": "door", "name": "Door" });
    device.say(topic, says).await?;
    let expected = line(
        topic,
        "locks that introduce themselves have not been tried with a real one yet — if you want it \
         all the same, write `locks: true` below `mqtt:` in configuration.yaml",
    );
    assert_eq!(log.take(1).await?, [expected]);
    assert_eq!(hub.ids(), [""; 0]);
    // It is a thing of a device among others, and they are there.
    let says = json!({
        "device": { "identifiers": "1", "name": "Hall" },
        "origin": { "name": "t" },
        "components": {
            "door": { "platform": "lock", "command_topic": "door", "name": "Door", "unique_id": "d" },
            "lamp": { "platform": "switch", "command_topic": "lamp", "name": "Lamp", "unique_id": "l" },
        },
    });
    device.say("homeassistant/device/hall/config", says).await?;
    hub.until_it_is("switch.hall_lamp", "unknown").await?;
    assert_eq!(hub.ids(), ["switch.hall_lamp"]);
    hub.stop().await
}

#[tokio::test]
async fn a_line_is_one_line_whatever_the_topic_is() -> TestResult {
    let (log, _guard) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("odd").await?;
    for name in ["a\nb".to_owned(), "x".repeat(5000)] {
        let topic = format!("homeassistant/switch/{name}/config");
        device.say(&topic, "{").await?;
    }
    for line in log.take(2).await? {
        assert!(!line.contains('\n'), "{line}");
        assert!(line.len() < 400, "{line}");
    }
    hub.stop().await
}

#[tokio::test]
async fn it_is_said_again_when_it_begins_again() -> TestResult {
    let scratch = Scratch::new()?;
    let (log, _guard) = Log::new();
    let hub = Hub::start(&scratch).await?;
    let device = plug_in(&hub, "reading").await?;
    let wrong = json!({ "schema": "json" });
    let topic = place("reading");
    let expected = [line(&topic, "it does not say its `command_topic`")];
    device.say(&topic, &wrong).await?;
    assert_eq!(log.take(1).await?, expected);
    device.say(&topic, lamp("reading")).await?;
    device.say(&topic, &wrong).await?;
    assert_eq!(log.take(1).await?, expected);
    device.say(&topic, "").await?;
    device.say(&topic, &wrong).await?;
    assert_eq!(log.take(1).await?, expected);
    // Another reason is another line.
    device.say(&topic, "[]").await?;
    let expected = line(&topic, "what it says about itself cannot be read");
    assert_eq!(log.take(1).await?, [expected]);
    hub.stop().await
}

#[tokio::test]
async fn a_thing_that_is_there_already_is_named() -> TestResult {
    let scratch = Scratch::new()?;
    let (log, _guard) = Log::new();
    let hub = Hub::start(&scratch).await?;
    let device = plug_in(&hub, "reading").await?;
    let other = place("other");
    device.say(&other, lamp("reading")).await?;
    let reason = known(&place("reading"));
    assert_eq!(log.take(1).await?, [line(&other, &reason)]);
    let mut part = lamp("reading");
    part["platform"] = json!("light");
    let whole = json!({
        "device": part["device"].clone(), "origin": { "name": "tool" },
        "components": { "reading": part.clone(), "second": { "platform": "camera", "unique_id": "f" } },
    });
    let whole_topic = "homeassistant/device/hall/config";
    device.say(whole_topic, &whole).await?;
    let mut lines = log.take(2).await?;
    lines.sort();
    let expected = [
        line(&format!("{whole_topic} reading"), &reason),
        line(
            &format!("{whole_topic} second"),
            "your home has nothing of this kind yet — look for an update of your home",
        ),
    ];
    assert_eq!(lines, expected);
    // The same place in two ways: `light`, `hall reading`.
    let topic = "homeassistant/light/hall/reading/config";
    let mut first = lamp("first");
    first["device"] = json!({ "identifiers": "x" });
    device.say(topic, &first).await?;
    hub.until("the first one is there", |hub| hub.ids().len() == 2)
        .await?;
    part["unique_id"] = json!("new");
    let whole = json!({
        "device": { "identifiers": "x" }, "origin": { "name": "tool" },
        "components": { "reading": part },
    });
    device.say(whole_topic, &whole).await?;
    let reason = "it has introduced itself in another place already — take the older one away if it has moved";
    let expected = [line(&format!("{whole_topic} reading"), reason)];
    assert_eq!(log.take(1).await?, expected);
    hub.stop().await
}

/// Two parts of one device have one place, and are told apart by their ids only.
#[tokio::test]
async fn two_parts_with_one_id_are_named() -> TestResult {
    let scratch = Scratch::new()?;
    let (log, _guard) = Log::new();
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("hall").await?;
    let part = json!({ "platform": "switch", "command_topic": "a", "unique_id": "same" });
    let whole = json!({
        "device": { "identifiers": "x" }, "origin": { "name": "tool" },
        "components": { "first": part.clone(), "second": part },
    });
    device
        .say("homeassistant/device/hall/config", &whole)
        .await?;
    let reason = "another one has the same `unique_id` — give each of them one of its own";
    let expected = line("homeassistant/device/hall/config second", reason);
    assert_eq!(log.take(1).await?, [expected]);
    hub.stop().await
}

/// A thousand things nobody can use, and a device with more than there is room
/// for, do not fill the disk.
#[tokio::test]
async fn the_log_has_an_end() -> TestResult {
    let scratch = Scratch::new()?;
    let (log, _guard) = Log::new();
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("house").await?;
    for number in 0..300 {
        let says = json!({
            "state_topic": "a", "unique_id": number, "name": number,
            "device": { "identifiers": "loud" },
        });
        let topic = format!("homeassistant/sensor/loud/{number}/config");
        device.say(&topic, says).await?;
    }
    let reason = "its device has too many parts — have it introduce fewer of them";
    let expected = [line("homeassistant/sensor/loud", reason)];
    assert_eq!(log.take(1).await?, expected);
    for number in 0..1000 {
        let topic = format!("homeassistant/switch/w{number}/config");
        device.say(&topic, "{}{").await?;
    }
    let lines = log.take(256).await?;
    let last = "more devices than these cannot be shown in your home, and are not named here";
    assert_eq!(lines.last().map(String::as_str), Some(last));
    drop(plug_in(&hub, "reading").await?);
    log.take(0).await?;
    // One is right now, and there is room for one.
    device.say("homeassistant/switch/w0/config", "").await?;
    for name in ["new", "newer", "newest"] {
        let topic = format!("homeassistant/switch/{name}/config");
        device.say(&topic, "{}{").await?;
    }
    let lines = log.take(2).await?;
    assert!(lines[0].contains("switch/new/config"), "{lines:?}");
    assert_eq!(lines[1], last);
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_is_shown_already_is_no_mistake() -> TestResult {
    let scratch = Scratch::new()?;
    let (log, _guard) = Log::new();
    let hub = Hub::start(&scratch).await?;
    let address = ("mac".to_owned(), "00:00:5e:00:53:01".to_owned());
    hub.home.add_entity(
        cave_home_hub::NewEntity {
            platform: "tasmota".to_owned(),
            unique_id: "1".to_owned(),
            domain: "switch".to_owned(),
            name: "Plug".to_owned(),
            device: Some(cave_home_hub::DeviceInfo {
                connections: vec![address.clone()],
                ..cave_home_hub::DeviceInfo::default()
            }),
        },
        None,
    )?;
    let device = hub.device("plug").await?;
    let says = json!({
        "command_topic": "a", "name": "Plug", "unique_id": "p",
        "device": { "connections": [address] },
    });
    let topic = "homeassistant/switch/plug/config";
    device.say(topic, &says).await?;
    let expected = format!(
        "the device at `{topic}` is shown by your hub already, so what it says about itself is \
         not used"
    );
    assert_eq!(log.take(1).await?, [expected]);
    device.say(topic, &says).await?;
    drop(plug_in(&hub, "reading").await?);
    log.take(0).await?;
    hub.stop().await
}

/// A home that has a lock from before keeps it until somebody says no: rules go by it.
#[tokio::test]
async fn a_lock_from_before_stays_until_somebody_says_no() -> TestResult {
    let scratch = Scratch::new()?;
    let topic = "homeassistant/lock/door/config";
    let says = json!({ "command_topic": "door", "name": "Door", "unique_id": "d" });
    let kept = "the lock at `homeassistant/lock/door/config` was in your home before, so it stays: locks \
                 that introduce themselves have not been tried with a real one yet; write `locks: true` \
                 below `mqtt:` in configuration.yaml if you want it, and `locks: false` if not";
    for (locks, state, said) in [
        (Some(true), "unlocked", None),
        (None, "unlocked", Some(kept)),
        (Some(false), "unavailable", None),
    ] {
        let (log, _guard) = Log::new();
        let mut hub = Hub::without_adapter(&scratch, Arc::new(broker()))?;
        hub.listen_with(Settings {
            locks,
            ..Settings::default()
        })
        .await?;
        let device = hub.device("door").await?;
        device.say(topic, &says).await?;
        let lamp = json!({ "command_topic": "lamp", "name": "Lamp", "unique_id": "l" });
        device.say("homeassistant/switch/lamp/config", lamp).await?;
        hub.until_it_is("switch.lamp", "unknown").await?;
        assert_eq!(hub.state("lock.door").as_deref(), Some(state), "{locks:?}");
        let said: Vec<String> = said.into_iter().map(str::to_owned).collect();
        assert_eq!(log.take(said.len()).await?, said, "{locks:?}");
        drop(device);
        hub.stop().await?;
    }
    Ok(())
}

/// A home that has not asked for locks from here has this one by its own part. So it
/// is left to that and not refused, and nothing else of its device is shown.
#[tokio::test]
async fn a_lock_with_a_part_of_its_own_needs_no_word() -> TestResult {
    let (log, _guard) = Log::new();
    let scratch = Scratch::new()?;
    let mut hub = Hub::without_adapter(&scratch, Arc::new(broker()))?;
    hub.listen_with(Settings::default()).await?;
    let device = hub.device("door").await?;
    let gate = json!({ "identifiers": "gate", "name": "Garden gate" });
    let light = json!({
        "name": "Light", "device": gate, "command_topic": "gate/light", "unique_id": "light",
    });
    device
        .say("homeassistant/switch/light/config", light)
        .await?;
    hub.until_it_is("switch.garden_gate_light", "unknown")
        .await?;
    let lock = json!({
        "name": "Gate", "device": gate, "command_topic": "nuki/2B00F1C4/lockAction",
        "unique_id": "lock",
    });
    device.say("homeassistant/lock/gate/config", lock).await?;
    hub.until_it_is_gone("switch.garden_gate_light").await?;
    assert_eq!(
        log.take(1).await?,
        [
            "the device at `homeassistant/lock/gate/config` is left to `nuki`, the part of your home that has such locks"
        ]
    );
    assert_eq!(hub.ids(), [""; 0]);
    hub.stop().await
}

/// Locks of one make have a part of their own in the home, and it has them
/// whatever they call themselves here.
#[tokio::test]
async fn a_lock_that_has_a_part_of_its_own_is_left_to_it() -> TestResult {
    let (log, _guard) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("door").await?;
    let gate = json!({ "identifiers": "gate", "name": "Garden gate" });
    let says = |more: Value| {
        let mut says = json!({ "name": "Gate", "device": gate });
        if let (Some(says), Value::Object(more)) = (says.as_object_mut(), more) {
            says.extend(more);
        }
        says
    };
    // A part of it that says nothing of that comes first.
    let light = json!({ "command_topic": "gate/light", "unique_id": "light" });
    device
        .say("homeassistant/switch/light/config", says(light))
        .await?;
    hub.until_it_is("switch.garden_gate_gate", "unknown")
        .await?;
    // A sensor of a lock is left out alone, and it is said once for the device.
    let battery = json!({ "state_topic": "nuki/2B00F1C4/batteryChargeState", "unique_id": "b" });
    device
        .say("homeassistant/sensor/gate/config", says(battery))
        .await?;
    let lines = log.take(1).await?;
    assert_eq!(
        lines,
        [
            "the device at `homeassistant/sensor/gate/config` is left to `nuki`, the part of your home that has such locks"
        ]
    );
    // The home has the lock by the other part, so nobody is warned.
    let level = *log.level.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(level, Some(Level::INFO));
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(hub.ids(), ["switch.garden_gate_gate"]);
    // With the lock itself all of it goes.
    let lock =
        json!({ "~": "nuki/2B00F1C4", "command_topic": "~/lockAction", "unique_id": "lock" });
    device
        .say("homeassistant/lock/gate/config", says(lock.clone()))
        .await?;
    hub.until_it_is_gone("switch.garden_gate_gate").await?;
    log.take(0).await?;
    // One that only sounds like it is none, and nor is one without a number.
    for (name, topic) in [
        ("other", "nukis/1/set"),
        ("far", "home/nuki/1/set"),
        ("make", "nuki/gate/set"),
        ("number", "nuki/1/set"),
        ("nobody", "nuki/0/lockAction"),
        ("long", "nuki/123456789/lockAction"),
        ("deep", "nuki/2B00F1C4/lockAction/set"),
    ] {
        let other = json!({ "name": name, "command_topic": topic, "unique_id": name });
        device
            .say(&format!("homeassistant/lock/{name}/config"), other)
            .await?;
        hub.until_it_is(&format!("lock.{name}"), "unlocked").await?;
    }
    assert_eq!(
        hub.ids(),
        [
            "lock.deep",
            "lock.far",
            "lock.long",
            "lock.make",
            "lock.nobody",
            "lock.number",
            "lock.other"
        ]
    );
    // Once it is another one, it is there with all it has.
    let mut own = lock;
    own["~"] = json!("gate");
    device
        .say("homeassistant/lock/gate/config", says(own))
        .await?;
    device.say("homeassistant/sensor/gate/config", "").await?;
    hub.until("all of it is there", |hub| hub.ids().len() == 9)
        .await?;
    log.take(0).await?;
    hub.stop().await
}

/// It is said once for a device, not for each of its things, and not again with
/// the next message.
#[tokio::test]
async fn a_device_that_takes_too_long_is_named_once() -> TestResult {
    let (log, _guard) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("slow").await?;
    for number in 0..256 {
        let template = format!(
            "{{% for a in value_json %}}{{% if 'x' in value_json %}}{{% endif %}}{{% endfor %}}{number}"
        );
        let says = json!({
            "state_topic": "s", "value_template": template, "unique_id": format!("u{number}"),
            "name": format!("n{number}"), "device": { "identifiers": "slow", "name": "slow" },
        });
        let topic = format!("homeassistant/sensor/n{number}/config");
        device.say(&topic, says).await?;
    }
    let message = Value::from(vec![1; 1000]).to_string();
    device.say("s", &message).await?;
    let lines = log.take(1).await?;
    let (before, rest) = lines[0].split_once("sensor/n").ok_or("no place")?;
    assert_eq!(
        before,
        "your hub takes too long to read what the device at `homeassistant/"
    );
    assert!(
        rest.ends_with("/config` says, so a part of it can be out of date in your home"),
        "{rest}"
    );
    device.say("s", &message).await?;
    // Something of it is there, and what comes after it is heard.
    device.say(&place("reading"), lamp("reading")).await?;
    hub.until_it_is("light.hall_reading", "unavailable").await?;
    log.take(0).await?;
    hub.stop().await
}

/// Where the device `name` says what its choice `number` is.
fn choice(name: &str, number: usize) -> String {
    format!("homeassistant/select/{name}{number}/config")
}

/// Thirty choices of the device `name`, for which there is no room, and the line
/// about that.
async fn say_too_much(device: &Device, name: &str, log: &Log) -> TestResult {
    let words: Vec<String> = (0..3000).map(|number| format!("{number:x}")).collect();
    for number in 0..30 {
        let says = json!({
            "command_topic": "c", "options": words, "unique_id": format!("{name}{number}"),
            "name": null, "device": { "identifiers": name, "name": name },
        });
        device.say(&choice(name, number), says).await?;
    }
    let lines = log.take(1).await?;
    assert!(
        lines[0].starts_with(&format!("the device at `homeassistant/select/{name}")),
        "{lines:?}"
    );
    assert!(
        lines[0].ends_with(
            ": your hub has no room left for all that it says about itself — have it say less \
             about itself"
        ),
        "{lines:?}"
    );
    Ok(())
}

/// One line for a device there is no room for, however many things it has, and
/// each at a topic of its own. Another one when there has been room in between.
#[tokio::test]
async fn a_device_there_is_no_room_for_is_named_once() -> TestResult {
    let (log, _guard) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let device = hub.device("large").await?;
    for name in ["one", "two"] {
        say_too_much(&device, name, &log).await?;
    }
    device.say(&place("reading"), lamp("reading")).await?;
    hub.until_it_is("light.hall_reading", "unavailable").await?;
    log.take(0).await?;
    for name in ["one", "two"] {
        for number in 0..30 {
            device.say(&choice(name, number), "").await?;
        }
    }
    say_too_much(&device, "one", &log).await?;
    hub.stop().await
}
