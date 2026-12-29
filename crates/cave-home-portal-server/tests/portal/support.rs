// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a data folder, and a home with its Portal in it.

use crate::client::{Browser, Client};
use cave_home_hub::command::{Alarm, Fan, Lock};
use cave_home_hub::{
    Attributes, BoxFuture, Clock, Command, Control, ControlError, Home, HomeConfig, NewEntity,
};
use cave_home_portal_server::{
    DeviceAccess, EnergySource, Entrance, Log, NewDevices, Portal, PortalConfig, PreparedPortal,
};
use serde_json::Value;
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;
use tokio::net::TcpListener;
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

/// What `message` says besides `path`, in small letters. Whoever runs the tests
/// can have any words in the name of the folder for temporary files.
pub fn besides(path: &Path, message: &str) -> String {
    let path = path.display().to_string();
    assert!(message.contains(&path), "{message}");
    message.replace(&path, "").to_lowercase()
}

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A new, empty folder below the system's folder for temporary files, removed
/// when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-portal-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The lines the Portal had for the log.
#[derive(Clone, Default)]
pub struct Lines(Arc<Mutex<Vec<String>>>);

impl Lines {
    /// All of them so far.
    pub fn all(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn log(&self) -> Log {
        let lines = self.0.clone();
        Log::new(move |line| {
            let mut lines = lines.lock().unwrap_or_else(PoisonError::into_inner);
            lines.push(line.to_owned());
        })
    }
}

/// The settings of a Portal that has its files in `folder`, and what it says
/// to the log.
pub fn settings(folder: &Path) -> (PortalConfig, Lines) {
    let lines = Lines::default();
    let config = PortalConfig {
        data_dir: folder.to_owned(),
        name: None,
        device_sign_in: DeviceAccess {
            address: "192.0.2.7".to_owned(),
            name: "lamps".to_owned(),
            password_file: "lamp-password.txt".to_owned(),
        },
        log: lines.log(),
    };
    (config, lines)
}

/// What a device does when it is asked for something.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Does {
    /// It does it and reports its new state.
    AsAsked,
    /// It says that it was asked, and nothing else ever.
    Silently,
    /// It does not, for this reason.
    Nothing(&'static ControlError),
    /// It has no answer, not even that.
    NotAnswer,
}

/// A device that notes what it is asked for.
struct Device {
    home: Home,
    id: OnceLock<String>,
    does: Does,
    asked: UnboundedSender<Command>,
}

impl Control for Device {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let state = match command {
                Command::TurnOff(_) | Command::Fan(Fan::Off) => "off",
                Command::TurnOn(_) | Command::Fan(_) => "on",
                Command::Cover(_) => "open",
                Command::Lock(Lock::Lock, _) => "locked",
                Command::Lock(..) => "unlocked",
                Command::Climate(_) => "heat",
                Command::Activate(_) => "2026-12-24T08:00:00+00:00",
                Command::MediaPlayer(_) => "playing",
                Command::Alarm(Alarm::Disarm, _) => "disarmed",
                Command::Alarm(..) => "arming",
                _ => return Err(ControlError::NotSupported),
            };
            let _ = self.asked.send(command);
            match self.does {
                Does::AsAsked => {
                    if let Some(id) = self.id.get() {
                        let _ = self.home.report(id, state, Attributes::new());
                    }
                    Ok(())
                }
                Does::Silently => Ok(()),
                Does::Nothing(reason) => Err(reason.clone()),
                Does::NotAnswer => std::future::pending().await,
            }
        })
    }
}

/// A home with its Portal, on a port of its own.
pub struct Hub {
    pub home: Home,
    pub portal: Portal,
    pub address: SocketAddr,
    pub lines: Lines,
    /// What the people of the home type to sign in.
    pub password: String,
}

impl Hub {
    /// Start the home that has its files in `folder`.
    pub async fn start(folder: &Path) -> Result<Self, TestError> {
        Self::start_on(TcpListener::bind("127.0.0.1:0").await?, folder)
    }

    /// [`start`](Self::start) for a home that has this name.
    pub async fn start_called(name: Option<&str>, folder: &Path) -> Result<Self, TestError> {
        let (config, lines) = settings(folder);
        let name = name.map(str::to_owned);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        Self::start_with(listener, PortalConfig { name, ..config }, lines)
    }

    /// [`start`](Self::start) with a listener that is there already.
    pub fn start_on(listener: TcpListener, folder: &Path) -> Result<Self, TestError> {
        let (config, lines) = settings(folder);
        Self::start_with(listener, config, lines)
    }

    fn start_with(
        listener: TcpListener,
        config: PortalConfig,
        lines: Lines,
    ) -> Result<Self, TestError> {
        Self::start_through(listener, Entrance::default(), config, lines, None)
    }

    /// [`start`](Self::start) for a home that finds this.
    pub async fn start_finding(folder: &Path, look: NewDevices) -> Result<Self, TestError> {
        let (config, lines) = settings(folder);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let prepared = PreparedPortal::prepare(config)?.with_new_devices(look);
        Self::start_prepared(listener, prepared, folder, lines, None)
    }

    /// [`start`](Self::start) for a home that counts its energy.
    pub async fn start_counting(
        energy: Arc<dyn EnergySource>,
        folder: &Path,
    ) -> Result<Self, TestError> {
        let (config, lines) = settings(folder);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let data_dir = config.data_dir.clone();
        let prepared = PreparedPortal::prepare(config)?.with_energy(energy);
        let home = Home::start(HomeConfig { data_dir })?;
        Ok(Self {
            password: prepared.sign_in().password().to_owned(),
            portal: prepared.start(listener, home.clone()),
            home,
            address,
            lines,
        })
    }

    /// [`start_on`](Self::start_on) for a home that is reached in this way.
    pub fn start_behind(
        listener: TcpListener,
        entrance: Entrance,
        folder: &Path,
    ) -> Result<Self, TestError> {
        let (config, lines) = settings(folder);
        Self::start_through(listener, entrance, config, lines, None)
    }

    /// [`start`](Self::start) for a home that goes by `clock`.
    pub async fn start_by(clock: Clock, folder: &Path) -> Result<Self, TestError> {
        let (config, lines) = settings(folder);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        Self::start_through(listener, Entrance::default(), config, lines, Some(clock))
    }

    fn start_through(
        listener: TcpListener,
        entrance: Entrance,
        config: PortalConfig,
        lines: Lines,
        clock: Option<Clock>,
    ) -> Result<Self, TestError> {
        let folder = config.data_dir.clone();
        let prepared = PreparedPortal::prepare(config)?.with_entrance(entrance);
        Self::start_prepared(listener, prepared, &folder, lines, clock)
    }

    fn start_prepared(
        listener: TcpListener,
        prepared: PreparedPortal,
        folder: &Path,
        lines: Lines,
        clock: Option<Clock>,
    ) -> Result<Self, TestError> {
        let address = listener.local_addr()?;
        let data_dir = folder.to_owned();
        let home = Home::prepare(HomeConfig { data_dir })?;
        let home = match clock {
            Some(clock) => home.with_clock(clock).start(),
            None => home.start(),
        };
        Ok(Self {
            password: prepared.sign_in().password().to_owned(),
            portal: prepared.start(listener, home.clone()),
            home,
            address,
            lines,
        })
    }

    pub async fn client(&self) -> Result<Client, TestError> {
        Client::connect(self.address).await
    }

    pub const fn browser(&self, language: &'static str) -> Browser {
        Browser::new(self.address, language)
    }

    /// The browser of somebody who has signed in.
    pub async fn signed_in(&self, language: &'static str) -> Result<Browser, TestError> {
        let mut browser = self.browser(language);
        let answer = browser.try_to_sign_in("family", &self.password).await?;
        match answer.leads_to() {
            Some("/") => Ok(browser),
            _ => Err(format!("not signed in: {answer:?}").into()),
        }
    }

    /// Add a device of the kind `domain` and have it report `state`. Returns
    /// its id. One without a state has not reported yet.
    pub fn add(
        &self,
        domain: &str,
        name: &str,
        state: Option<(&str, Value)>,
    ) -> Result<String, TestError> {
        let id = self.home.add_entity(entity(domain, name), None)?;
        if let Some((state, attributes)) = state {
            self.report(&id, state, attributes)?;
        }
        Ok(id)
    }

    /// Add a device that can be switched and is `state`. Returns its id and
    /// what it is asked for.
    pub fn add_switched(
        &self,
        domain: &str,
        name: &str,
        state: &str,
        does: Does,
    ) -> Result<(String, UnboundedReceiver<Command>), TestError> {
        self.add_of("test", domain, name, state, does)
    }

    /// The same for a device of this `platform`.
    pub fn add_of(
        &self,
        platform: &str,
        domain: &str,
        name: &str,
        state: &str,
        does: Does,
    ) -> Result<(String, UnboundedReceiver<Command>), TestError> {
        let (sender, asked) = unbounded_channel();
        let device = Arc::new(Device {
            home: self.home.clone(),
            id: OnceLock::new(),
            does,
            asked: sender,
        });
        let id = self.home.add_entity(
            NewEntity {
                platform: platform.to_owned(),
                ..entity(domain, name)
            },
            Some(device.clone()),
        )?;
        device.id.set(id.clone())?;
        self.report(&id, state, Value::Object(serde_json::Map::new()))?;
        Ok((id, asked))
    }

    /// Have the device `id` report `state`, with an object of attributes.
    pub fn report(&self, id: &str, state: &str, attributes: Value) -> TestResult {
        let attributes: Attributes = serde_json::from_value(attributes)?;
        Ok(self.home.report(id, state, attributes)?)
    }

    /// Stop the Portal, and then the home.
    pub async fn stop(self) -> TestResult {
        within(self.portal.stop()).await??;
        within(self.home.stop()).await??;
        Ok(())
    }
}

/// A device of the platform `test`.
fn entity(domain: &str, name: &str) -> NewEntity {
    NewEntity {
        platform: "test".to_owned(),
        unique_id: format!("{domain} {name}"),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    }
}
