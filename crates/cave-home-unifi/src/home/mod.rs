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
//! | `unifi` | `device_tracker` | each phone on the Wi-Fi, `home` or `not_home`. It has left when nothing was heard of it for [`NetworkSettings::away_after`]. |
//! | | `switch` | each Wi-Fi for guests; the network access of each device in [`NetworkSettings::pausable`] |
//! | `unifiprotect` | `camera` | each camera: `recording`, `idle`, or not available |
//! | | `event` | the doorbell, `ring` |
//! | | `binary_sensor` | movement, and a person, a vehicle or an animal that a camera has recognised |
//! | | `select`, `switch` | when a camera records, and its privacy (with a name and a password only) |
//! | `unifi_access` | `lock` | each door, `locked` or `unlocked`. `lock.unlock` and `lock.open` open it for a moment. |
//! | | `binary_sensor` | whether the door stands open, if it has a sensor for that |
//! | | `event` | who was let in and who was not; the doorbell |
//!
//! Names, unique ids, attributes and classes are those of Home Assistant,
//! release 2026.5.2, unless the module says otherwise.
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
//! take that for somebody who rings, and a home cannot leave it out yet
//! (`not_from`). So such a rule needs one condition, for the console that comes
//! back and for the start of the home:
//! `{{ states('event.front_door_doorbell') not in ['unknown', 'unavailable'] }}`.
//!
//! # The certificate
//!
//! A console has made its certificate itself. It is remembered at the first
//! connection, in [`FILE_NAME`] in the data folder, and nothing else is
//! accepted from then on; or it is the one in [`UnifiConfig::certificate`].

mod access;
mod console;
mod hands;
mod line;
mod memory;
mod network;
mod pictures;
mod protect;
mod report;
mod services;
mod shown;
mod words;

pub use access::MAX_DOORS;
pub use memory::FILE_NAME;
pub use network::MAX_PHONES;
pub use pictures::{Picture, PictureError, Pictures};
pub use protect::MAX_CAMERAS;
pub use report::{LineStatus, Trouble};
pub use words::Language;

use crate::access::{AccessClient, AccessConfig};
use crate::auth::Credentials;
use crate::console::{Console, ConsoleKind};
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
use services::{Services, Ways};
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

/// What the home has to know about the console.
#[derive(Debug, Clone)]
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

/// What the home shows of the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkSettings {
    /// The site, if the console has several.
    pub site: String,
    /// How long a phone may be silent before it has left.
    pub away_after: Duration,
    /// The Wi-Fi networks whose phones are shown, by name. All but those for
    /// guests if it is empty.
    pub wifi: Vec<String>,
    /// The devices that say who is at home, by MAC address, also those with a
    /// cable. Without it, every device on the Wi-Fi that is no guest.
    pub devices: Option<Vec<String>>,
    /// The devices that can be paused, by MAC address: the tablet of a child.
    pub pausable: Vec<String>,
    /// The Wi-Fi networks for guests by name, if the console does not mark
    /// them as such.
    pub guest_wifi: Vec<String>,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            site: "default".to_owned(),
            away_after: AWAY_AFTER,
            wifi: Vec::new(),
            devices: None,
            pausable: Vec::new(),
            guest_wifi: Vec::new(),
        }
    }
}

impl NetworkSettings {
    /// With the addresses as the console writes them.
    fn tidy(mut self) -> Self {
        let devices = self.devices.iter_mut().flatten();
        for address in devices.chain(&mut self.pausable) {
            *address = address.trim().to_ascii_lowercase().replace('-', ":");
        }
        self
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
    #[error(
        "`{0}` is no address of a UniFi console — write it as `192.0.2.1` or `console.example.net`"
    )]
    Address(String),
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
    services: Services,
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
    memory: Arc<Memory>,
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
            self.memory.path().to_owned(),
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
        let (host, port) = place(&config.address)?;
        let port = port.unwrap_or_else(|| config.kind.default_port());
        let memory = Arc::new(Memory::open(&config.data_dir)?);
        let (stop, stopped) = watch::channel(false);
        let mut start = Start {
            runtime: Handle::current(),
            stop: stopped.clone(),
            address: config.address.clone(),
            memory: memory.clone(),
            lines: Vec::new(),
        };
        let hands = Hands::new(start.runtime.clone(), stopped);
        let ways = Ways::default();
        let language = config.language;

        let console = match config.kind {
            ConsoleKind::UnifiOs => Console::unifi_os(&host),
            ConsoleKind::Legacy => Console::legacy(&host),
        };
        let gate = |port: u16, given| Gate::new(format!("{host}:{port}"), given, memory.clone());
        let station = Station::new(
            console.with_port(port),
            config.sign_in,
            gate(port, config.certificate)?,
        )?;
        let station = Arc::new(station);
        let protect = config
            .protect
            .then(|| Arc::new(ProtectWire::new(station.clone())));
        let pictures = Pictures::new(protect.clone(), hands.clone());
        // Before anything is started, so that an error leaves nothing behind.
        let access = match config.access {
            Some(settings) => {
                let gate = gate(settings.port, settings.certificate)?;
                let reached = AccessConfig::new(&host, settings.token).with_port(settings.port);
                let client = AccessClient::new(reached, gate.transport()?);
                Some(Arc::new(AccessWire::new(client, gate)))
            }
            None => None,
        };

        let network = config.network.map(|settings| {
            let look = Arc::new(Notify::new());
            let wire = Arc::new(NetworkWire {
                station: station.clone(),
                site: settings.site.clone(),
            });
            let side = NetworkSide::new(
                home.clone(),
                settings,
                language,
                memory.clone(),
                wire.clone(),
                hands.clone(),
                look.clone(),
            );
            start.line(Application::Network, &station.gate, wire, side, look)
        });
        let protect = protect.map(|wire| {
            let side = ProtectSide::new(
                home.clone(),
                language,
                memory.clone(),
                wire.clone(),
                hands.clone(),
                ways.clone(),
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
            let side = AccessSide::new(home.clone(), language, wire.clone(), ways.clone());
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
                services: Services::register(home, &ways, &hands),
                pictures,
                hands,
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
        self.rest.services.remove();
        self.stop.send_replace(true);
        for line in self.lines {
            if let Err(error) = line.await {
                tracing::error!(target: "cave_home_unifi", "a connection has ended: {error}");
            }
        }
        self.rest.hands.rest().await;
        let memory = self.rest.memory;
        // It waits for the disk.
        let _ = tokio::task::spawn_blocking(move || memory.save()).await;
    }
}

/// The host in `address`, and the port if there is one.
fn place(address: &str) -> Result<(String, Option<u16>), StartError> {
    let wrong = || StartError::Address(address.to_owned());
    let address = address.trim();
    if address.contains(['/', '@', '?', '#', '\\']) {
        return Err(wrong());
    }
    // With another scheme than https, which would leave out its usual port.
    let url = url::Url::parse(&format!("wss://{address}")).map_err(|_| wrong())?;
    let host = url.host_str().filter(|host| !host.is_empty());
    // `:443` is the usual one of wss as well, and says the same as none.
    let is_usual = address.ends_with(":443");
    let port = url.port().or_else(|| is_usual.then_some(443));
    Ok((host.ok_or_else(wrong)?.to_owned(), port))
}

/// The error of a command, in the words of the home.
fn refusal(error: &UnifiError) -> ControlError {
    let why = match error {
        UnifiError::InvalidArgument(why) => why.clone(),
        UnifiError::Login(_) | UnifiError::Unauthorized(_) | UnifiError::Forbidden(_) => {
            "your UniFi console does not allow that with the account or the key it was given"
                .to_owned()
        }
        // It has answered.
        UnifiError::Http { status, .. } if *status < 500 => {
            "your UniFi console has refused".to_owned()
        }
        UnifiError::RateLimited { .. } => {
            "your UniFi console has too much to do, try it again in a moment".to_owned()
        }
        _ => "your UniFi console does not answer".to_owned(),
    };
    ControlError::Unreachable(why)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_a_host_with_or_without_a_port() {
        for (address, host, port) in [
            ("192.0.2.1", "192.0.2.1", None),
            (" console.example.net ", "console.example.net", None),
            ("192.0.2.1:8443", "192.0.2.1", Some(8443)),
            ("192.0.2.1:443", "192.0.2.1", Some(443)),
            ("[2001:db8::1]:7443", "[2001:db8::1]", Some(7443)),
            ("[2001:db8::1]", "[2001:db8::1]", None),
        ] {
            let found = place(address).ok();
            assert_eq!(found, Some((host.to_owned(), port)), "{address}");
        }
        for address in [
            "",
            ":443",
            "https://192.0.2.1",
            "a@192.0.2.1",
            "192.0.2.1/x",
            "a b",
        ] {
            assert!(place(address).is_err(), "{address}");
        }
    }

    #[test]
    fn addresses_of_devices_are_read_as_people_write_them() {
        let settings = NetworkSettings {
            devices: Some(vec!["00-00-5E-00-53-01".to_owned()]),
            pausable: vec![" 00:00:5E:00:53:02".to_owned()],
            ..NetworkSettings::default()
        };
        let settings = settings.tidy();
        assert_eq!(settings.devices, Some(vec!["00:00:5e:00:53:01".to_owned()]));
        assert_eq!(settings.pausable, ["00:00:5e:00:53:02"]);
    }
}
