// SPDX-License-Identifier: Apache-2.0
//! The settings of the household, in the file of the package.

mod scratch;

use cave_home_binary::config::{Config, ConfigLayer, Layer};
use cave_home_binary::options::{Trouble, in_text, read, refused_port, words_in};
use scratch::Scratch;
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

/// What systemd 252 and 257 make of such lines: a service printed the words it
/// was given.
#[test]
fn the_options_are_those_the_service_gets() -> TestResult {
    for (line, words) in [
        (r#"CAVE_HOME_OPTIONS="--name home-2""#, "--name|home-2"),
        ("CAVE_HOME_OPTIONS='--name  home-2'", "--name|home-2"),
        ("CAVE_HOME_OPTIONS=--name home-2  ", "--name|home-2"),
        (r#" CAVE_HOME_OPTIONS = "--name home-2""#, "--name|home-2"),
        (r#"CAVE_HOME_OPTIONS="--name 'home-2'""#, "--name|home-2"),
        (r#"CAVE_HOME_OPTIONS='--name "home 2"'"#, "--name|home 2"),
        (r#"CAVE_HOME_OPTIONS="--name \"home 2\"""#, "--name|home 2"),
        (r#"CAVE_HOME_OPTIONS="--name "a"""#, "--name|a"),
        (r#"CAVE_HOME_OPTIONS="--name" a"#, "--namea"),
        (r#"CAVE_HOME_OPTIONS="--name a"#, "--name|a"),
        ("CAVE_HOME_OPTIONS='--name a", "--name|a"),
        (r#"CAVE_HOME_OPTIONS="--name 'a""#, "--name|a"),
        (r#"CAVE_HOME_OPTIONS="--name a'b""#, "--name|ab"),
        (r#"CAVE_HOME_OPTIONS="--name a" # why"#, "--name|a#|why"),
        ("CAVE_HOME_OPTIONS=--name a # why", "--name|a|#|why"),
        ("CAVE_HOME_OPTIONS=--a\nCAVE_HOME_OPTIONS=--b", "--b"),
        (r#"CAVE_HOME_OPTIONS="--a" "--b""#, "--a--b"),
        ("export CAVE_HOME_OPTIONS=--a", ""),
        ("CAVE_HOME_OPTIONS=\"--name a;b\"", "--name|a;b"),
        ("; CAVE_HOME_OPTIONS=--a", ""),
        // A space from a web page is no space for systemd.
        ("CAVE_HOME_OPTIONS=\"--name\u{a0}home\"", "--name\u{a0}home"),
        ("CAVE_HOME_OPTIONS=--name home\u{a0}", "--name|home\u{a0}"),
        // The end of a line in a file of long ago.
        ("CAVE_HOME_OPTIONS=\"--name a\rb\"", "--name|a|b"),
        ("CAVE_HOME_OPTIONS=--name a\r--plan", "--name|a"),
        ("CAVE_HOME_OPTIONS=\"--name a\"\r--x", "--name|a"),
        ("# c\rCAVE_HOME_OPTIONS=--name cr", "--name|cr"),
        (r"CAVE_HOME_OPTIONS=--name a\ b", "--name|a|b"),
    ] {
        let text = packed()?.replace("CAVE_HOME_OPTIONS=\"\"", line);
        assert_eq!(words_in(&text).join("|"), words, "{line}");
    }
    let settings = with("CAVE_HOME_OPTIONS=\"--portal-port 8124 --name 'home-2'\"")??;
    assert_eq!(settings.portal_port, Some(8124));
    assert_eq!(settings.node_name.as_deref(), Some("home-2"));
    Ok(())
}

/// A service has no right to these ports.
#[test]
fn a_port_that_is_not_for_a_home_is_named() -> TestResult {
    let config = |options: &str| -> Result<Config, Box<dyn std::error::Error>> {
        let flags = with(&format!("CAVE_HOME_OPTIONS=\"{options}\""))??;
        Ok(Config::from_layers(&[ConfigLayer::defaults(), flags])?)
    };
    for option in ["--port", "--device-port", "--portal-port"] {
        let said = refused_port(&config(&format!("{option} 80"))?, 1024).ok_or("no word")?;
        assert!(said.contains(&format!("`{option}`")), "{said}");
        assert!(said.contains("port 80 "), "{said}");
        assert!(said.contains("from 1024 to 65535"), "{said}");
        assert_eq!(
            refused_port(&config(&format!("{option} 1024"))?, 1024),
            None
        );
        // Some computers give them to everybody.
        assert_eq!(refused_port(&config(&format!("{option} 80"))?, 0), None);
    }
    Ok(())
}

#[test]
fn a_slip_is_named() -> TestResult {
    for (line, named) in [
        ("CAVE_HOME_OPTIONS=\"--portal-prot 8124\"", "--portal-prot"),
        ("CAVE_HOME_OPTIONS=\"--portal-port lamp\"", "lamp"),
        ("CAVE_HOME_OPTIONS=\"--portal-port\"", "--portal-port"),
        (
            "CAVE_HOME_OPTIONS=\"--portal-port\u{a0}8124\"",
            "--portal-port",
        ),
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

/// A remark ends with its line, whatever is at the end of it (systemd.exec(5),
/// `EnvironmentFile=`).
#[test]
fn a_remark_does_not_go_on_in_the_next_line() -> TestResult {
    let settings = with("# C:\\\nCAVE_HOME_OPTIONS=\"--portal-port 8124\"")??;
    assert_eq!(settings.portal_port, Some(8124));
    Ok(())
}

/// A remark from an old editor, and nothing wrong with the options.
#[test]
fn a_letter_that_cannot_be_read_does_not_hide_the_options() -> TestResult {
    let folder = Scratch::new()?;
    let path = folder.path().join("options");
    std::fs::write(
        &path,
        b"# caf\xe9\nCAVE_HOME_OPTIONS=\"--portal-port 8124\"\n",
    )?;
    let settings = read(&path)?.ok_or("there is a file")?;
    assert_eq!(settings.portal_port, Some(8124));
    assert_eq!(read(&folder.path().join("none"))?, None);
    Ok(())
}
