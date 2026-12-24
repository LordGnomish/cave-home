// SPDX-License-Identifier: Apache-2.0
//! Inverters, meters and batteries in the running home (ADR-035).
//!
//! ```no_run
//! use cave_home_energy::{Address, Pace};
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_solar_forecast::Site;
//! use cave_home_solar_sunspec::home::{Place, SunSpec, SunSpecConfig};
//! use cave_home_solar_sunspec::modbus::PORT;
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let config = SunSpecConfig {
//!     // The inverter, and the meter that is reached through it.
//!     places: vec![Place {
//!         address: Address::read("192.0.2.10", PORT)?,
//!         units: vec![1, 200],
//!         pace: Pace::default(),
//!     }],
//!     site: Some(Site::new(52.5, 13.4)?),
//!     ..SunSpecConfig::default()
//! };
//! let inverters = SunSpec::start(config, &home)?;
//! // … the inverter is in `home.states()` a moment later.
//! inverters.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What the home gets
//!
//! A device for each one that says who it is (model 1), with what its other
//! models say. The unique ids are its maker and its serial number with one of
//! these behind them; a device without a serial number has its address, its
//! unit and its place in the chain instead.
//!
//! | id | from the models |
//! |---|---|
//! | `power`, `current`, `voltage`, `frequency`, `dc_power`, `energy`, `temperature`, `status`, `problem` | 101 to 103, 111 to 113, 701 |
//! | `string_1_power`, `string_1_energy`, `string_1_voltage`, `string_1_current`, … | 160 |
//! | `meter_power`, `meter_consumed`, `meter_produced` | 201 to 204, 211 to 214 |
//! | `battery_charge`, `battery_power`, `battery_status`, `battery_problem` | 802, 713, 124 |
//! | `battery_energy`, `battery_return_energy` | 160 of an inverter of Fronius: what came out of its battery, and what went into it |
//!
//! What a device has never said is not in the home. `problem` has the attribute
//! `problems`, a list. The power of a battery is above 0 when it gives; that of
//! a meter is as the meter counts, because the models do not say which way.
//!
//! # Night
//!
//! Many inverters are gone from the network at night. One that does not answer
//! while the sun is down, or that has said good night before
//! ([`cave_home_solar_forecast::night`]), is `sleeping`: it gives 0 W, its
//! counters keep what they had, and the log says nothing. Any other device that
//! does not answer twice is not available, and the log says so once.
//!
//! # Questions
//!
//! Each address has one connection, on which one question is asked at a time
//! ([`crate::modbus`]). Nothing is ever written.

mod chain;
mod things;

use crate::battery::decode_battery;
use crate::modbus::{Client, ModbusError, Refusal};
use crate::strings::decode_strings;
use crate::{decode_inverter, decode_meter, inverter_events};
use cave_home_energy::{Address, Board, Kind, Lang, Pace, tidy};
use cave_home_hub::{DeviceInfo, Home, Refused};
use cave_home_solar_forecast::Site;
use cave_home_solar_forecast::night::may_sleep;
use chain::{Block, Found, Identity, Trouble};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use things::{Shown, Things};
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::sleep;

const LOG: &str = "cave_home_solar_sunspec";
const PLATFORM: &str = "sunspec";

/// What a device is called that has not said its name.
const NAMELESS: &str = "the inverter";

/// So often a device may miss a question before it counts as gone.
const MISSES: u32 = 2;

/// While a device is missing that was behind a unit before, the unit is asked
/// for its devices again after so many seconds: a meter can be slower to start
/// than its inverter.
const LOOK_AGAIN_S: i64 = 5 * 60;

/// Where devices are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub address: Address,
    /// The numbers of the devices behind this address. Most inverters are 1;
    /// some have their meter behind a number of its own.
    pub units: Vec<u8>,
    /// How often they are asked.
    pub pace: Pace,
}

/// The settings of the adapter.
#[derive(Debug, Clone, Default)]
pub struct SunSpecConfig {
    pub places: Vec<Place>,
    /// Where the house is, to know when it is night there.
    pub site: Option<Site>,
    pub language: Lang,
}

/// Why the adapter has not started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("there is nothing the inverters could run on")]
pub struct NoRuntime;

/// Which place and which unit there shows which device: one that is named twice
/// is shown once.
type Owners = Arc<Mutex<HashMap<String, (usize, u8)>>>;

/// The devices of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
#[derive(Debug)]
pub struct SunSpec {
    stop: watch::Sender<()>,
    /// One task for each address.
    running: Vec<JoinHandle<()>>,
}

impl SunSpec {
    /// Look after the devices in `config` and keep `home` up to date until it
    /// is stopped. It does not wait for them.
    ///
    /// It runs on the tokio runtime this is called on.
    ///
    /// # Errors
    /// There is no such runtime.
    pub fn start(config: SunSpecConfig, home: &Home) -> Result<Self, NoRuntime> {
        let runtime = Handle::try_current().map_err(|_| NoRuntime)?;
        let owners = Owners::default();
        let (stop, stopped) = watch::channel(());
        let places = config.places.into_iter().enumerate();
        let running = places
            .map(|(number, place)| {
                let units = place.units.into_iter().map(Unit::new).collect();
                let station = Station {
                    number,
                    client: Client::new(place.address, place.pace),
                    board: Board::new(home.clone(), PLATFORM),
                    site: config.site,
                    language: config.language,
                    owners: owners.clone(),
                };
                runtime.spawn(station.run(units, place.pace, stopped.clone()))
            })
            .collect();
        Ok(Self { stop, running })
    }

    /// Stop looking after the devices, and wait until nothing of it runs any
    /// more. They stay in the home and are not available.
    pub async fn stop(self) {
        // Nobody hears it if all have ended already.
        let _ = self.stop.send(());
        for place in self.running {
            if let Err(error) = place.await {
                tracing::error!(
                    target: LOG,
                    "an inverter has ended: {error} — start your home again"
                );
            }
        }
    }
}

/// What is known of one unit behind an address.
struct Unit {
    number: u8,
    devices: Vec<Device>,
    /// Whether its models are to be looked for.
    is_new: bool,
    /// When that was done last, in seconds after 1970.
    looked: i64,
    /// The devices that have been there and are not.
    missing: HashSet<String>,
    /// How often in a row it has not answered while nothing was known of it.
    misses: u32,
    /// Whether the log says that something is wrong with it.
    is_said: bool,
    /// Whether the log says that a device behind it is shown for another place.
    is_twice: bool,
}

impl Unit {
    fn new(number: u8) -> Self {
        Self {
            number,
            devices: Vec::new(),
            is_new: true,
            looked: 0,
            missing: HashSet::new(),
            misses: 0,
            is_said: false,
            is_twice: false,
        }
    }
}

/// A device that has said who it is.
struct Device {
    /// What tells it from all others, for ever.
    key: String,
    info: DeviceInfo,
    found: Found,
    /// What it has said last.
    last: Vec<Shown>,
    /// Since when it has nothing to do, in seconds after 1970.
    good_night: Option<i64>,
    /// How often in a row it has not answered.
    misses: u32,
    /// How often in a row it has refused to say a part of it.
    refusals: u32,
    is_said: bool,
    /// Whether what it was taken for before is out of the home.
    is_tidy: bool,
}

/// Everything behind one address.
struct Station {
    number: usize,
    client: Client,
    board: Board,
    site: Option<Site>,
    language: Lang,
    owners: Owners,
}

impl Station {
    async fn run(mut self, mut units: Vec<Unit>, pace: Pace, mut stopped: watch::Receiver<()>) {
        let looking = async {
            loop {
                for unit in &mut units {
                    self.look(unit).await?;
                }
                sleep(pace.poll).await;
            }
        };
        tokio::select! {
            biased;
            _ = stopped.changed() => {}
            // It ends when the home has stopped.
            ended = looking => {
                let _: Result<(), Refused> = ended;
            }
        }
        let _ = self.board.take_away("");
    }

    fn now(&self) -> i64 {
        self.board.home().clock().now().unix_timestamp()
    }

    /// Look at one unit once.
    async fn look(&mut self, unit: &mut Unit) -> Result<(), Refused> {
        let since = self.now().saturating_sub(unit.looked).saturating_abs();
        if unit.is_new || (!unit.missing.is_empty() && since >= LOOK_AGAIN_S) {
            unit.looked = self.now();
            match chain::find(&self.client, unit.number).await {
                Ok(found) if found.iter().any(Found::is_understood) => self.meet(unit, found)?,
                // Those that are known are asked all the same.
                _ if !unit.is_new => {}
                Ok(_) => return self.miss_unit(unit, Trouble::Unknown),
                Err(trouble) => return self.miss_unit(unit, trouble),
            }
        }
        let mut is_away = false;
        for device in &mut unit.devices {
            let said = if is_away {
                Err(ModbusError::Silence)
            } else {
                self.ask(unit.number, device).await
            };
            match said {
                Ok(said) => self.hear(device, said)?,
                Err(error) => {
                    // The others would not answer either, each after a while.
                    is_away |= !matches!(error, ModbusError::Refused(_));
                    self.miss(unit.number, device)?;
                    // It may be another one now, or have another program.
                    unit.is_new = true;
                }
            }
        }
        Ok(())
    }

    /// `found` is behind the unit now.
    fn meet(&mut self, unit: &mut Unit, found: Vec<Found>) -> Result<(), Refused> {
        let mut before = std::mem::take(&mut unit.devices);
        let mut is_elsewhere = false;
        for (found, place) in found.into_iter().zip(1..) {
            let key = self.key(&found.identity, unit, place);
            let this = (self.number, unit.number);
            let owner = *self.owners.lock().entry(key.clone()).or_insert(this);
            if owner != this {
                is_elsewhere = true;
                if !unit.is_twice {
                    unit.is_twice = true;
                    tracing::warn!(
                        target: LOG,
                        "the inverter at {} is named twice — it is shown once",
                        self.client.address()
                    );
                }
                continue;
            }
            let info = info(&found.identity, &key);
            let known = before.iter().position(|device| device.key == key);
            let device = known.map(|at| before.swap_remove(at));
            unit.devices.push(match device {
                Some(device) => Device {
                    info,
                    found,
                    is_tidy: false,
                    ..device
                },
                None => Device {
                    key,
                    info,
                    found,
                    last: Vec::new(),
                    good_night: None,
                    misses: 0,
                    refusals: 0,
                    is_said: false,
                    is_tidy: false,
                },
            });
        }
        // Another device has taken its place.
        for gone in before {
            if self.let_go(&gone.key, unit.number) {
                self.board.take_away(&format!("{}_", gone.key))?;
            }
            unit.missing.insert(gone.key);
        }
        for device in &unit.devices {
            unit.missing.remove(&device.key);
        }
        // One that is shown for another place may be gone from there one day.
        unit.is_new = is_elsewhere;
        unit.misses = 0;
        unit.is_twice = is_elsewhere;
        if std::mem::take(&mut unit.is_said) && !is_elsewhere {
            tracing::warn!(
                target: LOG,
                "the inverter at {}, device {}, answers now",
                self.client.address(),
                unit.number
            );
        }
        Ok(())
    }

    /// What tells the device from all others, for ever: its maker and its
    /// serial number, or where it is.
    fn key(&self, identity: &Identity, unit: &Unit, place: usize) -> String {
        let has_serial = identity
            .serial
            .chars()
            .any(|letter| letter.is_alphanumeric() && letter != '0');
        let key = if has_serial {
            format!("{}_{}", identity.maker, identity.serial)
        } else {
            format!("{}_{}_{place}", self.client.address(), unit.number)
        };
        // Two in one chain with the same number are two.
        let mut key_of_this = key.clone();
        let mut count = 1;
        while unit.devices.iter().any(|device| device.key == key_of_this) {
            count += 1;
            key_of_this = format!("{key}#{count}");
        }
        key_of_this
    }

    /// The unit does not say what it is.
    fn miss_unit(&mut self, unit: &mut Unit, trouble: Trouble) -> Result<(), Refused> {
        unit.misses = unit.misses.saturating_add(1);
        for device in &mut unit.devices {
            self.miss(unit.number, device)?;
        }
        let is_known = !unit.devices.is_empty();
        let is_night = may_sleep(self.site, None, self.now());
        if unit.is_said || is_known || is_night || unit.misses < MISSES {
            return Ok(());
        }
        unit.is_said = true;
        let (address, number) = (self.client.address(), unit.number);
        match trouble {
            Trouble::Away => tracing::warn!(
                target: LOG,
                "the inverter at {address}, device {number}, does not answer — check that it has \
                 power and that `Modbus TCP` is switched on in its settings; \
                 for some makers `units` or `port` is another number"
            ),
            Trouble::Unknown => tracing::warn!(
                target: LOG,
                "the inverter at {address}, device {number}, does not say what your home \
                 understands — switch on `SunSpec` in its settings; for some makers `units` is another \
                 number"
            ),
        }
        Ok(())
    }

    /// Everything the device says. A model next to the inverter that it refuses
    /// is left out.
    async fn ask(&self, unit: u8, device: &Device) -> Result<Things, ModbusError> {
        let found = &device.found;
        let mut things = Things::new(device.key.clone(), self.language);
        let strange = |_| ModbusError::Strange;
        if let Some(block) = found.inverter() {
            let values = chain::read(&self.client, unit, block).await?;
            let says = decode_inverter(block.model, &values).map_err(strange)?;
            let events = inverter_events(block.model, &values).map_err(strange)?;
            things.inverter(&says, &events);
        }
        let mut refused = None;
        let mut flows = None;
        if let Some(block) = found.strings() {
            if let Some(values) = self.read(unit, block, &mut refused).await? {
                // Some have fewer strings than they say. The rest is still good.
                let mut strings = decode_strings(&values).unwrap_or_default();
                flows = found.flows_among(&mut strings);
                things.strings(&strings);
                if let Some(flows) = &flows {
                    things.flows(flows, strings.len());
                }
            }
        }
        if let Some(block) = found.meter() {
            if let Some(values) = self.read(unit, block, &mut refused).await? {
                things.meter(&decode_meter(block.model, &values).map_err(strange)?);
            }
        }
        if let Some(block) = found.battery() {
            if let Some(values) = self.read(unit, block, &mut refused).await? {
                let mut says = decode_battery(block.model, &values).map_err(strange)?;
                if let Some(flows) = &flows {
                    says.power_w = says.power_w.or_else(|| flows.power_w());
                }
                things.battery(&says);
            }
        }
        things.is_whole = refused.is_none();
        match refused {
            Some(why) if things.shown.is_empty() => Err(ModbusError::Refused(why)),
            _ => Ok(things),
        }
    }

    /// The values of `block`, or `None` and in `refused` why the device does
    /// not say them.
    async fn read(
        &self,
        unit: u8,
        block: Block,
        refused: &mut Option<Refusal>,
    ) -> Result<Option<Vec<u16>>, ModbusError> {
        match chain::read(&self.client, unit, block).await {
            Err(ModbusError::Refused(why)) => {
                *refused = Some(why);
                Ok(None)
            }
            values => values.map(Some),
        }
    }

    fn hear(&mut self, device: &mut Device, said: Things) -> Result<(), Refused> {
        self.show(&device.info, &said.shown)?;
        device.refusals = if said.is_whole {
            0
        } else {
            device.refusals.saturating_add(1)
        };
        if device.refusals >= MISSES {
            self.take_away_but(&device.key, &said.shown)?;
        }
        device.good_night = said.has_nothing_to_do.then(|| self.now());
        device.last = said.shown;
        device.misses = 0;
        if std::mem::take(&mut device.is_said) {
            let name = device.info.name.as_deref().unwrap_or(NAMELESS);
            tracing::warn!(target: LOG, "{name} at {} answers now", self.client.address());
        }
        if !said.no_strings.is_empty() && !device.is_tidy {
            self.remove(&said.no_strings)?;
            device.is_tidy = true;
        }
        Ok(())
    }

    fn show(&mut self, info: &DeviceInfo, things: &[Shown]) -> Result<(), Refused> {
        for shown in things {
            // A counter that is not read has not begun again.
            let is_kept = shown.thing.kind != Kind::Energy && self.board.has(&shown.thing);
            if shown.state.is_some() || is_kept {
                let state = shown.state.as_deref();
                let more = shown.more.clone();
                self.board.show(info, &shown.thing, state, more)?;
            }
        }
        Ok(())
    }

    /// Take everything whose id begins like one of these out of the home, also
    /// what it knows from an earlier start.
    fn remove(&self, beginnings: &[String]) -> Result<(), Refused> {
        for entity in self.board.home().own_entities(PLATFORM) {
            let id = entity.unique_id();
            if beginnings.iter().any(|begins| id.starts_with(begins)) {
                match entity.remove() {
                    // Somebody has done that already.
                    Err(Refused::Removed(_)) => {}
                    answer => answer?,
                }
            }
        }
        Ok(())
    }

    /// Have everything of the device `key` not available but for `these`.
    fn take_away_but(&mut self, key: &str, these: &[Shown]) -> Result<(), Refused> {
        let prefix = format!("{key}_");
        let is_one = |id: &str| these.iter().any(|shown| shown.thing.unique_id == id);
        self.board
            .take_away_if(|id| id.starts_with(&prefix) && !is_one(id))
    }

    /// Somebody else may show the device `key` from now on. Returns whether it was
    /// this `unit` that did: another one keeps what it shows.
    fn let_go(&self, key: &str, unit: u8) -> bool {
        let mut owners = self.owners.lock();
        let is_ours = owners.get(key) == Some(&(self.number, unit));
        if is_ours {
            owners.remove(key);
        }
        is_ours
    }

    /// The device has not answered.
    fn miss(&mut self, unit: u8, device: &mut Device) -> Result<(), Refused> {
        device.misses = device.misses.saturating_add(1);
        if device.misses < MISSES {
            return Ok(());
        }
        let owner = self.owners.lock().get(&device.key).copied();
        if owner.is_some_and(|owner| owner != (self.number, unit)) {
            // Who does not show it says nothing about it.
            return Ok(());
        }
        let has_inverter = device.found.inverter().is_some();
        let now = self.now();
        if has_inverter && may_sleep(self.site, device.good_night, now) {
            // It gets up some time after the sun.
            device.good_night.get_or_insert(now);
            let asleep: Vec<Shown> = device.last.iter().filter_map(Shown::asleep).collect();
            self.show(&device.info, &asleep)?;
            return self.take_away_but(&device.key, &asleep);
        }
        self.board.take_away(&format!("{}_", device.key))?;
        // It may come back in another place.
        self.let_go(&device.key, unit);
        if !device.is_said {
            device.is_said = true;
            let name = device.info.name.as_deref().unwrap_or(NAMELESS);
            tracing::warn!(
                target: LOG,
                "{name} at {} does not answer — check that it has power",
                self.client.address()
            );
        }
        Ok(())
    }
}

fn info(identity: &Identity, key: &str) -> DeviceInfo {
    let Identity {
        maker,
        model,
        version,
        serial,
    } = identity;
    DeviceInfo {
        identifiers: vec![(PLATFORM.to_owned(), key.to_owned())],
        name: tidy(model)
            .or_else(|| tidy(maker))
            .or_else(|| Some("Inverter".to_owned())),
        manufacturer: tidy(maker),
        model: tidy(model),
        sw_version: tidy(version),
        serial_number: tidy(serial),
        ..DeviceInfo::default()
    }
}
