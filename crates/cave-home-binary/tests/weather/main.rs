// SPDX-License-Identifier: Apache-2.0
//! `cave-home run` with a weather station, as a household sets it up: a section in
//! `configuration.yaml`, a rule, and the path from the file that the home writes. The
//! station is this test. No real one has been connected yet.

#[path = "../address/mod.rs"]
mod address;
#[path = "../garden/program.rs"]
mod program;
#[path = "../scratch/mod.rs"]
mod scratch;

use program::{Program, cave_home};
use scratch::Scratch;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step.
const WAIT: Duration = Duration::from_secs(60);

const RULE: &str = "\
- alias: Tell when it blows
  triggers:
    - trigger: numeric_state
      entity_id: sensor.garden_wind_gust
      above: 35
  actions:
    - action: input_boolean.turn_on
      target:
        entity_id: input_boolean.windy
";

const STATION: &str = "PASSKEY=0000000000000000000000005E005301&stationtype=GW2000A_V3.1.2\
                       &model=GW2000A&dateutc=2026-12-24+09:00:00&tempf=41.0&humidity=80";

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

/// Where the page is, from the line that says it.
fn page(line: &str) -> Result<SocketAddr, TestError> {
    let (_, rest) = line.split_once("http://").ok_or("no address")?;
    let end = rest.find(|letter: char| !(letter.is_ascii_digit() || ":.".contains(letter)));
    let address = rest.get(..end.unwrap_or(rest.len())).unwrap_or_default();
    Ok(address.trim_end_matches('.').parse()?)
}

/// The status that somebody gets who asks for `path`.
fn ask(address: SocketAddr, path: &str) -> Result<u16, TestError> {
    let mut stream = TcpStream::connect_timeout(&address, WAIT)?;
    stream.set_read_timeout(Some(WAIT))?;
    let question = format!("{path}?ID=1&tempf=41.0");
    write!(
        stream,
        "GET {question} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    )?;
    status(stream)
}

/// The status that `body` gets at `path`.
fn send(address: SocketAddr, path: &str, body: &str) -> Result<u16, TestError> {
    let mut stream = TcpStream::connect_timeout(&address, WAIT)?;
    stream.set_read_timeout(Some(WAIT))?;
    let length = body.len();
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {length}\r\n\r\n{body}"
    )?;
    status(stream)
}

fn status(mut stream: TcpStream) -> Result<u16, TestError> {
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    let status = answer.split(' ').nth(1).ok_or("no status")?;
    Ok(status.parse()?)
}

/// What a person types into the station.
fn path_in(folder: &Path) -> Result<String, TestError> {
    let file = folder.join("weather-station.txt");
    assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o777, 0o600);
    let text = fs::read_to_string(file)?;
    let path = text.lines().find_map(|line| line.strip_prefix("Path: "));
    Ok(path.ok_or("no path")?.to_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_sends_the_weather_and_a_rule_hears_it() -> TestResult {
    let folder = home_with(&[
        (
            "configuration.yaml",
            "ecowitt:\n  name: Garden\ninput_boolean:\n  windy:\n    name: Windy\n",
        ),
        ("automations.yaml", RULE),
    ])?;
    let folder = folder.path();
    let place = folder.to_string_lossy();
    let (said, is_right) = cave_home(&["check-config", "--data-dir", &place])?;
    assert!(is_right, "{said}");
    // Whoever only looks at the settings makes no address.
    assert!(!folder.join("weather-station.txt").exists());

    let mut home = Program::run(folder).await?;
    let address = page(&home.wait_for("the page of your home is at").await?)?;
    let path = path_in(folder)?;
    assert_eq!(path.len(), "/api/webhook/".len() + 32);
    assert_eq!(
        send(address, &path, &format!("{STATION}&windgustmph=5.0"))?,
        200
    );
    home.wait_for("something for the first time").await?;
    assert_eq!(
        send(address, &path, &format!("{STATION}&windgustmph=30.0"))?,
        200
    );
    // Another protocol asks, and does not send.
    assert_eq!(ask(address, &path)?, 404);
    home.wait_for("choose the protocol `Ecowitt`").await?;
    // Another protocol, and another address.
    assert_eq!(send(address, &path, "tempf=41.0")?, 400);
    home.wait_for("choose the protocol `Ecowitt`").await?;
    let other = format!("/api/webhook/{}", "0".repeat(32));
    assert_eq!(send(address, &other, STATION)?, 404);
    let printed = home.stop().await?;

    // Nobody reads the address or the key of the station in the log.
    let word = path.rsplit('/').next().unwrap_or_default();
    for line in &printed {
        assert!(!line.contains(word) && !line.contains("5E005301"), "{line}");
    }
    let (known, _) = cave_home(&["devices", "--data-dir", &place])?;
    for id in [
        "sensor.garden_wind_gust",
        "sensor.garden_outdoor_temperature",
    ] {
        assert!(known.contains(id), "{id}: {known}");
    }
    // The helper keeps how it was: the rule has switched it on.
    let kept = fs::read_dir(folder)?.filter_map(Result::ok);
    let kept = kept.filter_map(|file| fs::read_to_string(file.path()).ok());
    let kept: Vec<String> = kept.filter(|text| text.contains("windy")).collect();
    assert!(kept.iter().any(|text| text.contains("\"on\"")), "{kept:#?}");

    // The address is the same after a restart.
    let mut home = Program::run(folder).await?;
    let address = page(&home.wait_for("the page of your home is at").await?)?;
    assert_eq!(path_in(folder)?, path);
    assert_eq!(send(address, &path, STATION)?, 200);
    home.stop().await?;
    Ok(())
}

/// Without the section nobody listens, whatever file is still there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_without_a_station_has_no_such_address() -> TestResult {
    let word = "0123456789abcdef0123456789abcdef";
    let file = format!("Path: /api/webhook/{word}\n");
    let folder = home_with(&[("weather-station.txt", &file)])?;
    let mut home = Program::run(folder.path()).await?;
    let address = page(&home.wait_for("the page of your home is at").await?)?;
    assert_eq!(
        send(address, &format!("/api/webhook/{word}"), STATION)?,
        404
    );
    home.stop().await?;
    Ok(())
}

/// A file that somebody has changed is said, and stays as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_address_that_can_be_guessed_is_not_opened() -> TestResult {
    for (text, expected) in [
        (
            "Path: /api/webhook/garden\n",
            "needs 32 or more small letters and digits",
        ),
        ("nothing\n", "there is no `Path:` with an address"),
    ] {
        let folder = home_with(&[
            ("configuration.yaml", "ecowitt:\n"),
            ("weather-station.txt", text),
        ])?;
        let mut home = Program::run(folder.path()).await?;
        let line = home.wait_for(expected).await?;
        assert!(line.contains("weather-station.txt"), "{line}");
        let address = page(&home.wait_for("the page of your home is at").await?)?;
        assert_eq!(send(address, "/api/webhook/garden", STATION)?, 404);
        home.stop().await?;
        assert_eq!(
            fs::read_to_string(folder.path().join("weather-station.txt"))?,
            text
        );
    }
    Ok(())
}
