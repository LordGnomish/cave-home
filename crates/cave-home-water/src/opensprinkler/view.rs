// SPDX-License-Identifier: Apache-2.0
//! A garden in the words of the home: domains, classes, units and attributes as
//! Home Assistant has them (`components/valve`, `number`, `sensor`,
//! `binary_sensor`). It has no `OpenSprinkler` of its own.

use super::PLATFORM;
use super::config::ControllerSettings;
use super::durations::{Durations, LONGEST};
use super::orders::{LONGEST_DELAY, Target};
use super::said::{Now, Options, Program, Sensor, Starter, Station};
use super::shown::Thing;
use super::words::{self, Language, Words};
use cave_home_hub::feature::valve;
use cave_home_hub::{Attributes, DeviceInfo, NewEntity};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::macros::format_description;

const UNKNOWN: &str = "unknown";

/// Everything the hub knows about a garden.
pub struct Known {
    /// What tells it from all others: its hardware address, or where it is if it
    /// does not say that.
    pub id: String,
    pub options: Options,
    pub stations: Vec<Station>,
    pub programs: Vec<Program>,
    pub now: Now,
    /// How far its clock is behind the time in UTC, in seconds.
    pub behind: i64,
    /// Turns of the meter today.
    pub turns_today: Option<f64>,
}

impl Known {
    /// What the unique ids of its programmes begin with.
    pub fn programs_begin_with(&self) -> String {
        format!("{}-program-", self.id)
    }

    pub fn id_of_program(&self, program: &Program) -> String {
        let (start, key) = (self.programs_begin_with(), &program.key);
        format!("{start}{}-{}", key.number, key.name)
    }

    pub fn id_of_station(&self, station: usize) -> String {
        format!("{}-station-{}", self.id, station + 1)
    }

    /// `time` by the clock of the garden, as Home Assistant writes a time.
    fn time(&self, time: i64) -> Option<String> {
        let form = format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]+00:00");
        let time = OffsetDateTime::from_unix_timestamp(time.checked_add(self.behind)?).ok()?;
        time.format(form).ok()
    }

    /// The time in so many seconds.
    fn time_in(&self, seconds: i64) -> Option<String> {
        self.time(self.now.clock.checked_add(seconds)?)
    }
}

/// What everything in one garden has in common.
pub struct View<'a> {
    pub known: &'a Known,
    pub settings: &'a ControllerSettings,
    pub durations: &'a Durations,
    pub language: Language,
}

impl View<'_> {
    /// What the household calls the garden.
    pub fn garden(&self) -> String {
        let own = self.settings.name.as_deref();
        let name = own.or(self.known.now.name.as_deref());
        let usual = self.language.of(words::GARDEN);
        name.unwrap_or(usual).to_owned()
    }

    fn station(&self, station: usize) -> String {
        let own = self.settings.stations.get(&(station + 1));
        let said = self.known.stations.get(station).map(|one| &one.name);
        let name = own.or(said).filter(|name| !name.is_empty());
        name.cloned().unwrap_or_else(|| {
            let number = (station + 1).to_string();
            self.language.with(words::STATION, &number)
        })
    }

    /// The name of a programme, or `manual` or `once`, which are the same in
    /// every language because rules ask for them.
    fn starter(&self, starter: Starter) -> Option<&str> {
        match starter {
            Starter::Hand => Some("manual"),
            Starter::Once => Some("once"),
            Starter::Program(index) => {
                let program = self.known.programs.get(index);
                program.map(|program| program.key.name.as_str())
            }
        }
    }

    /// Everything the home shows of it.
    pub fn things(&self) -> Vec<Thing> {
        let mut things = vec![self.switch(), self.stop(), self.rain_delay()];
        things.extend(self.pause());
        things.push(self.running());
        things.push(self.last());
        things.extend(self.level());
        things.extend(self.sensors());
        for (index, station) in self.known.stations.iter().enumerate() {
            if !station.is_disabled {
                things.push(self.valve(index));
                if !self.is_pump(index) {
                    things.push(self.duration(index));
                }
            }
        }
        for program in &self.known.programs {
            things.extend(self.program(program));
        }
        things
    }

    fn is_pump(&self, station: usize) -> bool {
        self.known.options.masters.contains(&station)
    }

    fn thing(&self, domain: &str, unique_id: String, name: String, state: String) -> Thing {
        Thing {
            entity: NewEntity {
                platform: PLATFORM.to_owned(),
                unique_id,
                domain: domain.to_owned(),
                name,
                device: Some(self.device()),
            },
            state,
            attributes: Attributes::new(),
            target: None,
        }
    }

    /// Something of the garden as a whole.
    fn whole(&self, domain: &str, mark: &str, name: Words, state: Option<String>) -> Thing {
        let unique_id = format!("{}-{mark}", self.known.id);
        let name = format!("{} {}", self.garden(), self.language.of(name));
        let state = state.unwrap_or_else(|| UNKNOWN.to_owned());
        self.thing(domain, unique_id, name, state)
    }

    fn device(&self) -> DeviceInfo {
        let known = self.known;
        let mut device = DeviceInfo::default();
        device
            .identifiers
            .push((PLATFORM.to_owned(), known.id.clone()));
        if let Some(mac) = &known.now.mac {
            let digits: Vec<char> = mac.chars().collect();
            let pairs = digits.chunks(2).map(|pair| pair.iter().collect::<String>());
            let mac = pairs.collect::<Vec<_>>().join(":");
            device.connections.push(("mac".to_owned(), mac));
        }
        device.manufacturer = Some("OpenSprinkler".to_owned());
        device.name = Some(self.garden());
        device.sw_version = Some(known.options.version());
        let hardware = known.options.hardware.filter(|number| *number > 0);
        device.hw_version = hardware.map(|number| format!("{}.{}", number / 10, number % 10));
        device.configuration_url = Some(format!("http://{}/", self.settings.address));
        device
    }

    fn switch(&self) -> Thing {
        let now = &self.known.now;
        // Before 2.2.1(1) a pause is only switched: one that has ended in between
        // would begin again.
        let can_pause = now.is_paused.is_some() && self.known.options.is_from(221, 1);
        self.whole(
            "switch",
            "watering",
            words::WATERING,
            Some(on_off(now.is_enabled)),
        )
        .for_(Target::Garden { can_pause })
    }

    fn stop(&self) -> Thing {
        self.whole("button", "stop", words::STOP, None)
            .for_(Target::Stop)
    }

    /// The hours that are left. One that has begun counts.
    fn rain_delay(&self) -> Thing {
        let now = &self.known.now;
        let left = now
            .delayed_until
            .map_or(0, |end| end.saturating_sub(now.clock));
        let hours = left.div_ceil_by(3600).to_string();
        let until = now.delayed_until.and_then(|end| self.known.time(end));
        self.whole("number", "rain-delay", words::RAIN_DELAY, Some(hours))
            .with(number(0, LONGEST_DELAY, "h"))
            .with([("until", json!(until))])
            .for_(Target::RainDelay)
    }

    fn pause(&self) -> Option<Thing> {
        let is_paused = self.known.now.is_paused?;
        let state = Some(on_off(is_paused));
        Some(self.whole("binary_sensor", "paused", words::PAUSED, state))
    }

    fn running(&self) -> Thing {
        let now = &self.known.now;
        let starter = now.starter();
        let state = starter.map_or(Some("idle"), |starter| self.starter(starter));
        let thing = self.whole(
            "sensor",
            "running",
            words::RUNNING,
            state.map(str::to_owned),
        );
        let Some(starter) = starter else {
            return thing;
        };
        let open = now.open_for(starter).map(|station| self.station(station));
        let left = now.over_in(starter);
        thing.with([
            ("stations", json!(open.collect::<Vec<_>>())),
            ("minutes_left", json!(left.map(minutes))),
            (
                "ends_at",
                json!(left.and_then(|left| self.known.time_in(left))),
            ),
        ])
    }

    fn last(&self) -> Thing {
        let last = self.known.now.last;
        let state = last.and_then(|last| self.known.time(last.end));
        let thing = self
            .whole("sensor", "last", words::LAST, state)
            .with([("device_class", json!("timestamp"))]);
        let Some(last) = last else { return thing };
        let starter = last.starter.and_then(|starter| self.starter(starter));
        thing.with([
            ("station", json!(self.station(last.station))),
            ("minutes", json!(minutes(last.took))),
            ("started_by", json!(starter)),
        ])
    }

    fn level(&self) -> Option<Thing> {
        let level = self.known.options.level?.to_string();
        let thing = self.whole("sensor", "level", words::LEVEL, Some(level));
        Some(thing.with([
            ("unit_of_measurement", json!("%")),
            ("state_class", json!("measurement")),
        ]))
    }

    /// What is at the terminals for sensors.
    fn sensors(&self) -> Vec<Thing> {
        let (now, options) = (&self.known.now, &self.known.options);
        let mut things = Vec::new();
        let mut before = Vec::new();
        for (index, kind) in options.sensors.iter().enumerate() {
            let Some(kind) = *kind else { continue };
            let (words, class) = match kind {
                Sensor::Flow => {
                    things.extend(self.meter());
                    continue;
                }
                Sensor::Rain => (words::RAIN, Some("moisture")),
                Sensor::Soil => (words::SOIL, Some("moisture")),
                Sensor::Switch => (words::SWITCH, None),
            };
            let state = now.active.get(index).copied().flatten().map(on_off);
            let mark = format!("sensor-{}", index + 1);
            let mut thing = self.whole("binary_sensor", &mark, words, state);
            if before.contains(&kind) {
                thing.entity.name = format!("{} {}", thing.entity.name, index + 1);
            }
            before.push(kind);
            things.push(match class {
                // Not in Home Assistant. By its class it would be a leak.
                Some(class) => {
                    thing.with([("device_class", json!(class)), ("danger", json!(false))])
                }
                None => thing,
            });
        }
        things
    }

    /// How much runs now, and how much has run today.
    fn meter(&self) -> [Thing; 2] {
        let known = self.known;
        let unit = self.settings.volume;
        // Without its rate, nobody knows what a turn is.
        let pulse = Some(known.options.pulse).filter(|pulse| *pulse > 0.0);
        let volume = |turns: Option<f64>| Some(rounded(turns? * pulse?));
        let flow = volume(known.now.turns.map(|turns| turns * 60.0));
        let used = volume(known.turns_today);
        let looks = |class: &str, unit: &str, adds_up: &str| {
            [
                ("device_class", json!(class)),
                ("unit_of_measurement", json!(unit)),
                ("state_class", json!(adds_up)),
            ]
        };
        [
            self.whole("sensor", "flow", words::FLOW, flow).with(looks(
                "volume_flow_rate",
                unit.flow(),
                "measurement",
            )),
            self.whole("sensor", "used-today", words::USED, used)
                .with(looks("water", unit.volume(), "total_increasing")),
        ]
    }

    fn valve(&self, station: usize) -> Thing {
        let (known, now) = (self.known, &self.known.now);
        let is_open = now.is_open(station);
        let run = now.run(station);
        let left = run.filter(|_| is_open).map(|run| run.left);
        let starter = run.and_then(|run| self.starter(run.starter));
        let can = if self.is_pump(station) {
            0
        } else {
            valve::OPEN | valve::CLOSE
        };
        let state = if is_open { "open" } else { "closed" };
        let id = known.id_of_station(station);
        self.thing("valve", id, self.station(station), state.to_owned())
            .with([
                ("device_class", json!("water")),
                ("supported_features", json!(can)),
                ("is_closed", json!(!is_open)),
                ("station", json!(station + 1)),
                ("waiting", json!(run.is_some() && !is_open)),
                ("started_by", json!(starter)),
                ("minutes_left", json!(left.map(minutes))),
                ("ends_at", json!(left.and_then(|left| known.time_in(left)))),
            ])
            .for_(Target::Station(station))
    }

    fn duration(&self, station: usize) -> Thing {
        let id = self.known.id_of_station(station);
        let minutes = self.durations.of(&id).to_string();
        let name = self.language.with(words::DURATION, &self.station(station));
        self.thing("number", id, name, minutes)
            .with(number(1, LONGEST, "min"))
            .for_(Target::Duration(station))
    }

    fn program(&self, program: &Program) -> [Thing; 2] {
        let id = self.known.id_of_program(program);
        let mut name = program.key.name.clone();
        if program.key.number > 1 {
            name = format!("{name} {}", program.key.number);
        }
        let named = |words| self.language.with(words, &name);
        let state = on_off(program.is_enabled);
        [
            self.thing("switch", id.clone(), named(words::PROGRAM), state)
                .for_(Target::Program(program.key.clone())),
            self.thing(
                "button",
                id,
                named(words::START_PROGRAM),
                UNKNOWN.to_owned(),
            )
            .for_(Target::StartProgram(program.key.clone())),
        ]
    }
}

impl Thing {
    fn with(mut self, attributes: impl IntoIterator<Item = (&'static str, Value)>) -> Self {
        let named = attributes.into_iter();
        let named = named.map(|(name, value)| (name.to_owned(), value));
        self.attributes.extend(named);
        self
    }

    fn for_(mut self, target: Target) -> Self {
        self.target = Some(target);
        self
    }
}

fn on_off(is_on: bool) -> String {
    if is_on { "on" } else { "off" }.to_owned()
}

/// The limits of a number that counts `unit`.
fn number(min: u16, max: u16, unit: &'static str) -> [(&'static str, Value); 6] {
    [
        ("device_class", json!("duration")),
        ("unit_of_measurement", json!(unit)),
        ("min", json!(min)),
        ("max", json!(max)),
        ("step", json!(1)),
        ("mode", json!("auto")),
    ]
}

/// So many seconds in minutes. One that has begun counts.
fn minutes(seconds: i64) -> i64 {
    seconds.div_ceil_by(60)
}

trait DivCeil {
    /// How many of `by` it takes for it, which is not less than 0.
    fn div_ceil_by(self, by: Self) -> Self;
}

impl DivCeil for i64 {
    fn div_ceil_by(self, by: Self) -> Self {
        self / by + Self::from(self % by > 0)
    }
}

/// With two places behind the point at most.
fn rounded(number: f64) -> String {
    ((number * 100.0).round() / 100.0).to_string()
}
