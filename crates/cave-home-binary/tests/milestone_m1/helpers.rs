// SPDX-License-Identifier: Apache-2.0
//! Switches, timers, scenes and scripts of the household, in the home that runs:
//! rules use them, they are worth the same after a restart, and a mistake in the
//! file takes nothing away.

use crate::program::{Program, says};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult};
use cave_home_history::store::{self, History};
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const FILE: &str = "configuration.yaml";

/// The bath is ventilated when the home starts, and after that the evening
/// begins.
const HOME: &str = "\
input_boolean:
  film:
  ventilated:
input_number:
  brightness: {min: 0, max: 100}
input_text:
  code: {mode: password, initial: tulip-7-kettle}
timer:
  bath: {duration: 1}
recorder:
scene: !include scenes.yaml
script: !include scripts.yaml
";
const SCENES: &str = "\
- name: Film
  entities:
    input_boolean.film: \"on\"
";
const SCRIPTS: &str = "\
evening:
  sequence:
    - action: scene.turn_on
      target: {entity_id: scene.film}
    - action: input_number.set_value
      target: {entity_id: input_number.brightness}
      data: {value: 30}
";
const RULES: &str = "\
automation:
  - alias: Ventilate the bath
    triggers: [{trigger: time_pattern, seconds: \"/1\"}]
    conditions: [{condition: state, entity_id: input_boolean.ventilated, state: \"off\"}]
    actions:
      - {action: input_boolean.turn_on, target: {entity_id: input_boolean.ventilated}}
      - {action: timer.start, target: {entity_id: timer.bath}}
  - alias: The evening begins
    triggers: [{trigger: event, event_type: timer.finished, event_data: {entity_id: timer.bath}}]
    actions: [{action: script.evening}]
";

/// Each thing in the file, as the home calls it.
const THINGS: [&str; 7] = [
    "input_boolean.film",
    "input_boolean.ventilated",
    "input_number.brightness",
    "input_text.code",
    "timer.bath",
    "scene.film",
    "script.evening",
];

fn write(folder: &Path, name: &str, text: &str) -> TestResult {
    let path = folder.join(name);
    fs::write(&path, text)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

fn folder() -> Result<Scratch, TestError> {
    let folder = Scratch::new()?;
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o700))?;
    write(folder.path(), "scenes.yaml", SCENES)?;
    write(folder.path(), "scripts.yaml", SCRIPTS)?;
    Ok(folder)
}

/// What `id` is worth in the file in which the home keeps that.
pub fn kept(folder: &Path, id: &str) -> Option<String> {
    let file = fs::read(folder.join(cave_home_helpers::FILE_NAME)).ok()?;
    let file: Value = serde_json::from_slice(&file).ok()?;
    let state = file.get("states")?.get(id)?.get("state")?;
    state.as_str().map(str::to_owned)
}

/// Waits until `id` is kept as `state`.
pub async fn becomes(folder: &Path, id: &str, state: &str) -> TestResult {
    let begun = Instant::now();
    while kept(folder, id).as_deref() != Some(state) {
        if begun.elapsed() > Duration::from_secs(60) {
            return Err(format!("{id} is {:?} and not {state}", kept(folder, id)).into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

/// The lines that begin with one of `begins`, without the name of the program.
fn about<'l>(printed: &'l [String], begins: &[&str]) -> Vec<&'l str> {
    let lines = printed.iter();
    let lines = lines.filter_map(|line| line.strip_prefix("cave-home: "));
    lines
        .filter(|line| begins.iter().any(|begin| line.starts_with(begin)))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rules_use_them_and_they_are_worth_the_same_after_a_restart() -> TestResult {
    let folder = folder()?;
    let folder = folder.path();
    write(folder, FILE, &format!("{HOME}{RULES}"))?;
    let home = Program::run(folder, &[]).await?;
    becomes(folder, "input_number.brightness", "30.0").await?;
    becomes(folder, "input_boolean.film", "on").await?;
    let printed = home.stop().await?;
    // The rules name nothing that is not there, and nothing went wrong.
    let expected = format!("your home follows 2 rules from {}/{FILE}", folder.display());
    let begins = ["your home follows", FILE, "your home starts without"];
    assert_eq!(about(&printed, &begins), [expected]);
    let text = printed.join("\n");
    for word in [
        "does not know",
        "could not be saved",
        "did not end",
        "tulip",
    ] {
        assert!(!text.contains(word), "{text}");
    }

    // Nothing sets them any more.
    write(folder, FILE, HOME)?;
    let home = Program::run(folder, &[]).await?;
    home.stop().await?;
    assert_eq!(
        kept(folder, "input_number.brightness").as_deref(),
        Some("30.0")
    );
    let known = says(&["devices", "--data-dir", &folder.to_string_lossy()])?;
    for id in THINGS {
        assert!(known.contains(id), "{id}: {known}");
    }
    let history = History::open(folder, &store::Settings::default())?;
    let written = history.entities();
    for id in THINGS {
        let is_written = written.iter().any(|one| &*one.entity_id == id);
        assert_eq!(is_written, id != "input_text.code", "{id}");
    }
    let film = history.last_change("input_boolean.film", None, i64::MAX);
    let film = film.map(|entry| format!("{:?}", entry.value));
    assert_eq!(film.as_deref(), Some("Word(\"on\")"));
    Ok(())
}

/// The timer was over while the home stood still. The fan goes off all the same,
/// because the rules are there when they hear of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rule_hears_of_a_timer_that_was_over_during_a_stop() -> TestResult {
    let folder = folder()?;
    let folder = folder.path();
    let text = HOME.replace("{duration: 1}", "{duration: 3600, restore: true}");
    write(folder, FILE, &format!("{text}{RULES}"))?;
    let home = Program::run(folder, &[]).await?;
    becomes(folder, "timer.bath", "active").await?;
    home.stop().await?;
    assert_eq!(kept(folder, "input_boolean.film").as_deref(), Some("off"));

    // That was long ago.
    let path = folder.join(cave_home_helpers::FILE_NAME);
    let mut file: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let end = file.pointer_mut("/states/timer.bath/attributes/finishes_at");
    *end.ok_or("the timer has no end")? = "2024-02-03T04:05:06+00:00".into();
    write(folder, cave_home_helpers::FILE_NAME, &file.to_string())?;
    let home = Program::run(folder, &[]).await?;
    becomes(folder, "input_boolean.film", "on").await?;
    home.stop().await?;
    assert_eq!(kept(folder, "timer.bath").as_deref(), Some("idle"));
    Ok(())
}

/// A rule names groups, of the household and of its messages, and switches what
/// is in them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rules_use_groups() -> TestResult {
    const GROUPS: &str = "\
input_boolean: {a: , b: }
input_number: {warm: {min: 0, max: 30, initial: 20}, cold: {min: 0, max: 30, initial: 10}}
group:
  both: {name: Both, entities: [input_boolean.a, input_boolean.b], all: true}
sensor: {platform: group, type: mean, name: Mean, entities: [input_number.warm, input_number.cold]}
notify: {platform: group, name: Everybody, services: [{action: ada}]}
recorder:
automation:
  - alias: All of them
    triggers: [{trigger: time_pattern, seconds: \"/1\"}]
    conditions: [{condition: state, entity_id: group.both, state: \"off\"}]
    actions: [{action: input_boolean.turn_on, target: {entity_id: group.both}}]
";
    let folder = folder()?;
    let folder = folder.path();
    write(folder, FILE, GROUPS)?;
    let home = Program::run(folder, &[]).await?;
    for id in ["input_boolean.a", "input_boolean.b"] {
        becomes(folder, id, "on").await?;
    }
    let printed = home.stop().await?;
    let expected = format!("your home follows 1 rule from {}/{FILE}", folder.display());
    let begins = ["your home follows", FILE, "your home starts without"];
    assert_eq!(about(&printed, &begins), [expected]);
    let history = History::open(folder, &store::Settings::default())?;
    let last = |id: &str| {
        let last = history.last_change(id, None, i64::MAX);
        last.map(|entry| format!("{:?}", entry.value))
    };
    assert_eq!(last("group.both").as_deref(), Some("Word(\"on\")"));
    let mean = format!("{:?}", history.states(&["sensor.mean"], 0, i64::MAX));
    assert!(mean.contains("15"), "{mean}");
    Ok(())
}

/// Nobody loses the name and the room of a timer because of a slip.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mistake_takes_nothing_out_of_the_home() -> TestResult {
    let folder = folder()?;
    let folder = folder.path();
    write(folder, FILE, HOME)?;
    Program::run(folder, &[]).await?.stop().await?;

    let slip = HOME.replace("duration: 1", "durration: 1");
    write(folder, FILE, &slip)?;
    write(folder, "scripts.yaml", "evening:\n  sequense: []\n")?;
    let printed = Program::run(folder, &[]).await?.stop().await?;
    let check = "correct it, check it with `sudo cave-home check-config --data-dir";
    let expected = [
        format!(
            "{FILE}, line 9: timer \"bath\": `durration` is not a setting of a timer; did you \
             mean `duration`?"
        ),
        "scripts.yaml, line 2: script \"evening\": `sequense` is not a setting of a script; did \
         you mean `sequence`?"
            .to_owned(),
        "scripts.yaml, line 2: script \"evening\": `sequence` is missing".to_owned(),
        format!(
            "your home goes on with `timer` and `script` as they were before — {check} {}`, and \
             start your home again",
            folder.display()
        ),
    ];
    let begins = [FILE, "scripts.yaml", "your home goes", "your home starts"];
    assert_eq!(about(&printed, &begins), expected);
    let checked = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(["check-config", "--data-dir"])
        .arg(folder)
        .output()?;
    assert!(!checked.status.success());
    let said = String::from_utf8(checked.stderr)?;
    let said: Vec<&str> = said.lines().collect();
    assert_eq!(said[..3], expected[..3]);
    assert!(said[3].starts_with("your home would go on with `timer` and `script`"));
    for id in ["timer.bath", "script.evening"] {
        assert!(is_gone(folder, id).is_none(), "{id}");
    }

    // Without anything from before they are not there, and still not forgotten.
    fs::remove_file(folder.join("configuration.last-good.yaml"))?;
    let printed = Program::run(folder, &[]).await?.stop().await?;
    let without = about(&printed, &["your home starts without `timer` and `script`"]);
    assert_eq!(without.len(), 1, "{printed:#?}");
    for id in ["timer.bath", "script.evening"] {
        assert!(is_gone(folder, id).is_none(), "{id}");
    }

    // Somebody has taken it out: its week begins.
    write(folder, FILE, "input_boolean:\n  film:\n")?;
    Program::run(folder, &[]).await?.stop().await?;
    assert!(is_gone(folder, "timer.bath").is_some());
    Ok(())
}

/// Since when the home keeps `id` only for the case that it comes back.
fn is_gone(folder: &Path, id: &str) -> Option<String> {
    let file = fs::read(folder.join(cave_home_helpers::FILE_NAME)).ok()?;
    let file: Value = serde_json::from_slice(&file).ok()?;
    let since = file.get("states")?.get(id)?.get("gone_since")?;
    since.as_str().map(str::to_owned)
}

/// A file with what they were worth that cannot be used stops no home, and
/// somebody can change that while it runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_cannot_be_read_is_tried_again() -> TestResult {
    let folder = folder()?;
    let folder = folder.path();
    write(folder, FILE, HOME)?;
    let file = folder.join(cave_home_helpers::FILE_NAME);
    fs::create_dir(&file)?;
    let mut home = Program::run(folder, &[]).await?;
    let line = home.said("and tries it again")?;
    assert!(
        line.contains("your home starts without the part with your timers, scenes and scripts"),
        "{line}"
    );
    fs::remove_dir(&file)?;
    home.wait_for("the part with your timers, scenes and scripts works now")
        .await?;
    home.stop().await?;
    assert_eq!(kept(folder, "input_boolean.film").as_deref(), Some("off"));

    // One of a newer version is left as it is.
    write(folder, cave_home_helpers::FILE_NAME, "{\"version\": 99}\n")?;
    let home = Program::run(folder, &[]).await?;
    assert!(home.said("saved by a newer version").is_ok());
    let printed = home.stop().await?;
    assert_eq!(fs::read_to_string(&file)?, "{\"version\": 99}\n");
    assert!(!printed.join("\n").contains("tries it again"));
    Ok(())
}
