// SPDX-License-Identifier: Apache-2.0
//! The part "What works today" of the README is what the program does. Whoever
//! puts something into the program, or takes it out, changes both.

mod scratch;

use scratch::Scratch;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// The folder of the repository.
fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The rows of the table below the line `heading` in the README, without its two
/// first lines.
fn table(heading: &str) -> Result<Vec<String>, TestError> {
    let readme = std::fs::read_to_string(repository().join("README.md"))?;
    let (_, rest) = readme
        .split_once(&format!("\n{heading}\n"))
        .ok_or_else(|| format!("the README has no `{heading}`"))?;
    let lines = rest.lines().skip_while(|line| !line.starts_with('|'));
    let rows = lines.take_while(|line| line.starts_with('|')).skip(2);
    Ok(rows.map(str::to_owned).collect())
}

/// What stands between two backquotes in `text`.
fn code(text: &str) -> impl Iterator<Item = &str> {
    text.split('`').skip(1).step_by(2)
}

/// The crates of this workspace that `name` needs to be built, itself included.
fn parts_of(name: &str, found: &mut BTreeSet<String>) -> std::io::Result<()> {
    if !found.insert(name.to_owned()) {
        return Ok(());
    }
    let path = repository().join("crates").join(name).join("Cargo.toml");
    let manifest = std::fs::read_to_string(path)?;
    let (_, needs) = manifest
        .split_once("\n[dependencies]\n")
        .unwrap_or_default();
    let needs = needs.split("\n[").next().unwrap_or_default();
    for line in needs.lines().filter(|line| line.starts_with("cave-home-")) {
        let part = line.split([' ', '=']).next().unwrap_or_default();
        parts_of(part, found)?;
    }
    Ok(())
}

/// A home reads every section that the first table names.
#[test]
fn the_home_reads_what_the_table_names() -> TestResult {
    let folder = Scratch::new()?;
    let path = folder.path().join("configuration.yaml");
    // Whether the home reads a section called `name`.
    let is_read = |name: &str| -> Result<bool, TestError> {
        std::fs::write(&path, format!("{name}:\n"))?;
        // Whoever writes it has the folder for themselves.
        for path in [folder.path(), &path] {
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
            std::fs::set_permissions(path, mode)?;
        }
        let (Ok(said) | Err(said)) = cave_home_binary::configuration::check(folder.path());
        Ok(!said.contains("your home does nothing with"))
    };
    assert!(!is_read("something_else")?, "the home reads anything");

    let mut sections = 0;
    for row in table("### In the program")? {
        for name in code(&row).filter_map(|name| name.strip_suffix(':')) {
            assert!(is_read(name)?, "`{name}:` is not read: {row}");
            sections += 1;
        }
    }
    assert!(sections > 0, "the table names no section");
    Ok(())
}

/// Every crate that the program is built without is in the second table, and no
/// other one.
#[test]
fn the_second_table_has_what_the_program_is_built_without() -> TestResult {
    let mut parts = BTreeSet::new();
    parts_of("cave-home-binary", &mut parts)?;
    let mut others = BTreeSet::new();
    for folder in std::fs::read_dir(repository().join("crates"))? {
        let name = folder?.file_name();
        let name = name.to_str().ok_or("a name that is no text")?;
        if !parts.contains(name) {
            others.insert(name.to_owned());
        }
    }
    let rows = table("### Not in the program yet")?;
    let named: BTreeSet<_> = rows.iter().flat_map(|row| code(row)).collect();
    let named: BTreeSet<_> = named
        .into_iter()
        .filter(|name| name.starts_with("cave-home-"))
        .map(str::to_owned)
        .collect();
    let missing: Vec<_> = others.difference(&named).collect();
    let too_much: Vec<_> = named.difference(&others).collect();
    assert!(
        missing.is_empty() && too_much.is_empty(),
        "to be added to the table: {missing:?}, to be taken out of it: {too_much:?}"
    );
    Ok(())
}

/// A page of the repository, with every run of spaces and line ends as one space.
fn page(path: &str) -> Result<String, TestError> {
    let text = std::fs::read_to_string(repository().join(path))?;
    Ok(text.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The page that says what to write names nothing that the program is built
/// without, not even in passing.
#[test]
fn the_page_about_devices_has_nothing_that_is_not_in_the_program() -> TestResult {
    let devices = page("docs/devices/README.md")?;
    for row in table("### Not in the program yet")? {
        let what = row.split('|').nth(1).unwrap_or_default().trim();
        assert!(!what.is_empty(), "{row}");
        assert!(
            !devices.contains(what),
            "docs/devices/README.md speaks of `{what}`, and the README says that it is not in the \
             program: take it out of that page, or out of the second table"
        );
    }
    Ok(())
}

/// Somebody who starts with one of these pages hears of more than lamps with
/// Tasmota, and where to read on.
#[test]
fn who_sets_up_a_home_hears_what_can_be_in_it() -> TestResult {
    let install = page("docs/install.md")?;
    let readme = page("README.md")?;
    for expected in [
        "(../README.md#what-works-today)",
        "(devices/README.md)",
        "sudo cave-home found",
    ] {
        assert!(install.contains(expected), "docs/install.md: {expected}");
    }
    let (_, status) = readme.split_once("## Status").ok_or("no status")?;
    let (status, _) = status.split_once("## ").ok_or("no end of the status")?;
    assert!(status.contains("(docs/devices/README.md)"), "{status}");
    Ok(())
}

/// Two parts of the program show phones: a `UniFi` console, and devices that
/// introduce themselves.
#[test]
fn the_pages_say_who_sees_the_phones() -> TestResult {
    let readme = page("README.md")?;
    let (_, followed) = readme
        .split_once("so `followed` is")
        .ok_or("no `followed`")?;
    let (followed, _) = followed.split_once("`device_class`").ok_or("no end")?;
    let people = page("docs/devices/people.md")?;
    let (_, seen) = people
        .split_once("The devices themselves,")
        .ok_or("no devices")?;
    let (seen, _) = seen.split_once("## Rules").ok_or("no rules")?;
    for text in [followed, seen] {
        assert!(text.contains("unifi.md)"), "{text}");
        assert!(text.contains("mqtt.md)"), "{text}");
    }
    Ok(())
}

/// The page of the home shows the energy of the days that it remembers, and
/// nothing else of them yet.
#[test]
fn the_page_about_the_past_says_what_a_home_shows_of_it() -> TestResult {
    let history = page("docs/devices/history.md")?;
    let energy = page("docs/devices/energy.md")?;
    assert!(energy.contains("## On the page of your home"), "{energy}");
    assert!(history.contains("(energy.md#on-the-page-of-your-home)"));
    assert!(!history.contains("The page of your home does not show it yet"));
    Ok(())
}
