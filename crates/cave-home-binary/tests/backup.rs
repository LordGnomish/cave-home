// SPDX-License-Identifier: Apache-2.0
//! The commands for the copies of a home, typed as a person types them.

mod address;
mod scratch;

use address::own_address;
use scratch::Scratch;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

type TestError = Box<dyn std::error::Error>;
type TestResult<T = ()> = Result<T, TestError>;

/// Words that stay out of what a household reads (Charter §6.3, ADR-007).
const TECHNICAL: [&str; 9] = [
    "tar",
    "sha",
    "archive",
    "encrypt",
    "decrypt",
    "passphrase",
    "x25519",
    "rename",
    "mount",
];

/// What a family has: a home, a stick and, later, a new card.
struct Family {
    scratch: Scratch,
}

impl Family {
    fn new() -> TestResult<Self> {
        let scratch = Scratch::new()?;
        for folder in ["home", "stick"] {
            fs::create_dir(scratch.path().join(folder))?;
        }
        fs::write(scratch.path().join("home/automations.yaml"), "[]\n")?;
        Ok(Self { scratch })
    }

    fn at(&self, name: &str) -> PathBuf {
        self.scratch.path().join(name)
    }

    /// `cave-home` with `words` for the home in the folder `home`, and `typed`
    /// when it asks.
    fn say(&self, words: &[&str], home: &str, typed: &str) -> TestResult<Output> {
        let mut program = Command::new(env!("CARGO_BIN_EXE_cave-home"))
            .args(words)
            .arg("--data-dir")
            .arg(self.at(home))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(mut input) = program.stdin.take() {
            // A command that asks nothing may have ended by now.
            let _ = input.write_all(typed.as_bytes());
        }
        Ok(program.wait_with_output()?)
    }

    /// The only copy on the stick.
    fn copy(&self) -> TestResult<String> {
        let mut copies = Vec::new();
        for entry in fs::read_dir(self.at("stick"))? {
            let path = entry?.path();
            if path.extension().is_some_and(|end| end == "age") {
                copies.push(path.to_string_lossy().into_owned());
            }
        }
        match copies.as_slice() {
            [copy] => Ok(copy.clone()),
            other => Err(format!("{other:?}").into()),
        }
    }
}

/// What a command has said that has done its work.
fn done(output: &Output) -> TestResult<String> {
    if !output.status.success() {
        return Err(format!("{output:?}").into());
    }
    let said = String::from_utf8(output.stdout.clone())?;
    in_plain_words(&said);
    Ok(said)
}

/// What a command has said that has not.
fn refused(output: &Output) -> TestResult<String> {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let said = String::from_utf8(output.stderr.clone())?;
    in_plain_words(&said);
    Ok(said)
}

fn in_plain_words(said: &str) {
    let said = said.to_lowercase();
    for word in said.split(|letter: char| !letter.is_alphanumeric()) {
        assert!(!TECHNICAL.contains(&word), "{word}: {said}");
    }
}

/// The line with the key.
fn key_in(said: &str) -> TestResult<&str> {
    let line = said.lines().find(|line| line.contains("AGE-SECRET-KEY-1"));
    Ok(line.ok_or("no key")?.trim())
}

/// `cave-home run` with its data in `data_dir`, as soon as it shows its page.
struct Running {
    program: Child,
    /// What it has said until then.
    said: Vec<String>,
}

impl Running {
    fn at(data_dir: &Path) -> TestResult<Self> {
        let address: Ipv4Addr = own_address();
        // All open at once, so that they differ.
        let open = [(); 3].map(|()| TcpListener::bind((address, 0)));
        let mut ports = Vec::new();
        for port in open {
            ports.push(port?.local_addr()?.port().to_string());
        }
        let address = address.to_string();
        let mut program = Command::new(env!("CARGO_BIN_EXE_cave-home"))
            .args(["run", "--bind", &address, "--port", &ports[0]])
            .args(["--device-bind", &address, "--device-port", &ports[1]])
            .args(["--portal-bind", &address, "--portal-port", &ports[2]])
            .arg("--data-dir")
            .arg(data_dir)
            .stdout(Stdio::piped())
            .spawn()?;
        let output = program.stdout.take().ok_or("no output")?;
        let mut running = Self {
            program,
            said: Vec::new(),
        };
        let mut output = BufReader::new(output);
        let mut line = String::new();
        while !line.contains("the page of your home is at") {
            line.clear();
            if output.read_line(&mut line)? == 0 {
                return Err("it has ended".into());
            }
            running.said.push(line.trim_end().to_owned());
        }
        // It goes on writing.
        std::thread::spawn(move || std::io::copy(&mut output, &mut std::io::sink()));
        Ok(running)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}

/// The whole story: the home runs, a copy is made, the card breaks, and the
/// home runs again from a new one with the same sign-ins.
#[test]
fn a_home_comes_back_on_a_new_card() -> TestResult {
    let family = Family::new()?;
    // Helpers have a file of their own, and so have most parts of the home.
    let settings = "input_boolean:\n  guests:\n    name: Guests\n";
    fs::write(family.at("home/configuration.yaml"), settings)?;
    drop(Running::at(&family.at("home"))?);
    let running = Running::at(&family.at("home"))?;
    let stick = family.at("stick");
    let stick = stick.to_string_lossy();
    let said = done(&family.say(&["backup", &stick, "--print-key"], "home", "")?)?;
    let key = key_in(&said)?.to_owned();
    assert!(said.contains("Write this key down"), "{said}");
    // In a test everything is on one disk, and a person has to hear that.
    assert!(said.contains("same disk"), "{said}");
    let copy = family.copy()?;
    assert!(said.contains(&copy), "{said}");
    drop(running);

    let said = done(&family.say(&["backup", "check", &copy], "home", &key)?)?;
    assert!(said.contains("whole"), "{said}");

    let said = done(&family.say(&["restore", &copy], "card", &format!("{key}\n"))?)?;
    assert!(said.contains("cave-home run"), "{said}");
    for name in [
        "portal-sign-in.txt",
        "device-sign-in.txt",
        "automations.yaml",
    ] {
        let (old, new) = (family.at("home").join(name), family.at("card").join(name));
        assert_eq!(fs::read(old)?, fs::read(new)?, "{name}");
    }
    // Whatever parts the home has by now: each of their files has come along.
    // The rest is about the old disk, or there only while the home runs.
    let mut there = Vec::new();
    for entry in fs::read_dir(family.at("home"))? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if ![".backup.lock", "backup-status.json", "orders.sock"].contains(&name.as_str()) {
            assert!(family.at("card").join(&name).exists(), "{name}");
            there.push(name);
        }
    }
    assert!(there.len() > 5, "{there:?}");
    let running = Running::at(&family.at("card"))?;
    let error = refused(&family.say(&["restore", &copy, "--replace"], "card", &key)?)?;
    assert!(error.contains("stop it first"), "{error}");
    drop(running);

    let error = refused(&family.say(&["restore", &copy], "card", &key)?)?;
    assert!(error.contains("--replace"), "{error}");
    let said = done(&family.say(&["restore", &copy, "--replace"], "card", &key)?)?;
    assert!(said.contains("card.before-"), "{said}");
    Ok(())
}

#[test]
fn the_key_is_shown_once() -> TestResult {
    let family = Family::new()?;
    let stick = family.at("stick");
    let stick = stick.to_string_lossy();
    let first = done(&family.say(&["backup", &stick, "--print-key"], "home", "")?)?;
    let key = key_in(&first)?.to_owned();
    for words in [
        &["backup"][..],
        &["backup", &stick, "--print-key"],
        &["backup", "status"],
    ] {
        let said = done(&family.say(words, "home", "")?)?;
        assert!(!said.contains("AGE-SECRET-KEY-1"), "{said}");
    }
    let new = done(&family.say(&["backup", "new-key", "--print-key"], "home", "")?)?;
    assert_ne!(key_in(&new)?, key);
    assert!(new.contains("older copies"), "{new}");
    Ok(())
}

/// A timer, or a line that throws away what is said: nobody would see the key,
/// and nobody could open a copy.
#[test]
fn no_key_is_made_up_where_nobody_sees_it() -> TestResult {
    let family = Family::new()?;
    let stick = family.at("stick");
    let stick = stick.to_string_lossy();
    let error = refused(&family.say(&["backup", &stick], "home", "")?)?;
    assert!(error.contains("--print-key"), "{error}");
    assert!(!family.at("home/backup.json").exists());
    // The output is closed before anybody has read the key.
    let program = env!("CARGO_BIN_EXE_cave-home");
    let status = Command::new("sh")
        .args(["-c", "exec \"$0\" \"$@\" > /dev/full", program])
        .args(["backup", &stick, "--print-key", "--data-dir"])
        .arg(family.at("home"))
        .stderr(Stdio::null())
        .status()?;
    assert_eq!(status.code(), Some(1));
    assert!(!family.at("home/backup.json").exists());

    let said = done(&family.say(&["backup", &stick, "--print-key"], "home", "")?)?;
    let key = key_in(&said)?.to_owned();
    // From then on there is no key to show.
    done(&family.say(&["backup", &stick], "home", "")?)?;
    let error = refused(&family.say(&["backup", "new-key"], "home", "")?)?;
    assert!(error.contains("--print-key"), "{error}");
    let status = done(&family.say(&["backup", "status"], "home", "")?)?;
    assert!(
        status.contains("paper") && status.contains("new-key"),
        "{status}"
    );
    let mut copies = Vec::new();
    for entry in fs::read_dir(family.at("stick"))? {
        copies.push(entry?.path().to_string_lossy().into_owned());
    }
    copies.sort();
    let last = copies.last().ok_or("no copy")?;
    done(&family.say(&["backup", "check", last], "home", &key)?)?;
    Ok(())
}

/// The history is on a disk that is not connected.
#[test]
fn a_copy_without_everything_says_so() -> TestResult {
    let family = Family::new()?;
    std::os::unix::fs::symlink("nowhere", family.at("home/history"))?;
    let stick = family.at("stick");
    let words = ["backup", &stick.to_string_lossy(), "--print-key"];
    let said = done(&family.say(&words, "home", "")?)?;
    let key = key_in(&said)?.to_owned();
    let status = done(&family.say(&["backup", "status"], "home", "")?)?;
    let copy = family.copy()?;
    let checked = done(&family.say(&["backup", "check", &copy], "home", &key)?)?;
    for said in [said, status, checked] {
        assert!(said.contains("`history` is not in"), "{said}");
    }
    // On the day it counts, too. There is no link to delete then.
    let restored = done(&family.say(&["restore", &copy], "card", &key)?)?;
    assert!(restored.contains("`history` is not in"), "{restored}");
    assert!(!restored.contains("delete the link"), "{restored}");
    Ok(())
}

/// Nobody types sixty letters to hear something that was clear before.
#[test]
fn the_key_is_asked_for_last() -> TestResult {
    let family = Family::new()?;
    let stick = family.at("stick");
    let words = ["backup", &stick.to_string_lossy(), "--print-key"];
    done(&family.say(&words, "home", "")?)?;
    let copy = family.copy()?;
    let rules = family.at("home/automations.yaml");
    let rules = rules.to_string_lossy();
    for (words, expected) in [
        (
            &["restore", "/nowhere.age", "--replace"][..],
            "/nowhere.age",
        ),
        (&["restore", &rules, "--replace"], "not a copy"),
        (&["restore", &copy], "--replace"),
        (&["backup", "check", "/nowhere.age"], "/nowhere.age"),
        (&["backup", "check", &rules], "not a copy"),
    ] {
        let error = refused(&family.say(words, "home", "")?)?;
        assert!(error.contains(expected), "{error}");
        assert!(!error.contains("Type the key"), "{error}");
    }
    let running = Running::at(&family.at("home"))?;
    let error = refused(&family.say(&["restore", &copy, "--replace"], "home", "")?)?;
    assert!(error.contains("stop it first"), "{error}");
    assert!(!error.contains("Type the key"), "{error}");
    drop(running);
    Ok(())
}

/// A stick is too small for all that is usually kept.
#[test]
fn somebody_can_say_how_many_copies_stay() -> TestResult {
    let family = Family::new()?;
    let error = refused(&family.say(&["backup", "keep", "3", "2", "1"], "home", "")?)?;
    assert!(error.contains("cave-home backup <folder"), "{error}");
    let stick = family.at("stick");
    let words = ["backup", &stick.to_string_lossy(), "--print-key"];
    done(&family.say(&words, "home", "")?)?;
    let old = family.at("stick/cave-home-2020-01-01-030000Z.age");
    fs::write(&old, "old")?;
    let said = done(&family.say(&["backup", "keep", "0", "0", "0"], "home", "")?)?;
    assert!(said.contains("cave-home-2020-01-01-030000Z.age"), "{said}");
    assert!(!old.exists());
    family.copy()?;
    let said = done(&family.say(&["backup", "keep", "3", "2", "1"], "home", "")?)?;
    assert!(said.contains("3 days, 2 weeks and 1 month"), "{said}");
    let status = done(&family.say(&["backup", "status"], "home", "")?)?;
    assert!(status.contains("3 days, 2 weeks and 1 month"), "{status}");
    Ok(())
}

#[test]
fn a_last_copy_that_is_gone_is_noticed() -> TestResult {
    let family = Family::new()?;
    let stick = family.at("stick");
    let words = ["backup", &stick.to_string_lossy(), "--print-key"];
    done(&family.say(&words, "home", "")?)?;
    let status = || done(&family.say(&["backup", "status"], "home", "")?);
    assert!(!status()?.contains("not there now"));
    fs::remove_file(family.copy()?)?;
    let said = status()?;
    assert!(said.contains("It is not there now"), "{said}");
    Ok(())
}

#[test]
fn a_command_that_cannot_do_its_work_says_what_to_do() -> TestResult {
    let family = Family::new()?;
    let error = refused(&family.say(&["backup"], "home", "")?)?;
    assert!(error.contains("cave-home backup <folder"), "{error}");
    let said = done(&family.say(&["backup", "status"], "home", "")?)?;
    assert!(said.contains("cave-home backup <folder"), "{said}");
    let error = refused(&family.say(&["backup"], "nowhere", "")?)?;
    assert!(error.contains("no home"), "{error}");
    assert!(!family.at("nowhere").exists());

    let stick = family.at("stick");
    let said = done(&family.say(
        &["backup", &stick.to_string_lossy(), "--print-key"],
        "home",
        "",
    )?)?;
    let copy = family.copy()?;
    let error = refused(&family.say(&["restore", &copy], "card", "AGE-SECRET-KEY-1 ABCD\n")?)?;
    assert!(error.contains("letter by letter"), "{error}");
    // The key is not repeated: the sentence may end up in a mail to somebody.
    assert!(!error.contains("ABCD"), "{error}");
    let error = refused(&family.say(&["restore", &copy], "card", "")?)?;
    assert!(error.contains("no key"), "{error}");
    assert!(!family.at("card").exists());

    fs::rename(&stick, family.at("away"))?;
    let error = refused(&family.say(&["backup"], "home", "")?)?;
    assert!(error.contains("plug the stick in"), "{error}");
    let status = done(&family.say(&["backup", "status"], "home", "")?)?;
    assert!(status.contains("plug the stick in"), "{status}");
    assert!(status.contains("The last good copy"), "{status}");
    drop(said);
    Ok(())
}

/// The power has failed while a home was put back. The home that is there starts,
/// and half a home with all its passwords does not lie around.
#[test]
fn what_an_interrupted_restore_has_left_goes_with_the_next_start() -> TestResult {
    let family = Family::new()?;
    let left = family.at(".home.restoring");
    fs::create_dir_all(left.join("home"))?;
    fs::write(left.join("home/device-sign-in.txt"), "half")?;
    fs::set_permissions(&left, fs::Permissions::from_mode(0o700))?;
    let running = Running::at(&family.at("home"))?;
    assert!(!left.exists());
    let mut said = running.said.iter();
    let said = said.find(|line| line.contains("was interrupted"));
    in_plain_words(said.ok_or("nothing was said")?);
    drop(running);
    // And with the next copy, for a home that may not touch it.
    fs::create_dir_all(left.join("home"))?;
    fs::set_permissions(&left, fs::Permissions::from_mode(0o700))?;
    let stick = family.at("stick").to_string_lossy().into_owned();
    let said = done(&family.say(&["backup", &stick, "--print-key"], "home", "")?)?;
    assert!(said.contains("was interrupted"), "{said}");
    assert!(!left.exists());
    Ok(())
}
