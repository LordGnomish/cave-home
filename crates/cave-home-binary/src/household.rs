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
use crate::adapters::{self, Adapters, AtHome, Cameras, Part, With};
use crate::automations;
use crate::config::ConfigLayer;
use crate::configuration::{
    DeviceSettings, HomeSettings, PageSettings, Reading, Settings, Unencrypted,
};
use crate::encryption::{Encryption, Lookout, Wording};
use crate::energies::Energies;
use crate::log::{hide, log_line};
use crate::memory::Memory;
use crate::messaging::{Messaging, MessagingConfig, Ports};
use crate::network::{Addresses, Host, Known, Place};
use crate::newcomers;
use crate::orders::{self, Counter, Orders};
use crate::own_sign_ins::OwnSignIns;
use crate::server::{RuntimeConfig, bind};
use crate::sign_in::{FILE_NAME, SignIn, USER_NAME};
use cave_home_hub::{DataFolder, Home, HomeError, PreparedHome};
use cave_home_portal_server::{
    Deliveries, DeviceAccess, Entrance, HubAddress, Log, NewDevices, Portal, PortalConfig,
    PreparedPortal,
};
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::time::sleep;
use tokio_rustls::TlsAcceptor;

/// The port a device connects to unless a person tells it another one, that of
/// MQTT.
const USUAL_PORT: u16 = 1883;

/// How often the home looks whether this computer has another address or
/// another time zone. Those are questions to the system, and nothing goes into
/// the network.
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
    /// What the household calls the home, for its page.
    name: Option<String>,
    /// The data folder.
    folder: PathBuf,
    settings: Settings,
    /// The adapters that have something to do in this home.
    parts: Vec<Box<dyn Part>>,
    /// The address of this computer for the phones of the family.
    address: String,
    /// Whether it looks for new devices.
    looks_around: bool,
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
    own: OwnSignIns,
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
        let plain = match &cfg.device_messaging {
            Some(config) => open_for_devices(config, &written.devices, for_devices).await?,
            None => None,
        };
        let page = match &cfg.page {
            Some(config) => {
                let listener = open_the_page(config, &written.page, for_the_page, &mut say).await?;
                Some((config, listener))
            }
            None => None,
        };
        let devices = match &cfg.device_messaging {
            Some(config) => {
                let page = page.as_ref().map(|(_, listener)| listener);
                let ports = DevicePorts::open(config, &written.devices, plain, page, &mut say);
                let ports = ports.await?;
                ports.map(|ports| {
                    Devices::prepare(config, ports, written.devices.announced.as_deref())
                })
            }
            None => None,
        };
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
        let name = core.as_ref().and_then(|core| core.name.clone());
        let page =
            page.map(|(config, listener)| Page::prepare(config, listener, devices.as_ref(), name));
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
            counter: None,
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
        let orders = Orders::default();
        let deliveries = Deliveries::default();
        if let Some(messaging) = &mut household.messaging {
            messaging.take(&orders);
        }
        let memory = Memory::default();
        let with = With {
            home: home.clone(),
            folder: core.folder.clone(),
            devices: household.messaging.as_ref().map(Messaging::clients),
            address: core.address,
            orders: orders.clone(),
            deliveries: deliveries.clone(),
            hiding: settings.hiding.clone(),
            at_home: AtHome::default(),
            memory: memory.clone(),
            cameras: Cameras::default(),
        };
        household.counter = match Counter::open(&core.folder, orders.clone()) {
            Ok(counter) => Some(counter),
            Err(reason) => {
                log_line(&format!(
                    "commands such as `cave-home zigbee join` do not reach your home: there can \
                     be no `{}` in {} ({reason})",
                    orders::FILE_NAME,
                    core.folder.display()
                ));
                None
            }
        };
        household.adapters = Adapters::start(core.parts, with).await;
        orders.all_are_there();
        let copy = settings.to_keep();
        let rules = automations::follow_those(home, &core.folder, settings.rules, log_line);
        household.adapters.rules_are_there();
        if let Some(line) = copy.keep(&core.folder, rules) {
            log_line(&line);
        }
        let encryption = household.encryption.as_deref();
        let (folder, looks_around) = (core.folder, core.looks_around);
        let began = Instant::now();
        let look = move || newcomers::look(&folder, looks_around, began.elapsed());
        let new_devices = NewDevices::new(look);
        household.page = page.map(|mut page| {
            page.entrance.deliveries = deliveries;
            page.start(home, encryption, memory, new_devices)
        });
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
        // Asked of `reading` a second time, a mistake would be told twice.
        let mut again = Reading::of(reading.folder());
        let looks_around = connected_devices && adapters::looks(&mut again, address);
        Self {
            home: home.with_clock(about.clock()),
            name: about.name.clone(),
            folder: reading.folder().to_owned(),
            looks_around,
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

/// The port for devices that do not encrypt, and who can use it: `given`, or as
/// `config` says. `None` if the household does without.
async fn open_for_devices(
    config: &MessagingConfig,
    written: &DeviceSettings,
    given: Option<TcpListener>,
) -> io::Result<Option<(TcpListener, Unencrypted)>> {
    if written.unencrypted == Unencrypted::None {
        return Ok(None);
    }
    let listener = open(given, &config.bind_addr, config.bind_port, "--device-port").await?;
    Ok(Some((listener, written.unencrypted.clone())))
}

impl DevicePorts {
    /// With the encrypted one, as the household has written it. It comes last: whoever
    /// writes the port of the `page` there has the page all the same. `None` if there
    /// is no port at all because of what is written.
    ///
    /// # Errors
    /// No device could connect, and that is not because of the settings.
    async fn open(
        config: &MessagingConfig,
        written: &DeviceSettings,
        plain: Option<(TcpListener, Unencrypted)>,
        page: Option<&TcpListener>,
        mut say: impl FnMut(String),
    ) -> io::Result<Option<Self>> {
        const OPTION: &str = "encrypted_port";
        let address = &config.bind_addr;
        let usual = DeviceSettings::default().encrypted_port;
        let mut port = written.encrypted_port;
        let mut opened = bind(address, port, OPTION).await;
        if let (Err(error), None, true) = (&opened, &plain, port != usual) {
            say(format!(
                "{error} — until `mqtt` in configuration.yaml is corrected, your devices connect \
                 at the usual port, {usual}"
            ));
            port = usual;
            opened = bind(address, port, OPTION).await;
        }
        let encrypted = match opened {
            Ok(listener) => Some(listener),
            Err(error) => {
                let page = page.and_then(|page| page.local_addr().ok());
                let is_that_of_the_page = page.is_some_and(|page| page.port() == port);
                if plain.is_none() && !is_that_of_the_page {
                    return Err(error);
                }
                let how = if plain.is_some() { " encrypted" } else { "" };
                say(format!("your devices cannot connect{how}: {error}"));
                None
            }
        };
        let is_any = plain.is_some() || encrypted.is_some();
        Ok(is_any.then_some(Self { plain, encrypted }))
    }
}

impl Devices {
    fn prepare(
        config: &MessagingConfig,
        ports: DevicePorts,
        announced: Option<&str>,
    ) -> io::Result<Self> {
        let place = |listener: &TcpListener| Ok::<_, io::Error>(Place::of(listener.local_addr()?));
        let plain = ports.plain.as_ref().map(|(listener, _)| place(listener));
        let encrypted = ports.encrypted.as_ref().map(place).transpose()?;
        let (place, encrypted) = match (plain.transpose()?, encrypted) {
            (Some(plain), encrypted) => (plain, encrypted),
            (None, Some(encrypted)) => (encrypted, None),
            (None, None) => return Err(io::Error::other("your devices have no port")),
        };
        let sign_in = SignIn::load_or_create(&config.data_dir).map_err(io::Error::other)?;
        let prefix = announced.unwrap_or("homeassistant");
        Ok(Self {
            ports,
            place,
            encrypted,
            own: OwnSignIns::load(&config.data_dir, sign_in.name(), prefix)?,
            sign_in,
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
        let messaging = Messaging::start(ports, &self.sign_in, self.own);
        log_line(&sign_in_is_in(
            "devices",
            self.sign_in.is_new(),
            self.sign_in.path(),
        ));
        let entries = entries(self.sign_in.name(), "from that file");
        let mut line = where_devices_connect(&self.place, &entries);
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
    /// one, and `name` what the home is called.
    fn prepare(
        config: &PageConfig,
        listener: TcpListener,
        devices: Option<&Devices>,
        name: Option<String>,
    ) -> io::Result<Self> {
        let address = listener.local_addr()?;
        let place = Place::of(address);
        let portal = PreparedPortal::prepare(PortalConfig {
            data_dir: config.data_dir.clone(),
            name,
            device_sign_in: DeviceAccess {
                address: devices.map_or_else(
                    || place.host.to_string(),
                    |devices| what_a_device_needs(&devices.place),
                ),
                name: name_of(devices),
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
    fn start(
        self,
        home: &Home,
        encryption: Option<&Encryption>,
        memory: Memory,
        new_devices: NewDevices,
    ) -> Portal {
        let sign_in = self.portal.sign_in();
        let is_new = sign_in.is_new();
        let where_it_is = sign_in_is_in("family", is_new, sign_in.path());
        let energy = Arc::new(Energies::new(memory, home.clock().clone()));
        let portal = self.portal.with_entrance(self.entrance);
        let portal = portal.with_energy(energy);
        let portal = portal.with_new_devices(new_devices);
        let page = portal.start(self.listener, home.clone());
        log_line(&where_it_is);
        // At the first start of all there is no phone yet.
        let was_there_before = encryption.filter(|_| !is_new);
        if let Some(line) = was_there_before.and_then(Encryption::about_the_phones) {
            log_line(&line);
        }
        let line = where_the_page_is(&self.place, &self.others);
        let wording = encryption.map(Encryption::wording).unwrap_or_default();
        log_line(&wording.corrected(&line));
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
    /// Also what a person [enters](entries) in a device.
    devices: Option<(SocketAddr, Known, String)>,
    page: Option<(SocketAddr, Known)>,
}

impl Whereabouts {
    fn of(devices: Option<&Devices>, page: Option<&Page>) -> io::Result<Self> {
        // The log says the place, whatever has happened since it was found.
        let known = |place: &Place, listens_at| {
            let (now, is_sure) = Place::now(listens_at);
            Known::new(place.clone(), is_sure && now == *place)
        };
        let devices = devices.map(|devices| {
            let DevicePorts { plain, encrypted } = &devices.ports;
            let plain = plain.as_ref().map(|(listener, _)| listener);
            let listener = plain.or(encrypted.as_ref());
            let listener = listener.ok_or_else(|| io::Error::other("your devices have no port"))?;
            let listens_at = listener.local_addr()?;
            let known = known(&devices.place, listens_at);
            let sign_in = &devices.sign_in;
            let entries = entries(sign_in.name(), &format!("in {}", sign_in.path().display()));
            io::Result::Ok((listens_at, known, entries))
        });
        let page = page.map(|page| {
            let listens_at = page.listener.local_addr()?;
            io::Result::Ok((listens_at, known(&page.place, listens_at)))
        });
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
        encryption: Option<Box<Encryption>>,
    ) {
        let mut lookout = encryption.map(Lookout::on);
        loop {
            sleep(LOOK_AGAIN).await;
            let wording = lookout.as_ref().map(Lookout::wording);
            let wording = wording.map_or_else(Wording::default, Wording::clone);
            let say = |line: &str| log_line(&wording.corrected(line));
            let moved = self.look(Place::now, Addresses::others_than, is_still_here, say);
            if let (Some(on_the_page), Some(address)) = (&on_the_page, moved) {
                on_the_page.is_now(address);
            }
            if let Some(lookout) = &mut lookout {
                let page = self.page.as_ref().map(|(_, known)| known.place());
                lookout.look(page, log_line).await;
            }
        }
    }

    /// Look once. `find` says where others reach what listens at an address, and
    /// whether that is sure; `others` which more addresses it is open on; and
    /// `is_here` whether this computer has an address.
    /// Returns what the page has to say from now on, if that is news.
    fn look(
        &mut self,
        find: impl Fn(SocketAddr) -> (Place, bool),
        others: impl Fn(SocketAddr) -> Vec<Ipv4Addr>,
        is_here: impl Fn(IpAddr) -> bool,
        mut say: impl FnMut(&str),
    ) -> Option<String> {
        let mut for_devices = None;
        if let Some((listens_at, known, entries)) = &mut self.devices {
            let (now, is_sure) = find(*listens_at);
            if let Some(before) = known.is_now(now, is_sure) {
                let place = known.place();
                match before.host {
                    Host::Address(before) if !is_here(before) => {
                        say(&devices_have_to_know(place, before, entries));
                    }
                    _ => say(&where_devices_connect(place, entries)),
                }
                for_devices = Some(what_a_device_needs(place));
            }
        }
        let mut for_the_page = None;
        if let Some((listens_at, known)) = &mut self.page {
            let (now, is_sure) = find(*listens_at);
            if let Some(before) = known.is_now(now, is_sure) {
                let place = known.place();
                let line = where_the_page_is(place, &others(*listens_at));
                match before.host {
                    Host::Address(address) if !is_here(address) => say(&format!(
                        "{line}; it is no longer at http://{before}, and everybody signs in once \
                         more"
                    )),
                    _ => say(&line),
                }
                for_the_page = Some(place.host.to_string());
            }
        }
        if self.devices.is_some() {
            for_devices
        } else {
            for_the_page
        }
    }
}

/// Whether this computer has `address`. It can have several, one of a cable and
/// one of Wi-Fi for example, and is found at each. Nobody hears of the question:
/// only an address of its own can be that of a socket (bind(2)).
fn is_still_here(address: IpAddr) -> bool {
    UdpSocket::bind((address, 0)).is_ok()
}

/// The name that the devices sign in with.
fn name_of(devices: Option<&Devices>) -> String {
    let name = devices.map_or(USER_NAME, |devices| devices.sign_in.name());
    name.to_owned()
}

/// What a person enters in a device besides the address: this `name`, and a
/// password of which only its `place` is said.
fn entries(name: &str, place: &str) -> String {
    format!("User {name}, and the password {place}")
}

/// Where the devices of the home connect. The words are those on the page of a
/// device with Tasmota.
fn where_devices_connect(place: &Place, entries: &str) -> String {
    let Place { host, port } = place;
    format!(
        "your devices can connect to {place} — in the settings of a device with Tasmota: Host \
         {host}, Port {port}, {entries}"
    )
}

/// What to do now that the devices of the home connect at `place` and no longer
/// at the address `before`.
fn devices_have_to_know(place: &Place, before: IpAddr, entries: &str) -> String {
    let Place { host, port } = place;
    format!(
        "this computer has another address in your network, {host} instead of {before}: your \
         devices do not find your home until you enter it — in the settings of a device with \
         Tasmota: Host {host}, Port {port}, {entries}"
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
    /// Where commands reach the home.
    counter: Option<Counter>,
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
            counter,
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
            () = follow_the_time_zone(home.as_ref()) => {}
        }

        let _ = close.send(());
        let shown = match shown {
            Some(ended) => ended,
            None => page.await,
        };
        // Rules for this moment have their time while the devices are there. What
        // is heard of the devices from now on comes from the stop, and is no
        // reason to switch anything.
        if let Some(home) = &home {
            automations::say_what_ends(home, log_line);
            home.stop_automations().await;
        }
        if let Some(counter) = counter {
            counter.close().await;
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

/// Have the home, if the node has one, go by the time zone of its computer also
/// when somebody puts that right, and say so. Its clock and its rules follow at
/// once. The helpers, the energy and the forecast for the roof have read it at
/// their start and keep it. This does not end.
async fn follow_the_time_zone(home: Option<&Home>) {
    let Some(home) = home else {
        return std::future::pending().await;
    };
    let clock = home.clock();
    loop {
        sleep(LOOK_AGAIN).await;
        if clock.refresh_zone() {
            let now = clock.now();
            let there = clock.zone().map(|zone| format!(" in {zone}"));
            log_line(&format!(
                "the time zone of this computer has changed: it is {:02}:{:02} now{}, and your \
                 rules go by that — start your home again so that schedules and what it counts by \
                 the day do too",
                now.hour(),
                now.minute(),
                there.unwrap_or_default()
            ));
        }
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
    use std::fs;
    use std::io::Write as _;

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
            Ok((listens_at, Known::new(at("hub", port), false)))
        };
        Ok(Whereabouts {
            devices: devices.map(port).transpose()?.map(|(listens_at, known)| {
                let entries = entries("workshop", "in /data/devices.txt");
                (listens_at, known, entries)
            }),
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
                let find = |listens_at: SocketAddr| (at(host, listens_at.port()), true);
                whereabouts.look(
                    find,
                    |_| vec![tunnel],
                    |_| false,
                    |line| said.push(line.to_owned()),
                )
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
                let entries = format!("Host 192.0.2.7, Port {port}, User workshop");
                assert!(line.contains(&entries), "{line}");
                assert!(
                    line.ends_with("the password in /data/devices.txt"),
                    "{line}"
                );
                assert!(!line.contains("instead of"), "{line}");
            }
            assert_eq!(said, Vec::<String>::new());
        }
        Ok(())
    }

    /// The router has given the hub another address, weeks after the start.
    #[test]
    fn a_change_names_both_addresses_and_what_to_do() -> TestResult {
        let mut whereabouts = without_an_address(Some(1883), 8123)?;
        let mut said = Vec::new();
        for host in ["192.0.2.7", "192.0.2.20"] {
            said.clear();
            let find = |listens_at: SocketAddr| (at(host, listens_at.port()), true);
            whereabouts.look(
                find,
                |_| vec![],
                |_| false,
                |line| said.push(line.to_owned()),
            );
        }
        let [devices, page] = &said[..] else {
            return Err(format!("{said:?}").into());
        };
        assert!(
            devices.contains("192.0.2.20 instead of 192.0.2.7"),
            "{devices}"
        );
        assert!(
            devices.contains("Host 192.0.2.20, Port 1883, User workshop"),
            "{devices}"
        );
        assert!(
            devices.ends_with("the password in /data/devices.txt"),
            "{devices}"
        );
        assert!(page.contains("is at http://192.0.2.20:8123 "), "{page}");
        assert!(
            page.contains("no longer at http://192.0.2.7:8123"),
            "{page}"
        );
        Ok(())
    }

    /// The devices have a name and a password from the home they were in before.
    /// Whoever has to enter the new address reads that name.
    #[tokio::test]
    async fn a_change_names_the_sign_in_that_the_household_has_chosen() -> TestResult {
        let name = format!("cave-home-places-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        cave_home_files::create_folder(&folder)?;
        let mut file = cave_home_files::create(&folder.join(FILE_NAME))?;
        file.write_all(b"name: workshop\npassword: since.2019.in.every.lamp\n")?;
        let config = MessagingConfig {
            bind_addr: "127.0.0.1".to_owned(),
            bind_port: 0,
            data_dir: folder.clone(),
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let ports = DevicePorts {
            plain: Some((listener, Unencrypted::All)),
            encrypted: None,
        };
        let devices = Devices::prepare(&config, ports, Some("house"));
        fs::remove_dir_all(&folder)?;
        let devices = devices?;
        // No single device is called like that, nor like what announcements begin with.
        for name in ["workshop", "house"] {
            let refused = devices.own.add(name).err().unwrap_or_default();
            assert!(refused.contains("for something else"), "{refused}");
        }
        let mut whereabouts = Whereabouts::of(Some(&devices), None)?;
        let mut said = Vec::new();
        whereabouts.look(
            |listens_at| (at("192.0.2.20", listens_at.port()), true),
            |_| vec![],
            |_| true,
            |line| said.push(line.to_owned()),
        );
        let file = folder.join(FILE_NAME);
        let expected = format!(", User workshop, and the password in {}", file.display());
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].ends_with(&expected), "{said:?}");
        Ok(())
    }

    /// A hub on Wi-Fi gets a cable as well. The lamps still find it at the
    /// address they have.
    #[test]
    fn an_address_that_is_still_there_is_not_called_gone() -> TestResult {
        let mut whereabouts = without_an_address(Some(1883), 8123)?;
        let mut said = Vec::new();
        for host in ["192.0.2.7", "192.0.2.20"] {
            said.clear();
            let find = |listens_at: SocketAddr| (at(host, listens_at.port()), true);
            whereabouts.look(
                find,
                |_| vec![],
                |_| true,
                |line| said.push(line.to_owned()),
            );
        }
        let [devices, page] = &said[..] else {
            return Err(format!("{said:?}").into());
        };
        assert!(
            devices.contains("can connect to 192.0.2.20:1883"),
            "{devices}"
        );
        assert!(page.contains("is at http://192.0.2.20:8123 "), "{page}");
        for line in &said {
            for gone in ["instead of", "no longer", "do not find", "192.0.2.7"] {
                assert!(!line.contains(gone), "`{gone}`: {line}");
            }
        }
        Ok(())
    }

    #[test]
    fn this_computer_knows_which_addresses_it_has() -> TestResult {
        assert!(is_still_here("127.0.0.1".parse()?));
        // One for documentation, which nobody has (RFC 5737).
        assert!(!is_still_here("192.0.2.7".parse()?));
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
