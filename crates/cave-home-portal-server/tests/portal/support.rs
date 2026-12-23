// SPDX-License-Identifier: Apache-2.0
//! What the tests share: a data folder, and a home with its Portal in it.

use crate::client::{Browser, Client};
use cave_home_hub::{Home, HomeConfig};
use cave_home_portal_server::{DeviceAccess, Log, Portal, PortalConfig, PreparedPortal};
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::net::TcpListener;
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
        device_sign_in: DeviceAccess {
            address: "192.0.2.7".to_owned(),
            name: "lamps".to_owned(),
            password_file: "lamp-password.txt".to_owned(),
        },
        log: lines.log(),
    };
    (config, lines)
}

/// A home with its Portal, on a port of its own.
pub struct Hub {
    pub home: Home,
    pub portal: Portal,
    pub address: SocketAddr,
    pub lines: Lines,
}

impl Hub {
    /// Start the home that has its files in `folder`.
    pub async fn start(folder: &Path) -> Result<Self, TestError> {
        Self::start_on(TcpListener::bind("127.0.0.1:0").await?, folder)
    }

    /// [`start`](Self::start) with a listener that is there already.
    pub fn start_on(listener: TcpListener, folder: &Path) -> Result<Self, TestError> {
        let address = listener.local_addr()?;
        let (config, lines) = settings(folder);
        let prepared = PreparedPortal::prepare(config)?;
        let home = Home::start(HomeConfig {
            data_dir: folder.to_owned(),
        })?;
        Ok(Self {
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

    /// Stop the Portal, and then the home.
    pub async fn stop(self) -> TestResult {
        within(self.portal.stop()).await??;
        within(self.home.stop()).await??;
        Ok(())
    }
}
