// SPDX-License-Identifier: Apache-2.0
//! What the program that starts the home says to the Portal.

use cave_home_portal::newcomer::Search;
use parking_lot::Mutex;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

/// The settings of the Portal.
#[derive(Debug, Clone)]
pub struct PortalConfig {
    /// The data folder. The Portal keeps two files in it: the sign-in for the
    /// people of the home, `portal-sign-in.txt`, and who is signed in,
    /// `portal-sessions.json`.
    pub data_dir: PathBuf,
    /// What somebody who lives there calls the home. It is above every page and
    /// in the title of its tab. Without a name, or with nothing but blanks, the
    /// pages say "Our home" in the language of whoever reads them.
    pub name: Option<String>,
    /// What a person enters in a device, for the page of a home that has none
    /// yet.
    pub device_sign_in: DeviceAccess,
    /// Where the lines for the log go.
    pub log: Log,
}

/// What a person enters in the settings of a device, so that it finds the home
/// and may come in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceAccess {
    /// The address of the hub in the network of the home, as a person types
    /// it: `192.0.2.10`, never `0.0.0.0`.
    pub address: String,
    /// The name every device signs in with.
    pub name: String,
    /// The name of the file on the hub that has the password. The password
    /// itself is on no page.
    pub password_file: String,
}

/// The address of the hub in the network of the home.
///
/// It can change while the Portal runs: the router was later than the hub after
/// a power cut, or has given it another one. Every clone is about the same
/// Portal.
#[derive(Debug, Clone)]
pub struct HubAddress(Arc<Mutex<String>>);

impl HubAddress {
    pub(crate) fn new(address: String) -> Self {
        Self(Arc::new(Mutex::new(address)))
    }

    /// It is `address` from now on. The next page that is loaded says so.
    pub fn is_now(&self, address: String) {
        *self.0.lock() = address;
    }

    pub(crate) fn get(&self) -> String {
        self.0.lock().clone()
    }
}

/// Says what the hub has found and is not in the home yet.
///
/// Somebody is asked each time the page is opened, so what is on it is true at that
/// moment.
#[derive(Clone)]
pub struct NewDevices(Arc<dyn Fn() -> io::Result<Search> + Send + Sync>);

impl NewDevices {
    /// `look` may read a file: it is called where that keeps nobody waiting. Its error
    /// is a sentence for the log.
    pub fn new(look: impl Fn() -> io::Result<Search> + Send + Sync + 'static) -> Self {
        Self(Arc::new(look))
    }

    pub(crate) async fn look(&self) -> io::Result<Search> {
        let look = self.0.clone();
        let search = tokio::task::spawn_blocking(move || look()).await;
        search.map_err(io::Error::other)?
    }
}

impl Default for NewDevices {
    /// For a home that does not look.
    fn default() -> Self {
        Self::new(|| Ok(Search::Off))
    }
}

impl fmt::Debug for NewDevices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewDevices").finish_non_exhaustive()
    }
}

/// Takes what the Portal has to say to the person at the hub, a line at a
/// time and without an end of line.
///
/// Nothing of the household's is in a line: no name of a person, no state, no
/// password and no code. When a device could not do what somebody has asked it
/// for, the line has its id, as everything else in the log of a home and every
/// rule has it: nobody could look for the reason otherwise.
#[derive(Clone)]
pub struct Log(Arc<dyn Fn(&str) + Send + Sync>);

impl Log {
    /// `line` is called for every line, from any thread. It is to be quick.
    pub fn new(line: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self(Arc::new(line))
    }

    /// Say `line`.
    pub(crate) fn line(&self, line: &str) {
        (self.0)(line);
    }
}

impl fmt::Debug for Log {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Log").finish_non_exhaustive()
    }
}
