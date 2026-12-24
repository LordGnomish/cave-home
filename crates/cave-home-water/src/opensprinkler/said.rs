// SPDX-License-Identifier: Apache-2.0
//! What a controller says, as far as the home wants to know it.
//!
//! The names are those of the public API documentation (see `SOURCES.md`). What
//! only some versions say is an `Option` or has the value it has without it, so
//! an older controller and a newer one are read in the same way. Without what
//! every one of them says, it is no controller, and there is `None`.

use serde_json::Value;

/// The oldest firmware the home speaks to: 2.1.9.
pub const OLDEST: i64 = 219;

/// The sensors a controller can have at its own terminals.
const TERMINALS: usize = 4;

/// The most stations that are looked at. A controller has 200 at most.
pub const MOST_STATIONS: usize = 256;

/// As many programmes as a controller has, and some more: 40 in all versions
/// until now.
const MOST_PROGRAMS: usize = 100;

/// What the home needs of `/jo`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Options {
    /// 221 for 2.2.1.
    pub firmware: i64,
    pub minor: Option<i64>,
    /// 34 for 3.4.
    pub hardware: Option<i64>,
    /// The stations that the controller opens with others, from 0 on.
    pub masters: Vec<usize>,
    /// The kind of sensor at each terminal.
    pub sensors: [Option<Sensor>; TERMINALS],
    /// In percent of what stands in the programmes.
    pub level: Option<i64>,
    /// How much water one turn of the meter is.
    pub pulse: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sensor {
    Rain,
    Flow,
    Soil,
    /// It starts a programme.
    Switch,
}

impl Options {
    pub fn of(said: &Value) -> Option<Self> {
        let number = |name: &str| said.get(name).and_then(Value::as_i64);
        let masters = ["mas", "mas2", "mas3", "mas4"].into_iter();
        let masters = masters.filter_map(|name| usize::try_from(number(name)?).ok());
        let kinds = ["sn1t", "sn2t", "sn3t", "sn4t"];
        let sensors = kinds.map(|name| match number(name)? {
            1 => Some(Sensor::Rain),
            2 if name == "sn1t" => Some(Sensor::Flow),
            3 => Some(Sensor::Soil),
            240 => Some(Sensor::Switch),
            _ => None,
        });
        let byte = |name: &str| number(name).and_then(|byte| u8::try_from(byte).ok());
        let [low, high] = ["fpr0", "fpr1"].map(|name| f64::from(byte(name).unwrap_or(0)));
        Some(Self {
            firmware: number("fwv")?,
            minor: number("fwm"),
            hardware: number("hwv"),
            // They are counted from 1 on, and 0 is none.
            masters: masters.filter_map(|one| one.checked_sub(1)).collect(),
            sensors,
            level: number("wl"),
            pulse: high.mul_add(256.0, low) / 100.0,
        })
    }

    /// Whether it is this firmware or a later one: 221 and 4 for 2.2.1(4).
    pub fn is_from(&self, firmware: i64, minor: i64) -> bool {
        (self.firmware, self.minor.unwrap_or_default()) >= (firmware, minor)
    }

    /// `2.2.1 (4)`.
    pub fn version(&self) -> String {
        let number = self.firmware;
        let (major, middle, last) = (number / 100, number / 10 % 10, number % 10);
        let version = format!("{major}.{middle}.{last}");
        match self.minor {
            Some(minor) if minor > 0 => format!("{version} ({minor})"),
            _ => version,
        }
    }
}

/// One station in `/jn`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Station {
    pub name: String,
    pub is_disabled: bool,
}

pub fn stations(said: &Value) -> Option<Vec<Station>> {
    let names = said.get("snames")?.as_array()?.iter().take(MOST_STATIONS);
    let disabled = said.get("stn_dis").unwrap_or(&Value::Null);
    let stations = names.enumerate().map(|(index, name)| Station {
        name: name.as_str().unwrap_or_default().trim().to_owned(),
        is_disabled: bit(disabled, index),
    });
    Some(stations.collect())
}

/// The bit of the station `index` in a list with a byte for each eight of them,
/// the first one in the lowest bit.
fn bit(bytes: &Value, index: usize) -> bool {
    let byte = bytes.get(index / 8).and_then(Value::as_u64);
    byte.is_some_and(|byte| byte >> (index % 8) & 1 == 1)
}

/// The stations that open `station` with them, in `/je`. Each has a byte in two
/// hexadecimal digits for each eight stations.
pub fn leaders_of(said: &Value, station: usize) -> Vec<usize> {
    let opens = |special: &Value| {
        let bytes = special.get("sd")?.as_str()?;
        let byte = bytes.get(station / 8 * 2..station / 8 * 2 + 2)?;
        let byte = u8::from_str_radix(byte, 16).ok()?;
        let is_leader = special.get("st")?.as_i64()? == 7;
        Some(is_leader && byte >> (station % 8) & 1 == 1)
    };
    let specials = said.as_object().into_iter().flatten();
    let leaders = specials.filter(|(_, special)| opens(special).unwrap_or_default());
    leaders
        .filter_map(|(index, _)| index.parse().ok())
        .collect()
}

/// What tells a programme from the others: its name, and which one of that name
/// it is, from 1 on.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProgramKey {
    pub name: String,
    pub number: usize,
}

/// One programme in `/jp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub key: ProgramKey,
    pub is_enabled: bool,
    /// Whether it goes by the watering level.
    pub by_weather: bool,
    /// Whether it goes by a sensor (firmware 2.2.1(5) and later).
    pub by_sensor: bool,
}

pub fn programs(said: &Value) -> Option<Vec<Program>> {
    let said = said.get("pd")?.as_array()?;
    if said.len() > MOST_PROGRAMS {
        return None;
    }
    let mut programs: Vec<Program> = Vec::new();
    for program in said {
        let flag = program.get(0)?.as_i64()?;
        let name = program.get(5)?.as_str()?.trim().to_owned();
        let sensor = program
            .get(7)
            .and_then(|sensor| sensor.get("flag")?.as_i64());
        let before = programs.iter().filter(|one| one.key.name == name).count();
        programs.push(Program {
            key: ProgramKey {
                name,
                number: before + 1,
            },
            is_enabled: flag & 1 == 1,
            by_weather: flag & 2 == 2,
            by_sensor: sensor.is_some_and(|flag| flag & 1 == 1),
        });
    }
    Some(programs)
}

/// What has started a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Starter {
    /// Somebody who has opened a station.
    Hand,
    /// Somebody who has started a programme, or one that is not kept.
    Once,
    /// The programme with this index, from 0 on.
    Program(usize),
}

impl Starter {
    fn of(pid: i64) -> Option<Self> {
        match pid {
            99 => Some(Self::Hand),
            254 => Some(Self::Once),
            pid => usize::try_from(pid).ok()?.checked_sub(1).map(Self::Program),
        }
    }
}

/// A station that runs or waits for its turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub starter: Starter,
    /// In seconds.
    pub left: i64,
    /// When it begins, by the clock of the controller.
    begins: i64,
}

/// The run that has ended last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastRun {
    pub station: usize,
    pub starter: Option<Starter>,
    /// In seconds.
    pub took: i64,
    /// By the clock of the controller.
    pub end: i64,
}

/// How it is now: `/jc`.
#[derive(Debug, Clone, PartialEq)]
pub struct Now {
    /// The clock of the controller, in seconds since 1970. It is the time on the
    /// wall there and no UTC.
    pub clock: i64,
    pub is_enabled: bool,
    /// When the rain delay ends, by the clock of the controller.
    pub delayed_until: Option<i64>,
    /// Whether the sensor at each terminal is active.
    pub active: [Option<bool>; TERMINALS],
    /// The stations that are open.
    open: Vec<bool>,
    /// Those that another one holds open.
    held: Vec<bool>,
    tells_held: bool,
    runs: Vec<Option<Run>>,
    pub last: Option<LastRun>,
    /// Turns of the meter in a second.
    pub turns: Option<f64>,
    /// `None` for a controller that cannot pause.
    pub is_paused: Option<bool>,
    /// The hardware address, in small letters without colons.
    pub mac: Option<String>,
    pub name: Option<String>,
}

impl Now {
    /// `count` is how many stations it has.
    pub fn of(said: &Value, count: usize) -> Option<Self> {
        let number = |name: &str| said.get(name).and_then(Value::as_i64);
        let clock = number("devt")?;
        let (bits, runs) = (said.get("sbits")?, said.get("ps")?.as_array()?);
        let held = said.get("bap").unwrap_or(&Value::Null);
        let run = |index: usize| {
            let run = runs.get(index)?;
            let field = |place: usize| run.get(place).and_then(Value::as_i64);
            Some(Run {
                starter: Starter::of(field(0)?)?,
                left: field(1)?.max(0),
                begins: field(2).unwrap_or_default(),
            })
        };
        let flow = ["flcrt", "flwrt"].map(|name| said.get(name).and_then(Value::as_f64));
        let turns = match flow {
            [Some(count), Some(window)] if window > 0.0 => Some(count / window),
            _ => None,
        };
        let text = |name: &str| said.get(name).and_then(Value::as_str);
        let mac = text("mac").and_then(|mac| {
            let digits: String = mac.chars().filter(char::is_ascii_hexdigit).collect();
            let is_one = digits.len() == 12 && digits.bytes().any(|digit| digit != b'0');
            is_one.then(|| digits.to_ascii_lowercase())
        });
        let name = text("dname").map(str::trim).filter(|name| !name.is_empty());
        let is_delayed = number("rd").is_none_or(|bit| bit != 0);
        let active = ["sn1", "sn2", "sn3", "sn4"];
        Some(Self {
            clock,
            is_enabled: number("en")? != 0,
            delayed_until: number("rdst").filter(|end| is_delayed && *end > clock),
            active: active.map(|name| number(name).map(|bit| bit != 0)),
            open: (0..count).map(|index| bit(bits, index)).collect(),
            held: (0..count).map(|index| bit(held, index)).collect(),
            tells_held: !held.is_null(),
            runs: (0..count).map(run).collect(),
            last: said.get("lrun").and_then(last_run),
            turns,
            is_paused: number("pq").map(|bit| bit != 0),
            mac,
            name: name.map(str::to_owned),
        })
    }

    pub fn is_open(&self, station: usize) -> bool {
        self.open.get(station).copied().unwrap_or_default()
    }

    /// Whether another station holds this one open.
    pub fn is_held(&self, station: usize) -> bool {
        self.held.get(station).copied().unwrap_or_default()
    }

    /// Whether it says which stations others hold open (firmware 2.2.1(6) and
    /// later).
    pub const fn tells_held(&self) -> bool {
        self.tells_held
    }

    /// What `station` does or is about to do.
    pub fn run(&self, station: usize) -> Option<Run> {
        self.runs.get(station).copied().flatten()
    }

    /// The runs of all stations, with their numbers from 0 on.
    fn all(&self) -> impl Iterator<Item = (usize, Run)> {
        let runs = self.runs.iter().enumerate();
        runs.filter_map(|(station, run)| Some((station, (*run)?)))
    }

    /// What has started the water that runs. If none does at the moment and
    /// some waits, it is what has started that.
    pub fn starter(&self) -> Option<Starter> {
        let open = self.all().find(|(station, _)| self.is_open(*station));
        open.or_else(|| self.all().next())
            .map(|(_, run)| run.starter)
    }

    /// The stations that are open for `starter`.
    pub fn open_for(&self, starter: Starter) -> impl Iterator<Item = usize> {
        let of_it = self.all().filter(move |(_, run)| run.starter == starter);
        of_it
            .map(|(station, _)| station)
            .filter(|station| self.is_open(*station))
    }

    /// When all that `starter` has started is over, in seconds from now.
    pub fn over_in(&self, starter: Starter) -> Option<i64> {
        let of_it = self.all().filter(|(_, run)| run.starter == starter);
        let ends = of_it.map(|(station, run)| {
            if self.is_open(station) {
                run.left
            } else {
                let waits = run.begins.saturating_sub(self.clock).max(0);
                waits.saturating_add(run.left)
            }
        });
        ends.max()
    }
}

fn last_run(said: &Value) -> Option<LastRun> {
    let field = |place: usize| said.get(place).and_then(Value::as_i64);
    let run = LastRun {
        station: usize::try_from(field(0)?).ok()?,
        starter: Starter::of(field(1)?),
        took: field(2)?.max(0),
        end: field(3)?,
    };
    // There has been none yet.
    (run.end > 0).then_some(run)
}

/// How many turns the meter has made in the records of a log. A record of the
/// meter begins with that number and has `fl` behind it.
pub fn turns_in(log: &Value) -> Option<f64> {
    let of_meter = |record: &&Value| record.get(1).and_then(Value::as_str) == Some("fl");
    let records = log.as_array()?.iter().filter(of_meter);
    let turns = records.filter_map(|record| record.get(0)?.as_f64());
    // The sum of nothing would be written as `-0`.
    let turns = turns.filter(|turns| *turns > 0.0);
    Some(turns.fold(0.0, |all, turns| all + turns))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_version_is_written_as_on_the_page_of_the_controller() {
        let version = |options: Value| Options::of(&options).map(|options| options.version());
        assert_eq!(version(json!({ "fwv": 219 })).as_deref(), Some("2.1.9"));
        let newer = version(json!({ "fwv": 221, "fwm": 7 }));
        assert_eq!(newer.as_deref(), Some("2.2.1 (7)"));
        assert_eq!(version(json!({ "ip1": 192 })), None);
    }

    #[test]
    fn stations_are_bits_in_bytes() {
        let bytes = json!([0b0000_0010, 0b1100_0000]);
        let set: Vec<usize> = (0..32).filter(|index| bit(&bytes, *index)).collect();
        assert_eq!(set, [1, 14, 15]);
    }

    #[test]
    fn a_station_is_opened_by_those_that_name_it() {
        // Stations 2, 3 and 4; station 10; one on another controller; nonsense.
        let said = json!({
            "0": { "st": 7, "sd": "0E00" }, "4": { "st": 7, "sd": "0202" },
            "5": { "st": 2, "sd": "FFFFFFFF005001" }, "6": { "st": 7, "sd": "ü" },
            "7": { "st": 7 }, "x": { "st": 7, "sd": "FFFF" },
        });
        for (station, leaders) in [(0, vec![]), (1, vec![0, 4]), (3, vec![0]), (9, vec![4])] {
            assert_eq!(leaders_of(&said, station), leaders, "{station}");
        }
        assert_eq!(leaders_of(&said, 16), Vec::<usize>::new());
        assert_eq!(leaders_of(&json!({ "result": 32 }), 0), Vec::<usize>::new());
    }

    #[test]
    fn two_programs_with_one_name_are_two() {
        let said = json!({ "pd": [
            [1, 0, 0, [], [], "Lawn"], [2, 0, 0, [], [], "Beds"], [3, 0, 0, [], [], "Lawn"],
        ] });
        let programs = programs(&said).unwrap_or_default();
        let keys: Vec<_> = programs
            .iter()
            .map(|program| (program.key.name.as_str(), program.key.number))
            .collect();
        assert_eq!(keys, [("Lawn", 1), ("Beds", 1), ("Lawn", 2)]);
    }

    #[test]
    fn what_is_no_controller_is_none() {
        for said in [
            json!([]),
            json!({}),
            json!({ "devt": 1, "en": 1 }),
            json!(7),
        ] {
            assert_eq!(Now::of(&said, 8), None, "{said}");
            assert_eq!(stations(&said), None, "{said}");
            assert_eq!(programs(&said), None, "{said}");
        }
        assert_eq!(turns_in(&json!({ "result": 32 })), None);
    }

    /// Numbers that make no sense end nothing.
    #[test]
    fn a_strange_number_is_none() {
        let said = json!({
            "devt": 100, "en": 1, "sbits": [-1, "x"], "rd": 1, "rdst": 50,
            "ps": [[-5, 1, 2], [1, -9, 0], [99], "x", [300, i64::MAX, 0]],
            "lrun": [-1, 1, 1, 1], "flwrt": 0, "flcrt": 3, "mac": "00:00:00:00:00:00",
        });
        let now = Now::of(&said, 16);
        let runs = now.as_ref().map(|now| now.all().collect::<Vec<_>>());
        let run = |station, index, left| {
            let starter = Starter::Program(index);
            let begins = 0;
            (
                station,
                Run {
                    starter,
                    left,
                    begins,
                },
            )
        };
        assert_eq!(runs, Some(vec![run(1, 0, 0), run(4, 299, i64::MAX)]));
        let shown = now.map(|now| (now.delayed_until, now.last, now.turns, now.mac));
        assert_eq!(shown, Some((None, None, None, None)));
    }
}
