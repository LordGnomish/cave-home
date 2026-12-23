// SPDX-License-Identifier: Apache-2.0
//! Real files, and how much is written into them.

use super::{Home, SECOND, TestResult, at, kept_on, message, state, subscribe};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::storage::{Disk, Folder, Found};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A folder of its own for one test. It goes with the test.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> Self {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-storage-{}-{number}", std::process::id());
        Self(std::env::temp_dir().join(name))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A [`Folder`] that is opened anew by each program.
struct Place(PathBuf, Option<Folder>);

impl Place {
    fn folder(&mut self) -> &mut Folder {
        self.1.get_or_insert_with(|| Folder::at(&self.0))
    }
}

impl Clone for Place {
    fn clone(&self) -> Self {
        Self(self.0.clone(), None)
    }
}

impl Disk for Place {
    fn name(&self) -> String {
        Folder::at(&self.0).name()
    }
    fn read(&mut self) -> io::Result<Option<Box<dyn Read + '_>>> {
        self.folder().read()
    }
    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.folder().append(bytes)
    }
    fn begin(&mut self) -> io::Result<()> {
        self.folder().begin()
    }
    fn add(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.folder().add(bytes)
    }
    fn replace(&mut self) -> io::Result<()> {
        self.folder().replace()
    }
    fn set_aside(&mut self) -> io::Result<String> {
        self.folder().set_aside()
    }
}

fn names(folder: &Path) -> TestResult<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

#[test]
fn a_folder_has_one_file_that_only_the_home_may_read() -> TestResult {
    let scratch = Scratch::new();
    let path = scratch.0.join("home/messaging");
    let mut home = Home::on(Place(path.clone(), None))?;
    assert!(matches!(home.found, Found::Nothing));
    // It is made when there is something to be written.
    assert!(!path.exists());
    home.connect("hub", 0);
    for number in 0..10 {
        home.publish("hub", state("counter", &number.to_string()));
        assert!(home.save()?);
        assert_eq!(names(&path)?, ["messages"]);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path.join("messages"))?.permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // What was left of a new file is of no account.
    fs::write(path.join("messages.new"), b"half")?;
    let mut home = home.power_cut(SECOND)?;
    assert!(matches!(home.found, Found::Whole));
    assert_eq!(home.retained("#"), [state("counter", "9")]);
    home.save()?;
    drop(home);

    // The file is damaged from the first byte on.
    fs::write(path.join("messages"), b"?")?;
    let mut home = Home::on(Place(path.clone(), None))?;
    let Found::Unreadable { kept_as, .. } = &home.found else {
        return Err("it was read".into());
    };
    let aside = path.join("messages.unreadable");
    assert_eq!(kept_as.as_deref(), aside.to_str());
    assert_eq!(fs::read(aside)?, b"?");
    home.save()?;
    assert!(names(&path)?.contains(&"messages".to_owned()));
    Ok(())
}

/// Where the folder is to be there is a file.
#[test]
fn a_folder_that_cannot_be_made_is_an_error_when_something_is_written() -> TestResult {
    let scratch = Scratch::new();
    fs::write(&scratch.0, b"in the way")?;
    let mut home = Home::on(Place(scratch.0.join("messaging"), None))?;
    home.connect("hub", 0);
    home.publish("hub", state("lamp", "on"));
    assert!(home.save().is_err());
    fs::remove_file(&scratch.0)?;
    assert!(home.save()?);
    assert_eq!(kept_on(home.disk.clone())?.retained.len(), 1);
    Ok(())
}

#[test]
fn ten_thousand_retained_messages() -> TestResult {
    let scratch = Scratch::new();
    let mut home = Home::on(Place(scratch.0.clone(), None))?;
    home.connect("hub", 0);
    let topic = |number| format!("home/device-{:03}/value-{:02}", number / 50, number % 50);
    for number in 0..10_000 {
        home.publish("hub", state(&topic(number), &number.to_string()));
    }
    home.save()?;
    for number in (0..10_000).step_by(7) {
        home.publish("hub", state(&topic(number), "new"));
    }
    let mut home = home.restart(&["hub"], SECOND)?;
    let mut expected: Vec<_> = (0..10_000)
        .map(|number| match number % 7 {
            0 => state(&topic(number), "new"),
            _ => state(&topic(number), &number.to_string()),
        })
        .collect();
    expected.sort_by(|a, b| a.topic.cmp(&b.topic));
    assert_eq!(home.broker.retained_count(), 10_000);
    assert_eq!(home.known().retained.len(), 10_000);
    assert_eq!(home.retained("#"), expected);
    Ok(())
}

/// The broker is asked for a thousand changes at a time, or a megabyte.
#[test]
fn the_broker_is_not_held_up_for_long() -> TestResult {
    let mut home = Home::new()?;
    home.connect("hub", 0);
    home.connect("valve", 3600);
    home.broker
        .handle("valve", subscribe("w/#", QoS::AtLeastOnce));
    home.broker.network_disconnect("valve");
    for number in 0..2500 {
        home.publish("hub", state(&format!("r/{number}"), "1"));
        let command = message(&format!("w/{number}"), "1");
        home.publish("hub", at(QoS::AtLeastOnce, 1, command));
    }
    let large = "x".repeat(300_000);
    for number in 0..9 {
        home.publish("hub", state(&format!("large/{number}"), &large));
    }
    let clock = home.clock;
    let broker = &mut home.broker;
    let mut sizes = Vec::new();
    home.storage.save(
        false,
        || clock,
        |clock, anew| {
            let changes = broker.take_changes(clock, anew);
            sizes.push(changes.list.len());
            changes
        },
    )?;
    assert!(sizes.iter().all(|&size| size <= 1001), "{sizes:?}");
    assert!(sizes.len() >= 7, "{sizes:?}");
    let kept = kept_on(home.disk.clone())?;
    assert_eq!(kept.retained.len(), 2509);
    assert_eq!(kept.clients["valve"].messages.len(), 2500);
    Ok(())
}

/// A device that introduces itself again with every start costs nothing.
#[test]
fn what_has_not_changed_is_not_written() -> TestResult {
    let mut home = Home::new()?;
    home.connect("hub", 0);
    home.publish("hub", state("lamp/name", "Küche"));
    assert!(home.save()?);
    let file = home.disk.file();
    home.publish("hub", state("lamp/name", "Küche"));
    home.publish("hub", state("lamp/new", "1"));
    home.publish("hub", state("lamp/new", ""));
    home.connect("lamp", 60);
    let mut anew = super::hello("lamp", 0);
    anew.clean_start = true;
    home.broker.connect(anew);
    assert!(!home.save()?);
    assert_eq!(home.disk.file(), file);
    Ok(())
}

/// What has been replaced does not stay for ever.
#[test]
fn the_file_does_not_grow_without_end() -> TestResult {
    let mut home = Home::new()?;
    home.connect("hub", 0);
    let picture = "x".repeat(100_000);
    let mut longest = 0;
    for number in 0..300 {
        home.publish("hub", state("camera", &format!("{number} {picture}")));
        home.publish("hub", state(&format!("topic/{}", number % 7), &picture));
        home.save()?;
        longest = longest.max(home.disk.file().len());
    }
    // 800 kilobytes are needed: twice that and 4 MiB, and what is written at
    // once.
    assert!((4 << 20..6_500_000).contains(&longest), "{longest}");
    let written = home.disk.contents().bytes;
    assert!(written < 300 * 210_000 + 20 * 1_000_000, "{written}");
    let known = home.known();
    assert_eq!(kept_on(home.disk.clone())?.retained, known.retained);
    Ok(())
}
