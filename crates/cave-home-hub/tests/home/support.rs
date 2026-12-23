// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a data folder, a home, and what a device family's
//! adapter would say about a lamp and do for it.

use cave_home_hub::{
    Attributes, BoxFuture, Clock, Command, Context, Control, ControlError, DeviceInfo, Event,
    EventOrigin, HassError, Home, HomeConfig, NewEntity,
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

/// A home with one room, whose id is `room`.
pub fn room(room: &str) -> Result<(Scratch, Home), TestError> {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    assert_eq!(home.areas().create(room)?.id, room);
    Ok((scratch, home))
}

/// Add the entity `id` to the only room of `home`. It says that it is `state`,
/// and what is in `looks`. Returns its id and what it is asked for.
pub fn add(
    home: &Home,
    id: &str,
    state: &str,
    looks: &Value,
) -> Result<(String, UnboundedReceiver<Command>), TestError> {
    let (domain, name) = id.split_once('.').ok_or("no id")?;
    let (control, asked) = notes();
    assert_eq!(home.add_entity(entity(domain, name, name), control)?, id);
    let looks = looks.as_object().into_iter().flatten();
    let looks = looks.map(|(name, value)| (name.clone(), value.clone()));
    home.report(id, state, looks.collect())?;
    let rooms = home.areas().list();
    let room = rooms.first().map(|room| room.id.as_str());
    home.entities().set_area(id, room)?;
    Ok((id.to_owned(), asked))
}

/// Call `service`, `light.turn_on` say, with `data`.
pub async fn call(home: &Home, service: &str, data: Value) -> Result<Option<Value>, HassError> {
    let (domain, service) = service.split_once('.').unwrap_or_default();
    let services = home.services();
    services
        .call(domain, service, Some(data), None, false)
        .await
}

/// A home with one device in it.
pub struct OneDevice {
    pub home: Home,
    pub id: String,
    /// What it is asked for.
    pub asked: UnboundedReceiver<Command>,
    _scratch: Scratch,
}

impl OneDevice {
    /// The device is a `domain`.
    pub fn new(domain: &str) -> Result<Self, TestError> {
        Self::by(Clock::system(), domain)
    }

    /// The same in a home that goes by `clock`.
    pub fn by(clock: Clock, domain: &str) -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        let home = Home::prepare(scratch.config())?.with_clock(clock).start();
        let (control, asked) = notes();
        let id = home.add_entity(entity(domain, "1", "Thing"), control)?;
        Ok(Self {
            home,
            id,
            asked,
            _scratch: scratch,
        })
    }

    /// The device says that it is `state`, and what is in `looks`.
    pub fn says(&self, state: &str, looks: &Value) -> TestResult {
        let looks = looks.as_object().into_iter().flatten();
        let looks = looks.map(|(name, value)| (name.clone(), value.clone()));
        Ok(self.home.report(&self.id, state, looks.collect())?)
    }

    /// Call `service` of its domain with `data` for it.
    pub async fn call(&self, service: &str, data: &Value) -> Result<(), HassError> {
        let domain = self.id.split_once('.').map_or("", |(domain, _)| domain);
        let mut data = data.clone();
        data["entity_id"] = self.id.as_str().into();
        let services = self.home.services();
        let answer = services.call(domain, service, Some(data), None, false);
        answer.await.map(drop)
    }

    /// The same. Returns the one thing the device was asked for.
    pub async fn asks(&mut self, service: &str, data: &Value) -> Result<Command, TestError> {
        self.call(service, data).await?;
        let command = self.asked.try_recv()?;
        assert!(self.asked.is_empty(), "{service} {data}: there is more");
        Ok(command)
    }

    /// The same for a call that is refused, without the device being asked.
    /// Returns why.
    pub async fn refuses(&self, service: &str, data: &Value) -> Result<String, TestError> {
        let answer = self.call(service, data).await;
        assert!(self.asked.is_empty(), "{service} {data}: it was asked");
        match answer {
            Ok(()) => Err(format!("{service} {data} was not refused").into()),
            Err(HassError::ServiceValidationError(why) | HassError::Other(why)) => Ok(why),
            Err(other) => Err(format!("{service} {data}: {other}").into()),
        }
    }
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
