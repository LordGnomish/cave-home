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
        let said = cave_home_binary::configuration::check(folder.path());
        let said = said.unwrap_or_else(|problem| problem.to_string());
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
