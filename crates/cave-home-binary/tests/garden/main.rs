// SPDX-License-Identifier: Apache-2.0
//! `cave-home run` with an `OpenSprinkler` in the garden, as a household sets it
//! up: `configuration.yaml`, `secrets.yaml` and `automations.yaml`. The
//! controller is written for this test ([`controller`]) from the public
//! documentation of its API. No real one has been connected yet.

#[path = "../address/mod.rs"]
mod address;
mod controller;
mod program;
#[path = "../scratch/mod.rs"]
mod scratch;

use controller::{Controller, PASSWORD};
use program::{Program, cave_home};
use scratch::Scratch;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;
use tokio::time::timeout;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step.
const WAIT: Duration = Duration::from_secs(60);

/// What the controller is sent instead of the password. It is as good as that.
const HASH: &str = "d5021314807b2bad04b40da131d23856";

const RULES: &str = "\
- alias: Water the dry lawn
  triggers:
    - trigger: state
      entity_id: binary_sensor.garden_soil
      to: \"off\"
  conditions:
    - condition: state
      entity_id: binary_sensor.garden_rain
      state: \"off\"
  actions:
    - action: opensprinkler.run_station
      target:
        entity_id: valve.front_lawn
      data:
        minutes: 15
- alias: Stop in the rain
  triggers:
    - trigger: state
      entity_id: binary_sensor.garden_rain
      to: \"on\"
  actions:
    - action: valve.close_valve
      target:
        entity_id: valve.front_lawn
";

/// A data folder with these files in it, for its owner only.
fn home_with(files: &[(&str, &str)]) -> Result<Scratch, TestError> {
    let folder = Scratch::new()?;
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o700))?;
    for (name, text) in files {
        let path = folder.path().join(name);
        fs::write(&path, text)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(folder)
}

fn has_no_password(said: &str) {
    for secret in [PASSWORD, HASH] {
        assert!(!said.contains(secret), "{said}");
    }
}

/// No file that the home has written has the password in it.
fn no_file_has_it(folder: &Path) -> TestResult {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_file() && !path.ends_with("secrets.yaml") {
            has_no_password(&String::from_utf8_lossy(&fs::read(&path)?));
        }
    }
    Ok(())
}

async fn until(what: &str, is_so: impl Fn() -> bool + Send + Sync) -> TestResult {
    let wait = async {
        while !is_so() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(WAIT, wait)
        .await
        .map_err(|_| format!("{what}: not in time").into())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rule_waters_the_lawn_and_the_rain_ends_it() -> TestResult {
    let garden = Controller::new()?;
    let settings = format!(
        "\
opensprinkler:
  host: 127.0.0.1
  port: {}
  password: !secret garden
  stations:
    - station: 1
      name: Front lawn
",
        garden.port
    );
    let secrets = format!("garden: {PASSWORD}\n");
    let folder = home_with(&[
        ("configuration.yaml", &settings),
        ("secrets.yaml", &secrets),
        ("automations.yaml", RULES),
    ])?;
    let folder = folder.path();
    let place = folder.to_string_lossy();
    let (said, is_right) = cave_home(&["check-config", "--data-dir", &place])?;
    assert!(is_right, "{said}");
    assert_eq!(said.lines().count(), 1, "{said}");
    has_no_password(&said);

    let home = Program::run(folder).await?;
    until("the first look", || !garden.asked("/jc").is_empty()).await?;
    // It was wet until now.
    until("a look at the soil", || garden.asked("/jc").len() > 1).await?;
    garden.is("sn2", false);
    until("the water", || !garden.asked("/cm").is_empty()).await?;
    garden.is("sn1", true);
    until("the end of the water", || garden.asked("/cm").len() == 2).await?;
    assert_eq!(
        garden.asked("/cm"),
        ["/cm?sid=0&en=1&t=900", "/cm?sid=0&en=0"]
    );

    let printed = home.stop().await?;
    assert_eq!(garden.asked("/cm").len(), 2);
    for line in &printed {
        has_no_password(line);
    }
    let is_there = |text: &str| printed.iter().any(|line| line.contains(text));
    let connects = format!(
        "your home connects to your OpenSprinkler at 127.0.0.1:{}",
        garden.port
    );
    assert!(is_there(&connects), "{printed:#?}");
    assert!(is_there("your home follows 2 rules"), "{printed:#?}");
    // Nothing went wrong, and the rules name nothing that is not there.
    for wrong in [
        "your garden at",
        "OpenSprinkler did not end",
        "without",
        "not in your home",
    ] {
        assert!(!is_there(wrong), "{wrong}: {printed:#?}");
    }
    no_file_has_it(folder)?;

    let (known, _) = cave_home(&["devices", "--data-dir", &place])?;
    for id in [
        "valve.front_lawn",
        "valve.beds",
        "number.front_lawn_duration",
        "number.garden_rain_delay",
        "switch.program_morning",
    ] {
        assert!(known.contains(id), "{id}: {known}");
    }
    Ok(())
}

/// A wrong password is a sentence for the household, and the home goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_password_is_said_without_it() -> TestResult {
    let garden = Controller::new()?;
    let settings = format!(
        "opensprinkler:\n  host: 127.0.0.1\n  port: {}\n  password: not this one\n",
        garden.port
    );
    let folder = home_with(&[("configuration.yaml", &settings)])?;
    let mut home = Program::run(folder.path()).await?;
    let line = home.wait_for("your garden at").await?;
    assert!(line.contains("its password is another one"), "{line}");
    let printed = home.stop().await?;
    assert!(
        !printed.iter().any(|line| line.contains("not this one")),
        "{printed:#?}"
    );
    Ok(())
}

/// What is wrong is said with its line, and never with the password.
#[test]
fn a_mistake_is_one_sentence_with_its_line() -> TestResult {
    for (section, line, expected) in [
        ("  port: 80", 2, "your OpenSprinkler needs `host`"),
        (
            "  host: a b",
            2,
            "`host` needs the address of your OpenSprinkler, such as `192.0.2.30`, not `a b`",
        ),
        (
            "  host: 192.0.2.30\n  port: 0",
            3,
            "`port` needs a whole number from 1 to 65535",
        ),
        (
            "  host: 192.0.2.30\n  passwort: rain in may",
            3,
            "did you mean `password`?",
        ),
        (
            "  host: 192.0.2.30\n  password: [rain in may]",
            3,
            "`password` needs a text",
        ),
        (
            "  host: 192.0.2.30\n  password:",
            3,
            "there is nothing behind `password`; it needs a text",
        ),
        (
            "  host: 192.0.2.30\n  volume_unit: buckets",
            3,
            "`volume_unit` cannot be `buckets`; it can be `L` or `gal`",
        ),
        (
            "  host: 192.0.2.30\n  stations:\n    - station: 0\n      name: A",
            4,
            "`station` needs a whole number from 1 to 256",
        ),
        (
            "  host: 192.0.2.30\n  stations:\n    - station: 2",
            4,
            "needs `name`",
        ),
        (
            "  host: 192.0.2.30\n  stations:\n    - {station: 2, name: A}\n    - {station: 2, name: B}",
            5,
            "station 2 has a name already",
        ),
        (
            "  - host: 192.0.2.30\n  - host: 192.0.2.30",
            3,
            "this OpenSprinkler stands here twice",
        ),
    ] {
        let folder = home_with(&[(
            "configuration.yaml",
            &format!("opensprinkler:\n{section}\n"),
        )])?;
        let place = folder.path().to_string_lossy();
        let (said, is_right) = cave_home(&["check-config", "--data-dir", &place])?;
        assert!(!is_right, "{section}: {said}");
        let first = said.lines().next().unwrap_or_default();
        let start = format!("configuration.yaml, line {line}: ");
        assert!(first.starts_with(&start), "{section}: {said}");
        assert!(first.contains(expected), "{section}: {said}");
        assert_eq!(said.matches("line ").count(), 1, "{section}: {said}");
        has_no_password(&said);
    }
    Ok(())
}
