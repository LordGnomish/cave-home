// SPDX-License-Identifier: Apache-2.0
//! Real files, and how much is written into them.

use super::{Home, SECOND, TestResult, at, kept_on, message, puback, state, subscribe};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::storage::{Disk, Folder, Found};
use cave_home_mqtt::v5::packet::PacketV5;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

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
    fn keep(&mut self) -> io::Result<String> {
        self.folder().keep()
    }
    fn room(&self) -> Option<u64> {
        Folder::at(&self.0).room()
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

/// The program starts another one while the folder changes hands. Between the
/// two steps that takes (fork and exec) the new program has a copy of
/// everything that is open.
#[cfg(unix)]
#[test]
fn a_folder_is_free_as_soon_as_somebody_lets_go_of_it() -> TestResult {
    let scratch = Scratch::new();
    let is_over = AtomicBool::new(false);
    std::thread::scope(|threads| {
        let starts = threads.spawn(|| -> io::Result<u32> {
            let mut starts = 0;
            while !is_over.load(Ordering::Relaxed) {
                Command::new("true").status()?;
                starts += 1;
            }
            Ok(starts)
        });
        let mut refused = 0;
        for number in 0..6000 {
            let mut folder = Folder::at(&scratch.0);
            refused += u32::from(folder.claim().is_err());
            // One that is only dropped lets go as well.
            if number % 2 == 0 {
                folder.release();
            }
        }
        is_over.store(true, Ordering::Relaxed);
        let starts = starts.join().map_err(|_| "the other thread")??;
        assert!(starts > 10, "{starts}");
        assert_eq!(refused, 0);
        Ok(())
    })
}

/// Devices go on while the disk takes its time, and more changes than are taken
/// at once. All of it is one change to the file, which has to come to its end.
#[test]
fn saving_comes_to_an_end_while_devices_go_on() -> TestResult {
    let mut home = Home::new()?;
    home.connect("hub", 0);
    let picture = "x".repeat(600_000);
    let clock = home.clock;
    let broker = &mut home.broker;
    let mut times = 0;
    home.storage.save(
        false,
        || clock,
        |clock, anew| {
            times += 1;
            for camera in 0..5 {
                if times <= 200 {
                    let picture = state(&format!("camera/{camera}"), &format!("{times} {picture}"));
                    broker.handle("hub", PacketV5::Publish(picture));
                }
            }
            broker.take_changes(clock, anew)
        },
    )?;
    assert!(times < 25, "{times}");
    assert!(home.disk.file().len() < 30_000_000);
    // The next time it is little by little again.
    for number in 0..2500 {
        home.publish("hub", state(&format!("r/{number}"), "1"));
    }
    let changes = home.broker.take_changes(&home.clock, false);
    assert_eq!((changes.list.len(), changes.complete), (1000, false));
    let mut known = home.known().retained;
    known.retain(|topic, _| topic.starts_with("camera/"));
    assert_eq!(kept_on(home.disk.clone())?.retained, known);
    Ok(())
}

/// 6 MB are needed and 20 are there. A new file has to fit next to the old one,
/// so it is begun in time.
#[test]
fn a_disk_with_little_room_is_enough() -> TestResult {
    let mut home = Home::new()?;
    home.disk.contents().capacity = Some(20_000_000);
    home.disk.contents().says_its_room = true;
    home.connect("hub", 0);
    let picture = "x".repeat(1_000_000);
    for number in 0..200 {
        let topic = format!("camera/{}", number % 6);
        home.publish("hub", state(&topic, &format!("{number} {picture}")));
        assert!(home.save()?, "{number}");
    }
    let known = home.known();
    assert_eq!(kept_on(home.disk.clone())?.retained, known.retained);
    Ok(())
}

/// Something else has taken the room, and a new file does not fit. The old one is
/// good, and is gone on with as long as it can be. What is gone by then goes from
/// it as well.
#[test]
fn where_there_is_no_room_for_a_new_file_the_old_one_goes_on() -> TestResult {
    // The disk can say how much room there is, or not.
    for says_so in [true, false] {
        let mut home = Home::new()?;
        home.disk.contents().says_its_room = says_so;
        home.connect("hub", 0);
        for client_id in ["valve", "lamp"] {
            home.connect(client_id, 3600);
            home.broker
                .handle(client_id, subscribe(client_id, QoS::AtLeastOnce));
            home.broker.network_disconnect(client_id);
            for number in 1..4 {
                home.publish("hub", at(QoS::AtLeastOnce, number, message(client_id, "1")));
            }
        }
        let picture = "x".repeat(1_000_000);
        let show = |home: &mut Home, number: usize| {
            let topic = format!("camera/{}", number % 3);
            home.publish("hub", state(&topic, &format!("{number} {picture}")));
        };
        // Two times three megabytes and 4 MiB is what may be there.
        for number in 0..11 {
            show(&mut home, number);
            home.save()?;
        }
        let before = home.disk.file();
        assert!(before.len() > 10_500_000, "{}", before.len());
        home.disk.contents().capacity = Some(before.len() + 1_500_000);
        // This is told while the new file is written, or right before.
        home.connect("lamp", 0);
        home.publish("hub", state("camera/0", ""));
        home.connect("valve", 3600);
        home.broker.handle("valve", puback(1));
        home.broker.network_disconnect("valve");
        show(&mut home, 11);
        assert!(home.save()?);
        assert!(home.disk.file().starts_with(&before));
        let known = home.known();
        assert_eq!(known.clients.len(), 1);
        let kept = kept_on(home.disk.clone())?;
        assert_eq!(kept.retained, known.retained);
        assert_eq!(kept.clients, known.clients);
        // Little fits all the same, and it is not tried with a new file each time.
        let length = home.disk.file().len();
        let writes = home.disk.contents().bytes;
        let begun = home.disk.contents().begun;
        for number in 0..5 {
            home.publish("hub", state("lamp", &number.to_string()));
            assert!(home.save()?);
        }
        let written = home.disk.contents().bytes - writes;
        assert_eq!(written, home.disk.file().len() - length);
        assert_eq!(home.disk.contents().begun, begun, "{says_so}");
        // Once there is room again a new file is begun.
        home.disk.contents().capacity = None;
        for number in 12..18 {
            show(&mut home, number);
            home.save()?;
        }
        assert!(!home.disk.file().starts_with(&before));
        assert_eq!(kept_on(home.disk.clone())?.retained, home.known().retained);
    }
    Ok(())
}

/// The damaged file is there under another name before the new one takes its
/// place, and only the last one that was damaged is.
#[test]
fn a_damaged_file_is_there_under_another_name() -> TestResult {
    let scratch = Scratch::new();
    let (file, aside) = (
        scratch.0.join("messages"),
        scratch.0.join("messages.unreadable"),
    );
    let place = || Place(scratch.0.clone(), None);
    let mut home = Home::on(place())?;
    assert!(home.disk.room().is_some_and(|room| room > 0));
    for round in 0..3 {
        home.connect("hub", 0);
        for number in 0..20 {
            home.publish("hub", state(&format!("{round}/{number}"), "1"));
            home.save()?;
        }
        let mut damaged = fs::read(&file)?;
        let middle = damaged.len() - 100;
        damaged[middle] ^= 1;
        fs::write(&file, &damaged)?;
        // The hub starts twice before it saves anything.
        for _ in 0..2 {
            home = Home::on(place())?;
            let Found::Damaged { kept_as } = &home.found else {
                return Err(format!("{:?}", home.found).into());
            };
            assert_eq!(kept_as.as_deref(), aside.to_str());
            assert_eq!(names(&scratch.0)?, ["messages", "messages.unreadable"]);
        }
        home.save()?;
        assert_eq!(names(&scratch.0)?, ["messages", "messages.unreadable"]);
        assert_eq!(fs::read(&aside)?, damaged);
        assert!(!fs::read(&file)?.starts_with(&damaged[..middle]));
        home = Home::on(place())?;
        assert!(matches!(home.found, Found::Whole));
    }
    Ok(())
}
