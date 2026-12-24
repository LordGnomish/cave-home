// SPDX-License-Identifier: Apache-2.0
//! A disk that is slow, does not answer at all, is full or damaged.

use super::device::{QOS_1, VERSIONS, Version};
use super::{Home, QUICK, Scratch, TestResult, log, until, within};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::storage::{Disk, Folder};
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

/// What the test does to the disk, and what it sees of it.
#[derive(Default)]
struct Held {
    /// Whoever writes waits as long as this is so.
    is_stuck: Mutex<bool>,
    goes_on: Condvar,
    /// How many wait or have waited.
    waiting: AtomicUsize,
    is_full: AtomicBool,
    /// The next one who writes panics.
    panics: AtomicBool,
    /// How often it was written to.
    writes: AtomicUsize,
}

impl Held {
    fn set_stuck(&self, is_stuck: bool) {
        *self.is_stuck.lock().unwrap_or_else(PoisonError::into_inner) = is_stuck;
        self.goes_on.notify_all();
    }

    fn write(&self) -> io::Result<()> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        let mut is_stuck = self.is_stuck.lock().unwrap_or_else(PoisonError::into_inner);
        if *is_stuck {
            self.waiting.fetch_add(1, Ordering::SeqCst);
        }
        while *is_stuck {
            is_stuck = self
                .goes_on
                .wait(is_stuck)
                .unwrap_or_else(PoisonError::into_inner);
        }
        drop(is_stuck);
        assert!(
            !self.panics.swap(false, Ordering::SeqCst),
            "as the test wants it"
        );
        if self.is_full.load(Ordering::SeqCst) {
            return Err(io::Error::from(io::ErrorKind::StorageFull));
        }
        Ok(())
    }
}

/// A folder in the hands of the test.
struct Card(Folder, Arc<Held>);

impl Disk for Card {
    fn name(&self) -> String {
        self.0.name()
    }
    fn read(&mut self) -> io::Result<Option<Box<dyn Read + '_>>> {
        self.0.read()
    }
    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.1.write()?;
        self.0.append(bytes)
    }
    fn begin(&mut self) -> io::Result<()> {
        self.0.begin()
    }
    fn add(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.1.write()?;
        self.0.add(bytes)
    }
    fn replace(&mut self) -> io::Result<()> {
        self.0.replace()
    }
    fn set_aside(&mut self) -> io::Result<String> {
        self.0.set_aside()
    }
}

/// While the disk does not answer, devices are served, sessions come and go, and
/// whatever happens is written when it is back.
#[tokio::test]
async fn nobody_waits_for_the_disk() -> TestResult {
    let scratch = Scratch::new();
    let held = Arc::new(Held::default());
    let home = Home::on(Card(Folder::at(&scratch.0), held.clone()), QUICK).await?;
    held.set_stuck(true);
    let commands = home.hub.publisher();
    commands
        .publish_retained("first", "1", QoS::AtLeastOnce)
        .await?;
    until("somebody writes", || {
        held.waiting.load(Ordering::SeqCst) == 1
    })
    .await?;
    for version in VERSIONS {
        let client_id = format!("{version:?}");
        let mut lamp = home.device(version, &client_id, false).await?;
        lamp.subscribe(version, &client_id, 1).await?;
        for number in 1..=300 {
            commands
                .publish_retained(&client_id, number.to_string(), QoS::AtLeastOnce)
                .await?;
            let payload = number.to_string();
            let message = version.publish(QOS_1, &client_id, Some(number), payload.as_bytes());
            lamp.expect(&message).await?;
            lamp.send(&super::device::ack(super::device::PUBACK, number))
                .await?;
        }
        lamp.expect_nothing().await?;
        lamp.lost().await?;
    }
    // One thread waits, however much there is to be written.
    assert_eq!(held.waiting.load(Ordering::SeqCst), 1);
    held.set_stuck(false);
    home.stop().await?;

    let home = Home::on(Folder::at(&scratch.0), QUICK).await?;
    for version in VERSIONS {
        let client_id = format!("{version:?}");
        home.device(version, &client_id, true).await?;
        let mut client = home.server.local_client(&client_id).await?;
        client.subscribe(&client_id).await?;
        let message = within("the retained message", client.next()).await?;
        assert_eq!(message.ok_or("no message")?.payload, "300");
    }
    home.stop().await
}

/// The disk never comes back. The connections are closed at once, and the stop
/// is over after a while.
#[tokio::test(start_paused = true)]
async fn a_stop_does_not_wait_for_a_dead_disk_for_ever() -> TestResult {
    let scratch = Scratch::new();
    let held = Arc::new(Held::default());
    let home = Home::on(Card(Folder::at(&scratch.0), held.clone()), QUICK).await?;
    held.set_stuck(true);
    let commands = home.hub.publisher();
    commands
        .publish_retained("t", "1", QoS::AtLeastOnce)
        .await?;
    let start = tokio::time::Instant::now();
    home.stop().await?;
    let waited = start.elapsed();
    assert!((20..21).contains(&waited.as_secs()), "{waited:?}");
    assert_eq!(log::installed().lines("takes too long").len(), 1);
    held.set_stuck(false);
    Ok(())
}

/// The line about this is there once, and one more when it is over.
#[tokio::test]
async fn a_full_disk_is_said_once_and_the_home_goes_on() -> TestResult {
    let scratch = Scratch::new();
    let held = Arc::new(Held::default());
    held.is_full.store(true, Ordering::SeqCst);
    let home = Home::on(Card(Folder::at(&scratch.0), held.clone()), QUICK).await?;
    let file = scratch.0.join("messages").display().to_string();
    let lines = || log::installed().lines(&file);
    let mut lamp = home.device(Version::V5, "lamp", false).await?;
    let mut number = 0_u32;
    let commands = home.hub.publisher();
    // It is tried again and again.
    while held.writes.load(Ordering::SeqCst) < 4 {
        number += 1;
        commands
            .publish_retained(&format!("t/{number}"), "1", QoS::AtLeastOnce)
            .await?;
        lamp.expect_nothing().await?;
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let expected = format!(
        "WARN what your devices say cannot be saved at the moment — make room on the disk: your \
         home \
         goes on and tries again, but after a restart it would not know what has happened since \
         file={file:?} \
         error={}",
        io::Error::from(io::ErrorKind::StorageFull)
    );
    // The fields come in the order in which they are written.
    let said = lines();
    assert_eq!(said.len(), 1, "{said:?}");
    let sorted = |line: &str| {
        let mut words: Vec<String> = line.split(' ').map(str::to_owned).collect();
        words.sort();
        words
    };
    assert_eq!(sorted(&said[0]), sorted(&expected));

    held.is_full.store(false, Ordering::SeqCst);
    let is_there = || fs::metadata(&file).is_ok();
    until("it is saved", is_there).await?;
    until("somebody says so", || {
        !log::installed().lines("is saved again").is_empty()
    })
    .await?;
    home.stop().await?;
    assert_eq!(lines().len(), 1);
    let home = Home::on(Folder::at(&scratch.0), QUICK).await?;
    let mut client = home.server.local_client("panel").await?;
    client.subscribe("t/#").await?;
    for _ in 0..number {
        within("a retained message", client.next()).await?;
    }
    home.stop().await
}

/// What was left of the file is there, and the log says that something may be
/// missing.
#[tokio::test]
async fn a_damaged_file_is_said_once() -> TestResult {
    for (damage, text) in [
        ("the end", "the end of what was saved is damaged"),
        ("the middle", "a part of what was saved is damaged"),
        ("the beginning", "the old file has been kept"),
    ] {
        let scratch = Scratch::new();
        let home = Home::on(Folder::at(&scratch.0), QUICK).await?;
        let commands = home.hub.publisher();
        commands
            .publish_retained("t", "1", QoS::AtLeastOnce)
            .await?;
        home.stop().await?;
        let file = scratch.0.join("messages");
        let mut bytes = fs::read(&file)?;
        match damage {
            "the end" => bytes.extend_from_slice(b"half a rec"),
            "the middle" => bytes.extend([&bytes[22..], &bytes[22..]].concat()),
            _ => bytes[0] = b'C',
        }
        if damage == "the middle" {
            let second = bytes.len() / 2;
            bytes[second] ^= 1;
        }
        fs::write(&file, bytes)?;
        let home = Home::on(Folder::at(&scratch.0), QUICK).await?;
        let mut client = home.server.local_client("panel").await?;
        client.subscribe("t").await?;
        let kept = tokio::time::timeout(Duration::from_millis(50), client.next()).await;
        assert_eq!(kept.is_ok(), damage != "the beginning", "{damage}");
        let lines = log::installed().lines(&file.display().to_string());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with("WARN ") && lines[0].contains(text),
            "{lines:?}"
        );
        home.stop().await?;
        // It is whole again.
        Home::on(Folder::at(&scratch.0), QUICK)
            .await?
            .stop()
            .await?;
        let file = file.display().to_string();
        assert_eq!(log::installed().lines(&file).len(), 1);
    }
    Ok(())
}

/// A home in which nothing happens writes nothing.
#[tokio::test]
async fn the_disk_rests_when_nothing_changes() -> TestResult {
    let scratch = Scratch::new();
    let held = Arc::new(Held::default());
    let home = Home::on(Card(Folder::at(&scratch.0), held.clone()), QUICK).await?;
    let mut lamp = home.device(Version::V311, "lamp", false).await?;
    lamp.subscribe(Version::V311, "lamp", 1).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = held.writes.load(Ordering::SeqCst);
    // At the start, and for the session.
    assert!((2..=4).contains(&before), "{before}");
    for _ in 0..100 {
        lamp.expect_nothing().await?;
        let commands = home.hub.publisher();
        commands.publish("somewhere", "1", QoS::AtLeastOnce).await?;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(held.writes.load(Ordering::SeqCst), before);
    home.stop().await
}

/// Something goes wrong in the program while it writes. What it was about is
/// written all the same, whether or not something else happens in the home.
#[tokio::test]
async fn a_panic_while_something_is_written_costs_nothing() -> TestResult {
    for happens in [true, false] {
        let scratch = Scratch::new();
        let held = Arc::new(Held::default());
        let home = Home::on(Card(Folder::at(&scratch.0), held.clone()), QUICK).await?;
        let commands = home.hub.publisher();
        held.panics.store(true, Ordering::SeqCst);
        commands
            .publish_retained("a", "1", QoS::AtLeastOnce)
            .await?;
        until("the panic", || !held.panics.load(Ordering::SeqCst)).await?;
        let writes = held.writes.load(Ordering::SeqCst);
        if happens {
            commands
                .publish_retained("b", "1", QoS::AtLeastOnce)
                .await?;
        } else {
            until("it is tried again", || {
                held.writes.load(Ordering::SeqCst) > writes
            })
            .await?;
        }
        // Then it is as before: one file, which grows. How often a new one is
        // begun until then depends on how busy the computer is.
        let file = scratch.0.join("messages");
        let id = || fs::metadata(&file).map(|file| ((file.dev(), file.ino()), file.len()));
        until("it is saved", || id().is_ok()).await?;
        let mut is_one_file = false;
        for round in 2..12 {
            let (before, length) = id()?;
            commands
                .publish_retained("a", round.to_string(), QoS::AtLeastOnce)
                .await?;
            until("the next one is saved", || {
                id().is_ok_and(|now| now != (before, length))
            })
            .await?;
            let (now, longer) = id()?;
            is_one_file = now == before && longer > length;
            if is_one_file {
                break;
            }
        }
        assert!(is_one_file, "each one is saved in a new file");
        home.stop().await?;
        let home = Home::on(Folder::at(&scratch.0), QUICK).await?;
        let mut client = home.server.local_client("panel").await?;
        client.subscribe("#").await?;
        for _ in 0..=usize::from(happens) {
            within("a retained message", client.next()).await?;
        }
        home.stop().await?;
    }
    Ok(())
}
