// SPDX-License-Identifier: Apache-2.0
//! Thermostats.
//!
//! What a thermostat shows and is told is as in Home Assistant
//! (`components/knx/climate.py` and `components/climate/entity.py`) and in xknx
//! (`xknx/devices/climate.py` and `climate_mode.py`, MIT). What nobody has said yet
//! is unknown here; there it is a guess.

use super::point::{Heard, Point, Say, bit, byte, percent, say_bit, say_byte};
use super::thing::{Answer, Refusal, Thing, Voice, Wish, attributes};
use crate::dpt::dpt20::{ControllerMode, OperationMode, Status};
use crate::dpt::{dpt6, dpt9};
use crate::installation::{Climate, Groups};
use crate::telegram::Payload;
use crate::{GroupAddress, GroupTelegram};
use cave_home_hub::Attributes;
use cave_home_hub::feature::climate as can;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

/// What a thermostat can be set to if nobody says otherwise.
const LEAST: f64 = 7.0;
const MOST: f64 = 35.0;

/// How long after its new temperature a thermostat may say how far it is shifted
/// for that. The two go out one after the other, and other telegrams may be in
/// between.
const TOGETHER: Duration = Duration::from_secs(2);

/// How far from its own temperature a thermostat is, as it came.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Shift {
    Steps(i8),
    Degrees(f64),
}

pub struct Thermostat {
    config: Climate,
    temperature: Point<f64>,
    target: Point<f64>,
    shift: Point<Shift>,
    /// The temperature it has by itself, from which it is shifted. It is worked
    /// out from its target and its shift, if both are from the same time.
    base: Option<f64>,
    is_target_new: bool,
    is_shift_new: bool,
    /// When it was set to another temperature without a word about its shift. That
    /// may come next.
    set_at: Option<Instant>,
    on: Point<bool>,
    active: Point<bool>,
    valve: Point<u8>,
    humidity: Point<f64>,
    operation: Point<OperationMode>,
    controller: Point<ControllerMode>,
    status: Point<Status>,
    /// `true` for heating.
    heat_cool: Point<bool>,
    /// One group for each of these modes.
    switches: [(OperationMode, Point<bool>); 4],
    /// The mode of operation, whoever told it last.
    preset: Option<OperationMode>,
    /// What it does, the same.
    does: Option<ControllerMode>,
    /// What it did before it was off.
    did: &'static str,
}

/// A temperature, or how far it is shifted. Nothing is colder than the absolute zero.
fn degrees(payload: &Payload) -> Option<f64> {
    let Payload::Bytes(bytes) = payload else {
        return None;
    };
    dpt9::decode(bytes).ok().filter(|value| *value >= -273.0)
}

fn shift(payload: &Payload) -> Option<Shift> {
    match payload {
        Payload::Bytes(bytes) if bytes.len() == 1 => dpt6::decode(bytes).ok().map(Shift::Steps),
        other => degrees(other).map(Shift::Degrees),
    }
}

fn operation(payload: &Payload) -> Option<OperationMode> {
    OperationMode::decode(&[byte(payload)?]).ok()
}

fn controller(payload: &Payload) -> Option<ControllerMode> {
    ControllerMode::decode(&[byte(payload)?]).ok()
}

fn status(payload: &Payload) -> Option<Status> {
    Status::decode(&[byte(payload)?]).ok()
}

fn say_degrees(value: f64) -> Result<Payload, Refusal> {
    let bytes = dpt9::encode(value).map_err(|error| Refusal::Unsuitable(error.to_string()))?;
    Ok(Payload::Bytes(bytes.to_vec()))
}

/// `value` with one digit behind the point, as Home Assistant shows
/// temperatures.
fn tenths(value: f64) -> f64 {
    (value * 10.0).round_ties_even() / 10.0
}

/// What Home Assistant calls `mode` (`CONTROLLER_MODES` in
/// `components/knx/const.py`). It knows six of them.
const fn hvac_mode(mode: ControllerMode) -> Option<&'static str> {
    match mode {
        ControllerMode::Auto => Some("auto"),
        ControllerMode::Heat => Some("heat"),
        ControllerMode::Cool => Some("cool"),
        ControllerMode::Off => Some("off"),
        ControllerMode::FanOnly => Some("fan_only"),
        ControllerMode::Dehumidification => Some("dry"),
        _ => None,
    }
}

fn controller_mode(word: &str) -> Option<ControllerMode> {
    let mut all = ControllerMode::ALL.into_iter();
    all.find(|mode| hvac_mode(*mode) == Some(word))
}

impl Thermostat {
    pub fn new(config: Climate) -> Self {
        let own = |groups: &Groups| Point::new(groups.clone(), groups.clone(), bit);
        Self {
            temperature: Point::heard(config.temperature.clone(), degrees),
            target: Point::new(config.target.clone(), config.target_state.clone(), degrees),
            shift: Point::new(config.shift.clone(), config.shift_state.clone(), shift),
            base: None,
            is_target_new: false,
            is_shift_new: false,
            set_at: None,
            on: Point::new(config.on_off.clone(), config.on_off_state.clone(), bit),
            active: Point::heard(config.active.clone(), bit),
            valve: Point::heard(config.valve.clone(), percent),
            humidity: Point::heard(config.humidity.clone(), degrees),
            operation: Point::new(
                config.operation_mode.clone(),
                config.operation_mode_state.clone(),
                operation,
            ),
            controller: Point::new(
                config.controller_mode.clone(),
                config.controller_mode_state.clone(),
                controller,
            ),
            status: Point::new(config.status.clone(), config.status_state.clone(), status),
            heat_cool: Point::new(
                config.heat_cool.clone(),
                config.heat_cool_state.clone(),
                bit,
            ),
            switches: [
                (OperationMode::Comfort, own(&config.comfort)),
                (OperationMode::Standby, own(&config.standby)),
                (OperationMode::Economy, own(&config.economy)),
                (OperationMode::BuildingProtection, own(&config.protection)),
            ],
            preset: None,
            does: None,
            did: config.default_mode,
            config,
        }
    }

    /// Whether anything tells what it does.
    fn has_controller(&self) -> bool {
        self.controller.is_there() || self.status.is_there() || self.heat_cool.is_there()
    }

    /// The modes of operation a person can choose.
    fn presets(&self) -> Vec<OperationMode> {
        let can = |mode: OperationMode| {
            let by_status = self.status.target().is_some() && mode != OperationMode::Auto;
            let by_switch = self.switches.iter().any(|(own, switch)| {
                switch.target().is_some() && (*own == mode || mode == OperationMode::Standby)
            });
            self.operation.target().is_some() || by_status || by_switch
        };
        let wanted = self.config.operation_modes.clone();
        let mut modes = wanted.unwrap_or_else(|| OperationMode::ALL.to_vec());
        modes.retain(|mode| can(*mode));
        modes
    }

    /// What a person can have it do.
    fn controls(&self) -> Vec<ControllerMode> {
        let can = |mode: ControllerMode| {
            let two = self.status.target().or_else(|| self.heat_cool.target());
            let is_one = matches!(mode, ControllerMode::Heat | ControllerMode::Cool);
            self.controller.target().is_some() || (two.is_some() && is_one)
        };
        let wanted = self.config.controller_modes.clone();
        let mut modes = wanted.unwrap_or_else(|| ControllerMode::ALL.to_vec());
        modes.retain(|mode| can(*mode));
        modes
    }

    /// The same in the words of Home Assistant, in the order it shows them.
    fn modes(&self) -> Vec<&'static str> {
        let mut modes: Vec<_> = self.controls().into_iter().filter_map(hvac_mode).collect();
        if self.on.is_there() {
            if modes.is_empty() {
                modes.push(self.did);
            }
            modes.push("off");
        }
        modes.sort_unstable();
        modes.dedup();
        if modes.is_empty() {
            modes.push(self.mode().unwrap_or(self.config.default_mode));
        }
        modes
    }

    /// What it does at the moment, if that is known.
    fn mode(&self) -> Option<&'static str> {
        if self.on.is_there() && !self.on_value()? {
            return Some("off");
        }
        if self.has_controller() {
            // One that is on and does not say more does what it usually does.
            let usual = Some(self.config.default_mode);
            return self.does.map_or_else(
                || usual.filter(|_| self.on.is_there()),
                |mode| hvac_mode(mode).or(usual),
            );
        }
        let is_heard =
            self.on.is_there() || self.temperature.value.is_some() || self.target.value.is_some();
        is_heard.then_some(self.config.default_mode)
    }

    fn on_value(&self) -> Option<bool> {
        self.on
            .value
            .map(|value| value != self.config.on_off_invert)
    }

    /// Whether it heats or cools right now.
    fn is_active(&self) -> Option<bool> {
        self.active
            .value
            .or_else(|| self.valve.value.map(|valve| valve > 0))
    }

    fn action(&self) -> Option<&'static str> {
        let mode = self.mode()?;
        if self.on.is_there() && mode == "off" {
            return Some("off");
        }
        let is_active = self.is_active();
        if is_active == Some(false) {
            return Some("idle");
        }
        if !self.has_controller() && is_active.is_none() {
            return None;
        }
        Some(match mode {
            "heat" => "heating",
            "cool" => "cooling",
            "off" => "off",
            "fan_only" => "fan",
            "dry" => "drying",
            _ => "idle",
        })
    }

    /// See [`base`](Self::base).
    fn work_out_base(&self) -> Option<f64> {
        let shift = match self.shift.value? {
            Shift::Steps(steps) => f64::from(steps) * self.config.step,
            Shift::Degrees(degrees) => degrees,
        };
        Some(self.target.value? - shift)
    }

    fn limits(&self) -> (f64, f64) {
        let base = self.base;
        let least = base.map(|base| base + self.config.shift_min);
        let most = base.map(|base| base + self.config.shift_max);
        (
            self.config.min_temp.or(least).unwrap_or(LEAST),
            self.config.max_temp.or(most).unwrap_or(MOST),
        )
    }

    fn set_temperature(&self, wanted: f64) -> Answer {
        let mut say = Vec::new();
        let target = self.target.target();
        if let Some(to) = self.shift.target() {
            let Some(base) = self.base else {
                let why = "the thermostat has not said yet from which temperature it starts";
                return Err(Refusal::Unsuitable(why.to_owned()));
            };
            let shift = wanted - base;
            let Climate {
                shift_min,
                shift_max,
                ..
            } = self.config;
            if !(shift_min..=shift_max).contains(&tenths(shift)) {
                let (least, most) = (tenths(base + shift_min), tenths(base + shift_max));
                let why = format!("it can be set from {least} to {most} °C at the moment");
                return Err(Refusal::Unsuitable(why));
            }
            let is_temperature = self
                .config
                .shift_is_temperature
                .unwrap_or(matches!(self.shift.value, Some(Shift::Degrees(_))));
            let value = if is_temperature {
                say_degrees(shift)?
            } else {
                let steps = (shift / self.config.step).round();
                let fits = (f64::from(i8::MIN)..=f64::from(i8::MAX)).contains(&steps);
                if !fits {
                    let why = "that is more steps than the thermostat can count".to_owned();
                    return Err(Refusal::Unsuitable(why));
                }
                Payload::Bytes(dpt6::encode(steps as i8).to_vec())
            };
            say.push(Say::write(to, value));
            if let Some(to) = target {
                say.push(Say::write(to, say_degrees(base + shift)?));
            }
        } else if let Some(to) = target {
            say.push(Say::write(to, say_degrees(wanted)?));
        } else {
            return Err(Refusal::NotSupported);
        }
        Ok(say)
    }

    fn set_preset(&self, word: &str) -> Answer {
        let presets = self.presets();
        let mode = presets.iter().find(|mode| mode.word() == word);
        let mode = mode.ok_or(Refusal::NotSupported)?;
        let mut say = Vec::new();
        if let Some(to) = self.operation.target() {
            say.push(Say::write(to, say_byte(mode.encode())));
        }
        if let (Some(to), Some(status)) = (self.status.target(), self.status.value) {
            let status = Status {
                mode: *mode,
                ..status
            };
            say.push(Say::write(to, say_byte(status.encode())));
        }
        for (own, switch) in &self.switches {
            if let Some(to) = switch.target() {
                say.push(Say::write(to, say_bit(own == mode)));
            }
        }
        something(say)
    }

    /// Have it do `mode`.
    fn control(&self, mode: ControllerMode) -> Vec<Say> {
        let mut say = Vec::new();
        if let Some(to) = self.controller.target() {
            say.push(Say::write(to, say_byte(mode.encode())));
        }
        let heating = match mode {
            ControllerMode::Heat => true,
            ControllerMode::Cool => false,
            _ => return say,
        };
        if let (Some(to), Some(status)) = (self.status.target(), self.status.value) {
            let status = Status { heating, ..status };
            say.push(Say::write(to, say_byte(status.encode())));
        }
        if let Some(to) = self.heat_cool.target() {
            say.push(Say::write(to, say_bit(heating)));
        }
        say
    }

    fn switch(&self, is_on: bool) -> Option<Say> {
        let to = self.on.target()?;
        Some(Say::write(to, say_bit(is_on != self.config.on_off_invert)))
    }

    fn set_mode(&self, word: &str) -> Answer {
        if !self.modes().contains(&word) {
            return Err(Refusal::NotSupported);
        }
        let mode = controller_mode(word).filter(|mode| self.controls().contains(mode));
        let mut say = mode.map_or_else(Vec::new, |mode| self.control(mode));
        if word == "off" {
            say.extend(self.switch(false));
        } else if self.on_value() != Some(true) {
            say.extend(self.switch(true));
        }
        // It may do that already, and nothing can change it.
        if say.is_empty() && self.mode() == Some(word) {
            return Ok(say);
        }
        something(say)
    }

    fn turn(&self, is_on: bool) -> Answer {
        if let Some(say) = self.switch(is_on) {
            return Ok(vec![say]);
        }
        let controls = self.controls();
        // Without a way to be off there is none to be on again.
        if !controls.contains(&ControllerMode::Off) {
            return Err(Refusal::NotSupported);
        }
        let mode = if is_on {
            controller_mode(self.did).filter(|mode| controls.contains(mode))
        } else {
            Some(ControllerMode::Off)
        };
        something(mode.map_or_else(Vec::new, |mode| self.control(mode)))
    }

    fn features(&self) -> u32 {
        let mut features = can::TARGET_TEMPERATURE;
        if !self.presets().is_empty() {
            features |= can::PRESET_MODE;
        }
        let controls = self.controls();
        let by_mode = controls.len() >= 2 && controls.contains(&ControllerMode::Off);
        if self.on.is_there() || by_mode {
            features |= can::TURN_ON | can::TURN_OFF;
        }
        features
    }

    /// What the last telegram means for the modes.
    fn hear_modes(&mut self, telegram: &GroupTelegram) -> Heard {
        let operation = self.operation.hear(telegram);
        if operation.news() {
            self.preset = self.operation.value;
        }
        let controller = self.controller.hear(telegram);
        if controller.news() {
            self.does = self.controller.value;
        }
        let heating = |is_heating| {
            if is_heating {
                ControllerMode::Heat
            } else {
                ControllerMode::Cool
            }
        };
        let status = self.status.hear(telegram);
        if let (true, Some(told)) = (status.news(), self.status.value) {
            self.preset = Some(told.mode);
            self.does = Some(heating(told.heating));
        }
        let heat_cool = self.heat_cool.hear(telegram);
        if heat_cool.news() {
            self.does = self.heat_cool.value.map(heating);
        }
        let mut heard = operation.and(controller).and(status).and(heat_cool);
        for (mode, switch) in &mut self.switches {
            let told = switch.hear(telegram);
            // Off says nothing about which of the others it is.
            if told.news() && switch.value == Some(true) {
                self.preset = Some(*mode);
            }
            heard = heard.and(told);
        }
        heard
    }
}

/// What there is to say, unless it is nothing: then the thermostat has not said
/// yet what is to be changed.
fn something(say: Vec<Say>) -> Answer {
    if say.is_empty() {
        let why = "the thermostat has not said yet in which mode it is";
        Err(Refusal::Unsuitable(why.to_owned()))
    } else {
        Ok(say)
    }
}

impl Thing for Thermostat {
    fn groups(&self) -> Vec<GroupAddress> {
        let switches = self.switches.iter().flat_map(|(_, switch)| switch.groups());
        self.temperature
            .groups()
            .chain(self.target.groups())
            .chain(self.shift.groups())
            .chain(self.on.groups())
            .chain(self.active.groups())
            .chain(self.valve.groups())
            .chain(self.humidity.groups())
            .chain(self.operation.groups())
            .chain(self.controller.groups())
            .chain(self.status.groups())
            .chain(self.heat_cool.groups())
            .chain(switches)
            .collect()
    }

    fn questions(&self) -> Vec<GroupAddress> {
        let states = [
            self.temperature.state(),
            self.target.state(),
            self.shift.state(),
            self.on.state(),
            self.active.state(),
            self.valve.state(),
            self.humidity.state(),
            self.operation.state(),
            self.controller.state(),
            self.status.state(),
            self.heat_cool.state(),
        ];
        let switches = self.switches.iter().map(|(_, switch)| switch.state());
        states.into_iter().chain(switches).flatten().collect()
    }

    fn hear(&mut self, telegram: &GroupTelegram, _voice: Voice, now: Instant) -> Heard {
        let (target_before, shift_before) = (self.target.value, self.shift.value);
        let shift = self.shift.hear(telegram);
        let target = self.target.hear(telegram);
        // With another shift it is set to another temperature. It may have said that
        // one first.
        let is_other = shift_before.is_some() && self.shift.value != shift_before;
        let is_shifted = is_other || !shift.check.is_empty();
        if is_shifted {
            let set_at = self.set_at.take();
            self.is_target_new = set_at.is_some_and(|at| now - at <= TOGETHER);
            self.is_shift_new = false;
        }
        let mut is_set = false;
        if target_before.is_some() && self.target.value != target_before {
            // This one may be the answer to a shift.
            is_set = !self.is_shift_new || self.is_target_new;
            self.set_at = is_set.then_some(now);
        }
        self.is_shift_new |= shift.news();
        self.is_target_new |= target.news();
        if self.is_shift_new && self.is_target_new {
            self.base = self.work_out_base().or(self.base);
        }
        let mut heard = self
            .temperature
            .hear(telegram)
            .and(target)
            .and(self.on.hear(telegram))
            .and(self.active.hear(telegram))
            .and(self.valve.hear(telegram))
            .and(self.humidity.hear(telegram));
        if is_shifted {
            heard.check.extend(self.target.state());
        }
        if is_set {
            // If it says so by itself, nobody asks. It may have got lost.
            heard.check.extend(self.shift.state());
        }
        let heard = heard.and(shift).and(self.hear_modes(telegram));
        if let Some(mode) = self.does.and_then(hvac_mode).filter(|mode| *mode != "off") {
            self.did = mode;
        }
        heard
    }

    fn shown(&self, _now: Instant) -> (Option<String>, Attributes) {
        let presets = self.presets();
        let has_presets = !presets.is_empty();
        let words: Vec<&str> = presets.iter().map(|mode| mode.word()).collect();
        let (least, most) = self.limits();
        let valve = self.valve.is_there();
        let step = Some(self.config.step).filter(|step| *step > 0.0);
        let attributes = attributes([
            ("hvac_modes", Some(json!(self.modes()))),
            // On the bus a thermostat has no other one (datapoint type 9.001).
            ("temperature_unit", Some(json!("°C"))),
            ("min_temp", Some(json!(tenths(least)))),
            ("max_temp", Some(json!(tenths(most)))),
            ("target_temp_step", step.map(Value::from)),
            ("preset_modes", has_presets.then(|| json!(words))),
            (
                "current_temperature",
                Some(json!(self.temperature.value.map(tenths))),
            ),
            ("temperature", Some(json!(self.target.value.map(tenths)))),
            ("current_humidity", self.humidity.value.map(Value::from)),
            ("hvac_action", self.action().map(Value::from)),
            (
                "preset_mode",
                has_presets.then(|| json!(self.preset.map(OperationMode::word))),
            ),
            ("command_value", valve.then(|| json!(self.valve.value))),
            ("supported_features", Some(json!(self.features()))),
        ]);
        (self.mode().map(str::to_owned), attributes)
    }

    fn wish(&mut self, wish: &Wish, _now: Instant) -> Answer {
        match wish {
            Wish::Temperature { degrees, mode } => {
                let mode = mode.map(|mode| self.set_mode(mode.word()));
                let mut say = mode.transpose()?.unwrap_or_default();
                say.extend(self.set_temperature(*degrees)?);
                Ok(say)
            }
            Wish::Mode(mode) => self.set_mode(mode.word()),
            Wish::Preset(preset) => self.set_preset(preset),
            Wish::On { .. } => self.turn(true),
            Wish::Off => self.turn(false),
            _ => Err(Refusal::NotSupported),
        }
    }

    fn forget(&mut self, _now: Instant) {
        self.temperature.value = None;
        self.target.value = None;
        self.shift.value = None;
        self.base = None;
        self.is_target_new = false;
        self.is_shift_new = false;
        self.set_at = None;
        self.on.value = None;
        self.active.value = None;
        self.valve.value = None;
        self.humidity.value = None;
        self.operation.value = None;
        self.controller.value = None;
        self.status.value = None;
        self.heat_cool.value = None;
        for (_, switch) in &mut self.switches {
            switch.value = None;
        }
        self.preset = None;
        self.does = None;
    }
}
