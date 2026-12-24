// SPDX-License-Identifier: Apache-2.0
//! The entities of a heat pump, made out of what it tells: as Home Assistant
//! has them (`components/vicare`), and what a command for one
//! of them means for the device.

use super::looks::{ACTIVITIES, Look, in_language, look};
use super::point::{
    Form, Limits, Point, Reading, Readings, Takes, Value, What, number, plain, text, yes,
};
use crate::Lang;
use cave_home_hub::command::{Climate, HvacMode, Temperature, WaterHeater};
use cave_home_hub::feature::climate as can;
use cave_home_hub::feature::water_heater::TARGET_TEMPERATURE;
use cave_home_hub::{Attributes, Command, ControlError, DeviceInfo, NewEntity};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use tokio::time::Instant;

/// The platform of all entities of the adapter.
pub const PLATFORM: &str = "heat_pump";

/// The state of an entity whose device says nothing about it.
pub const UNKNOWN: &str = "unknown";

/// What the entity of a heat pump stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Thing {
    /// One value, to look at or to set.
    One(Point),
    /// A heating circuit, by its number.
    Heating(u8),
    /// The hot water: how warm it is and is to be.
    HotWater,
    /// The button for hot water now.
    HotWaterNow,
    /// The one that ends it.
    HotWaterEnough,
    /// More heat for a while.
    ExtraHeat,
}

/// Which device it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    /// What tells it from every other heat pump, for ever.
    pub key: String,
    /// What the household calls it.
    pub name: String,
    pub maker: Option<String>,
    pub model: Option<String>,
    pub serial: Option<String>,
}

/// An entity as it is to be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub entity: NewEntity,
    pub state: String,
    pub attributes: Attributes,
}

/// One line that is not too long, for names a device or a file has given.
pub fn one_line(text: &str) -> String {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    words.join(" ").chars().take(64).collect()
}

/// The numbers of the heating circuits the device has.
pub fn circuits(readings: &Readings) -> BTreeSet<u8> {
    let points = readings.keys();
    points
        .filter(|point| {
            matches!(
                point.what,
                What::Mode | What::WantedTemperature | What::NormalTemperature
            )
        })
        .map(|point| point.part)
        .collect()
}

/// What the entities of one device have in common.
pub struct Drawer<'a> {
    pub about: &'a About,
    pub language: Lang,
    pub readings: &'a Readings,
}

impl Drawer<'_> {
    /// Everything the device shows, without the switch for more heat.
    pub fn all(&self) -> Vec<(Thing, Shown)> {
        let mut all = Vec::new();
        for circuit in circuits(self.readings) {
            all.push((Thing::Heating(circuit), self.heating(circuit)));
        }
        for point in self.readings.keys() {
            if let Some(shown) = self.one(*point) {
                all.push((Thing::One(*point), shown));
            }
        }
        if let Some(target) = self.readings.get(&What::HotWaterTarget.of(0)) {
            all.push((Thing::HotWater, self.hot_water(target)));
        }
        if self.takes(What::HotWaterOnce.of(0)).is_some() {
            let now = ["Hot water now", "Jetzt Warmwasser", "Şimdi sıcak su"];
            let enough = [
                "End hot water now",
                "Warmwasser jetzt beenden",
                "Sıcak su ısıtmayı bitir",
            ];
            for (thing, key, names) in [
                (Thing::HotWaterNow, "activate_onetimecharge", now),
                (Thing::HotWaterEnough, "deactivate_onetimecharge", enough),
            ] {
                let name = in_language(names, self.language);
                all.push((thing, self.shown("button", key, name, UNKNOWN, [])));
            }
        }
        all
    }

    fn takes(&self, point: Point) -> Option<&Takes> {
        self.readings.get(&point)?.takes.as_ref()
    }

    pub fn shown<const N: usize>(
        &self,
        domain: &str,
        key: &str,
        name: &str,
        state: &str,
        attributes: [(&str, Json); N],
    ) -> Shown {
        let About {
            key: device,
            name: device_name,
            ..
        } = self.about;
        let mut info = DeviceInfo {
            identifiers: vec![(PLATFORM.to_owned(), device.clone())],
            name: Some(device_name.clone()),
            ..DeviceInfo::default()
        };
        info.manufacturer.clone_from(&self.about.maker);
        info.model.clone_from(&self.about.model);
        info.serial_number.clone_from(&self.about.serial);
        Shown {
            entity: NewEntity {
                platform: PLATFORM.to_owned(),
                unique_id: format!("{device}-{key}"),
                domain: domain.to_owned(),
                name: format!("{device_name} {name}"),
                device: Some(info),
            },
            state: state.to_owned(),
            attributes: attributes
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        }
    }

    /// The name of something that there may be several of: with that of its
    /// circuit, or with a number.
    fn name_of(&self, name: &str, point: Point) -> String {
        let is_like = |other: &What| {
            (point.what.is_of_a_circuit() && other.is_of_a_circuit())
                || (point.what.is_of_a_compressor() && other.is_of_a_compressor())
        };
        let known = self.readings.keys();
        let parts: BTreeSet<u8> = known
            .filter(|known| is_like(&known.what))
            .map(|known| known.part)
            .collect();
        if parts.len() < 2 {
            return name.to_owned();
        }
        let own = text(self.readings, What::CircuitName.of(point.part))
            .filter(|_| point.what.is_of_a_circuit())
            .map(one_line)
            .filter(|own| !own.is_empty());
        own.map_or_else(
            || format!("{name} {}", u16::from(point.part) + 1),
            |own| format!("{name} {own}"),
        )
    }

    /// The entity for one value, if it has one of its own.
    fn one(&self, point: Point) -> Option<Shown> {
        let look = look(point.what)?;
        let reading = self.readings.get(&point)?;
        let is_part = point.what.is_of_a_circuit() || point.what.is_of_a_compressor();
        let key = if is_part {
            format!("{}-{}", look.key, point.part)
        } else {
            look.key.to_owned()
        };
        let name = self.name_of(look.name(self.language), point);
        let state = match (point.what, &reading.value) {
            (_, None) => UNKNOWN.to_owned(),
            (What::Faults, Some(Value::Number(count))) => on_off(*count > 0.0),
            (_, Some(Value::Number(number))) => plain(*number),
            (_, Some(Value::Yes(is_so))) => on_off(*is_so),
            (_, Some(Value::Text(text))) => text.clone(),
        };
        let class = json!(look.class);
        Some(match &reading.takes {
            Some(Takes::Number(limits)) => {
                let attributes = [
                    ("min", json!(limits.min)),
                    ("max", json!(limits.max)),
                    ("step", json!(limits.step)),
                    ("mode", json!("auto")),
                    ("device_class", class),
                    ("unit_of_measurement", json!(look.unit)),
                ];
                self.shown("number", &key, &name, &state, attributes)
            }
            Some(Takes::Words(words)) => {
                self.shown("select", &key, &name, &state, [("options", json!(words))])
            }
            Some(Takes::Yes) if point.what == What::Quiet => {
                self.shown("switch", &key, &name, &state, [])
            }
            _ => self.to_look_at(look, point, &key, &name, &state),
        })
    }

    fn to_look_at(&self, look: &Look, point: Point, key: &str, name: &str, state: &str) -> Shown {
        let is_one_of_few = look.options.contains(&state) || look.options.is_empty();
        let state = if is_one_of_few { state } else { UNKNOWN };
        let mut shown = self.shown(look.domain, key, name, state, []);
        let mut say = |name: &str, value: Json| shown.attributes.insert(name.to_owned(), value);
        if let Some(class) = look.class {
            say("device_class", json!(class));
        }
        if let Some(unit) = look.unit {
            say("unit_of_measurement", json!(unit));
        }
        if let Some(class) = look.state_class {
            say("state_class", json!(class));
        }
        if !look.options.is_empty() {
            say("options", json!(look.options));
        }
        if point.what == What::Faults {
            let which = text(self.readings, What::FaultCodes.of(0)).unwrap_or_default();
            let which: Vec<&str> = which.split(", ").filter(|one| !one.is_empty()).collect();
            say("errors", json!(which));
        }
        shown
    }

    /// The `climate` of a heating circuit.
    fn heating(&self, circuit: u8) -> Shown {
        let of = |what: What| what.of(circuit);
        let readings = self.readings;
        let mode = text(readings, of(What::Mode)).and_then(hvac_mode);
        let modes: Vec<&str> = match self.takes(of(What::Mode)) {
            Some(Takes::Words(words)) => modes(words),
            _ => mode.into_iter().collect(),
        }
        .into_iter()
        .map(HvacMode::word)
        .collect();
        // As in Home Assistant: a circuit without a thermometer in its rooms
        // shows the one in its water.
        let current = number(readings, of(What::RoomTemperature))
            .or_else(|| number(readings, of(What::CircuitSupplyTemperature)));
        let target = target(readings, circuit);
        let program = text(readings, of(What::Program));
        let mut features = 0;
        let mut attributes = Attributes::new();
        let mut say = |name: &str, value: Json| attributes.insert(name.to_owned(), value);
        if modes.contains(&"off") && self.takes(of(What::Mode)).is_some() {
            features |= can::TURN_OFF | can::TURN_ON;
        }
        say("hvac_modes", json!(modes));
        say("temperature_unit", json!("°C"));
        say("current_temperature", json!(current));
        if let Some((point, limits)) = target {
            features |= can::TARGET_TEMPERATURE;
            let wanted = number(readings, of(What::WantedTemperature));
            say(
                "temperature",
                json!(wanted.or_else(|| number(readings, point))),
            );
            say("min_temp", json!(limits.min));
            say("max_temp", json!(limits.max));
            say("target_temp_step", json!(limits.step));
        } else {
            let wanted = number(readings, of(What::WantedTemperature))
                .or_else(|| number(readings, program_temperature(program).of(circuit)));
            say("temperature", json!(wanted));
        }
        if let Some(Takes::Words(programs)) = self.takes(of(What::Program)) {
            features |= can::PRESET_MODE;
            let mut presets: Vec<&str> = programs.iter().filter_map(|word| preset(word)).collect();
            presets.dedup();
            say("preset_modes", json!(presets));
            say("preset_mode", json!(program.and_then(preset)));
        }
        say("active_program", json!(program));
        say("hvac_action", json!(self.action(circuit, mode)));
        for (what, name) in [
            (What::CurveSlope, "heating_curve_slope"),
            (What::CurveShift, "heating_curve_shift"),
        ] {
            if readings.contains_key(&of(what)) {
                say(name, json!(number(readings, of(what))));
            }
        }
        say("supported_features", json!(features));
        let name = in_language(["Heating", "Heizung", "Isıtma"], self.language);
        let name = self.name_of(name, of(What::Mode));
        let state = mode.map_or(UNKNOWN, HvacMode::word);
        let key = format!("heating-{circuit}");
        let mut shown = self.shown("climate", &key, &name, state, []);
        shown.attributes = attributes;
        shown
    }

    /// The `water_heater` for the hot water that is to be as warm as `target` says.
    fn hot_water(&self, target: &Reading) -> Shown {
        let state = yes(self.readings, What::HotWaterOn.of(0));
        let state = state.map_or_else(|| UNKNOWN.to_owned(), on_off);
        let current = number(self.readings, What::HotWaterTemperature.of(0));
        let wanted = target.value.as_ref().and_then(Value::number);
        let names = ["Hot water", "Warmwasser", "Sıcak su"];
        let name = in_language(names, self.language);
        let attributes = [
            ("current_temperature", json!(current)),
            ("temperature", json!(wanted)),
            ("temperature_unit", json!("°C")),
        ];
        let key = "domestic_hot_water";
        let mut shown = self.shown("water_heater", key, name, &state, attributes);
        let mut say = |name: &str, value: Json| shown.attributes.insert(name.to_owned(), value);
        let mut features = 0;
        if let Some(Takes::Number(limits)) = &target.takes {
            features = TARGET_TEMPERATURE;
            say("min_temp", json!(limits.min));
            say("max_temp", json!(limits.max));
            say("target_temp_step", json!(limits.step));
        }
        say("supported_features", json!(features));
        shown
    }

    /// What the heat pump does for a circuit just now (`hvac_action`).
    ///
    /// Home Assistant says `heating` whenever the compressor runs, if that does not
    /// say that it cools. Here a heat pump that makes hot water or melts its ice
    /// says so.
    fn action(&self, circuit: u8, mode: Option<HvacMode>) -> Option<&'static str> {
        let readings = self.readings;
        let is = |what: What| yes(readings, what.of(0)) == Some(true);
        let activity = text(readings, What::Activity.of(0));
        let compressors = readings.keys().filter(|p| p.what == What::Compressor);
        let runs: Vec<bool> = compressors.filter_map(|p| yes(readings, *p)).collect();
        if mode == Some(HvacMode::Off) {
            return Some("off");
        }
        if is(What::Defrosting) || activity == Some("defrosting") {
            return Some("defrosting");
        }
        if is(What::HotWaterCharging) || yes(readings, What::CircuitPump.of(circuit)) == Some(false)
        {
            return Some("idle");
        }
        match activity {
            Some("heating") => Some("heating"),
            Some("cooling") => Some("cooling"),
            Some(known) if ACTIVITIES.contains(&known) && !runs.contains(&true) => Some("idle"),
            _ if runs.contains(&true) && mode == Some(HvacMode::Cool) => Some("cooling"),
            _ if runs.contains(&true) => Some("heating"),
            _ if runs.is_empty() => None,
            _ => Some("idle"),
        }
    }
}

fn on_off(is_on: bool) -> String {
    (if is_on { "on" } else { "off" }).to_owned()
}

/// The words of the maker for how a circuit runs, in the order in which Home
/// Assistant looks for the one that stands for a mode
/// (`VICARE_TO_HA_HVAC_HEATING`).
const MODES: [(&str, HvacMode); 9] = [
    ("standby", HvacMode::Off),
    ("dhw", HvacMode::Off),
    ("forcedReduced", HvacMode::Off),
    ("dhwAndHeatingCooling", HvacMode::Auto),
    ("dhwAndHeating", HvacMode::Auto),
    ("heatingCooling", HvacMode::Auto),
    ("heating", HvacMode::Auto),
    ("cooling", HvacMode::Cool),
    ("forcedNormal", HvacMode::Heat),
];

/// The mode that `word` stands for.
fn hvac_mode(word: &str) -> Option<HvacMode> {
    let of_the_maker = MODES.iter().find(|(known, _)| *known == word);
    of_the_maker
        .map(|(_, mode)| *mode)
        .or_else(|| HvacMode::from_word(word))
}

/// The modes among `words`, each once, in the order of Home Assistant.
fn modes(words: &[String]) -> Vec<HvacMode> {
    let mut found = Vec::new();
    for word in in_order(words) {
        if let Some(mode) = hvac_mode(word) {
            if !found.contains(&mode) {
                found.push(mode);
            }
        }
    }
    found
}

/// The words that are not off, in the order in which one is taken for a circuit
/// that has not been on yet: heating first, with hot water where a word says
/// that, and cooling last. Whoever wants it warm does not want it cooled in
/// summer.
const ON: [&str; 9] = [
    "dhwAndHeating",
    "heating",
    "forcedNormal",
    "heat",
    "auto",
    "heat_cool",
    "heatingCooling",
    "dhwAndHeatingCooling",
    "cooling",
];

/// How a circuit has run, in the word of the device, and when it said so last.
pub struct OnceSo {
    word: String,
    last: Instant,
}

/// How each circuit has run when it was not off, the last way first, by its
/// number.
pub type History = BTreeMap<u8, Vec<OnceSo>>;

/// Who switches it on again after that long does not mean that it is to cool: the
/// summer may be over.
const SUMMER_IS_OVER: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Remember how the circuits run at `now`.
pub fn remember(history: &mut History, readings: &Readings, now: Instant) {
    for circuit in circuits(readings) {
        let word = text(readings, What::Mode.of(circuit));
        let is_on = |word: &&str| hvac_mode(word).is_some_and(|mode| mode != HvacMode::Off);
        let Some(word) = word.filter(is_on) else {
            continue;
        };
        let ways = history.entry(circuit).or_default();
        ways.retain(|way| way.word != word);
        ways.insert(
            0,
            OnceSo {
                word: word.to_owned(),
                last: now,
            },
        );
    }
}

/// The word among `words` for a circuit that is to be on: as it was last, or
/// else heating. With `mode` only one that stands for that.
fn on_again(words: &[String], ways: &[OnceSo], mode: Option<HvacMode>) -> Option<String> {
    let is_meant = |word: &&String| {
        hvac_mode(word)
            .is_some_and(|known| mode.map_or(known != HvacMode::Off, |mode| known == mode))
    };
    let is_from_summer = |way: &&OnceSo| {
        mode.is_none()
            && hvac_mode(&way.word) == Some(HvacMode::Cool)
            && way.last.elapsed() >= SUMMER_IS_OVER
    };
    let ways = ways.iter().filter(|way| !is_from_summer(way));
    let mut before = ways
        .map(|way| &way.word)
        .filter(|word| words.contains(word));
    let place = |word: &&String| {
        let known = ON.iter().position(|known| known == word);
        known.unwrap_or(ON.len())
    };
    before
        .find(is_meant)
        .or_else(|| words.iter().filter(is_meant).min_by_key(place))
        .cloned()
}

fn in_order(words: &[String]) -> impl Iterator<Item = &str> {
    let place = |word: &str| MODES.iter().position(|(known, _)| *known == word);
    let mut sorted: Vec<&str> = words.iter().map(String::as_str).collect();
    sorted.sort_by_key(|word| place(word).unwrap_or(MODES.len()));
    sorted.into_iter()
}

/// How a value makes a circuit or the hot water warmer than it is set now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warmer {
    /// It is off, or cools, and goes on or heats. Or it was cold, and is not any more.
    OnAgain,
    /// It gets more degrees, or a programme with more of them.
    MoreDegrees,
    /// The water is heated once. Somebody can want that again and again, without
    /// making it colder first.
    Once,
}

/// Nobody wants to live in a room that is colder than this, in degrees.
const COLD: f64 = 18.0;
/// Nor have a shower with water that is colder than this.
const COLD_WATER: f64 = 40.0;

/// Whether `value` for `point` makes a circuit or the hot water warmer, and how. If it `is_doubtful`
/// how it is now, because the last command got no answer, the same as now counts as
/// well.
pub fn warmer(
    readings: &Readings,
    point: Point,
    value: &Value,
    is_doubtful: bool,
) -> Option<Warmer> {
    let mode = |what: What| text(readings, what.of(point.part)).and_then(hvac_mode);
    let is_warm = |mode: HvacMode| !matches!(mode, HvacMode::Off | HvacMode::Cool);
    let is_more = |now: f64, then: f64| then > now || (is_doubtful && then >= now);
    if point.what == What::Mode {
        let then = value.text().and_then(hvac_mode)?;
        let is_on_again = match mode(What::Mode)? {
            // Whoever wants it cooled again in summer means that as well.
            HvacMode::Off => then != HvacMode::Off,
            HvacMode::Cool => is_warm(then),
            _ => is_doubtful && is_warm(then),
        };
        return is_on_again.then_some(Warmer::OnAgain);
    }
    if point.what == What::HotWaterTarget {
        // Water that is warm enough for a shower can wait for a few degrees more.
        value.number().filter(|then| *then >= COLD_WATER)?;
        return match number(readings, point) {
            Some(now) if now < COLD_WATER => Some(Warmer::OnAgain),
            _ => is_doubtful.then_some(Warmer::MoreDegrees),
        };
    }
    if point.what == What::HotWaterOnce {
        return (*value == Value::Yes(true)).then_some(Warmer::Once);
    }
    let (now, then) = match point.what {
        What::WantedTemperature
        | What::NormalTemperature
        | What::ReducedTemperature
        | What::ComfortTemperature
        | What::EcoTemperature => (number(readings, point), value.number()),
        What::Program => {
            let degrees = |program: Option<&str>| {
                number(readings, program_temperature(program).of(point.part))
            };
            (degrees(text(readings, point)), degrees(value.text()))
        }
        _ => return None,
    };
    let is_warmer = match (now, then) {
        (Some(now), Some(then)) if now < COLD && then >= COLD => return Some(Warmer::OnAgain),
        (Some(now), Some(then)) => is_more(now, then),
        // Not every programme says how warm it is.
        _ => {
            let cold = [What::ReducedTemperature, What::EcoTemperature];
            point.what == What::Program && !cold.contains(&program_temperature(value.text()))
        }
    };
    is_warmer.then_some(Warmer::MoreDegrees)
}

/// The number of the circuit whose thermostat has `unique_id`, of `device`.
pub fn circuit_of(device: &str, unique_id: &str) -> Option<u8> {
    let key = unique_id.strip_prefix(device)?.strip_prefix('-')?;
    key.strip_prefix("heating-")?.parse().ok()
}

/// The preset of Home Assistant for a programme (`VICARE_TO_HA_PRESET_HEATING`,
/// `components/vicare/types.py`).
pub fn preset(program: &str) -> Option<&'static str> {
    Some(match program {
        "comfort" | "comfortHeating" => "comfort",
        "eco" => "eco",
        "normal" | "normalHeating" | "home" => "home",
        "reduced" | "reducedHeating" | "sleep" => "sleep",
        _ => return None,
    })
}

/// The temperature that counts while `program` does. Of one that has none, as
/// when the heating is off, it is the normal one.
fn program_temperature(program: Option<&str>) -> What {
    match program {
        Some(word) if word.starts_with("comfort") => What::ComfortTemperature,
        Some(word) if word.starts_with("reduced") => What::ReducedTemperature,
        Some("eco") => What::EcoTemperature,
        // Away, the rooms are as warm as at night.
        Some("holiday" | "sleep") => What::ReducedTemperature,
        _ => What::NormalTemperature,
    }
}

/// What to set when somebody wants another temperature in `circuit`, `None` if
/// the device takes none now.
pub fn target(readings: &Readings, circuit: u8) -> Option<(Point, Limits)> {
    let program = text(readings, What::Program.of(circuit));
    let points = [What::WantedTemperature, program_temperature(program)];
    points.into_iter().find_map(|what| {
        let point = what.of(circuit);
        match readings.get(&point)?.takes {
            Some(Takes::Number(limits)) => Some((point, limits)),
            _ => None,
        }
    })
}

/// What to set so that `command` is done at `thing`, one after the other.
///
/// # Errors
/// The device cannot do that, or not as things are.
pub fn wishes(
    readings: &Readings,
    history: &History,
    thing: Thing,
    command: &Command,
) -> Result<Vec<(Point, Value)>, ControlError> {
    let takes = |point: Point| readings.get(&point).and_then(|known| known.takes.as_ref());
    match (thing, command) {
        (Thing::Heating(circuit), Command::Climate(command)) => {
            let ways = history.get(&circuit).map_or(&[][..], Vec::as_slice);
            for_a_circuit(readings, ways, circuit, command)
        }
        // One with a mode is refused as a whole: nobody can switch the hot water here.
        (Thing::HotWater, Command::WaterHeater(WaterHeater::Temperature { to, mode: None })) => {
            let point = What::HotWaterTarget.of(0);
            let Some(Takes::Number(limits)) = takes(point) else {
                return Err(ControlError::NotSupported);
            };
            Ok(vec![(point, Value::Number(limits.nearest(*to)))])
        }
        (Thing::HotWaterNow | Thing::HotWaterEnough, Command::Press) => {
            let point = What::HotWaterOnce.of(0);
            takes(point).ok_or(ControlError::NotSupported)?;
            Ok(vec![(point, Value::Yes(thing == Thing::HotWaterNow))])
        }
        (Thing::One(point), command) => {
            let value = match (takes(point), command) {
                (Some(Takes::Number(limits)), Command::Number(number)) => {
                    Value::Number(limits.nearest(*number))
                }
                (Some(Takes::Words(words)), Command::Select(word)) if words.contains(word) => {
                    Value::Text(word.clone())
                }
                (Some(Takes::Yes), Command::TurnOn(_)) => Value::Yes(true),
                (Some(Takes::Yes), Command::TurnOff(_)) => Value::Yes(false),
                _ => return Err(ControlError::NotSupported),
            };
            Ok(vec![(point, value)])
        }
        _ => Err(ControlError::NotSupported),
    }
}

fn for_a_circuit(
    readings: &Readings,
    ways: &[OnceSo],
    circuit: u8,
    command: &Climate,
) -> Result<Vec<(Point, Value)>, ControlError> {
    // Without a mode it is to go on, however that is.
    let mode_wish = |mode: Option<HvacMode>| -> Result<Vec<(Point, Value)>, ControlError> {
        let point = What::Mode.of(circuit);
        // It may be there in another word than the first one for it.
        let now = text(readings, point).and_then(hvac_mode);
        let is_so = now.is_some_and(|now| mode.map_or(now != HvacMode::Off, |mode| now == mode));
        if is_so {
            return Ok(Vec::new());
        }
        let takes = readings.get(&point).and_then(|known| known.takes.as_ref());
        let Some(Takes::Words(words)) = takes else {
            return Err(ControlError::NotSupported);
        };
        let word = if mode == Some(HvacMode::Off) {
            let mut words = in_order(words);
            let off = words.find(|word| hvac_mode(word) == mode);
            off.map(str::to_owned)
        } else {
            on_again(words, ways, mode)
        };
        let word = word.ok_or(ControlError::NotSupported)?;
        Ok(vec![(point, Value::Text(word))])
    };
    match command {
        // The mode in there is the first one that Home Assistant would take, and
        // that can be cooling. Here it goes on as it was.
        Climate::On(_) => mode_wish(None),
        Climate::Mode(mode) => mode_wish(Some(*mode)),
        Climate::Off => mode_wish(Some(HvacMode::Off)),
        Climate::Temperature {
            to: Temperature::To(to),
            mode,
        } => {
            let (point, limits) = target(readings, circuit).ok_or_else(|| {
                ControlError::Unsuitable(
                    "the heating takes no other temperature in the programme it is in".to_owned(),
                )
            })?;
            let mut wishes = mode
                .map(|mode| mode_wish(Some(mode)))
                .transpose()?
                .unwrap_or_default();
            wishes.push((point, Value::Number(limits.nearest(*to))));
            Ok(wishes)
        }
        Climate::Preset(wanted) => {
            let point = What::Program.of(circuit);
            let Some(Takes::Words(programs)) =
                readings.get(&point).and_then(|known| known.takes.as_ref())
            else {
                return Err(ControlError::NotSupported);
            };
            if text(readings, point).and_then(preset) == Some(wanted) {
                return Ok(Vec::new());
            }
            let program = programs.iter().find(|word| preset(word) == Some(wanted));
            let program = program.ok_or(ControlError::NotSupported)?;
            Ok(vec![(point, Value::Text(program.clone()))])
        }
        _ => Err(ControlError::NotSupported),
    }
}

/// The form a value of `point` has when a person or a file writes it.
pub fn in_form(form: Form, word: &str) -> Option<Value> {
    let word = word.trim();
    match form {
        Form::Number => {
            let number: f64 = word.parse().ok()?;
            number.is_finite().then_some(Value::Number(number))
        }
        Form::Yes => match word.to_ascii_lowercase().as_str() {
            "on" | "true" | "yes" | "1" | "1.0" => Some(Value::Yes(true)),
            "off" | "false" | "no" | "0" | "0.0" => Some(Value::Yes(false)),
            _ => None,
        },
        Form::Text => (!word.is_empty()).then(|| Value::Text(one_line(word))),
    }
}
