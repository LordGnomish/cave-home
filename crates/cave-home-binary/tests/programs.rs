// SPDX-License-Identifier: Apache-2.0
//! Which programs there are, and that nothing sends a person to another one.

mod scratch;

use cave_home_binary::config::ConfigLayer;
use scratch::Scratch;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The folder of the repository.
fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The names of the programs of the crates in `crates`: the `[[bin]]` sections, the
/// files in the folders `src/bin`, and a `src/main.rs` that no section has.
fn programs(crates: &Path) -> std::io::Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for folder in std::fs::read_dir(crates)? {
        let folder = folder?.path();
        let Ok(manifest) = std::fs::read_to_string(folder.join("Cargo.toml")) else {
            continue;
        };
        for section in manifest.split("[[bin]]").skip(1) {
            let section = section.split("\n[").next().unwrap_or_default();
            let mut lines = section.lines().filter_map(|line| line.split_once('='));
            let name = lines.find(|(key, _)| key.trim() == "name");
            names.extend(name.map(|(_, name)| name.trim().trim_matches('"').to_owned()));
        }
        if folder.join("src/main.rs").is_file() && !manifest.contains("\"src/main.rs\"") {
            let mut lines = manifest.lines().filter_map(|line| line.split_once('='));
            let name = lines.find(|(key, _)| key.trim() == "name");
            names.extend(name.map(|(_, name)| name.trim().trim_matches('"').to_owned()));
        }
        for file in std::fs::read_dir(folder.join("src/bin"))
            .into_iter()
            .flatten()
        {
            let path = file?.path();
            names.extend(path.file_stem().and_then(OsStr::to_str).map(str::to_owned));
        }
    }
    Ok(names)
}

/// All files below `folder` that end in `.md`.
fn texts(folder: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            texts(&path, found)?;
        } else if path.extension() == Some(OsStr::new("md")) {
            found.push(path);
        }
    }
    Ok(())
}

/// A household has `cave-home` and nothing else. The other two are for whoever
/// works on it: one compares it with the projects it follows, one is the plugin
/// that a container runtime calls.
#[test]
fn a_household_has_one_program() -> TestResult {
    let expected = ["cave-home", "cave-home-tracker", "flannel"];
    let programs = programs(&repository().join("crates"))?;
    assert_eq!(programs, expected.map(str::to_owned).into());
    Ok(())
}

/// Cargo names a `src/main.rs` that no `[[bin]]` section has after its package.
#[test]
fn a_program_without_a_section_is_one_too() -> TestResult {
    let folder = Scratch::new()?;
    for (package, sections) in [
        ("plain", ""),
        (
            "beside",
            "[[bin]]\nname = \"other\"\npath = \"src/other.rs\"\n",
        ),
        (
            "named",
            "[[bin]]\nname = \"called\"\npath = \"src/main.rs\"\n",
        ),
    ] {
        let source = folder.path().join(package).join("src");
        std::fs::create_dir_all(&source)?;
        std::fs::write(source.join("main.rs"), "fn main() {}\n")?;
        let manifest = format!("[package]\nname = \"{package}\"\n\n{sections}");
        std::fs::write(source.with_file_name("Cargo.toml"), manifest)?;
    }
    let expected = ["beside", "called", "other", "plain"];
    assert_eq!(programs(folder.path())?, expected.map(str::to_owned).into());
    Ok(())
}

/// Whatever a text has somebody start with `cargo run --bin` can be started.
#[test]
fn the_texts_start_programs_that_are_there() -> TestResult {
    let programs = programs(&repository().join("crates"))?;
    let mut found = vec![repository().join("README.md")];
    for folder in ["docs", "crates", "packaging"] {
        texts(&repository().join(folder), &mut found)?;
    }
    let mut started = 0;
    for path in found {
        let text = std::fs::read_to_string(&path)?;
        for rest in text.split("--bin ").skip(1) {
            let name = rest
                .split(|c: char| !c.is_alphanumeric() && c != '-')
                .next();
            let name = name.unwrap_or_default();
            assert!(programs.contains(name), "{}: `{name}`", path.display());
            started += 1;
        }
    }
    assert!(started > 0, "no text starts a program");
    Ok(())
}

/// The README has a person ask the home's own port with `kubectl`, at the address
/// where the port is when nobody says anything else.
#[test]
fn the_readme_asks_the_own_port_where_it_is() -> TestResult {
    let defaults = ConfigLayer::defaults();
    let address = defaults.bind_addr.ok_or("no address")?;
    let port = defaults.bind_port.ok_or("no port")?;
    let readme = std::fs::read_to_string(repository().join("README.md"))?;
    let command = format!("`kubectl --server=http://{address}:{port} get nodes`");
    assert!(readme.contains(&command), "no {command}");
    Ok(())
}
