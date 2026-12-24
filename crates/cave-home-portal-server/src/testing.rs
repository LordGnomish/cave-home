// SPDX-License-Identifier: Apache-2.0
//! What the unit tests share: a folder, the lines of a log, and a home with
//! its pages and without a port. The tests of a whole Portal are in tests/.

use crate::connection;
use crate::door::Peer;
use crate::guests::Room;
use crate::portal::{Ending, PreparedPortal, Show};
use crate::sessions::Cookie;
use crate::settings::{DeviceAccess, Log, PortalConfig};
use cave_home_hub::{
    Attributes, BoxFuture, Clock, Command, Control, ControlError, Home, HomeConfig, NewEntity,
    PreparedHome,
};
use parking_lot::Mutex;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use tokio::io::{DuplexStream, duplex};
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A folder of its own for a test, removed when it is over.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-portal-unit-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The lines for the log.
#[derive(Clone, Default)]
pub struct Lines(Arc<Mutex<Vec<String>>>);

impl Lines {
    pub fn log(&self) -> Log {
        let lines = self.0.clone();
        Log::new(move |line| lines.lock().push(line.to_owned()))
    }

    /// Those since this was asked last.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock())
    }
}

/// A device that has no answer.
struct Silent;

impl Control for Silent {
    fn command(&self, _command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(std::future::pending())
    }
}

/// A home with its pages.
pub struct Hub {
    pub home: Home,
    pub show: Show,
    /// What the log was told.
    pub lines: Lines,
    pub folder: Folder,
}

/// A connection to a [`Hub`] that is only in memory.
pub struct Connection {
    /// The end of the browser.
    pub browser: DuplexStream,
    /// The hub talks to the browser until this is done.
    pub serving: JoinHandle<()>,
    /// The Portal stops when this says so.
    pub close: watch::Sender<bool>,
}

impl Hub {
    pub fn new() -> Result<Self, TestError> {
        Self::prepared(|home| home)
    }

    /// A home that goes by this clock.
    pub fn by_the_clock(clock: Clock) -> Result<Self, TestError> {
        Self::prepared(|home| home.with_clock(clock))
    }

    fn prepared(set: impl FnOnce(PreparedHome) -> PreparedHome) -> Result<Self, TestError> {
        let folder = Folder::new()?;
        let lines = Lines::default();
        let prepared = PreparedPortal::prepare(PortalConfig {
            data_dir: folder.path().to_owned(),
            name: None,
            device_sign_in: DeviceAccess {
                address: "192.0.2.7".to_owned(),
                name: "lamps".to_owned(),
                password_file: "lamp-password.txt".to_owned(),
            },
            log: lines.log(),
        })?;
        let home = Home::prepare(HomeConfig {
            data_dir: folder.path().to_owned(),
        })?;
        let home = set(home).start();
        Ok(Self {
            show: prepared.show(home.clone()),
            home,
            lines,
            folder,
        })
    }

    /// The cookie of a browser that is signed in.
    pub fn signed_in(&self) -> std::io::Result<Cookie> {
        let cookie = Cookie::new()?;
        self.show.site.sessions.begin(&cookie, &[]);
        Ok(cookie)
    }

    /// Add a lamp that is off and has no answer. Returns its id.
    pub fn add_lamp(&self, name: &str) -> Result<String, TestError> {
        self.add_silent("light", name, "off")
    }

    /// The same for any device of the kind `domain`, which is `state`.
    pub fn add_silent(&self, domain: &str, name: &str, state: &str) -> Result<String, TestError> {
        self.add(domain, name, state, Some(Arc::new(Silent)))
    }

    /// The same for one that the home has no way to ask, and knows it at once.
    pub fn add_mute(&self, domain: &str, name: &str, state: &str) -> Result<String, TestError> {
        self.add(domain, name, state, None)
    }

    fn add(
        &self,
        domain: &str,
        name: &str,
        state: &str,
        control: Option<Arc<dyn Control>>,
    ) -> Result<String, TestError> {
        let device = NewEntity {
            platform: "test".to_owned(),
            unique_id: name.to_owned(),
            domain: domain.to_owned(),
            name: name.to_owned(),
            device: None,
        };
        let id = self.home.add_entity(device, control)?;
        self.home.report(&id, state, Attributes::new())?;
        Ok(id)
    }

    /// Connect a browser. While it does not read, `room` bytes fit into the
    /// connection.
    pub fn connect(&self, room: usize) -> Connection {
        let (browser, stream) = duplex(room);
        let (close, closing) = Ending::new();
        let peer = Peer {
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            is_encrypted: false,
        };
        let (door, room) = (self.show.door(), Arc::new(Room::new()));
        Connection {
            browser,
            serving: tokio::spawn(connection::serve(stream, peer, door, room, closing)),
            close,
        }
    }
}
