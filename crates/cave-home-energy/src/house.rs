// SPDX-License-Identifier: Apache-2.0
//! The balance of the house in the running home: it reads the sensors the
//! other adapters show, and shows what follows from them.

use crate::balance::{Answer, BatteryReading, House, Reading, Span};
use crate::day::{Calendar, Day, DaySums};
use crate::kept::Kept;
use crate::shown::{Board, Kind, Lang, Name, Thing, number, read_number};
use crate::slips::{PATIENCE, Slips};
use cave_home_hub::{Attributes, DeviceInfo, Event, Home, Refused};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::runtime::Handle;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::sleep;

const LOG: &str = "cave_home_energy";
const PLATFORM: &str = "energy";

/// How long the powers may not add up before they are not known: when the sun
/// comes out, one meter says so a few seconds before the other.
const MOMENT: time::Duration = time::Duration::minutes(1);

/// A sensor for power that goes in two directions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flow {
    pub entity: String,
    /// Whether the sensor counts the other way around.
    pub inverted: bool,
}

/// The meter between the house and the grid.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grid {
    /// Its power: above 0 it comes from the grid.
    pub power: Flow,
    /// The counter of what has come from the grid.
    pub taken: Option<String>,
    /// The counter of what has gone to the grid.
    pub given: Option<String>,
}

/// What one inverter of the roof gives to the house.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Roof {
    pub power: String,
    /// The counter of its energy, of all time or of the day.
    pub energy: Option<String>,
}

/// A battery of the house.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Battery {
    /// Its power: above 0 it gives.
    pub power: Flow,
    /// The counter of what it has given.
    pub given: Option<String>,
    /// The counter of what it has taken.
    pub taken: Option<String>,
    /// The place in [`EnergyConfig::roofs`] of the inverter it is behind, if
    /// what that inverter gives has the battery in it.
    pub behind: Option<usize>,
}

/// A charge point for a car.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Car {
    pub power: String,
    /// The counter of what cars have taken there.
    pub energy: Option<String>,
}

/// Which sensors of the home stand for which part of the house.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnergyConfig {
    /// Without it nobody knows what the rest of the house takes.
    pub grid: Option<Grid>,
    pub roofs: Vec<Roof>,
    pub batteries: Vec<Battery>,
    pub cars: Vec<Car>,
    pub language: Lang,
    /// Where the counters of the day are kept over a restart, `energy.json` in
    /// the data folder of the home say.
    pub file: Option<PathBuf>,
    /// How long it waits after a change for the others that belong to it.
    pub settle: Duration,
    /// How often it looks without a change: a day begins also when nothing
    /// happens.
    pub look: Duration,
}

impl Default for EnergyConfig {
    fn default() -> Self {
        Self {
            grid: None,
            roofs: Vec::new(),
            batteries: Vec::new(),
            cars: Vec::new(),
            language: Lang::En,
            file: None,
            settle: Duration::from_secs(1),
            look: Duration::from_secs(30),
        }
    }
}

/// Why there is no balance.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EnergyError {
    #[error("`{0}` is named twice for the energy of your home — it would be counted twice")]
    NamedTwice(String),
    #[error("a battery is behind inverter {0} of the roof, and there is none")]
    NoSuchRoof(usize),
    #[error("no part of your home is named for its energy")]
    NothingNamed,
    #[error("there is nothing the energy of your home could be worked out on")]
    NoRuntime,
}

impl EnergyConfig {
    /// Every sensor that is named.
    fn entities(&self) -> Vec<&String> {
        let grid = self.grid.iter().flat_map(|grid| {
            [
                Some(&grid.power.entity),
                grid.taken.as_ref(),
                grid.given.as_ref(),
            ]
        });
        let roofs = self.roofs.iter();
        let roofs = roofs.flat_map(|roof| [Some(&roof.power), roof.energy.as_ref()]);
        let batteries = self.batteries.iter().flat_map(|battery| {
            [
                Some(&battery.power.entity),
                battery.given.as_ref(),
                battery.taken.as_ref(),
            ]
        });
        let cars = self.cars.iter();
        let cars = cars.flat_map(|car| [Some(&car.power), car.energy.as_ref()]);
        let all = grid.chain(roofs).chain(batteries).chain(cars);
        all.flatten().collect()
    }

    fn check(&self) -> Result<(), EnergyError> {
        let mut seen = BTreeSet::new();
        for entity in self.entities() {
            if !seen.insert(entity) {
                return Err(EnergyError::NamedTwice(entity.clone()));
            }
        }
        if seen.is_empty() {
            return Err(EnergyError::NothingNamed);
        }
        let behind = self.batteries.iter().filter_map(|battery| battery.behind);
        let wrong = behind.into_iter().find(|roof| *roof >= self.roofs.len());
        wrong.map_or(Ok(()), |roof| Err(EnergyError::NoSuchRoof(roof + 1)))
    }
}

/// The balance of the house, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later, and does not keep what it has counted last.
#[derive(Debug)]
pub struct Energy {
    stop: oneshot::Sender<()>,
    running: JoinHandle<()>,
    /// It ends when the sensors are in the home.
    looked: Option<oneshot::Receiver<()>>,
}

impl Energy {
    /// Work out the balance of `home` from the sensors in `config` until it is
    /// stopped. It runs on the tokio runtime this is called on.
    ///
    /// # Errors
    /// A sensor stands for two parts of the house, a battery is behind an
    /// inverter there is not, no sensor is named, or there is no runtime.
    pub fn start(config: EnergyConfig, home: &Home) -> Result<Self, EnergyError> {
        config.check()?;
        let runtime = Handle::try_current().map_err(|_| EnergyError::NoRuntime)?;
        let (stop, stopped) = oneshot::channel();
        let (look, looked) = oneshot::channel();
        let running = runtime.spawn(run(config, home.clone(), stopped, look));
        Ok(Self {
            stop,
            running,
            looked: Some(looked),
        })
    }

    /// Wait until its sensors are in the home. Rules that are read afterwards find
    /// them.
    pub async fn first_look(&mut self) {
        if let Some(looked) = self.looked.take() {
            // Without a word it has ended, and there is nothing to wait for.
            let _ = looked.await;
        }
    }

    /// Stop, and wait until nothing of it runs any more. Its sensors stay in
    /// the home and are not available.
    pub async fn stop(self) {
        // Nobody hears it if it has ended already.
        let _ = self.stop.send(());
        if let Err(error) = self.running.await {
            tracing::error!(
                target: LOG,
                "the energy of your home has ended: {error} — start your home again"
            );
        }
    }
}

async fn run(
    config: EnergyConfig,
    home: Home,
    mut stopped: oneshot::Receiver<()>,
    looked: oneshot::Sender<()>,
) {
    let mut looked = Some(looked);
    let changed = Arc::new(Notify::new());
    let entities: BTreeSet<String> = config.entities().into_iter().cloned().collect();
    let teller = changed.clone();
    let listener = move |event: &Event| {
        let entity = event.data["entity_id"].as_str();
        if entity.is_some_and(|entity| entities.contains(entity)) {
            teller.notify_one();
        }
    };
    let _listening = home
        .bus()
        .async_listen_dyn("state_changed", Arc::new(listener));
    let (settle, look) = (config.settle, config.look);
    let (mut kept, sums) = Kept::new(config.file.clone()).loaded().await;
    let mut keeper = Keeper {
        calendar: Calendar::of(home.clock()),
        slips: Slips::since(home.clock().now()),
        board: Board::new(home, PLATFORM),
        config,
        sums,
        trouble: None,
        added_up: BTreeMap::new(),
    };
    loop {
        if keeper.look().is_err() {
            // The home has stopped.
            break;
        }
        if let Some(looked) = looked.take() {
            // Nobody may wait for it.
            let _ = looked.send(());
        }
        kept = kept.saved_now_and_then(keeper.sums.clone()).await;
        tokio::select! {
            biased;
            _ = &mut stopped => break,
            () = changed.notified() => {
                tokio::select! {
                    biased;
                    _ = &mut stopped => break,
                    () = sleep(settle) => {}
                }
            }
            () = sleep(look) => {}
        }
    }
    let _ = keeper.board.take_away("");
    kept.saved(keeper.sums).await;
}

/// The sums of the day, by the unique id of their sensor.
type Sums = BTreeMap<String, DaySums>;

struct Keeper {
    config: EnergyConfig,
    calendar: Calendar,
    board: Board,
    sums: Sums,
    slips: Slips,
    /// Since when something is wrong, and whether the log says so.
    trouble: Option<(OffsetDateTime, bool)>,
    /// When the powers did add up last, by the unique id of their sensor.
    added_up: BTreeMap<&'static str, OffsetDateTime>,
}

/// A sum of the day: its unique id, the counters it is made of, each with the
/// sensor for the power of the same thing, and how to work it out from what
/// they have counted.
struct DaySum<'a> {
    id: &'static str,
    /// `None` is a counter the household has not named.
    counters: Vec<(Option<&'a String>, &'a String)>,
    work: fn(&House) -> Answer,
}

impl Keeper {
    /// Look at the sensors, and show what follows from them.
    fn look(&mut self) -> Result<(), Refused> {
        let now = self.board.home().clock().now();
        for slip in self
            .slips
            .find(self.board.home(), now, self.config.entities())
        {
            tracing::warn!(
                target: LOG,
                "your home has no `{slip}`, which you have named for its energy — `cave-home devices` \
                 shows what your sensors are called"
            );
        }
        self.look_at_power(now)?;
        if let Some(day) = self.calendar.day(now, 0) {
            self.look_at_day(now, &day)?;
        }
        Ok(())
    }

    /// What `entity` says, and what the household calls it.
    fn read(&self, entity: &str, inverted: bool) -> Reading {
        let state = self.board.home().states().get(entity);
        let name = state
            .as_ref()
            .map_or_else(|| entity.to_owned(), cave_home_hub::State::name);
        let value = state.and_then(|state| read_number(&state.state, &state.attributes));
        let value = value.map(|value| if inverted { -value } else { value });
        Reading { name, value }
    }

    fn look_at_power(&mut self, now: OffsetDateTime) -> Result<(), Refused> {
        let config = &self.config;
        let flow = |flow: &Flow| self.read(&flow.entity, flow.inverted);
        let batteries = config.batteries.iter().map(|battery| BatteryReading {
            gives: flow(&battery.power),
            is_behind_roof: battery.behind.is_some(),
        });
        let house = House {
            grid: config.grid.as_ref().map(|grid| flow(&grid.power)),
            roofs: config
                .roofs
                .iter()
                .map(|roof| self.read(&roof.power, false))
                .collect(),
            batteries: batteries.collect(),
            cars: config
                .cars
                .iter()
                .map(|car| self.read(&car.power, false))
                .collect(),
        };
        let grid = house.grid.as_ref().map(|grid| {
            let missing = || Answer::Missing(vec![grid.name.clone()]);
            grid.value.map_or_else(missing, Answer::Known)
        });
        let rest = house.rest(Span::Now);
        self.note(now, rest.as_ref());
        for (id, answer) in [
            ("grid_power", grid),
            (
                "solar_power",
                (!house.roofs.is_empty()).then(|| house.sun(Span::Now)),
            ),
            (
                "battery_power",
                (!house.batteries.is_empty()).then(|| house.battery()),
            ),
            ("car_power", (!house.cars.is_empty()).then(|| house.cars())),
            ("rest_power", rest),
            ("spare_power", house.to_spare()),
        ] {
            let Some(answer) = answer else {
                continue;
            };
            if answer == Answer::DoesNotAddUp {
                // One meter may be a few seconds behind the other.
                let last = self.added_up.get(id);
                if last.is_some_and(|last| (*last..*last + MOMENT).contains(&now)) {
                    continue;
                }
            } else {
                self.added_up.insert(id, now);
            }
            self.show(id, Kind::Power, &answer, Attributes::new())?;
        }
        Ok(())
    }

    /// Have the log say once what has been wrong for a while.
    fn note(&mut self, now: OffsetDateTime, rest: Option<&Answer>) {
        let sentence = match rest {
            None | Some(Answer::Known(_)) => {
                self.trouble = None;
                return;
            }
            Some(Answer::Missing(names)) => format!(
                "what the rest of your home takes is not known: nothing is heard of {}",
                names.join(", ")
            ),
            Some(Answer::DoesNotAddUp) => "what the rest of your home takes is not known: your \
                 meters say that more goes out than comes in — is a part of the roof not named, or \
                 does a meter count the other way around?"
                .to_owned(),
        };
        let (since, is_said) = self.trouble.get_or_insert((now, false));
        if !*is_said && now - *since >= PATIENCE {
            *is_said = true;
            tracing::warn!(target: LOG, "{sentence}");
        }
    }

    fn look_at_day(&mut self, now: OffsetDateTime, day: &Day) -> Result<(), Refused> {
        let config = self.config.clone();
        for sum in day_sums(&config) {
            let (mut missing, mut values) = (Vec::new(), BTreeMap::new());
            for (counter, power) in &sum.counters {
                let Some(counter) = counter else {
                    let name = self.read(power, false).name;
                    missing.push(format!("{name} (kWh)"));
                    continue;
                };
                let Reading { name, value } = self.read(counter, false);
                if value.is_none() {
                    missing.push(name);
                }
                values.insert((*counter).clone(), value);
            }
            let sums = self.sums.entry(sum.id.to_owned()).or_default();
            if values.len() == sum.counters.len() {
                sums.hear(now, day, &values);
            }
            let began = sums.began(day);
            let answer = if missing.is_empty() {
                (sum.work)(&house_of_day(&config, sums))
            } else {
                Answer::Missing(missing)
            };
            let began = began.and_then(|began| began.format(&Rfc3339).ok());
            let more = began.map(|began| ("last_reset".to_owned(), json!(began)));
            let more = Attributes::from_iter(more);
            self.show(sum.id, Kind::EnergySince, &answer, more)?;
        }
        Ok(())
    }

    fn show(
        &mut self,
        id: &'static str,
        kind: Kind,
        answer: &Answer,
        mut more: Attributes,
    ) -> Result<(), Refused> {
        let state = match answer {
            Answer::Known(value) => number(*value),
            Answer::Missing(names) => {
                more.insert("missing".to_owned(), json!(names));
                None
            }
            Answer::DoesNotAddUp => {
                more.insert("does_not_add_up".to_owned(), json!(true));
                None
            }
        };
        let thing = Thing {
            unique_id: id.to_owned(),
            kind,
            name: name(id).text(self.config.language).to_owned(),
        };
        let device = DeviceInfo {
            identifiers: vec![(PLATFORM.to_owned(), "house".to_owned())],
            ..DeviceInfo::default()
        };
        self.board.show(&device, &thing, state.as_deref(), more)?;
        Ok(())
    }
}

/// The sums of the day for the parts of the house there are.
fn day_sums(config: &EnergyConfig) -> Vec<DaySum<'_>> {
    let grid = |is_taken: bool| {
        let grid = config.grid.iter();
        let counters = grid.map(move |grid| {
            let counter = if is_taken { &grid.taken } else { &grid.given };
            (counter.as_ref(), &grid.power.entity)
        });
        counters.collect::<Vec<_>>()
    };
    let batteries = |is_given: bool, behind: Option<bool>| {
        let batteries = config
            .batteries
            .iter()
            .filter(move |battery| behind.is_none_or(|behind| battery.behind.is_some() == behind));
        let counters = batteries.map(move |battery| {
            let counter = if is_given {
                &battery.given
            } else {
                &battery.taken
            };
            (counter.as_ref(), &battery.power.entity)
        });
        counters.collect::<Vec<_>>()
    };
    let roofs = config.roofs.iter();
    let roofs: Vec<_> = roofs
        .map(|roof| (roof.energy.as_ref(), &roof.power))
        .collect();
    let cars = config.cars.iter();
    let cars: Vec<_> = cars.map(|car| (car.energy.as_ref(), &car.power)).collect();

    let mut sums = vec![
        DaySum {
            id: "grid_energy_taken",
            counters: grid(true),
            work: |house| grid_flow(house, 1.0),
        },
        DaySum {
            id: "grid_energy_given",
            counters: grid(false),
            work: |house| grid_flow(house, -1.0),
        },
        DaySum {
            id: "battery_energy_given",
            counters: batteries(true, None),
            work: House::battery,
        },
        DaySum {
            id: "battery_energy_taken",
            counters: batteries(false, None),
            work: |house| match house.battery() {
                Answer::Known(value) => Answer::Known(-value),
                answer => answer,
            },
        },
        DaySum {
            id: "car_energy",
            counters: cars.clone(),
            work: House::cars,
        },
    ];
    if !roofs.is_empty() {
        let behind = [batteries(true, Some(true)), batteries(false, Some(true))];
        sums.push(DaySum {
            id: "solar_energy",
            counters: [roofs.clone(), behind.concat()].concat(),
            work: |house| house.sun(Span::Day),
        });
    }
    if config.grid.is_some() {
        let beside = [batteries(true, Some(false)), batteries(false, Some(false))];
        sums.push(DaySum {
            id: "rest_energy",
            counters: [grid(true), grid(false), roofs, beside.concat(), cars].concat(),
            work: |house| {
                let nothing = || Answer::Missing(Vec::new());
                house.rest(Span::Day).unwrap_or_else(nothing)
            },
        });
    }
    sums.retain(|sum| !sum.counters.is_empty());
    sums
}

fn grid_flow(house: &House, factor: f64) -> Answer {
    let value = house.grid.as_ref().and_then(|grid| grid.value);
    value.map_or_else(
        || Answer::Missing(Vec::new()),
        |value| Answer::Known(factor * value),
    )
}

/// The house as `sums` have counted it. A counter that is not among them has
/// counted nothing: who asks for a sum that needs it has it among them.
fn house_of_day(config: &EnergyConfig, sums: &DaySums) -> House {
    let counted = |counter: &Option<String>| {
        let counter = counter.as_ref();
        counter
            .and_then(|counter| sums.sum(counter))
            .unwrap_or_default()
    };
    let reading = |name: &String, value: f64| Reading {
        name: name.clone(),
        value: Some(value),
    };
    let net = |plus: &Option<String>, minus: &Option<String>| counted(plus) - counted(minus);
    let grid = config.grid.as_ref();
    let roofs = config.roofs.iter();
    let batteries = config.batteries.iter().map(|battery| BatteryReading {
        gives: reading(&battery.power.entity, net(&battery.given, &battery.taken)),
        is_behind_roof: battery.behind.is_some(),
    });
    let cars = config.cars.iter();
    House {
        grid: grid.map(|grid| reading(&grid.power.entity, net(&grid.taken, &grid.given))),
        roofs: roofs
            .map(|roof| reading(&roof.power, counted(&roof.energy)))
            .collect(),
        batteries: batteries.collect(),
        cars: cars
            .map(|car| reading(&car.power, counted(&car.energy)))
            .collect(),
    }
}

/// What the sensor with this unique id is called.
fn name(id: &str) -> Name {
    match id {
        "grid_power" => Name::new("Grid power", "Netzleistung", "Şebeke gücü"),
        "solar_power" => Name::new("Solar power", "Solarleistung", "Güneş gücü"),
        "battery_power" => Name::new("Battery power", "Batterieleistung", "Batarya gücü"),
        "car_power" => Name::new("Car charging power", "Ladeleistung Auto", "Araç şarj gücü"),
        "spare_power" => Name::new(
            "Solar power to spare",
            "Überschüssige Solarleistung",
            "Fazla güneş gücü",
        ),
        "rest_power" => Name::new(
            "Rest of the home power",
            "Leistung im übrigen Haus",
            "Evin geri kalanının gücü",
        ),
        "grid_energy_taken" => Name::new(
            "Energy from the grid today",
            "Energie aus dem Netz heute",
            "Bugün şebekeden alınan enerji",
        ),
        "grid_energy_given" => Name::new(
            "Energy to the grid today",
            "Energie ins Netz heute",
            "Bugün şebekeye verilen enerji",
        ),
        "battery_energy_given" => Name::new(
            "Energy from the battery today",
            "Energie aus der Batterie heute",
            "Bugün bataryadan alınan enerji",
        ),
        "battery_energy_taken" => Name::new(
            "Energy into the battery today",
            "Energie in die Batterie heute",
            "Bugün bataryaya giden enerji",
        ),
        "car_energy" => Name::new(
            "Energy for the car today",
            "Energie fürs Auto heute",
            "Bugün araca giden enerji",
        ),
        "solar_energy" => Name::new(
            "Solar energy today",
            "Solarenergie heute",
            "Bugünkü güneş enerjisi",
        ),
        _ => Name::new(
            "Rest of the home today",
            "Übriges Haus heute",
            "Bugün evin geri kalanı",
        ),
    }
}
