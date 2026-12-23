// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a data folder, a home, and what a device family's
//! adapter would say about a lamp and do for it.

use cave_home_hub::{
    Attributes, BoxFuture, Command, Context, Control, ControlError, DeviceInfo, Event, EventOrigin,
    Home, HomeConfig, NewEntity,
};
use serde_json::Value;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::timeout;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step. No test expects one to be quick.
pub const WAIT: Duration = Duration::from_secs(60);

/// Take `step`, or fail the test when it is not done within [`WAIT`].
pub async fn within<F: Future>(step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("not within {} seconds", WAIT.as_secs()).into())
}

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder below the system's folder for temporary files, removed
/// when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-hub-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The settings of a home that has its data in this folder.
    pub fn config(&self) -> HomeConfig {
        HomeConfig {
            data_dir: self.0.clone(),
        }
    }

    /// Start a home that has its data in this folder.
    pub fn home(&self) -> Result<Home, TestError> {
        Ok(Home::start(self.config())?)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An entity of the platform `test`.
pub fn entity(domain: &str, unique_id: &str, name: &str) -> NewEntity {
    NewEntity {
        platform: "test".to_owned(),
        unique_id: unique_id.to_owned(),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    }
}

/// The device that the platform `test` knows as `id`.
pub fn device(id: &str) -> DeviceInfo {
    DeviceInfo {
        identifiers: vec![("test".to_owned(), id.to_owned())],
        ..DeviceInfo::default()
    }
}

/// Attributes of a state.
pub fn attributes<const N: usize>(pairs: [(&str, Value); N]) -> Attributes {
    pairs
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// A device that notes what it is asked for, and does not report it.
struct Notes(UnboundedSender<Command>);

impl Control for Notes {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let noted = self.0.send(command);
        Box::pin(async move {
            noted.map_err(|_| ControlError::Unreachable("the test is over".to_owned()))
        })
    }
}

/// The way to a device, and what it is asked for.
pub fn notes() -> (Option<Arc<dyn Control>>, UnboundedReceiver<Command>) {
    let (sender, asked) = unbounded_channel();
    (Some(Arc::new(Notes(sender))), asked)
}

/// Wait until the automation `id` has run `times` times and can run again.
///
/// In Home Assistant an automation runs once at a time (`mode: single`), so a
/// button that is pressed before that may have been pressed for nothing. The
/// device has been asked a little earlier.
pub async fn has_run(home: &Home, id: &str, times: u64) -> TestResult {
    within(async {
        loop {
            let run = home.automations().get(id).map(|rule| rule.run_count);
            // A run is counted in its last step, which may not be over yet.
            next_step(home).await?;
            if run == Some(times) {
                return Ok(());
            }
        }
    })
    .await?
}

/// Wait until the home is done with what it is doing at the moment: it has one
/// thread, and a new task has its turn after that.
pub async fn next_step(home: &Home) -> TestResult {
    let (sender, mut done) = unbounded_channel();
    let start = move |_: &Event| {
        let sender = sender.clone();
        tokio::spawn(async move { sender.send(()) });
    };
    let _listening = home.bus().async_listen_dyn("test", Arc::new(start));
    let (origin, context) = (EventOrigin::Local, Context::new());
    home.bus()
        .fire(Event::new("test".to_owned(), Value::Null, origin, context));
    done.recv().await.ok_or_else(|| "the home has ended".into())
}
