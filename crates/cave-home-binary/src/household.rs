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
use crate::adapters::{self, Adapters, Part, With};
use crate::automations;
use crate::config::ConfigLayer;
use crate::configuration::{
    DeviceSettings, HomeSettings, PageSettings, Reading, Settings, Unencrypted,
};
use crate::encryption::Encryption;
use crate::log::{hide, log_line};
use crate::messaging::{Messaging, MessagingConfig, Ports};
use crate::network::{Addresses, Host, Known, Place};
use crate::server::{RuntimeConfig, bind};
use crate::sign_in::{FILE_NAME, SignIn, USER_NAME};
use cave_home_hub::{DataFolder, Home, HomeError, PreparedHome};
use cave_home_portal_server::{
    DeviceAccess, Entrance, HubAddress, Log, Portal, PortalConfig, PreparedPortal,
};
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::time::sleep;
use tokio_rustls::TlsAcceptor;

/// The port a device connects to unless a person tells it another one, that of
/// MQTT.
const USUAL_PORT: u16 = 1883;

/// How often the home looks whether this computer has another address. That
/// is a question to the system, and nothing goes into the network.
const LOOK_AGAIN: Duration = Duration::from_secs(10);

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
    whereabouts: Whereabouts,
    encryption: Option<Box<Encryption>>,
    /// What there is to say about the ports and the certificates.
    lines: Vec<String>,
}

/// What the household has written, as far as it is needed before anything runs.
#[derive(Default)]
struct Written {
    reading: Option<Reading>,
    home: HomeSettings,
    page: PageSettings,
    devices: DeviceSettings,
}

impl Written {
    /// What stands in `folder`, that of a home. A node without one has none.
    fn read(folder: Option<&Path>) -> Self {
        let Some(folder) = folder else {
            return Self::default();
        };
        let mut reading = Reading::of(folder);
        Self {
            home: HomeSettings::read(&mut reading),
            page: PageSettings::read(&mut reading),
            devices: DeviceSettings::read(&mut reading),
            reading: Some(reading),
        }
    }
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
    ports: DevicePorts,
    /// Where they find this computer: without encryption, if that is possible for
    /// any of them.
    place: Place,
    /// Where they find it with encryption, if that is another port.
    encrypted: Option<Place>,
    sign_in: SignIn,
}

/// The open ports for the devices, of which there is one at least.
struct DevicePorts {
    plain: Option<(TcpListener, Unencrypted)>,
    encrypted: Option<TcpListener>,
}

/// What the page of the home starts with.
struct Page {
    listener: TcpListener,
    /// Where the family finds it.
    place: Place,
    /// More addresses of this computer that it is on.
    others: Vec<Ipv4Addr>,
    portal: PreparedPortal,
    entrance: Entrance,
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
        let written = Written::read(cfg.home_core.as_ref().map(|core| &*core.data_dir));
        let mut lines = Vec::new();
        let mut say = |line| lines.push(line);
        // The ports first: as long as one of them is taken, no file is created.
        let devices = match &cfg.device_messaging {
            Some(config) => {
                let ports = DevicePorts::open(config, &written.devices, for_devices, &mut say);
                Some((config, ports.await?))
            }
            None => None,
        };
        let page = match &cfg.page {
            Some(config) => {
                let listener = open_the_page(config, &written.page, for_the_page, &mut say).await?;
                Some((config, listener))
            }
            None => None,
        };
        let devices = devices.map(|(config, ports)| Devices::prepare(config, ports));
        let devices = devices.transpose()?;
        let core = match (&cfg.home_core, folder, written.reading) {
            (Some(core), Some(taken), Some(reading)) => {
                let home = Home::prepare_in(taken, core.clone()).map_err(io::Error::other)?;
                let page = cfg.page.as_ref();
                let address = page.map_or("0.0.0.0", |page| &page.bind_addr);
                Some(Core::prepare(
                    home,
                    (reading, &written.home),
                    cfg.connected_devices,
                    address,
                ))
            }
            _ => None,
        };
        let page = page.map(|(config, listener)| Page::prepare(config, listener, devices.as_ref()));
        let mut page = page.transpose()?;
        let data_dir = cfg.page.as_ref().map(|page| &page.data_dir);
        let data_dir =
            data_dir.or_else(|| cfg.device_messaging.as_ref().map(|config| &config.data_dir));
        let encryption = match data_dir {
            Some(data_dir) => {
                let bound = bound(devices.as_ref(), page.as_ref())?;
                let names = written.home.names;
                Some(Box::new(Encryption::prepare(
                    data_dir,
                    written.page,
                    names,
                    bound,
                    say,
                )?))
            }
            None => None,
        };
        if let (Some(page), Some(encryption)) = (&mut page, &encryption) {
            page.entrance = encryption.entrance(&page.place);
        }
        Ok(Self {
            whereabouts: Whereabouts::of(devices.as_ref(), page.as_ref())?,
            page,
            devices,
            core,
            encryption,
            lines,
        })
    }

    /// Start its parts, one after the other. `started` is given the home core
    /// as soon as it runs, before the rules are read.
    pub async fn start(self, started: impl FnOnce(&Home)) -> Household {
        let Self {
            devices,
            core,
            page,
            whereabouts,
            encryption,
            lines,
        } = self;
        for line in lines {
            log_line(&line);
        }
        let acceptor = encryption.as_deref().map(Encryption::acceptor);
        let mut household = Household {
            messaging: devices.map(|devices| devices.start(acceptor)),
            encryption,
            home: None,
            adapters: Adapters::default(),
            page: None,
            whereabouts,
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
        };
        household.adapters = Adapters::start(core.parts, with).await;
        let copy = settings.to_keep();
        let rules = automations::follow_those(home, &core.folder, settings.rules, log_line);
        if let Some(line) = copy.keep(&core.folder, rules) {
            log_line(&line);
        }
        let encryption = household.encryption.as_deref();
        household.page = page.map(|page| page.start(home, encryption));
        household
    }
}

impl Core {
    /// Has everybody read what the household has written about `home`, whose `about`
    /// has been read already. Without `connected_devices` it is a home of its own, and
    /// nothing brings devices into it.
    fn prepare(
        home: PreparedHome,
        (mut reading, about): (Reading, &HomeSettings),
        connected_devices: bool,
        address: &str,
    ) -> Self {
        let is_there = |part| connected_devices || part != Component::Integrations;
        let parts = adapters::read(&mut reading, about, is_there);
        Self {
            home: home.with_clock(about.clock()),
            folder: reading.folder().to_owned(),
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

/// The address and the port of the page, for which the options of the program say
/// `address` and `port`. What the household has `written` counts where these are the
/// usual ones.
pub fn address_of_the_page(address: &str, port: u16, written: &PageSettings) -> (String, u16) {
    let usual = ConfigLayer::defaults();
    let is_usual = usual.portal_addr.as_deref() == Some(address);
    let host = written.host.filter(|_| is_usual);
    let host = host.map_or_else(|| address.to_owned(), |host| host.to_string());
    let is_usual = usual.portal_port == Some(port);
    let written = written.port.filter(|_| is_usual);
    (host, written.unwrap_or(port))
}

/// The port of the page: `listener`, or the one that `config` or the household has
/// chosen. An option of the program comes before what stands in the settings, and if
/// the port of those cannot be opened, the page is where it is without them: nobody
/// is to look for it in vain.
async fn open_the_page(
    config: &PageConfig,
    written: &PageSettings,
    listener: Option<TcpListener>,
    mut say: impl FnMut(String),
) -> io::Result<TcpListener> {
    const OPTION: &str = "--portal-port";
    let (address, port) = address_of_the_page(&config.bind_addr, config.bind_port, written);
    let is_written = (&address, port) != (&config.bind_addr, config.bind_port);
    if listener.is_none() && is_written {
        match bind(&address, port, "server_port").await {
            Ok(listener) => return Ok(listener),
            Err(error) => say(format!(
                "{error} — until `http` in configuration.yaml is corrected, the page of your home \
                 is at its usual port, {}",
                config.bind_port
            )),
        }
    }
    open(listener, &config.bind_addr, config.bind_port, OPTION).await
}

/// The addresses that somebody has chosen for a port.
fn bound(devices: Option<&Devices>, page: Option<&Page>) -> io::Result<Vec<IpAddr>> {
    let ports = devices.map(|devices| &devices.ports);
    let plain = ports.and_then(|ports| ports.plain.as_ref().map(|(listener, _)| listener));
    let encrypted = ports.and_then(|ports| ports.encrypted.as_ref());
    let page = page.map(|page| &page.listener);
    let listeners = plain.into_iter().chain(encrypted).chain(page);
    listeners
        .map(|listener| Ok(listener.local_addr()?.ip()))
        .collect()
}

impl DevicePorts {
    /// Open them as `config` and the household say, but for the plain one if it is
    /// given.
    ///
    /// # Errors
    /// No device could connect. When only the encrypted port cannot be opened, that is
    /// told, and the home starts without it.
    async fn open(
        config: &MessagingConfig,
        written: &DeviceSettings,
        given: Option<TcpListener>,
        mut say: impl FnMut(String),
    ) -> io::Result<Self> {
        let address = &config.bind_addr;
        let plain = match &written.unencrypted {
            Unencrypted::None => None,
            who => {
                let listener = open(given, address, config.bind_port, "--device-port").await?;
                Some((listener, who.clone()))
            }
        };
        let encrypted = bind(address, written.encrypted_port, "encrypted_port").await;
        let encrypted = match encrypted {
            Ok(listener) => Some(listener),
            Err(error) if plain.is_some() => {
                say(format!("your devices cannot connect encrypted: {error}"));
                None
            }
            Err(error) => return Err(error),
        };
        Ok(Self { plain, encrypted })
    }
}

impl Devices {
    fn prepare(config: &MessagingConfig, ports: DevicePorts) -> io::Result<Self> {
        let place = |listener: &TcpListener| Ok::<_, io::Error>(Place::of(listener.local_addr()?));
        let plain = ports.plain.as_ref().map(|(listener, _)| place(listener));
        let encrypted = ports.encrypted.as_ref().map(place).transpose()?;
        let (place, encrypted) = match (plain.transpose()?, encrypted) {
            (Some(plain), encrypted) => (plain, encrypted),
            (None, Some(encrypted)) => (encrypted, None),
            (None, None) => return Err(io::Error::other("your devices have no port")),
        };
        Ok(Self {
            ports,
            place,
            encrypted,
            sign_in: SignIn::load_or_create(&config.data_dir).map_err(io::Error::other)?,
        })
    }

    /// Start device messaging, and say where the sign-in of the devices is and
    /// what a person enters in one. The words are those on the page of a device
    /// with Tasmota. What the password is, is not said.
    fn start(self, acceptor: Option<TlsAcceptor>) -> Messaging {
        let DevicePorts { plain, encrypted } = self.ports;
        let is_plain = plain.is_some();
        let ports = Ports {
            plain,
            encrypted: encrypted.zip(acceptor),
        };
        let messaging = Messaging::start(ports, &self.sign_in);
        log_line(&sign_in_is_in(
            "devices",
            self.sign_in.is_new(),
            self.sign_in.path(),
        ));
        let mut line = where_devices_connect(&self.place);
        if !is_plain {
            line.push_str("; they have to encrypt the connection");
        } else if let Some(place) = &self.encrypted {
            line = format!(
                "{line}; one that can encrypt its connection takes port {}",
                place.port
            );
        }
        log_line(&line);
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
        let portal = PreparedPortal::prepare(PortalConfig {
            data_dir: config.data_dir.clone(),
            name: None,
            device_sign_in: DeviceAccess {
                address: devices.map_or_else(
                    || place.host.to_string(),
                    |devices| what_a_device_needs(&devices.place),
                ),
                name: USER_NAME.to_owned(),
                password_file: FILE_NAME.to_owned(),
            },
            log: Log::new(log_line),
        });
        Ok(Self {
            listener,
            place,
            others: Addresses::others_than(address),
            portal: portal.map_err(io::Error::other)?,
            entrance: Entrance::default(),
        })
    }

    /// Show `home`, and say where, and where the sign-in for the family is. What
    /// that is, is not said.
    fn start(self, home: &Home, encryption: Option<&Encryption>) -> Portal {
        let sign_in = self.portal.sign_in();
        let where_it_is = sign_in_is_in("family", sign_in.is_new(), sign_in.path());
        let portal = self.portal.with_entrance(self.entrance);
        let page = portal.start(self.listener, home.clone());
        log_line(&where_it_is);
        let line = where_the_page_is(&self.place, &self.others);
        log_line(&encryption.map_or_else(|| line.clone(), |known| known.corrected(&line)));
        if let Some(line) = encryption.and_then(|known| known.about_the_page(&self.place)) {
            log_line(&line);
        }
        page
    }
}

/// Where the ports for the devices and for the page are, as the log has said it
/// last.
#[derive(Default)]
struct Whereabouts {
    devices: Option<(SocketAddr, Known)>,
    page: Option<(SocketAddr, Known)>,
}

impl Whereabouts {
    fn of(devices: Option<&Devices>, page: Option<&Page>) -> io::Result<Self> {
        let known = |listener: &TcpListener, place: &Place| {
            io::Result::Ok((listener.local_addr()?, Known::new(place.clone())))
        };
        let devices = devices.and_then(|devices| {
            let DevicePorts { plain, encrypted } = &devices.ports;
            let plain = plain.as_ref().map(|(listener, _)| listener);
            Some(known(plain.or(encrypted.as_ref())?, &devices.place))
        });
        let page = page.map(|page| known(&page.listener, &page.place));
        Ok(Self {
            devices: devices.transpose()?,
            page: page.transpose()?,
        })
    }

    /// Look again and again, and say it in the log and on the page when this
    /// computer has another address. The `encryption` is looked at each time as well.
    /// This does not end.
    async fn follow(
        mut self,
        on_the_page: Option<HubAddress>,
        mut encryption: Option<Box<Encryption>>,
    ) {
        loop {
            sleep(LOOK_AGAIN).await;
            let moved = self.look(Place::of, Addresses::others_than, |line| {
                let known = encryption.as_ref();
                log_line(&known.map_or_else(|| line.to_owned(), |known| known.corrected(line)));
            });
            if let Some(encryption) = &mut encryption {
                let page = self.page.as_ref().map(|(_, known)| known.place());
                encryption.look(page, |line| log_line(&line));
            }
            if let (Some(on_the_page), Some(address)) = (&on_the_page, moved) {
                on_the_page.is_now(address);
            }
        }
    }

    /// Look once. `find` says where others reach what listens at an address, and
    /// `others` which more addresses it is open on.
    /// Returns what the page has to say from now on, if that is news.
    fn look(
        &mut self,
        find: impl Fn(SocketAddr) -> Place,
        others: impl Fn(SocketAddr) -> Vec<Ipv4Addr>,
        mut say: impl FnMut(&str),
    ) -> Option<String> {
        let news = |port: &mut Option<(SocketAddr, Known)>| {
            let (listens_at, known) = port.as_mut()?;
            known
                .is_now(find(*listens_at))
                .then(|| known.place().clone())
        };
        let devices = news(&mut self.devices);
        let page = news(&mut self.page);
        if let Some(place) = &devices {
            say(&where_devices_connect(place));
        }
        if let (Some(place), Some((listens_at, _))) = (&page, &self.page) {
            say(&where_the_page_is(place, &others(*listens_at)));
        }
        if self.devices.is_some() {
            devices.as_ref().map(what_a_device_needs)
        } else {
            page.map(|place| place.host.to_string())
        }
    }
}

/// Where the devices of the home connect. The words are those on the page of a
/// device with Tasmota.
fn where_devices_connect(place: &Place) -> String {
    let Place { host, port } = place;
    format!(
        "your devices can connect to {place} — in the settings of a device with Tasmota: Host \
         {host}, Port {port}, User {USER_NAME}, and the password from that file"
    )
}

/// What the page says that a device needs to find the home. It has no line for
/// the port.
fn what_a_device_needs(place: &Place) -> String {
    if place.port == USUAL_PORT {
        place.host.to_string()
    } else {
        place.to_string()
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
    whereabouts: Whereabouts,
    encryption: Option<Box<Encryption>>,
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
            whereabouts,
            encryption,
        } = self;
        let on_the_page = page.as_ref().map(Portal::hub_address);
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
            () = whereabouts.follow(on_the_page, encryption) => {}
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

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn at(host: &str, port: u16) -> Place {
        let host = host
            .parse()
            .map_or_else(|_| Host::Name(host.to_owned()), Host::Address);
        Place { host, port }
    }

    /// A computer that is called `hub` and has listened on these ports since a
    /// time when it had no address.
    fn without_an_address(
        devices: Option<u16>,
        page: u16,
    ) -> Result<Whereabouts, std::net::AddrParseError> {
        let port = |port| {
            let listens_at = SocketAddr::new("0.0.0.0".parse()?, port);
            Ok((listens_at, Known::new(at("hub", port))))
        };
        Ok(Whereabouts {
            devices: devices.map(port).transpose()?,
            page: Some(port(page)?),
        })
    }

    #[test]
    fn the_log_and_the_page_say_the_address_when_there_is_one() -> TestResult {
        for (devices, expected) in [
            (Some(1883), "192.0.2.7"),
            // The page has no line for the port.
            (Some(2883), "192.0.2.7:2883"),
            (None, "192.0.2.7"),
        ] {
            let mut whereabouts = without_an_address(devices, 8123)?;
            let mut said = Vec::new();
            let tunnel = Ipv4Addr::new(198, 51, 100, 2);
            let mut look = |host: &str| {
                let find = |listens_at: SocketAddr| at(host, listens_at.port());
                whereabouts.look(find, |_| vec![tunnel], |line| said.push(line.to_owned()))
            };
            assert_eq!(look("hub"), None);
            assert_eq!(look("192.0.2.7").as_deref(), Some(expected));
            // Once is enough.
            assert_eq!(look("192.0.2.7"), None);
            assert_eq!(look("hub"), None);

            let page = said.pop().ok_or("nothing about the page")?;
            assert!(page.contains("http://192.0.2.7:8123 "), "{page}");
            assert!(page.contains("try 198.51.100.2 instead"), "{page}");
            if let Some(port) = devices {
                let line = said.pop().ok_or("nothing about the devices")?;
                let entries = format!("Host 192.0.2.7, Port {port}, User home");
                assert!(line.contains(&entries), "{line}");
            }
            assert_eq!(said, Vec::<String>::new());
        }
        Ok(())
    }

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
