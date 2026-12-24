// SPDX-License-Identifier: Apache-2.0
//! What the README tells a person to write and to type.

mod scratch;

use cave_home_backup::FOR_DISKS;
use cave_home_binary::automations::{COPY_NAME, FILE_NAME, follow};
use cave_home_binary::cli::{Command as Typed, parse};
use cave_home_binary::config::{ConfigLayer, Layer};
use cave_home_binary::copies::HOW_IT_MAY;
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, Home, HomeConfig, NewEntity,
};
use scratch::Scratch;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// Upper bound for the time a lamp waits for its command.
const WAIT: Duration = Duration::from_secs(60);

/// A file of the repository.
fn file(path: &str) -> std::io::Result<String> {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::read_to_string(repository.join(path))
}

/// A lamp that notes what it is asked for.
struct Lamp(Sender<Command>);

impl Control for Lamp {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let noted = self.0.send(command);
        Box::pin(async move { noted.map_err(|_| ControlError::NotSupported) })
    }
}

/// Something of `domain` that is called `name`.
fn entity(domain: &str, name: &str) -> NewEntity {
    NewEntity {
        platform: "test".to_owned(),
        unique_id: name.to_owned(),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    }
}

/// The example of the settings, with the first rule next to it, has no mistake in
/// it and nothing that the home does not know.
#[test]
fn the_settings_of_the_readme_are_all_right() -> TestResult {
    let readme = file("README.md")?;
    let examples = readme.split("```yaml\n").skip(1);
    let mut examples = examples.filter_map(|rest| rest.split("```\n").next());
    let rules = examples.next().ok_or("no rule")?;
    let settings = examples.find(|one| one.starts_with("homeassistant:"));
    let folder = Scratch::new()?;
    std::fs::write(folder.path().join(FILE_NAME), rules)?;
    let path = folder.path().join("configuration.yaml");
    std::fs::write(&path, settings.ok_or("no settings")?)?;
    // Whoever writes them has the folder for themselves.
    for path in [folder.path(), &path, &folder.path().join(FILE_NAME)] {
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
        std::fs::set_permissions(path, mode)?;
    }
    let said = cave_home_binary::configuration::check(folder.path())?;
    let expected = format!(
        "{} is all right, with 1 rule. Your home reads it when it starts.",
        path.display()
    );
    assert_eq!(said, expected);
    Ok(())
}

/// What somebody has in this folder who has a certificate.
fn bring_a_certificate(folder: &Path) -> TestResult {
    let name = "home.example.org".to_owned();
    let made = rcgen::generate_simple_self_signed(vec![name])?;
    std::fs::create_dir(folder)?;
    std::fs::write(folder.join("fullchain.pem"), made.cert.pem())?;
    std::fs::write(folder.join("privkey.pem"), made.signing_key.serialize_pem())?;
    Ok(())
}

/// Every example of the pages about what can be in a home is a whole
/// `configuration.yaml` without a mistake. A block that begins with
/// `# secrets.yaml` is that file, for each example of its page. An example with locks
/// that were never tried with a real one says so, in a line more.
#[test]
fn the_examples_of_the_pages_are_all_right() -> TestResult {
    let pages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/devices");
    let mut examples = 0;
    for page in std::fs::read_dir(pages)? {
        let page = page?.path();
        let text = std::fs::read_to_string(&page)?;
        let blocks = text.split("```yaml\n").skip(1);
        let blocks = blocks.filter_map(|rest| rest.split("```\n").next());
        let is_secrets = |block: &&str| block.starts_with("# secrets.yaml\n");
        let (secrets, settings): (Vec<_>, Vec<_>) = blocks.partition(is_secrets);
        for example in settings {
            let folder = Scratch::new()?;
            let path = folder.path().join("configuration.yaml");
            std::fs::write(&path, example)?;
            let for_whom = path.with_file_name("secrets.yaml");
            std::fs::write(&for_whom, secrets.concat())?;
            if example.contains("ssl_certificate: tls/") {
                bring_a_certificate(&folder.path().join("tls"))?;
            }
            // Whoever writes them has the folder for themselves.
            for path in [folder.path(), &path, &for_whom] {
                let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
                std::fs::set_permissions(path, mode)?;
            }
            let said = cave_home_binary::configuration::check(folder.path())?;
            let expected = format!("{} is all right", path.display());
            let place = page.display();
            let is_new =
                |line: &&str| line.ends_with("yours at an open door before you rely on it");
            let (new, right): (Vec<_>, Vec<_>) = said.lines().partition(is_new);
            let has_such = ["  locks: true\n", "  doors:\n"].map(|one| example.contains(one));
            let count = usize::from(has_such.contains(&true));
            assert_eq!(new.len(), count, "{place}: {said}\n{example}");
            assert_eq!(right.len(), 1, "{place}: {said}\n{example}");
            assert!(
                right[0].starts_with(&expected),
                "{place}: {said}\n{example}"
            );
            examples += 1;
        }
    }
    assert!(examples > 0, "there is no example");
    Ok(())
}

/// A lamp that cannot be dimmed is a `switch`. The person puts the name of their
/// lamp into the rule and leaves the rest as it is.
#[test]
fn the_first_rule_of_the_readme_switches_a_lamp_of_either_kind() -> TestResult {
    let readme = file("README.md")?;
    let (_, rest) = readme.split_once("```yaml\n").ok_or("no example")?;
    let (example, about) = rest.split_once("```\n").ok_or("the example has no end")?;
    for kind in ["light", "switch"] {
        let rule = example.replace("light.porch", &format!("{kind}.porch"));
        the_rule_switches_a_lamp(&rule, kind)?;
    }

    // The README names the files as they are called.
    for name in [FILE_NAME, COPY_NAME, cave_home_hub::FILE_NAME] {
        assert!(readme.contains(&format!("`{name}`")), "{name}");
    }
    // What is not possible yet is in the list it links to.
    let list = "crates/cave-home-automation/parity.manifest.toml";
    assert!(about.contains(&format!("]({list})")), "no link");
    assert!(file(list)?.contains("automations.yaml"), "{list}");
    Ok(())
}

/// The `rule` toggles the lamp at the porch, which is a `kind` for the home, when
/// somebody presses the switch at the door.
fn the_rule_switches_a_lamp(rule: &str, kind: &str) -> TestResult {
    let folder = Scratch::new()?;
    let data_dir = folder.path().to_owned();
    std::fs::write(data_dir.join(FILE_NAME), rule)?;
    let home = Home::start(HomeConfig { data_dir })?;
    let (sender, asked) = channel();
    let lamp = home.add_entity(entity(kind, "Porch"), Some(Arc::new(Lamp(sender))))?;
    let switch = home.add_entity(entity("switch", "Door"), None)?;

    // Nothing to correct, nothing without an effect, nothing the home lacks.
    let mut said = Vec::new();
    follow(&home, folder.path(), |line| said.push(line.to_owned()));
    assert_eq!(said.len(), 1, "{said:#?}");
    assert!(said[0].contains("follows 1 rule from"), "{said:#?}");

    // The switch and the lamp come back after a power cut, both on. That is
    // nobody at the door.
    let report = |id: &str, state: &str| home.report(id, state, Attributes::new());
    report(&lamp, "on")?;
    report(&switch, "on")?;
    // Somebody is.
    report(&switch, "off")?;
    report(&switch, "on")?;
    assert_eq!(asked.recv_timeout(WAIT)?, Command::OFF, "{kind}");
    assert!(asked.try_recv().is_err());
    Ok(())
}

/// The lines of the blocks of `text`, those in a list among them, and what stands
/// between two backquotes in its sentences.
fn code_in(text: &str) -> Vec<&str> {
    let mut is_block = false;
    let mut code = Vec::new();
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            is_block = !is_block;
        } else if is_block {
            code.push(line.trim());
        } else {
            code.extend(line.split('`').skip(1).step_by(2));
        }
    }
    code
}

/// What a person types behind the name of the program: `cave-home …`, or
/// `cargo run --bin cave-home -- …`.
#[test]
fn the_commands_of_the_readme_are_commands_of_the_program() -> TestResult {
    let readme = file("README.md")?;
    let mut typed = Vec::new();
    for line in code_in(&readme) {
        let line = line.trim_start_matches("sudo ");
        let line = line.trim_start_matches("cargo run --bin ");
        let Some(arguments) = line.strip_prefix("cave-home ") else {
            continue;
        };
        let words: Vec<String> = arguments
            .split_whitespace()
            .filter(|word| *word != "--")
            .map(|word| word.trim_matches('"').to_owned())
            .collect();
        typed.push(parse(&words).map_err(|error| format!("`{line}`: {error}"))?);
    }
    let is_there = |command: fn(&Typed) -> bool| typed.iter().any(command);
    assert!(is_there(|typed| matches!(typed, Typed::Run { .. })));
    assert!(is_there(|typed| matches!(typed, Typed::Devices { .. })));
    assert!(is_there(|typed| matches!(
        typed,
        Typed::CheckAutomations { .. }
    )));
    Ok(())
}

/// What a person types on the page about the history, and that the page is there.
#[test]
fn the_page_about_the_history_has_commands_of_the_program() -> TestResult {
    let page = file("docs/devices/history.md")?;
    let mut typed = Vec::new();
    for line in code_in(&page) {
        let line = line.trim_start_matches("sudo ");
        if let Some(arguments) = line.strip_prefix("cave-home ") {
            let words: Vec<String> = arguments.split_whitespace().map(str::to_owned).collect();
            typed.push(parse(&words).map_err(|error| format!("`{line}`: {error}"))?);
        }
    }
    let is_there = |command: fn(&Typed) -> bool| typed.iter().any(command);
    assert!(is_there(|typed| matches!(
        typed,
        Typed::HistoryRemove { .. }
    )));
    assert!(is_there(|typed| matches!(
        typed,
        Typed::HistoryRename { .. }
    )));
    // What is kept for how long, unless somebody says something else.
    let keep = cave_home_history::store::Keep::default();
    for (days, words) in [
        (keep.detail_days, "10 days"),
        (keep.five_minutes_days, "60 days"),
        (keep.hours_days / 365, "10 years"),
    ] {
        assert!(words.starts_with(&days.to_string()), "{words}: {days}");
        assert!(page.contains(words), "{words}");
    }
    assert!(file("docs/devices/README.md")?.contains("](history.md)"));
    Ok(())
}

/// What a person types on the page about copies, and the part of it to which the
/// command leads when the home itself cannot write where the copies go.
#[test]
fn the_page_about_copies_has_commands_of_the_program() -> TestResult {
    let page = file("docs/backup.md")?.replace("<the copy>", "/media/stick/copy.age");
    let mut typed = Vec::new();
    for line in code_in(&page) {
        let line = line.trim_start_matches("sudo ");
        if let Some(arguments) = line.strip_prefix("cave-home ") {
            let words: Vec<String> = arguments.split_whitespace().map(str::to_owned).collect();
            typed.push(parse(&words).map_err(|error| format!("`{line}`: {error}"))?);
        }
    }
    let is_there = |command: fn(&Typed) -> bool| typed.iter().any(command);
    assert!(is_there(|typed| matches!(
        typed,
        Typed::Backup { dest: Some(_), .. }
    )));
    assert!(is_there(|typed| matches!(
        typed,
        Typed::BackupStatus { .. }
    )));
    assert!(is_there(|typed| matches!(typed, Typed::Restore { .. })));

    let (address, part) = HOW_IT_MAY.split_once('#').ok_or("no part of a page")?;
    assert!(address.ends_with("/blob/main/docs/backup.md"), "{address}");
    let mut parts = page.lines().filter_map(|line| line.strip_prefix("## "));
    let is_it = |heading: &str| heading.to_lowercase().replace(' ', "-") == part;
    assert!(parts.any(is_it), "there is no {part}");
    Ok(())
}

/// Sticks and the drives of other computers are where the copies go, and the system
/// lets the home write there and to no other folder.
#[test]
fn the_service_may_write_where_sticks_and_drives_are() -> TestResult {
    let unit = file("packaging/deb/cave-home.service")?;
    let lines = unit.lines();
    let folders = lines.filter_map(|line| line.strip_prefix("ReadWritePaths="));
    let folders: Vec<&str> = folders.flat_map(str::split_whitespace).collect();
    // `-`: a computer without one of them starts its home all the same.
    assert_eq!(folders, FOR_DISKS.map(|folder| format!("-{folder}")));
    Ok(())
}

/// The unit for systemd, the steps in the README and the program have to agree
/// on where the program and the data of the home are.
#[test]
fn the_service_is_the_program_with_its_default_settings() -> TestResult {
    let unit = file("packaging/deb/cave-home.service")?;
    let value = |key: &str| {
        let mut values = unit.lines().filter_map(|line| line.strip_prefix(key));
        let value = values.next().ok_or_else(|| format!("no {key}"));
        assert_eq!(values.next(), None, "{key} is there twice");
        value
    };
    // The settings of the household come last, and at first there are none.
    let command = value("ExecStart=")?;
    let command = command
        .strip_suffix(" $CAVE_HOME_OPTIONS")
        .ok_or("no settings")?;
    let settings = file("packaging/deb/settings")?;
    assert!(
        settings
            .lines()
            .any(|line| line == "CAVE_HOME_OPTIONS=\"\"")
    );
    let (program, arguments) = command.split_once(' ').ok_or("no command")?;
    let words: Vec<String> = arguments.split_whitespace().map(str::to_owned).collect();
    let Typed::Run { flags } = parse(&words)? else {
        return Err(format!("it does not start a home: {command}").into());
    };
    assert_eq!(*flags, ConfigLayer::empty(Layer::Flags));

    // What systemd calls the folder of a service, and the default of `run`.
    let folder = format!("/var/lib/{}", value("StateDirectory=")?);
    assert_eq!(ConfigLayer::defaults().data_dir.as_ref(), Some(&folder));

    // The package puts the program where the unit looks for it.
    let package = file("packaging/build.sh")?;
    let put = format!("put 755 \"$program\" {}", program.trim_start_matches('/'));
    assert!(package.lines().any(|line| line == put), "no `{put}`");

    let readme = file("README.md")?;
    let (_, name) = program.rsplit_once('/').ok_or("no path")?;
    for step in [
        format!("packaging/build.sh --program target/release/{name}"),
        format!("sudo cat {folder}/portal-sign-in.txt"),
        format!("sudo cat {folder}/device-sign-in.txt"),
        format!("{folder}/{FILE_NAME}"),
    ] {
        assert!(readme.contains(&step), "the README has no `{step}`");
    }
    Ok(())
}
