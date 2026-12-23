// SPDX-License-Identifier: Apache-2.0
//! What a hub runs for the household, on top of the control plane: the message
//! broker for its devices, the home core, everything that brings something into
//! the home ([`crate::adapters`]), the rules and the page of the home, the Portal.
//!
//! [`crate::server`] starts and stops it in three steps:
//!
//! 1. [`PreparedHousehold::prepare`] opens the ports and sees to the files, those
//!    in which the household says what its home is among them
//!    ([`crate::configuration`]). Whatever can go wrong is known then, and nothing
//!    runs yet, so that a home does not run in part.
//! 2. [`PreparedHousehold::start`] starts the parts in the order of
//!    [`crate::bootstrap::Plan`]: each one finds those it relies on. The rules
//!    belong to the home core, and are followed when its devices can come.
//! 3. [`Household::run_until`] stops them the other way round, whatever the
//!    reason is. Nobody presses a button any more when the rules end, no rule
//!    takes it for something that happens at home when the devices go, and the
//!    home core saves what it knows when nobody has anything to tell it.

use crate::Component;
use crate::adapters::{self, Adapters, AtHome, Part, With};
use crate::automations;
use crate::configuration::{HomeSettings, Reading, Settings};
use crate::log::{hide, log_line};
use crate::messaging::{Messaging, MessagingConfig};
use crate::network::{Addresses, Host, Place};
use crate::server::{RuntimeConfig, bind};
use crate::sign_in::{FILE_NAME, SignIn, USER_NAME};
use cave_home_hub::{DataFolder, Home, HomeError, PreparedHome};
use cave_home_portal_server::{DeviceAccess, Log, Portal, PortalConfig, PreparedPortal};
use std::future::Future;
use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::pin::pin;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

/// The port a device connects to unless a person tells it another one, that of
/// MQTT.
const USUAL_PORT: u16 = 1883;

/// Where the page of the home is, and where its files are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageConfig {
    /// The address for the phones of the family.
    pub bind_addr: String,
    /// The port of the page.
    pub bind_port: u16,
    /// The data folder, with the sign-in of the family and who is signed in.
    pub data_dir: PathBuf,
}

/// Take the data folder, before anything in it is read or created: one program
/// at a time writes the files of a home. `None` for a node that keeps none.
pub fn take_folder(cfg: &RuntimeConfig) -> io::Result<Option<DataFolder>> {
    let home = cfg.home_core.as_ref().map(|home| &home.data_dir);
    let devices = cfg
        .device_messaging
        .as_ref()
        .map(|devices| &devices.data_dir);
    let taken = home.or(devices).map(DataFolder::take).transpose();
    taken.map_err(io::Error::other)
}

/// A household that can start.
pub struct PreparedHousehold {
    devices: Option<Devices>,
    core: Option<Core>,
    page: Option<Page>,
}

/// What the home core starts with, and what comes into it.
struct Core {
    home: PreparedHome,
    /// The data folder.
    folder: PathBuf,
    settings: Settings,
    /// The adapters that have something to do in this home.
    parts: Vec<Box<dyn Part>>,
    /// The address of this computer for the phones of the family.
    address: String,
}

/// What device messaging starts with.
struct Devices {
    listener: TcpListener,
    /// Where they find this computer.
    place: Place,
    sign_in: SignIn,
}

/// What the page of the home starts with.
struct Page {
    listener: TcpListener,
    /// Where the family finds it.
    place: Place,
    /// Whether it is on every address of this computer.
    is_everywhere: bool,
    portal: PreparedPortal,
}

impl PreparedHousehold {
    /// Open the ports, those for the devices and for the page unless a listener
    /// is given, and see to the files in `folder`, which has been taken for it.
    /// A part that `cfg` does not name is left out.
    ///
    /// # Errors
    /// A port is taken, or a file cannot be used, as a sentence for the person
    /// at the hub.
    pub async fn prepare(
        cfg: &RuntimeConfig,
        folder: Option<&DataFolder>,
        for_devices: Option<TcpListener>,
        for_the_page: Option<TcpListener>,
    ) -> io::Result<Self> {
        // The ports first: as long as one of them is taken, no file is created.
        let devices = match &cfg.device_messaging {
            Some(config) => {
                let (address, port) = (&config.bind_addr, config.bind_port);
                let listener = open(for_devices, address, port, "--device-port").await?;
                Some((config, listener))
            }
            None => None,
        };
        let page = match &cfg.page {
            Some(config) => {
                let (address, port) = (&config.bind_addr, config.bind_port);
                let listener = open(for_the_page, address, port, "--portal-port").await?;
                Some((config, listener))
            }
            None => None,
        };
        let devices = devices.map(|(config, listener)| Devices::prepare(config, listener));
        let devices = devices.transpose()?;
        let core = match (&cfg.home_core, folder) {
            (Some(core), Some(taken)) => {
                let home = Home::prepare_in(taken, core.clone()).map_err(io::Error::other)?;
                let page = cfg.page.as_ref();
                let address = page.map_or("0.0.0.0", |page| &page.bind_addr);
                Some(Core::prepare(
                    home,
                    &core.data_dir,
                    cfg.connected_devices,
                    address,
                ))
            }
            _ => None,
        };
        let page = page.map(|(config, listener)| Page::prepare(config, listener, devices.as_ref()));
        Ok(Self {
            page: page.transpose()?,
            devices,
            core,
        })
    }

    /// Start its parts, one after the other. `started` is given the home core
    /// as soon as it runs, before the rules are read.
    pub async fn start(self, started: impl FnOnce(&Home)) -> Household {
        let Self {
            devices,
            core,
            page,
        } = self;
        let mut household = Household {
            messaging: devices.map(Devices::start),
            home: None,
            adapters: Adapters::default(),
            page: None,
        };
        let Some(core) = core else {
            return household;
        };
        let home = household.home.insert(start_home(core.home));
        started(home);
        let mut settings = core.settings;
        hide(settings.hiding.clone());
        for line in settings.lines() {
            log_line(&line);
        }
        let with = With {
            home: home.clone(),
            folder: core.folder.clone(),
            devices: household.messaging.as_ref().map(Messaging::clients),
            address: core.address,
            hiding: settings.hiding.clone(),
            at_home: AtHome::default(),
        };
        household.adapters = Adapters::start(core.parts, with).await;
        let copy = settings.to_keep();
        let rules = automations::follow_those(home, &core.folder, settings.rules, log_line);
        if let Some(line) = copy.keep(&core.folder, rules) {
            log_line(&line);
        }
        household.page = page.map(|page| page.start(home));
        household
    }
}

impl Core {
    /// Reads what the household has written about `home` in `folder`. Without
    /// `connected_devices` it is a home of its own, and nothing brings devices
    /// into it.
    fn prepare(home: PreparedHome, folder: &Path, connected_devices: bool, address: &str) -> Self {
        let mut reading = Reading::of(folder);
        let about = HomeSettings::read(&mut reading);
        let is_there = |part| connected_devices || part != Component::Integrations;
        let parts = adapters::read(&mut reading, &about, is_there);
        Self {
            home: home.with_clock(about.clock()),
            folder: folder.to_owned(),
            settings: reading.finish(),
            parts,
            address: address.to_owned(),
        }
    }
}

/// The open port `listener`, or `port` on `address`, which is chosen with
/// `option`.
async fn open(
    listener: Option<TcpListener>,
    address: &str,
    port: u16,
    option: &str,
) -> io::Result<TcpListener> {
    match listener {
        Some(listener) => Ok(listener),
        None => bind(address, port, option).await,
    }
}

impl Devices {
    fn prepare(config: &MessagingConfig, listener: TcpListener) -> io::Result<Self> {
        Ok(Self {
            place: Place::of(listener.local_addr()?),
            listener,
            sign_in: SignIn::load_or_create(&config.data_dir).map_err(io::Error::other)?,
        })
    }

    /// Start device messaging, and say where the sign-in of the devices is and
    /// what a person enters in one. The words are those on the page of a device
    /// with Tasmota. What the password is, is not said.
    fn start(self) -> Messaging {
        let messaging = Messaging::start(self.listener, &self.sign_in);
        log_line(&sign_in_is_in(
            "devices",
            self.sign_in.is_new(),
            self.sign_in.path(),
        ));
        let Place { host, port } = &self.place;
        log_line(&format!(
            "your devices can connect to {} — in the settings of a device with Tasmota: Host \
             {host}, Port {port}, User {USER_NAME}, and the password from that file",
            self.place
        ));
        messaging
    }
}

impl Page {
    /// `devices` is what the first device needs, for the page of a home without
    /// one.
    fn prepare(
        config: &PageConfig,
        listener: TcpListener,
        devices: Option<&Devices>,
    ) -> io::Result<Self> {
        let address = listener.local_addr()?;
        let place = Place::of(address);
        let hub = match devices {
            // The page has no line for the port.
            Some(devices) if devices.place.port != USUAL_PORT => devices.place.to_string(),
            Some(devices) => devices.place.host.to_string(),
            None => place.host.to_string(),
        };
        let portal = PreparedPortal::prepare(PortalConfig {
            data_dir: config.data_dir.clone(),
            name: None,
            device_sign_in: DeviceAccess {
                address: hub,
                name: USER_NAME.to_owned(),
                password_file: FILE_NAME.to_owned(),
            },
            log: Log::new(log_line),
        });
        Ok(Self {
            listener,
            place,
            is_everywhere: address.ip().is_unspecified(),
            portal: portal.map_err(io::Error::other)?,
        })
    }

    /// Show `home`, and say where, and where the sign-in for the family is. What
    /// that is, is not said.
    fn start(self, home: &Home) -> Portal {
        let sign_in = self.portal.sign_in();
        let where_it_is = sign_in_is_in("family", sign_in.is_new(), sign_in.path());
        let page = self.portal.start(self.listener, home.clone());
        log_line(&where_it_is);
        let others = if self.is_everywhere {
            Addresses::of_this_computer().others
        } else {
            Vec::new()
        };
        log_line(&where_the_page_is(&self.place, &others));
        page
    }
}

/// Where the page of the home is, and what to do with that. `others` are more
/// addresses at which it is.
fn where_the_page_is(place: &Place, others: &[Ipv4Addr]) -> String {
    let next = match &place.host {
        host if host.is_only_here() => "only this computer can open it".to_owned(),
        Host::Address(address) => {
            let others: Vec<String> = others.iter().map(ToString::to_string).collect();
            let instead = if others.is_empty() {
                String::new()
            } else {
                format!(
                    "; if it does not open there, try {} instead of {address}",
                    others.join(" or ")
                )
            };
            format!("open it on a phone, a tablet or a computer{instead}")
        }
        Host::Name(name) => format!(
            "open it on a phone, a tablet or a computer; this one does not know its address in \
             your network, so if they do not find `{name}`, take the address your router shows \
             for it, here and for your devices"
        ),
    };
    format!("the page of your home is at http://{place} — {next}")
}

/// Where the sign-in for `whom` is.
fn sign_in_is_in(whom: &str, is_new: bool, path: &Path) -> String {
    let which = if is_new { "a new" } else { "the" };
    format!("{which} sign-in for your {whom} is in {}", path.display())
}

/// Start the home core and say where the file is that it keeps. There is none
/// before the home knows something.
fn start_home(prepared: PreparedHome) -> Home {
    let home = prepared.start();
    log_line(&format!(
        "what your home knows about its devices and rooms is kept in {}",
        home.file_path().display()
    ));
    home
}

/// A household that runs.
pub struct Household {
    messaging: Option<Messaging>,
    home: Option<Home>,
    adapters: Adapters,
    page: Option<Portal>,
}

impl Household {
    /// Run until `end` resolves or one of the two ports cannot be used any
    /// more. Then stop everything, and return when nothing of it runs any more.
    ///
    /// # Errors
    /// A port cannot be used any more, or what the home knows could not be saved.
    /// It has stopped in order all the same.
    pub async fn run_until<E>(self, end: E) -> io::Result<()>
    where
        E: Future<Output = ()>,
    {
        let Self {
            mut messaging,
            home,
            adapters,
            page,
        } = self;
        let (close, closing) = oneshot::channel::<()>();
        let closing = async {
            let _ = closing.await;
        };
        let mut page = pin!(show(page, closing));
        let mut shown = None;
        tokio::select! {
            () = end => {}
            () = ends_by_itself(&mut messaging) => {}
            ended = &mut page => shown = Some(ended),
        }

        let _ = close.send(());
        let shown = match shown {
            Some(ended) => ended,
            None => page.await,
        };
        if let Some(home) = &home {
            automations::rest(home);
        }
        adapters.stop().await;
        let saved = stop_home(home).await;
        let messaging = stop_messaging(messaging).await;
        // The first one is the reason for the end, if there was one.
        shown.and(messaging).and(saved)
    }
}

/// Show the page, if the node has one, until `end` resolves or its port cannot
/// be used any more.
async fn show(page: Option<Portal>, end: impl Future<Output = ()>) -> io::Result<()> {
    let Some(page) = page else {
        end.await;
        return Ok(());
    };
    let outcome = page.run_until(end).await;
    log_line("the page of your home is closed");
    outcome
}

/// Wait until the port for the devices cannot be used any more.
async fn ends_by_itself(messaging: &mut Option<Messaging>) {
    match messaging {
        Some(messaging) => messaging.ends_by_itself().await,
        None => std::future::pending().await,
    }
}

/// Disconnect the devices, if the node has any.
async fn stop_messaging(messaging: Option<Messaging>) -> io::Result<()> {
    let Some(messaging) = messaging else {
        return Ok(());
    };
    let outcome = messaging.stop().await;
    log_line("your devices are disconnected");
    outcome
}

/// Stop the home core, if the node has one. The log says at once when
/// something could not be saved: the stop goes on, and may end with another
/// error than this one.
async fn stop_home(home: Option<Home>) -> io::Result<()> {
    let Some(home) = home else {
        return Ok(());
    };
    let stopped: Result<(), HomeError> = home.stop().await;
    match &stopped {
        Ok(()) => log_line("what your home knows about its devices and rooms is saved"),
        Err(error) => log_line(&error.to_string()),
    }
    stopped.map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;

    /// The line about the page for a computer with these addresses in other
    /// networks.
    fn line(host: Host, others: &[Ipv4Addr]) -> String {
        where_the_page_is(&Place { host, port: 8123 }, others)
    }

    #[test]
    fn the_line_about_the_page_says_what_to_do_with_it() {
        let hub = Host::Address(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 7)));
        let (tunnel, cable) = (
            Ipv4Addr::new(198, 51, 100, 2),
            Ipv4Addr::new(203, 0, 113, 4),
        );
        let open = "the page of your home is at http://192.0.2.7:8123 — open it on a phone, a \
                    tablet or a computer";
        assert_eq!(line(hub.clone(), &[]), open);
        assert_eq!(
            line(hub.clone(), &[tunnel]),
            format!("{open}; if it does not open there, try 198.51.100.2 instead of 192.0.2.7")
        );
        assert_eq!(
            line(hub, &[tunnel, cable]),
            format!(
                "{open}; if it does not open there, try 198.51.100.2 or 203.0.113.4 instead of \
                 192.0.2.7"
            )
        );
        let here = line(Host::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)), &[]);
        assert!(here.ends_with("only this computer can open it"), "{here}");
        let nameless = line(Host::Name("hub".to_owned()), &[]);
        assert!(
            nameless.contains("the address your router shows"),
            "{nameless}"
        );
    }
}
