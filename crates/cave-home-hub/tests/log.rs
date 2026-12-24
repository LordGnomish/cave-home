// SPDX-License-Identifier: Apache-2.0
//! What a home says in the log while it runs, in a process of its own and one
//! test after the other: whoever listens there hears every home of the process.

use cave_home_hub::service::{EntityService, Whom};
use cave_home_hub::{
    BoxFuture, Command, Control, ControlError, DeviceInfo, FILE_NAME, Home, HomeConfig, NewEntity,
};
use serde_json::{Value, json};
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

/// Passes on every line.
struct Log(Mutex<Sender<String>>);

struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for Log {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn event(&self, event: &Event<'_>) {
        let mut line = Line(String::new());
        event.record(&mut line);
        let lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = lines.send(line.0);
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

/// The lines of the process from now on, for as long as they are held.
fn listen() -> MutexGuard<'static, Receiver<String>> {
    static LINES: OnceLock<Mutex<Receiver<String>>> = OnceLock::new();
    let lines = LINES.get_or_init(|| {
        let (sender, lines) = channel();
        // Nobody else in this process wants to hear them.
        let _ = tracing::subscriber::set_global_default(Log(Mutex::new(sender)));
        Mutex::new(lines)
    });
    let lines = lines.lock().unwrap_or_else(PoisonError::into_inner);
    // The last words of the home of the test before.
    while lines.try_recv().is_ok() {}
    lines
}

/// An empty folder with this name.
fn scratch(name: &str) -> PathBuf {
    let name = format!("cave-home-hub-log-{name}-{}", std::process::id());
    let scratch = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&scratch);
    scratch
}

/// The disk of a hub is full for a while, and nobody changes anything more.
#[test]
fn what_could_not_be_saved_is_saved_as_soon_as_it_is_possible() -> TestResult {
    let lines = listen();
    let scratch = scratch("full");
    let (data_dir, aside) = (scratch.join("home"), scratch.join("aside"));
    let home = Home::start(HomeConfig {
        data_dir: data_dir.clone(),
    })?;
    // Nothing can be written: something else is in the place of the folder.
    fs::rename(&data_dir, &aside)?;
    fs::write(&data_dir, "")?;
    home.areas().create("Kitchen")?;
    let said = lines.recv_timeout(WAIT)?;
    assert!(
        said.starts_with("the names and rooms are not saved yet: "),
        "{said}"
    );

    fs::remove_file(&data_dir)?;
    fs::rename(&aside, &data_dir)?;
    let begun = Instant::now();
    let path = data_dir.join(FILE_NAME);
    while !fs::read_to_string(&path).is_ok_and(|text| text.contains("Kitchen")) {
        if begun.elapsed() > WAIT {
            return Err("the room is not in the file".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        lines.recv_timeout(WAIT)?,
        "the names and rooms are saved now"
    );
    assert_eq!(lines.try_iter().count(), 0);
    drop(home);
    fs::remove_dir_all(&scratch)?;
    Ok(())
}

/// What the devices can do is something a home does well without. A word about
/// it is enough, and nothing else waits for it.
#[test]
fn that_nobody_knows_what_the_devices_can_do_is_said_once() -> TestResult {
    let lines = listen();
    let scratch = scratch("abilities");
    // Something that is no file is in its place.
    let path = scratch.join("what-devices-can-do.json");
    fs::create_dir_all(&path)?;
    let home = Home::start(HomeConfig {
        data_dir: scratch.clone(),
    })?;
    let said = lines.recv_timeout(WAIT)?;
    let start = format!(
        "what your devices can do cannot be read in `{}` (",
        path.display()
    );
    assert!(said.starts_with(&start), "{said}");
    assert!(said.contains("nothing is lost"), "{said}");
    let lamp = NewEntity {
        platform: "test".to_owned(),
        unique_id: "1".to_owned(),
        domain: "light".to_owned(),
        name: "Lamp".to_owned(),
        device: None,
    };
    let lamp = home.add(lamp, None)?;
    let says = |effect: &str| {
        let effects = [("effect_list".to_owned(), json!([effect]))];
        lamp.report("on", effects.into())
    };
    says("Candle")?;
    // The names are in their file, and so the stop is one without an error.
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(home.stop())?;
    let said: Vec<String> = lines.try_iter().collect();
    let start = "what your devices can do is not saved (";
    assert!(said.len() == 1 && said[0].starts_with(start), "{said:?}");
    drop(lines);
    fs::remove_dir_all(&scratch)?;
    Ok(())
}

/// Somebody writes a name into the file while the home runs, which reads it when it
/// starts and never again. Then something else changes, and the home writes the file
/// anew. The name is not lost: what somebody has written is in a file next to it.
#[test]
fn a_file_that_somebody_has_changed_meanwhile_is_kept() -> TestResult {
    let lines = listen();
    let scratch = scratch("by-hand");
    let home = Home::start(HomeConfig {
        data_dir: scratch.clone(),
    })?;
    let path = scratch.join(FILE_NAME);
    let aside = scratch.join("names-and-rooms.changed-by-hand.json");
    let until_it_has = |name: &str| -> TestResult {
        let begun = Instant::now();
        while !fs::read_to_string(&path).is_ok_and(|text| text.contains(name)) {
            assert!(begun.elapsed() < WAIT, "`{name}` is not in the file");
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    };
    home.areas().create("Kitchen")?;
    until_it_has("Kitchen")?;
    // What the home has written itself is no news.
    home.areas().create("Hall")?;
    until_it_has("Hall")?;
    assert!(!aside.exists());

    let by_hand = fs::read_to_string(&path)?.replace("Kitchen", "Cooking");
    fs::write(&path, &by_hand)?;
    home.areas().create("Attic")?;
    let expected = format!(
        "somebody has changed `{}` while your home was running, and it goes by what it knew \
         before: that file is `{}` now — change names and rooms on the page of your home, or stop \
         your home first",
        path.display(),
        aside.display()
    );
    assert_eq!(lines.recv_timeout(WAIT)?, expected);
    until_it_has("Attic")?;
    assert!(fs::read_to_string(&path)?.contains("Kitchen"));
    assert_eq!(fs::read_to_string(&aside)?, by_hand);

    // It is gone, which nobody has to keep, and then there is one that somebody else
    // has written. A stop looks as well.
    fs::remove_file(&path)?;
    fs::remove_file(&aside)?;
    home.areas().create("Cellar")?;
    until_it_has("Cellar")?;
    assert!(!aside.exists());
    fs::write(&path, "rooms")?;
    home.areas().create("Bath")?;
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(home.stop())?;
    assert_eq!(fs::read_to_string(&aside)?, "rooms");
    assert!(fs::read_to_string(&path)?.contains("Bath"));
    assert_eq!(lines.try_iter().collect::<Vec<_>>(), [expected]);
    drop(lines);
    fs::remove_dir_all(&scratch)?;
    Ok(())
}

/// A device that does whatever it is asked for.
struct Obedient;

impl Control for Obedient {
    fn command(&self, _: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

/// A kitchen with two lamps and a blind, each of them a device of its own. The
/// lamp on the shelf cannot be reached.
fn kitchen(data_dir: PathBuf) -> Result<Home, Box<dyn std::error::Error + Send + Sync>> {
    let home = Home::start(HomeConfig { data_dir })?;
    home.areas().create("Kitchen")?;
    for (domain, name) in [("light", "Desk"), ("light", "Shelf"), ("cover", "Blind")] {
        let entity = NewEntity {
            platform: "test".to_owned(),
            unique_id: name.to_owned(),
            domain: domain.to_owned(),
            name: name.to_owned(),
            device: Some(DeviceInfo {
                identifiers: vec![("test".to_owned(), name.to_owned())],
                ..DeviceInfo::default()
            }),
        };
        let id = home.add_entity(entity, Some(Arc::new(Obedient)))?;
        home.entities().set_area(&id, Some("kitchen"))?;
    }
    home.set_available("light.shelf", false)?;
    Ok(home)
}

/// A call, and the lines in the log about it.
type Heard<'a> = (&'static str, Value, &'a [&'a str]);

fn expect(home: &Home, lines: &Receiver<String>, calls: Vec<Heard<'_>>) -> TestResult {
    let runtime = tokio::runtime::Runtime::new()?;
    for (service, data, expected) in calls {
        let services = home.services();
        let (domain, service) = service.split_once('.').ok_or("no service")?;
        runtime.block_on(services.call(domain, service, Some(data.clone()), None, false))?;
        let said: Vec<String> = lines.try_iter().collect();
        assert_eq!(said, expected, "{data}");
    }
    Ok(())
}

/// Whom somebody has named and who was not asked is one line, and a word that
/// is no colour is one, and so is a call that is for nobody. What is only found
/// through a room and cannot do it is not worth a word.
#[test]
fn a_call_says_whom_it_does_not_reach() -> TestResult {
    let lines = listen();
    let scratch = scratch("call");
    let home = kitchen(scratch.clone())?;
    let devices = home.devices().list();
    let mut devices: Vec<String> = devices.into_iter().map(|device| device.id).collect();
    devices.push("x1".to_owned());
    let calls: Vec<Heard> = vec![
        (
            "light.turn_on",
            json!({
                "entity_id": ["light.desk", "light.shelf", "cover.blind", "light.ghost"],
                "area_id": ["kitchen", "attic"], "device_id": devices,
            }),
            &[
                "light.turn_on is not for cover.blind",
                "light.turn_on: your home cannot reach the room `attic`, the device `x1`, light.ghost, light.shelf — check how it is written, and that it has power",
            ],
        ),
        ("light.turn_on", json!({ "area_id": "kitchen" }), &[]),
        ("light.turn_off", json!({ "entity_id": "all" }), &[]),
        (
            "light.toggle",
            json!({ "entity_id": "light.desk", "color_name": "blau" }),
            &["there is no colour called `blau`: the light is white instead"],
        ),
        (
            "light.toggle",
            json!({ "entity_id": "light.desk", "color_name": "blue" }),
            &[],
        ),
        (
            "homeassistant.turn_on",
            json!({ "entity_id": ["light.desk", "cover.blind"] }),
            &["homeassistant.turn_on is not possible for cover.blind"],
        ),
        (
            "homeassistant.turn_on",
            json!({ "area_id": "kitchen" }),
            &[],
        ),
        (
            "homeassistant.turn_on",
            json!({ "area_id": "attic" }),
            &[
                "homeassistant.turn_on: your home cannot reach the room `attic` — check how it is written, and that it has power",
            ],
        ),
        // More goes on than somebody wants, as in Home Assistant, which says nothing.
        (
            "light.turn_off",
            json!({
                "area_id": "kitchen",
                "exclude": { "area_id": ["attic", "Kitchen"], "entity_id": "light.none" },
            }),
            &[
                "light.turn_off: write `kitchen` for the room `Kitchen` — that stays when the room gets another name",
                "light.turn_off is to leave out the room `attic`, light.none: your home does not \
                 have that",
            ],
        ),
        (
            "homeassistant.turn_off",
            json!({ "area_id": "kitchen", "exclude": { "device_id": "x1" } }),
            &[
                "homeassistant.turn_off is to leave out the device `x1`: your home does not have \
               that",
            ],
        ),
        // It cannot be reached at the moment, and is left out all the same.
        (
            "light.turn_off",
            json!({ "area_id": "kitchen", "exclude": { "entity_id": "light.shelf" } }),
            &[],
        ),
        // Once, and not for each kind of device in the kitchen.
        (
            "homeassistant.toggle",
            json!({ "area_id": ["attic", "kitchen"], "device_id": "x1" }),
            &[
                "homeassistant.toggle: your home cannot reach the room `attic`, the device `x1` — check how it is written, and that it has power",
            ],
        ),
        (
            "homeassistant.turn_on",
            json!({ "entity_id": "none" }),
            &["homeassistant.turn_on is for no entity"],
        ),
        (
            "homeassistant.turn_on",
            json!({}),
            &["homeassistant.turn_on is for no entity"],
        ),
        // The covers of the kitchen are not told of the lamp.
        (
            "homeassistant.toggle",
            json!({ "entity_id": "light.desk", "area_id": "kitchen" }),
            &[],
        ),
    ];
    expect(&home, &lines, calls)?;
    drop(home);
    // The home of the next test may say something now.
    drop(lines);
    fs::remove_dir_all(&scratch)?;
    Ok(())
}

/// A rule for a room, or for everything there is, that does nothing: whoever
/// looks for the reason finds a line. What is only found and cannot do it is
/// left out without a word all the same.
#[test]
fn a_call_that_reaches_nobody_says_so() -> TestResult {
    let lines = listen();
    let scratch = scratch("nobody");
    let home = kitchen(scratch.clone())?;
    home.areas().create("Attic")?;
    let opens = [("supported_features".to_owned(), json!(1))];
    home.report("cover.blind", "open", opens.into())?;
    let blind = home.entities().get("cover.blind");
    let blind = blind.and_then(|blind| blind.device_id).ok_or("no device")?;
    let calls: Vec<Heard> = vec![
        // There is no switch in the kitchen, and nothing at all in the attic.
        (
            "switch.turn_on",
            json!({ "area_id": "kitchen" }),
            &["switch.turn_on for the room `kitchen`: there is no `switch` that can be reached"],
        ),
        (
            "light.turn_on",
            json!({ "area_id": ["attic", "kitchen"] }),
            &[],
        ),
        (
            "homeassistant.turn_on",
            json!({ "area_id": "attic" }),
            &["homeassistant.turn_on for the room `attic`: there is nothing that can be switched"],
        ),
        // Who is named is said already.
        (
            "homeassistant.turn_on",
            json!({ "entity_id": "cover.blind", "area_id": "attic" }),
            &["homeassistant.turn_on is not possible for cover.blind"],
        ),
        (
            "switch.turn_on",
            json!({ "entity_id": "light.desk", "area_id": "kitchen" }),
            &["switch.turn_on is not for light.desk"],
        ),
        // It is there, and cannot do that.
        ("cover.stop_cover", json!({ "area_id": "kitchen" }), &[]),
        ("light.turn_on", json!({ "entity_id": "none" }), &[]),
        ("light.turn_on", json!({ "area_id": "none" }), &[]),
    ];
    expect(&home, &lines, calls)?;
    // A blind is no light, and cannot be switched, only moved.
    let there = "there is no `light` that can be reached";
    let line = format!("light.turn_on for the room `attic`, the device `{blind}`: {there}");
    let data = json!({ "area_id": "attic", "device_id": blind });
    expect(&home, &lines, vec![("light.turn_on", data, &[&line])])?;
    let there = "there is nothing that can be switched";
    let line = format!("homeassistant.turn_on for the device `{blind}`: {there}");
    let data = json!({ "device_id": blind });
    expect(
        &home,
        &lines,
        vec![("homeassistant.turn_on", data, &[&line])],
    )?;
    // Now no lamp of the kitchen has power.
    home.set_available("light.desk", false)?;
    let calls: Vec<Heard> = vec![
        (
            "light.turn_off",
            json!({ "area_id": "kitchen" }),
            &["light.turn_off for the room `kitchen`: there is no `light` that can be reached"],
        ),
        (
            "light.turn_off",
            json!({ "entity_id": "all" }),
            &["light.turn_off for `all`: there is no `light` that can be reached"],
        ),
        (
            "homeassistant.turn_off",
            json!({ "area_id": "kitchen" }),
            &[
                "homeassistant.turn_off for the room `kitchen`: there is nothing that can be \
               switched",
            ],
        ),
        // One line is enough.
        (
            "light.turn_off",
            json!({ "area_id": "kitchen", "entity_id": "light.desk" }),
            &[
                "light.turn_off: your home cannot reach light.desk — check how it is written, and that it has power",
            ],
        ),
        (
            "homeassistant.turn_off",
            json!({ "area_id": ["kitchen", "cellar"] }),
            &[
                "homeassistant.turn_off: your home cannot reach the room `cellar` — check how it is written, and that it has power",
            ],
        ),
    ];
    expect(&home, &lines, calls)?;
    drop(home);
    drop(lines);
    fs::remove_dir_all(&scratch)?;
    Ok(())
}

/// Whoever leaves all of them out knows that nobody is left. If that is not the
/// reason, the line is there, whoever is left out.
#[test]
fn a_call_that_leaves_everybody_out_is_not_worth_a_word() -> TestResult {
    let lines = listen();
    let scratch = scratch("left-out");
    let home = kitchen(scratch.clone())?;
    let but = |id: &str| json!({ "area_id": "kitchen", "exclude": { "entity_id": id } });
    let whole = json!({ "area_id": "kitchen", "exclude": { "area_id": "kitchen" } });
    let nobody = |service, kind| {
        format!("{service} for the room `kitchen`: there is no `{kind}` that can be reached")
    };
    let no_switch = nobody("switch.turn_on", "switch");
    let no_switch = [no_switch.as_str()];
    let calls: Vec<Heard> = vec![
        ("light.turn_on", but("light.desk"), &[]),
        ("homeassistant.turn_on", whole, &[]),
        ("switch.turn_on", but("light.desk"), &no_switch),
    ];
    expect(&home, &lines, calls)?;
    // Without power the lamp could not be reached anyway, and a blind is no lamp.
    home.set_available("light.desk", false)?;
    let no_lamp = nobody("light.turn_off", "light");
    let no_lamp = [no_lamp.as_str()];
    let there = "there is nothing that can be switched";
    let nothing = format!("homeassistant.turn_off for the room `kitchen`: {there}");
    let nothing = [nothing.as_str()];
    let calls: Vec<Heard> = vec![
        ("light.turn_off", but("light.desk"), &no_lamp),
        ("light.turn_off", but("cover.blind"), &no_lamp),
        ("homeassistant.turn_off", but("light.desk"), &nothing),
        ("homeassistant.turn_off", but("cover.blind"), &nothing),
    ];
    expect(&home, &lines, calls)?;
    drop(home);
    drop(lines);
    fs::remove_dir_all(&scratch)?;
    Ok(())
}

/// A lamp that is there and only of another kind is not missing, and whoever
/// reads that it is looks for the reason at the lamp. A room that somebody
/// calls by its name is not missing either.
#[test]
fn what_is_there_is_not_said_to_be_missing() -> TestResult {
    let lines = listen();
    let scratch = scratch("there");
    let home = kitchen(scratch.clone())?;
    // The adapter of another family has a service for its own lamps.
    let others = Whom::Platform {
        platform: "wled",
        domain: "light",
    };
    let preset = EntityService::new("wled", "preset", others, |_| Ok(()));
    let _preset = home.add_service(preset, |_, ()| std::future::ready(Ok(None)))?;
    let calls: Vec<Heard> = vec![
        // Whether it can be reached or not.
        (
            "cover.stop_cover",
            json!({ "entity_id": ["light.shelf", "light.desk"] }),
            &["cover.stop_cover is not for light.desk, light.shelf"],
        ),
        (
            "wled.preset",
            json!({ "entity_id": "light.desk" }),
            &["wled.preset is not for light.desk"],
        ),
        (
            "light.turn_off",
            json!({ "area_id": "Kitchen" }),
            &[
                "light.turn_off: write `kitchen` for the room `Kitchen` — that stays when the room gets another name",
            ],
        ),
        (
            "light.turn_off",
            json!({ "area_id": ["KITCHEN", "attic", "kitchen"] }),
            &[
                "light.turn_off: write `kitchen` for the room `KITCHEN` — that stays when the room gets another name",
                "light.turn_off: your home cannot reach the room `attic` — check how it is written, and that it has power",
            ],
        ),
        (
            "homeassistant.turn_off",
            json!({ "area_id": "Kitchen" }),
            &[
                "homeassistant.turn_off: write `kitchen` for the room `Kitchen` — that stays when the room gets another name",
            ],
        ),
    ];
    expect(&home, &lines, calls)?;
    drop(home);
    drop(lines);
    fs::remove_dir_all(&scratch)?;
    Ok(())
}

/// Several rules switch the same lamp, so the line says which one it is.
#[test]
fn a_call_of_a_rule_names_the_rule() -> TestResult {
    let lines = listen();
    let scratch = scratch("rule");
    let home = kitchen(scratch.clone())?;
    let rules = "
- alias: Good night
  triggers: {trigger: event, event_type: bed}
  actions:
    - {action: light.turn_off, target: {area_id: attic}}
    - {action: homeassistant.turn_off, target: {entity_id: light.ghost}}
    - {action: cover.stop_cover, target: {entity_id: light.desk}}
";
    let rules = cave_home_automation::rules::from_text(rules);
    for rule in rules.map_err(|problems| format!("{problems:?}"))?.rules {
        home.automations().add(rule.config)?;
    }
    let runtime = tokio::runtime::Runtime::new()?;
    let data = json!({ "entity_id": "automation.good_night" });
    let services = home.services();
    runtime.block_on(services.call("automation", "trigger", Some(data), None, false))?;
    let check = "check how it is written, and that it has power";
    for expected in [
        format!(
            "light.turn_off in the rule `Good night`: your home cannot reach the room `attic` — {check}"
        ),
        format!(
            "homeassistant.turn_off in the rule `Good night`: your home cannot reach light.ghost — {check}"
        ),
        "cover.stop_cover in the rule `Good night` is not for light.desk".to_owned(),
    ] {
        assert_eq!(lines.recv_timeout(WAIT)?, expected);
    }
    // Somebody at the page is no rule.
    let data = json!({ "entity_id": "light.desk" });
    runtime.block_on(services.call("cover", "stop_cover", Some(data), None, false))?;
    let said = lines.recv_timeout(WAIT)?;
    assert_eq!(said, "cover.stop_cover is not for light.desk");
    drop(home);
    drop(lines);
    fs::remove_dir_all(&scratch)?;
    Ok(())
}
