// SPDX-License-Identifier: Apache-2.0
//! A `UniFi` console in the home: who is at home, who rings, what the cameras
//! see, and which door is open.
//!
//! [`Unifi::start`] connects to the console, brings what it knows into the
//! home, keeps it up to date and passes on what the home asks for, until
//! [`Unifi::stop`]. A console that is not there at the start is waited for.
//!
//! ```no_run
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_unifi::Credentials;
//! use cave_home_unifi::home::{Unifi, UnifiConfig};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let folder: std::path::PathBuf = "/var/lib/cave-home".into();
//! let home = Home::start(HomeConfig { data_dir: folder.clone() })?;
//! let sign_in = Credentials::password("home", "the password of that account");
//! let unifi = Unifi::start(UnifiConfig::new(folder, "192.0.2.1", sign_in), &home)?;
//! // `home.states()` has the phones, cameras and doors a moment later.
//! let picture = unifi.pictures().take("camera.front_door").await?;
//! println!("a picture of {} bytes", picture.jpeg.len());
//! // Who relies on something stops before it.
//! unifi.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What the home gets
//!
//! | platform | domain | what |
//! |---|---|---|
//! | `unifi` | `device_tracker` | each phone in [`NetworkSettings::follow`], `home` or `not_home`. It has left when nothing was heard of it for [`NetworkSettings::away_after`]. |
//! | | `switch` | each Wi-Fi for guests, if [`NetworkSettings::guest_wifi`] says so; the network access of each device in [`NetworkSettings::pausable`] |
//! | `unifiprotect` | `camera` | each camera: `recording`, `idle`, or not available |
//! | | `event` | the doorbell, `ring` |
//! | | `binary_sensor` | movement, and a person, a vehicle or an animal that a camera has recognised |
//! | | `select`, `switch` | when a camera records, and its privacy (with a name and a password only) |
//! | `unifi_access` | `lock` | each door, `locked` or `unlocked`. `lock.unlock` and `lock.open` open it for a moment. |
//! | | `binary_sensor` | whether the door stands open, if it has a sensor for that |
//! | | `event` | who was let in and who was not; the doorbell |
//!
//! Names, unique ids, attributes and classes are those of Home Assistant,
//! unless the module says otherwise. The releases of it and of all other
//! sources stand in one place, the `parity.manifest.toml` of this crate.
//!
//! # Who is followed
//!
//! Nobody, until the settings name a phone ([`NetworkSettings::follow`]). To be
//! on the Wi-Fi is not to agree to that. [`on_the_wifi`] shows a person whom there
//! is to choose from. Of every other device the home keeps
//! nothing: it is not in its states, nor in [`FILE_NAME`], nor in the log.
//! Whoever is taken out of the settings is gone with the next start, and
//! [`forget`] is for a home without a console. A home that wants no more than the
//! switch for the guests does not even ask who is there.
//!
//! # When the console is away
//!
//! The home keeps the last states for five seconds. After that they are not
//! available until the console is back, and are looked at anew then. Whoever
//! was at home has the whole delay to be heard of again, so the restart of a
//! console does not empty the house.
//!
//! An `event` that comes back is `unknown` until something happens again, as
//! everything is that has not reported yet. Home Assistant shows the last time
//! again; a rule that starts whenever the state of the doorbell changes would
//! take that for somebody who rings. So such a rule needs one more line below
//! its `entity_id`, for the console that comes back and for the start of the
//! home: `not_to: [unavailable, unknown]`.
//!
//! # The certificate
//!
//! A console has made its certificate itself. It is remembered at the first
//! connection, in [`FILE_NAME`] in the data folder, and nothing else is
//! accepted from then on; or it is the one in [`UnifiConfig::certificate`].

mod access;
mod address;
mod choosing;
mod console;
mod hands;
mod line;
mod memory;
mod network;
mod pictures;
mod protect;
mod report;
mod shown;
mod words;

pub use access::MAX_DOORS;
pub use address::{MacAddress, NoMacAddress};
pub use choosing::on_the_wifi;
pub use memory::{FILE_NAME, remembered_certificate};
pub use network::LONGEST_AWAY_AFTER;
pub use pictures::{Picture, PictureError, Pictures};
pub use protect::MAX_CAMERAS;
pub use report::{LineStatus, Trouble};
pub use words::Language;

use crate::access::{AccessClient, AccessConfig};
use crate::auth::Credentials;
use crate::console::{Console, ConsoleKind, NoAddress};
use crate::error::UnifiError;
use crate::tls::Fingerprint;
use access::{AccessSide, AccessWire};
use cave_home_hub::{ControlError, Home};
use cave_home_unifi_network::AWAY_AFTER;
use console::{Gate, Station};
use hands::Hands;
use line::{Line, Side, Wire};
use memory::Memory;
use network::{NetworkSide, NetworkWire};
use protect::{ProtectSide, ProtectWire};
use report::{Application, Report};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

/// What the home has to know about the console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiConfig {
    /// The data folder of the home. The adapter keeps [`FILE_NAME`] in it.
    pub data_dir: PathBuf,
    /// The language of the names.
    pub language: Language,
    /// The address or the name of the console in the network of the home, with
    /// a port behind a colon if it is another one than usual.
    pub address: String,
    /// `UniFi` OS, unless it is a controller from before that.
    pub kind: ConsoleKind,
    /// An API key, or the name and the password of a local account.
    pub sign_in: Credentials,
    /// The certificate the console has to have. Without it the first one is
    /// remembered.
    pub certificate: Option<Fingerprint>,
    /// `None` if the home is to know nothing about the network.
    pub network: Option<NetworkSettings>,
    /// Whether there are cameras.
    pub protect: bool,
    /// `None` if there are no doors.
    pub access: Option<AccessSettings>,
}

impl UnifiConfig {
    /// A console with Network and Protect, and without doors.
    #[must_use]
    pub fn new(
        data_dir: impl Into<PathBuf>,
        address: impl Into<String>,
        sign_in: Credentials,
    ) -> Self {
        Self {
            data_dir: data_dir.into(),
            language: Language::default(),
            address: address.into(),
            kind: ConsoleKind::UnifiOs,
            sign_in,
            certificate: None,
            network: Some(NetworkSettings::default()),
            protect: true,
            access: None,
        }
    }
}

/// A device in the network that the settings name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// What the home calls it, whatever the console does: `Mira's phone`.
    pub name: String,
    pub address: MacAddress,
}

/// What the home shows of the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkSettings {
    /// The site, if the console has several.
    pub site: String,
    /// The phones that say who is at home, on whatever Wi-Fi they are. It can
    /// be anything that somebody carries, and also a device with a cable. The
    /// home follows nobody else, and nobody at all if this is empty.
    pub follow: Vec<Device>,
    /// How long a phone may be silent before it has left: [`LONGEST_AWAY_AFTER`] at
    /// most.
    pub away_after: Duration,
    /// The devices that can be paused: the tablet of a child.
    pub pausable: Vec<Device>,
    /// The Wi-Fi networks for guests that can be switched: those that the console
    /// marks as such, and these by name as well. `None` if there is to be no
    /// switch for any of them.
    pub guest_wifi: Option<Vec<String>>,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            site: "default".to_owned(),
            follow: Vec::new(),
            away_after: AWAY_AFTER,
            pausable: Vec::new(),
            guest_wifi: Some(Vec::new()),
        }
    }
}

/// How the home reaches the doors.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessSettings {
    /// The token made in the settings of Access. It is another one than the
    /// key of the console.
    pub token: String,
    /// The port of Access.
    pub port: u16,
    /// The certificate on that port, which is not that of the console. Without
    /// it the first one is remembered.
    pub certificate: Option<Fingerprint>,
}

impl AccessSettings {
    /// Access at the usual port of the console.
    #[must_use]
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            port: crate::access::api::DEFAULT_ACCESS_PORT,
            certificate: None,
        }
    }
}

/// Without the token.
impl fmt::Debug for AccessSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccessSettings")
            .field("port", &self.port)
            .field("certificate", &self.certificate)
            .finish_non_exhaustive()
    }
}

/// Why nothing was started. The sentences are for the person at the hub.
#[derive(Debug, Error)]
pub enum StartError {
    #[error(transparent)]
    Address(#[from] NoAddress),
    #[error(
        "what your home remembers of your UniFi console in `{}` cannot be read ({reason}) — put a \
         saved copy back, or delete the file: your home then takes the console it finds for \
         yours",
        path.display()
    )]
    Memory { path: PathBuf, reason: io::Error },
    #[error("this computer cannot make a safe connection to your UniFi console ({0})")]
    Connection(String),
}

/// Have `home` forget everybody whom it has followed.
///
/// There is no console in its settings any more. What it keeps in `folder` about
/// them goes as well. The cameras and doors stay in the home with their names, as
/// every other device does.
///
/// # Errors
/// [`StartError::Memory`]
pub fn forget(home: &Home, folder: &Path) -> Result<(), StartError> {
    let memory = Memory::open(folder)?;
    if network::remove_others(home, &memory, None).is_ok() {
        memory.save();
    }
    Ok(())
}

/// How the connections are, `None` for what the home is not to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnifiStatus {
    pub network: Option<LineStatus>,
    pub protect: Option<LineStatus>,
    pub access: Option<LineStatus>,
}

/// A console in the home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later. There is one in a home.
#[derive(Debug)]
pub struct Unifi {
    stop: watch::Sender<bool>,
    lines: Vec<JoinHandle<()>>,
    network: Option<watch::Receiver<LineStatus>>,
    protect: Option<watch::Receiver<LineStatus>>,
    access: Option<watch::Receiver<LineStatus>>,
    rest: Rest,
}

/// What is not a line.
struct Rest {
    memory: Arc<Memory>,
    hands: Hands,
    pictures: Pictures,
}

impl fmt::Debug for Rest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("..")
    }
}

/// What all lines are started with.
struct Start {
    runtime: Handle,
    stop: watch::Receiver<bool>,
    address: String,
    lines: Vec<JoinHandle<()>>,
}

impl Start {
    fn line<W: Wire, S: Side<All = W::All> + 'static>(
        &mut self,
        application: Application,
        gate: &Gate,
        wire: Arc<W>,
        side: S,
        look: Arc<Notify>,
    ) -> watch::Receiver<LineStatus> {
        let report = Report::new(
            application,
            self.address.clone(),
            gate.certificate.clone(),
            gate.file(),
        );
        let status = report.status.subscribe();
        let line = Line {
            wire,
            side,
            look,
            stop: self.stop.clone(),
            report,
        };
        self.lines.push(self.runtime.spawn(line.run()));
        status
    }
}

impl Unifi {
    /// Connect to the console of `config`, and keep `home` up to date.
    ///
    /// It has to be called on a tokio runtime, and runs there. It does not wait
    /// for the console: [`status`](Self::status) says how the connection is.
    ///
    /// # Errors
    /// The address is none, or [`FILE_NAME`] cannot be used.
    pub fn start(config: UnifiConfig, home: &Home) -> Result<Self, StartError> {
        let console = Console::at(&config.address, config.kind)?;
        let memory = Arc::new(Memory::open(&config.data_dir)?);
        let (stop, stopped) = watch::channel(false);
        let mut start = Start {
            runtime: Handle::current(),
            stop: stopped.clone(),
            address: config.address.clone(),
            lines: Vec::new(),
        };
        let hands = Hands::new(start.runtime.clone(), stopped);
        let language = config.language;

        let host = console.host().to_owned();
        let gate = |place: String, given| Gate::new(place, given, memory.clone());
        let gate_of_console = gate(console.place(), config.certificate)?;
        let station = Station::new(console, config.sign_in, gate_of_console)?;
        let station = Arc::new(station);
        let protect = config
            .protect
            .then(|| Arc::new(ProtectWire::new(station.clone())));
        let pictures = Pictures::new(protect.clone(), hands.clone());
        // Before anything is started, so that an error leaves nothing behind.
        let access = match config.access {
            Some(settings) => {
                let reached = AccessConfig::new(host, settings.token).with_port(settings.port);
                let gate = gate(reached.place(), settings.certificate)?;
                let client = AccessClient::new(reached, gate.transport()?);
                Some(Arc::new(AccessWire::new(client, gate)))
            }
            None => None,
        };

        // The console may be away. Whoever does not stand in the settings any more
        // is gone all the same.
        if network::remove_others(home, &memory, config.network.as_ref()).is_ok() {
            station.gate.keep();
        }

        let network = config.network.map(|settings| {
            let look = Arc::new(Notify::new());
            let wire = Arc::new(NetworkWire::new(station.clone(), &settings));
            let follows_somebody = !settings.follow.is_empty();
            let side = NetworkSide::new(
                home.clone(),
                settings,
                language,
                memory.clone(),
                wire.clone(),
                hands.clone(),
                look.clone(),
            );
            let application = Application::Network { follows_somebody };
            start.line(application, &station.gate, wire, side, look)
        });
        let protect = protect.map(|wire| {
            let side = ProtectSide::new(
                home.clone(),
                language,
                memory.clone(),
                wire.clone(),
                hands.clone(),
                pictures.clone(),
            );
            start.line(
                Application::Protect,
                &station.gate,
                wire,
                side,
                Arc::default(),
            )
        });
        let access = access.map(|wire| {
            let side = AccessSide::new(home.clone(), language, wire.clone(), hands.clone());
            let gate = &wire.clone().gate;
            start.line(Application::Access, gate, wire, side, Arc::default())
        });
        Ok(Self {
            stop,
            lines: start.lines,
            network,
            protect,
            access,
            rest: Rest {
                memory,
                hands,
                pictures,
            },
        })
    }

    /// How the connections are.
    #[must_use]
    pub fn status(&self) -> UnifiStatus {
        let now = |status: &Option<watch::Receiver<LineStatus>>| {
            status.as_ref().map(|status| *status.borrow())
        };
        UnifiStatus {
            network: now(&self.network),
            protect: now(&self.protect),
            access: now(&self.access),
        }
    }

    /// Pictures of the moment from the cameras.
    #[must_use]
    pub fn pictures(&self) -> Pictures {
        self.rest.pictures.clone()
    }

    /// Stop, and wait until nothing of it runs any more. What the home has of
    /// the console stays there and is not available.
    ///
    /// If the home has stopped before, it has ended by itself or ends now.
    pub async fn stop(self) {
        self.stop.send_replace(true);
        for line in self.lines {
            if let Err(error) = line.await {
                tracing::error!(
                    target: "cave_home_unifi",
                    "a connection has ended: {error} — start your home again"
                );
            }
        }
        self.rest.hands.rest().await;
        let memory = self.rest.memory;
        // It waits for the disk.
        let _ = tokio::task::spawn_blocking(move || memory.save()).await;
    }
}

/// The error of a command, in the words of the home. A console that has said
/// no can be reached.
fn refusal(error: &UnifiError) -> ControlError {
    let unsuitable = |why: &str| ControlError::Unsuitable(why.to_owned());
    let unreachable = |why: &str| ControlError::Unreachable(why.to_owned());
    match error {
        UnifiError::InvalidArgument(why) => unsuitable(why),
        UnifiError::Login(_)
        | UnifiError::SecondFactor
        | UnifiError::NoSuchSite(_)
        | UnifiError::Unauthorized(_)
        | UnifiError::Forbidden(_) => unsuitable(
            "your UniFi console does not allow that with the account or the key it was given",
        ),
        UnifiError::Http { status, .. } if *status < 500 => {
            unsuitable("your UniFi console has refused")
        }
        UnifiError::RateLimited { .. } => {
            unreachable("your UniFi console has too much to do, try it again in a moment")
        }
        _ => unreachable("your UniFi console does not answer"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_console_that_has_answered_can_be_reached() {
        let cannot = "cannot be reached";
        let why = "the camera records as all others do";
        let refused = refusal(&UnifiError::InvalidArgument(why.to_owned()));
        assert_eq!(refused.to_string(), why);
        for error in [
            UnifiError::Login(String::new()),
            UnifiError::SecondFactor,
            UnifiError::NoSuchSite(String::new()),
            UnifiError::Unauthorized(String::new()),
            UnifiError::Forbidden(String::new()),
            UnifiError::from_status(400, ""),
        ] {
            let refused = refusal(&error).to_string();
            assert!(!refused.contains(cannot), "{error}: {refused}");
        }
        for error in [
            UnifiError::Transport(String::new()),
            UnifiError::from_status(502, ""),
            UnifiError::from_status(429, ""),
        ] {
            let refused = refusal(&error).to_string();
            assert!(refused.contains(cannot), "{error}: {refused}");
        }
    }
}
