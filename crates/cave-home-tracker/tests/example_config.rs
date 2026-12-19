// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors

//! The example config shipped in `examples/` must stay a valid `tracker.yaml`,
//! and it describes a made-up project: cave-home's tracker is not set up for
//! any other real project.

use std::path::PathBuf;

use cave_home_tracker::config::{TrackerConfig, UpstreamRef};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn example_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/example-project.tracker.yaml")
}

#[test]
fn the_shipped_example_is_a_valid_config() -> TestResult {
    let cfg = TrackerConfig::from_path(&example_path())?;

    assert_eq!(cfg.project, "example-project");
    assert_eq!(cfg.upstreams.len(), 2);
    assert_eq!(cfg.subsystems.len(), 3);
    Ok(())
}

#[test]
fn the_example_shows_a_ported_and_a_first_party_subsystem() -> TestResult {
    let cfg = TrackerConfig::from_path(&example_path())?;

    let ported = cfg
        .subsystems
        .iter()
        .find(|s| s.name == "runtime-core")
        .ok_or("a ported subsystem")?;
    assert_eq!(ported.upstreams.len(), 1);
    assert!(cfg.upstream(&ported.upstreams[0].name).is_some());

    let first_party = cfg
        .subsystems
        .iter()
        .find(|s| s.name == "cli")
        .ok_or("a first-party subsystem")?;
    assert_eq!(first_party.upstreams, Vec::<UpstreamRef>::new());
    Ok(())
}

#[test]
fn the_examples_directory_holds_this_one_example() -> TestResult {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }

    assert_eq!(names, ["example-project.tracker.yaml"]);
    Ok(())
}
