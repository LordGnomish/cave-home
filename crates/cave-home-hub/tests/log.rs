// SPDX-License-Identifier: Apache-2.0
//! What a home says in the log while it runs, in a process of its own: whoever
//! listens there hears every home of the process.

use cave_home_hub::{FILE_NAME, Home, HomeConfig};
use std::fmt;
use std::fs;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// Upper bound for any single step. No test expects one to be quick.
const WAIT: Duration = Duration::from_secs(60);

/// Passes on every line.
struct Log(Mutex<Sender<String>>);

struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for Log {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn event(&self, event: &Event<'_>) {
        let mut line = Line(String::new());
        event.record(&mut line);
        let lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = lines.send(line.0);
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

/// The lines of the process from now on.
fn listen() -> Result<Receiver<String>, tracing::subscriber::SetGlobalDefaultError> {
    let (sender, lines) = channel();
    tracing::subscriber::set_global_default(Log(Mutex::new(sender)))?;
    Ok(lines)
}

/// The disk of a hub is full for a while, and nobody changes anything more.
#[test]
fn what_could_not_be_saved_is_saved_as_soon_as_it_is_possible() -> TestResult {
    let lines = listen()?;
    let name = format!("cave-home-hub-log-{}", std::process::id());
    let scratch = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&scratch);
    let (data_dir, aside) = (scratch.join("home"), scratch.join("aside"));
    let home = Home::start(HomeConfig {
        data_dir: data_dir.clone(),
    })?;
    // Nothing can be written: something else is in the place of the folder.
    fs::rename(&data_dir, &aside)?;
    fs::write(&data_dir, "")?;
    home.areas().create("Kitchen")?;
    let said = lines.recv_timeout(WAIT)?;
    assert!(
        said.starts_with("the names and rooms are not saved yet: "),
        "{said}"
    );

    fs::remove_file(&data_dir)?;
    fs::rename(&aside, &data_dir)?;
    let begun = Instant::now();
    let path = data_dir.join(FILE_NAME);
    while !fs::read_to_string(&path).is_ok_and(|text| text.contains("Kitchen")) {
        if begun.elapsed() > WAIT {
            return Err("the room is not in the file".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        lines.recv_timeout(WAIT)?,
        "the names and rooms are saved now"
    );
    assert_eq!(lines.try_iter().count(), 0);
    drop(home);
    fs::remove_dir_all(&scratch)?;
    Ok(())
}
