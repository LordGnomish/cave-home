// SPDX-License-Identifier: Apache-2.0
//! The settings of the household, in the file of the package.

use cave_home_binary::config::{ConfigLayer, Layer};
use cave_home_binary::options::{Trouble, in_text};
use std::path::Path;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The file as the package brings it.
fn packed() -> std::io::Result<String> {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::read_to_string(repository.join("packaging/deb/settings"))
}

/// The file with `line` in the place of its last one.
fn with(line: &str) -> Result<Result<ConfigLayer, Trouble>, std::io::Error> {
    Ok(in_text(&packed()?.replace("CAVE_HOME_OPTIONS=\"\"", line)))
}

#[test]
fn the_file_of_the_package_changes_nothing() -> TestResult {
    for text in [&*packed()?, "", "# nothing\n", "SOMETHING_ELSE=1\n"] {
        assert_eq!(
            in_text(text),
            Ok(ConfigLayer::empty(Layer::Flags)),
            "{text}"
        );
    }
    Ok(())
}

/// As systemd reads it (systemd.exec(5), `EnvironmentFile=`), and as it puts it
/// into the command.
#[test]
fn the_options_are_those_the_service_gets() -> TestResult {
    for line in [
        "CAVE_HOME_OPTIONS=\"--portal-port 8124 --name home-2\"",
        "CAVE_HOME_OPTIONS='--portal-port 8124  --name home-2'",
        "CAVE_HOME_OPTIONS=--portal-port 8124 --name home-2  ",
        "  CAVE_HOME_OPTIONS = \"--portal-port 8124 --name home-2\"",
        // The last one counts.
        "CAVE_HOME_OPTIONS=\"--portal-port 1\"\nCAVE_HOME_OPTIONS=\"--portal-port 8124 --name home-2\"",
    ] {
        let settings = with(line)?.map_err(|trouble| format!("{line}: {trouble}"))?;
        assert_eq!(settings.portal_port, Some(8124), "{line}");
        assert_eq!(settings.node_name.as_deref(), Some("home-2"), "{line}");
    }
    Ok(())
}

#[test]
fn a_slip_is_named() -> TestResult {
    for (line, named) in [
        ("CAVE_HOME_OPTIONS=\"--portal-prot 8124\"", "--portal-prot"),
        ("CAVE_HOME_OPTIONS=\"--portal-port lamp\"", "lamp"),
        ("CAVE_HOME_OPTIONS=\"--portal-port\"", "--portal-port"),
        // No end, and more than the two quotes.
        (
            "CAVE_HOME_OPTIONS=\"--portal-port 8124",
            "CAVE_HOME_OPTIONS",
        ),
        ("CAVE_HOME_OPTIONS=\"--name \"a\"\"", "CAVE_HOME_OPTIONS"),
        // These start nothing, or something else.
        ("CAVE_HOME_OPTIONS=\"--plan\"", "--plan"),
        ("CAVE_HOME_OPTIONS=\"--help\"", "--help"),
    ] {
        let Err(trouble) = with(line)? else {
            return Err(format!("nobody has noticed {line}").into());
        };
        assert!(trouble.to_string().contains(named), "{trouble}");
    }
    Ok(())
}
