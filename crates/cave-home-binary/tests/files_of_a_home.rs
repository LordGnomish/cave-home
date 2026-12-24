// SPDX-License-Identifier: Apache-2.0
//! Every file that a home keeps comes back from a copy.
//!
//! The names stand here once more, and the test looks for them in the sources of
//! all crates. A new one that nobody has thought about here makes it red: then
//! somebody has to say whether it is in a copy (ADR-041, ADR-044).

mod scratch;

use scratch::Scratch;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// What is in the data folder and comes back.
const COMES_BACK: [&str; 46] = [
    "automations.last-good.yaml",
    "automations.yaml",
    "backup.json",
    "calendars-kept/1f2e.ics",
    "calendars-kept/1f2e.json",
    "certificates/authority.crt",
    "certificates/authority.key",
    "certificates/home.crt",
    "certificates/home.key",
    "configuration.last-good.yaml",
    "configuration.yaml",
    "device-sign-in.txt",
    "energy.json",
    "esphome-devices.json",
    "found-devices.json",
    "free-at-home.json",
    "heat-pump-calls.json",
    "heat-pump-extra-heat.json",
    "heat-pump-sign-in.json",
    "helpers.json",
    "history/log-1",
    "hue-bridge-02005eaa0002.forgotten",
    "hue-bridge-02005eaa0002.json",
    "hue-bridge-02005eaa0002.known",
    "hue-bridge.json",
    "ignored-devices.json",
    "matter-home.json",
    "names-and-rooms.changed-by-hand.json",
    "names-and-rooms.damaged.json",
    "names-and-rooms.json",
    "notifications-accounts.json",
    "notifications-messages.jsonl",
    "notifications-secrets.yaml",
    "notifications-sign-in.txt",
    "notifications.yaml",
    "opensprinkler.json",
    "portal-sessions.json",
    "portal-sign-in.txt",
    "secrets.yaml",
    "solar-forecast.json",
    "somfy.json",
    "unifi.json",
    "weather-kept.json",
    "what-devices-can-do.json",
    "zigbee-devices.json",
    "zigbee-network.json",
];

/// What the sources name as well, and why it is not such a file.
const DOES_NOT: [(&str, &str); 9] = [
    ("about.json", "the beginning of a copy"),
    ("contents.json", "the end of a copy"),
    ("ready.json", "next to the home, while it is restored"),
    ("ready.unfinished", "the same, written in part"),
    (
        "start-options.txt",
        "only in a copy: /etc/default/cave-home, for which `start_options` has tests",
    ),
    ("about-these-copies.txt", "in the folder with the copies"),
    ("backup-status.json", "about the copies of this disk"),
    ("orders.sock", "a door to the home that runs, and no file"),
    (".hue-bridge.json.unfinished", "written in part"),
];

/// How the names of files end that a home keeps.
const ENDINGS: [&str; 15] = [
    "json",
    "jsonl",
    "txt",
    "yaml",
    "yml",
    "ics",
    "crt",
    "key",
    "pem",
    "db",
    "sock",
    "log",
    "bin",
    "dat",
    "unfinished",
];

/// The names of files that are constants in the sources, and where.
fn names_in_the_sources() -> TestResult<BTreeMap<String, PathBuf>> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut open = Vec::new();
    for entry in fs::read_dir(crates)? {
        open.push(entry?.path().join("src"));
    }
    let mut found = BTreeMap::new();
    while let Some(path) = open.pop() {
        if path.is_dir() {
            for entry in fs::read_dir(&path)? {
                open.push(entry?.path());
            }
        } else if path.extension().is_some_and(|ending| ending == "rs") {
            for line in fs::read_to_string(&path)?.lines() {
                if let Some(name) = name_in(line) {
                    found.insert(name.to_owned(), path.clone());
                }
            }
        }
    }
    Ok(found)
}

/// The name of a file in a line such as `pub const FILE_NAME: &str = "helpers.json";`.
fn name_in(line: &str) -> Option<&str> {
    let (is, value) = line.split_once("str = \"")?;
    if is.trim_start().starts_with("//") {
        return None;
    }
    let name = value.split('"').next()?;
    let is_a_file = Path::new(name)
        .extension()
        .is_some_and(|ending| ENDINGS.iter().any(|known| ending == *known));
    (is.contains("const ") && is_a_file && !name.contains(['/', ' '])).then_some(name)
}

#[test]
fn every_file_that_the_sources_name_is_known_here() -> TestResult {
    let known: BTreeSet<&str> = COMES_BACK
        .iter()
        .filter_map(|path| path.rsplit('/').next())
        .chain(DOES_NOT.map(|(name, _)| name))
        .collect();
    let named = names_in_the_sources()?;
    // The search itself works.
    for name in ["names-and-rooms.json", "backup.json", "authority.key"] {
        assert!(named.contains_key(name), "{name}: {named:?}");
    }
    let mut new = named;
    new.retain(|name, _| !known.contains(name.as_str()));
    assert!(
        new.is_empty(),
        "in a copy or not? say it in this test: {new:?}"
    );
    Ok(())
}

fn say(words: &[&str], home: &Path, typed: &str) -> TestResult<Output> {
    let mut program = Command::new(env!("CARGO_BIN_EXE_cave-home"))
        .args(words)
        .arg("--data-dir")
        .arg(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut input) = program.stdin.take() {
        // A command that asks nothing may have ended by now.
        let _ = input.write_all(typed.as_bytes());
    }
    let output = program.wait_with_output()?;
    if output.status.success() {
        Ok(output)
    } else {
        Err(format!("{words:?}: {output:?}").into())
    }
}

#[test]
fn every_file_of_a_home_comes_back() -> TestResult {
    let scratch = Scratch::new()?;
    let at = |name: &str| scratch.path().join(name);
    let (home, stick, new) = (at("home"), at("stick"), at("new"));
    fs::create_dir(&stick)?;
    fs::create_dir(&home)?;
    let choice = "backup.json";
    for path in COMES_BACK.iter().filter(|path| **path != choice) {
        let file = home.join(path);
        fs::create_dir_all(file.parent().ok_or("no folder")?)?;
        fs::write(&file, format!("what is in {path}"))?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
    }
    let to_the_stick = ["backup", &*stick.to_string_lossy(), "--print-key"];
    let said = String::from_utf8(say(&to_the_stick, &home, "")?.stdout)?;
    let key = said.lines().find(|line| line.contains("AGE-SECRET-KEY-1"));
    let key = key.ok_or("no key")?.trim();
    let mut copy = None;
    for entry in fs::read_dir(&stick)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ending| ending == "age") {
            copy = Some(path);
        }
    }
    let copy = copy.ok_or("no copy")?;
    say(
        &["restore", &copy.to_string_lossy()],
        &new,
        &format!("{key}\n"),
    )?;
    for path in COMES_BACK {
        let there = fs::read(new.join(path)).map_err(|error| format!("{path}: {error}"))?;
        assert_eq!(there, fs::read(home.join(path))?, "{path}");
        let mode = fs::metadata(new.join(path))?.permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{path}");
    }
    Ok(())
}
