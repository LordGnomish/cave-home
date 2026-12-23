// SPDX-License-Identifier: Apache-2.0
//! Copies of a home that goes on living.

use crate::support::{
    Chance, Scratch, TestError, TestResult, chosen, file_of, replace, restore_to, rounds,
    small_home, write,
};
use cave_home_history::recorder::{Recorder, RecorderSettings};
use cave_home_history::store::{Change, History, Number, Settings, Value};
use cave_home_hub::{Attributes, Home, HomeConfig, NewEntity};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

fn sensor(name: &str) -> NewEntity {
    NewEntity {
        platform: "test".to_owned(),
        unique_id: name.to_owned(),
        domain: "sensor".to_owned(),
        name: name.to_owned(),
        device: None,
    }
}

/// Start the home in `folder` and its history, and end both. Returns how many
/// entities it knows and what the history knows last of `sensor.counter`.
async fn starts(folder: &Path) -> TestResult<(usize, Option<String>)> {
    // The history sets a file aside that it cannot read, and goes on.
    let config = HomeConfig {
        data_dir: folder.to_owned(),
    };
    let home = Home::start(config)?;
    let known = home.entities().list().len();
    let history = History::open(folder, &settings().history)?;
    let last = history.state_at("sensor.counter", i64::MAX - 1);
    drop(history);
    home.stop().await?;
    for name in crate::support::names(&folder.join("history"))? {
        assert!(!name.starts_with("damaged"), "{name}");
    }
    Ok((known, last.map(|last| format!("{last:?}"))))
}

fn settings() -> RecorderSettings {
    let mut settings = RecorderSettings {
        save_every: Duration::from_millis(1),
        ..RecorderSettings::default()
    };
    settings.history.keep_free = 0;
    settings
}

/// A home whose names, states and files change as fast as this computer can.
#[tokio::test(flavor = "multi_thread")]
async fn every_copy_of_a_busy_home_is_a_home_that_starts() -> TestResult {
    let scratch = small_home()?;
    fs::remove_dir_all(scratch.home())?;
    let config = HomeConfig {
        data_dir: scratch.home(),
    };
    let home = Home::start(config)?;
    let counter = home.add_entity(sensor("Counter"), None)?;
    let recorder = Recorder::start(&home, &scratch.home(), settings())?;
    let (backup, key) = chosen(&scratch)?;
    let is_over = Arc::new(AtomicBool::new(false));

    let states = thread::spawn({
        let (home, is_over) = (home.clone(), is_over.clone());
        move || -> TestResult {
            for number in 0_u64.. {
                if is_over.load(Ordering::Relaxed) {
                    break;
                }
                home.report(&counter, &number.to_string(), Attributes::new())?;
                if number % 500 == 0 {
                    home.add_entity(sensor(&format!("Sensor {number}")), None)?;
                }
                thread::sleep(Duration::from_micros(50));
            }
            Ok(())
        }
    });
    let files = thread::spawn({
        let (folder, is_over) = (scratch.home(), is_over.clone());
        move || -> TestResult {
            let mut chance = Chance::new(3);
            while !is_over.load(Ordering::Relaxed) {
                // A file is always one letter over and over.
                let letter = b'a' + u8::try_from(chance.below(26))?;
                let len = usize::try_from(chance.below(30_000))?;
                let name = format!("rules-{}", chance.below(20));
                replace(&folder.join(name), vec![letter; len])?;
                let gone = format!("rules-{}", chance.below(20));
                let _ = fs::remove_file(folder.join(gone));
            }
            Ok(())
        }
    });

    let mut known = 0;
    for number in 0..rounds(8) {
        let backup = backup.clone();
        let made = tokio::task::spawn_blocking(move || backup.make()).await??;
        let to = scratch.path().join(format!("new-{number}"));
        restore_to(&to, &file_of(&made), &key)?;
        for name in crate::support::names(&to)? {
            if name.starts_with("rules-") {
                let content = fs::read(to.join(&name))?;
                assert!(content.windows(2).all(|two| two[0] == two[1]), "{name}");
            }
        }
        let (now, last) = starts(&to).await?;
        assert!(now >= known, "{now} of {known}");
        assert!(number == 0 || last.is_some(), "no history in {number}");
        known = now;
        fs::remove_dir_all(&to)?;
    }
    is_over.store(true, Ordering::Relaxed);
    let ended = |thread: thread::JoinHandle<TestResult>| -> TestResult {
        thread.join().map_err(|_| TestError::from("ended"))?
    };
    ended(states)?;
    ended(files)?;
    recorder.stop().await?;
    home.stop().await?;
    Ok(())
}

/// The history writes a number that grows, and moves what it has from file to
/// file. A copy has all numbers up to one of them, and none is missing.
#[test]
fn a_copy_of_the_history_has_no_hole() -> TestResult {
    let scratch = small_home()?;
    fs::remove_dir_all(scratch.home().join("history"))?;
    let settings = Settings {
        keep_free: 0,
        ..Settings::default()
    };
    let history = Arc::new(History::open(&scratch.home(), &settings)?);
    let (backup, key) = chosen(&scratch)?;
    let is_over = Arc::new(AtomicBool::new(false));
    let hours = Duration::from_secs(10 * 3_600);
    let begin = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)? - hours;
    let begin = i64::try_from(begin.as_millis())?;
    let saved = Arc::new(AtomicU64::new(0));
    let writer = thread::spawn({
        let (is_over, saved) = (is_over.clone(), saved.clone());
        move || -> TestResult {
            let id: Arc<str> = "sensor.counter".into();
            let mut number: i64 = 0;
            while !is_over.load(Ordering::Relaxed) {
                // Each save has 1,000 numbers: every 66 of them the history
                // moves its log to a sorted file, and now and then puts those
                // together.
                let changes: Vec<Change> = (0..1_000)
                    .map(|_| {
                        number += 1;
                        Change {
                            entity_id: id.clone(),
                            at: begin + number,
                            value: Value::Number(Number::decimal(number, 0)),
                            description: None,
                        }
                    })
                    .collect();
                if history.record(&changes) > 0 {
                    return Err("the history has no room".into());
                }
                history.save()?;
                history.tidy(begin + number, false)?;
                saved.store(u64::try_from(number)?, Ordering::Release);
                thread::sleep(Duration::from_millis(2));
            }
            Ok(())
        }
    });
    for round in 0..rounds(6) {
        let before = saved.load(Ordering::Acquire);
        let made = backup.make()?;
        let to = scratch.path().join(format!("new-{round}"));
        restore_to(&to, &file_of(&made), &key)?;
        let copy = History::open(&to, &settings)?;
        let states = copy.states(&["sensor.counter"], begin, i64::MAX - 1);
        let states = states.first().ok_or("no counter")?;
        let numbers = states.changes.iter().map(|change| change.value.to_string());
        // The last one says that nobody has written since.
        let numbers = numbers.filter_map(|number| number.parse().ok());
        let numbers: Vec<u64> = numbers.collect();
        let last = numbers.last().copied().unwrap_or(0);
        assert!(last >= before, "{last} of {before}");
        assert!(numbers.iter().copied().eq(1..=last), "a hole before {last}");
        drop(copy);
        fs::remove_dir_all(&to)?;
    }
    is_over.store(true, Ordering::Relaxed);
    writer.join().map_err(|_| "the writer has ended")??;
    // The history did move something meanwhile.
    assert!(saved.load(Ordering::Acquire) > 5 * 66_000);
    Ok(())
}

/// A log that only grows is good up to where it was when the copy began.
#[test]
fn a_file_that_grows_all_the_time_is_copied() -> TestResult {
    let scratch = small_home()?;
    let path = scratch.home().join("messages/messages");
    write(&path, "")?;
    let (backup, key) = chosen(&scratch)?;
    let is_over = Arc::new(AtomicBool::new(false));
    let writer = thread::spawn({
        let is_over = is_over.clone();
        move || -> std::io::Result<()> {
            let mut file = fs::OpenOptions::new().append(true).open(path)?;
            for number in 0_u64.. {
                if is_over.load(Ordering::Relaxed) {
                    break;
                }
                std::io::Write::write_all(&mut file, format!("{number:07}\n").as_bytes())?;
                if number % 10 == 0 {
                    thread::sleep(Duration::from_millis(1));
                }
            }
            Ok(())
        }
    });
    for round in 0..rounds(10) {
        let made = backup.make()?;
        let to = scratch.path().join(format!("new-{round}"));
        restore_to(&to, &file_of(&made), &key)?;
        let content = fs::read_to_string(to.join("messages/messages"))?;
        let whole = content.len() / 8 * 8;
        for (number, line) in content[..whole].lines().enumerate() {
            assert_eq!(line.parse::<usize>()?, number);
        }
    }
    is_over.store(true, Ordering::Relaxed);
    writer.join().map_err(|_| "the writer has ended")??;
    Ok(())
}

/// Two copies at once would write to one file.
#[test]
fn one_copy_is_made_at_a_time() -> TestResult {
    let scratch: Scratch = small_home()?;
    write(&scratch.home().join("large"), vec![1; 1_000_000])?;
    let (backup, _) = chosen(&scratch)?;
    let results: Vec<_> = thread::scope(|scope| {
        let threads: Vec<_> = (0..4).map(|_| scope.spawn(|| backup.make())).collect();
        threads
            .into_iter()
            .map(thread::ScopedJoinHandle::join)
            .collect()
    });
    let mut made = 0;
    for result in results {
        match result.map_err(|_| "ended")? {
            Ok(_) => made += 1,
            Err(cave_home_backup::BackupError::Busy) => {}
            Err(error) => return Err(error.into()),
        }
    }
    assert!(made >= 1);
    assert_eq!(crate::support::copies(&scratch.stick())?.len(), made);
    // A copy that another one was in the way of is no problem to tell of.
    assert_eq!(backup.status()?.problem, None);
    Ok(())
}
