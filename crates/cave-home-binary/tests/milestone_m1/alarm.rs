// SPDX-License-Identifier: Apache-2.0
//! The alarm of the house in the home that runs: a window opens at night, the
//! siren sounds, and a restart does not disarm the house. The window and the siren
//! are switches of the household.

use crate::helpers::becomes;
use crate::program::Program;
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult};
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

const FILE: &str = "configuration.yaml";

const HOME: &str = "\
input_boolean:
  night: {initial: true}
  window: {initial: false}
  siren: {initial: false}
recorder:
alarm_control_panel:
  - platform: manual
    name: House
    code: !secret alarm
    arming_time: 0
    delay_time: 1
    trigger_time: 600
automation:
  - alias: Good night
    triggers: [{trigger: time_pattern, seconds: \"/1\"}]
    conditions:
      - {condition: state, entity_id: alarm_control_panel.house, state: disarmed}
      - {condition: state, entity_id: input_boolean.night, state: \"on\"}
    actions:
      - action: alarm_control_panel.alarm_arm_night
        target: {entity_id: alarm_control_panel.house}
        data: {code: !secret alarm}
      - {action: input_boolean.turn_on, target: {entity_id: input_boolean.window}}
  - alias: A window opens at night
    triggers: [{trigger: state, entity_id: input_boolean.window, to: \"on\"}]
    conditions: [{condition: state, entity_id: alarm_control_panel.house, state: armed_night}]
    actions:
      - action: alarm_control_panel.alarm_trigger
        target: {entity_id: alarm_control_panel.house}
  - alias: The alarm sounds
    triggers: [{trigger: state, entity_id: alarm_control_panel.house, to: triggered}]
    actions: [{action: input_boolean.turn_on, target: {entity_id: input_boolean.siren}}]
";

/// No word of these stands anywhere else.
const CODE: &str = "tulip-7-kettle";

fn write(folder: &Path, name: &str, text: &str) -> TestResult {
    let path = folder.join(name);
    fs::write(&path, text)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

fn folder() -> Result<Scratch, TestError> {
    let folder = Scratch::new()?;
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o700))?;
    write(folder.path(), "secrets.yaml", &format!("alarm: {CODE}\n"))?;
    Ok(folder)
}

/// How the alarm is in the file about it.
fn kept(folder: &Path) -> Option<String> {
    let file = fs::read(folder.join(cave_home_alarm::home::FILE_NAME)).ok()?;
    let file: Value = serde_json::from_slice(&file).ok()?;
    let state = file.pointer("/alarms/house/state")?;
    state.as_str().map(str::to_owned)
}

async fn is(folder: &Path, state: &str) -> TestResult {
    let begun = Instant::now();
    while kept(folder).as_deref() != Some(state) {
        if begun.elapsed() > Duration::from_secs(60) {
            return Err(format!("the alarm is {:?} and not {state}", kept(folder)).into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_opens_at_night_and_the_siren_sounds() -> TestResult {
    let folder = folder()?;
    let folder = folder.path();
    write(folder, FILE, HOME)?;
    let home = Program::run(folder, &[]).await?;
    is(folder, "triggered").await?;
    becomes(folder, "input_boolean.siren", "on").await?;
    let mut printed = home.stop().await?;

    // Another siren hears of it after a restart, because the alarm still sounds.
    let text = HOME.replace("night: {initial: true}", "night: {initial: false}");
    let text = text.replace("siren", "horn");
    write(folder, FILE, &text)?;
    let home = Program::run(folder, &[]).await?;
    becomes(folder, "input_boolean.horn", "on").await?;
    is(folder, "triggered").await?;
    printed.extend(home.stop().await?);

    // The code is in none of it, and in no file but the one it stands in.
    let text = printed.join("\n");
    let slip = format!("{FILE}, line");
    for word in [CODE, "does not know", "could not be saved", &slip] {
        assert!(!text.contains(word), "{word}: {text}");
    }
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            } else if entry.file_type()?.is_file() && entry.file_name() != "secrets.yaml" {
                let content = fs::read(entry.path())?;
                let content = String::from_utf8_lossy(&content);
                assert!(!content.contains(CODE), "{}", entry.path().display());
            }
        }
    }
    Ok(())
}

/// Somebody makes a slip in the section of the alarm, which stays armed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mistake_does_not_disarm_the_house() -> TestResult {
    let folder = folder()?;
    let folder = folder.path();
    let quiet = HOME.replace("window, to: \"on\"", "window, to: \"off\"");
    write(folder, FILE, &quiet)?;
    let home = Program::run(folder, &[]).await?;
    is(folder, "armed_night").await?;
    home.stop().await?;

    write(folder, FILE, &quiet.replace("delay_time", "delai_time"))?;
    let printed = Program::run(folder, &[]).await?.stop().await?;
    let line = "`delai_time` is not a field of an alarm; did you mean `delay_time`?";
    assert!(
        printed.iter().any(|said| said.contains(line)),
        "{printed:#?}"
    );
    assert_eq!(kept(folder).as_deref(), Some("armed_night"));
    // Without anything from before it is not there, and not forgotten.
    fs::remove_file(folder.join("configuration.last-good.yaml"))?;
    Program::run(folder, &[]).await?.stop().await?;
    assert_eq!(kept(folder).as_deref(), Some("armed_night"));
    // Nobody watched while the home did not run, and the log says so.
    write(folder, FILE, &quiet)?;
    let printed = Program::run(folder, &[]).await?.stop().await?;
    let is_told = printed
        .iter()
        .any(|line| line.contains("nobody watched the house"));
    assert!(is_told, "{printed:#?}");
    Ok(())
}
