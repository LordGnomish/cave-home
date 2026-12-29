// SPDX-License-Identifier: Apache-2.0
//! The triggers and conditions of a domain, as Home Assistant 2026 has them:
//! `light.turned_on`, `motion.is_detected`.
//!
//! They are about entities, rooms and devices (`target`) and about one of
//! their states or attributes. Those about a number (`humidity.changed`) and
//! those that need to know what a device can do are not here yet.
//!
//! # Upstream: `homeassistant/components/*/{trigger,condition}.py`, as far as
//!   they are made by `make_entity_*_trigger` and `make_entity_state_condition`
//!   of `homeassistant/helpers/{trigger,condition}`

use serde_json::{Value as Json, json};

use crate::automation::plan::{Aim, Change, Check, EntityWatch, Kind, Length, Watched, Which};

use super::cut;
use super::findings::Read;
use super::nearest::nearest;
use super::problem::{Expected, NotYet, Part, ProblemKind};
use super::reader::{Given, Reader, Shape, Spot};
use super::yaml::Value;

/// The name, the domains with the class that counts, the attribute instead of
/// the state, the states it comes from and those it comes to. `-` is none,
/// and `*` anything else.
const TRIGGERS: &str = "\
air_quality.co_cleared binary_sensor:carbon_monoxide - - off
air_quality.co_detected binary_sensor:carbon_monoxide - - on
air_quality.gas_cleared binary_sensor:gas - - off
air_quality.gas_detected binary_sensor:gas - - on
air_quality.smoke_cleared binary_sensor:smoke - - off
air_quality.smoke_detected binary_sensor:smoke - - on
alarm_control_panel.armed alarm_control_panel - arming,disarmed,disarming,pending,triggered armed_away,armed_custom_bypass,armed_home,armed_night,armed_vacation
alarm_control_panel.disarmed alarm_control_panel - - disarmed
alarm_control_panel.triggered alarm_control_panel - - triggered
battery.became_low binary_sensor:battery - - on
battery.no_longer_low binary_sensor:battery - - off
battery.started_charging binary_sensor:battery_charging - - on
battery.stopped_charging binary_sensor:battery_charging - - off
climate.started_cooling climate hvac_action - cooling
climate.started_drying climate hvac_action - drying
climate.started_heating climate hvac_action - heating
climate.turned_off climate - - off
climate.turned_on climate - off auto,cool,dry,fan_only,heat,heat_cool
fan.turned_off fan - - off
fan.turned_on fan - - on
humidifier.started_drying humidifier action - drying
humidifier.started_humidifying humidifier action - humidifying
humidifier.turned_off humidifier - - off
humidifier.turned_on humidifier - - on
illuminance.cleared binary_sensor:light - - off
illuminance.detected binary_sensor:light - - on
lawn_mower.became_idle lawn_mower - - idle
lawn_mower.errored lawn_mower - - error
lawn_mower.paused_mowing lawn_mower - - paused
lawn_mower.returned_to_dock lawn_mower - - docked
lawn_mower.started_mowing lawn_mower - - mowing
lawn_mower.started_returning lawn_mower - - returning
light.turned_off light - - off
light.turned_on light - - on
lock.jammed lock - - jammed
lock.locked lock - - locked
lock.opened lock - - open
lock.unlocked lock - - unlocked
media_player.paused_playing media_player - buffering,playing paused
media_player.started_playing media_player - idle,off,on,paused buffering,playing
media_player.stopped_playing media_player - buffering,paused,playing idle,off,on
media_player.turned_off media_player - buffering,idle,on,paused,playing off
media_player.turned_on media_player - off buffering,idle,on,paused,playing
moisture.cleared binary_sensor:moisture - - off
moisture.detected binary_sensor:moisture - - on
motion.cleared binary_sensor:motion - - off
motion.detected binary_sensor:motion - - on
occupancy.cleared binary_sensor:occupancy - - off
occupancy.detected binary_sensor:occupancy - - on
remote.turned_off remote - - off
remote.turned_on remote - - on
schedule.block_ended schedule - - off
siren.turned_off siren - - off
siren.turned_on siren - - on
switch.turned_off switch,input_boolean - - off
switch.turned_on switch,input_boolean - - on
timer.cancelled timer last_transition - cancelled
timer.finished timer last_transition - finished
timer.paused timer last_transition - paused
timer.restarted timer last_transition - restarted
timer.started timer last_transition - started
update.became_available update - - on
vacuum.errored vacuum - - error
vacuum.paused_cleaning vacuum - - paused
vacuum.returned_to_dock vacuum - - docked
vacuum.started_cleaning vacuum - - cleaning
vacuum.started_returning vacuum - - returning
valve.closed valve is_closed false true
valve.opened valve is_closed true false
vibration.cleared binary_sensor:vibration - - off
vibration.detected binary_sensor:vibration - - on
water_heater.turned_off water_heater - - off
water_heater.turned_on water_heater - off *";

/// The name, the domains with the class that counts, the attribute instead of
/// the state, and the states that are meant behind another `-`.
const CONDITIONS: &str = "\
air_quality.is_co_cleared binary_sensor:carbon_monoxide - - off
air_quality.is_co_detected binary_sensor:carbon_monoxide - - on
air_quality.is_gas_cleared binary_sensor:gas - - off
air_quality.is_gas_detected binary_sensor:gas - - on
air_quality.is_smoke_cleared binary_sensor:smoke - - off
air_quality.is_smoke_detected binary_sensor:smoke - - on
alarm_control_panel.is_armed alarm_control_panel - - armed_away,armed_custom_bypass,armed_home,armed_night,armed_vacation
alarm_control_panel.is_disarmed alarm_control_panel - - disarmed
alarm_control_panel.is_triggered alarm_control_panel - - triggered
battery.is_charging binary_sensor:battery_charging - - on
battery.is_low binary_sensor:battery - - on
battery.is_not_charging binary_sensor:battery_charging - - off
battery.is_not_low binary_sensor:battery - - off
calendar.is_event_active calendar - - on
climate.is_cooling climate hvac_action - cooling
climate.is_drying climate hvac_action - drying
climate.is_heating climate hvac_action - heating
climate.is_off climate - - off
climate.is_on climate - - auto,cool,dry,fan_only,heat,heat_cool
fan.is_off fan - - off
fan.is_on fan - - on
humidifier.is_drying humidifier action - drying
humidifier.is_humidifying humidifier action - humidifying
humidifier.is_off humidifier - - off
humidifier.is_on humidifier - - on
illuminance.is_detected binary_sensor:light - - on
illuminance.is_not_detected binary_sensor:light - - off
lawn_mower.is_docked lawn_mower - - docked
lawn_mower.is_encountering_an_error lawn_mower - - error
lawn_mower.is_idle lawn_mower - - idle
lawn_mower.is_mowing lawn_mower - - mowing
lawn_mower.is_paused lawn_mower - - paused
lawn_mower.is_returning lawn_mower - - returning
light.is_off light - - off
light.is_on light - - on
lock.is_jammed lock - - jammed
lock.is_locked lock - - locked
lock.is_open lock - - open
lock.is_unlocked lock - - unlocked
media_player.is_not_playing media_player - - buffering,idle,off,on,paused
media_player.is_off media_player - - off
media_player.is_on media_player - - buffering,idle,on,paused,playing
media_player.is_paused media_player - - paused
media_player.is_playing media_player - - playing
moisture.is_detected binary_sensor:moisture - - on
moisture.is_not_detected binary_sensor:moisture - - off
motion.is_detected binary_sensor:motion - - on
motion.is_not_detected binary_sensor:motion - - off
occupancy.is_detected binary_sensor:occupancy - - on
occupancy.is_not_detected binary_sensor:occupancy - - off
remote.is_off remote - - off
remote.is_on remote - - on
schedule.is_off schedule - - off
schedule.is_on schedule - - on
siren.is_off siren - - off
siren.is_on siren - - on
switch.is_off switch,input_boolean - - off
switch.is_on switch,input_boolean - - on
timer.is_active timer - - active
timer.is_idle timer - - idle
timer.is_paused timer - - paused
todo.all_completed todo - - 0
update.is_available update - - on
update.is_not_available update - - off
vacuum.is_cleaning vacuum - - cleaning
vacuum.is_docked vacuum - - docked
vacuum.is_encountering_an_error vacuum - - error
vacuum.is_paused vacuum - - paused
vacuum.is_returning vacuum - - returning
valve.is_closed valve is_closed - true
valve.is_open valve is_closed - false
vibration.is_detected binary_sensor:vibration - - on
vibration.is_not_detected binary_sensor:vibration - - off
water_heater.is_off water_heater - - off";

/// Triggers that had another name before release 2026.12, which Home Assistant
/// does not take any more. A home here does: they mean the same.
const RENAMED: [(&str, &str); 6] = [
    ("battery.low", "battery.became_low"),
    ("battery.not_low", "battery.no_longer_low"),
    ("lawn_mower.docked", "lawn_mower.returned_to_dock"),
    ("schedule.turned_off", "schedule.block_ended"),
    ("update.update_became_available", "update.became_available"),
    ("vacuum.docked", "vacuum.returned_to_dock"),
];

pub(super) const TRIGGER: Shape = Shape {
    part: Part::Trigger(None),
    fields: &[
        "trigger",
        "id",
        "alias",
        "variables",
        "enabled",
        "target",
        "options",
    ],
    older: &[("platform", "trigger")],
    no_effect: &["note"],
    not_yet: &[],
};

pub(super) const CONDITION: Shape = Shape {
    part: Part::Condition(None),
    fields: &["condition", "target", "options", "enabled"],
    older: &[],
    no_effect: &["alias", "note"],
    not_yet: &[],
};

const AIM: Shape = Shape {
    part: Part::Target,
    fields: &["entity_id", "area_id"],
    older: &[],
    no_effect: &[],
    not_yet: &[
        // It has another id after every start of the home.
        ("device_id", NotYet::Target("device_id")),
        ("floor_id", NotYet::Target("floor_id")),
        ("label_id", NotYet::Target("label_id")),
        ("exclude", NotYet::Target("exclude")),
    ],
};

const OPTIONS: Shape = Shape {
    part: Part::Options,
    fields: &["behavior", "for"],
    older: &[],
    no_effect: &[],
    not_yet: &[],
};

/// A line of one of the two lists.
#[derive(Clone, Copy)]
pub(super) struct Line<'l> {
    kinds: &'l str,
    attribute: &'l str,
    from: &'l str,
    to: &'l str,
}

fn line<'l>(list: &'l str, name: &str) -> Option<Line<'l>> {
    list.lines().find_map(|line| {
        let mut words = line.split(' ');
        let is_it = words.next() == Some(name);
        let mut next = || words.next().filter(|_| is_it);
        Some(Line {
            kinds: next()?,
            attribute: next()?,
            from: next()?,
            to: next()?,
        })
    })
}

pub(super) fn trigger(name: &str) -> Option<Line<'static>> {
    let renamed = RENAMED.iter().find(|(old, _)| *old == name);
    line(TRIGGERS, renamed.map_or(name, |(_, new)| new))
}

pub(super) fn condition(name: &str) -> Option<Line<'static>> {
    line(CONDITIONS, name)
}

/// The states in a column. Those of an attribute can be a yes or a no.
fn states(column: &str) -> Vec<Json> {
    let state = |state: &str| match state {
        "true" => json!(true),
        "false" => json!(false),
        state => json!(state),
    };
    column.split(',').map(state).collect()
}

impl Line<'_> {
    fn kinds(&self) -> Vec<Kind> {
        let kind = |kind: &str| {
            let (domain, class) = kind.split_once(':').unwrap_or((kind, "-"));
            let some = |text: &str| (text != "-").then(|| text.to_owned());
            Kind {
                domain: domain.to_owned(),
                device_class: some(class),
                attribute: some(self.attribute),
            }
        };
        self.kinds.split(',').map(kind).collect()
    }

    fn change(&self) -> Change {
        match (self.from, self.to) {
            (from, "*") => Change::From(json!(from)),
            ("-", to) => Change::To(states(to)),
            (from, to) => Change::Between {
                from: states(from),
                to: states(to),
            },
        }
    }
}

impl Reader<'_> {
    pub(super) fn domain_trigger(&mut self, given: &Given<'_>) -> Read<Watched> {
        // The last two are the names of the first and the third from before
        // release 2026.12.
        const WORDS: [&str; 5] = ["each", "first", "all", "any", "last"];
        let name = Spot::from(self.need(given, "trigger")?);
        let name = self.word(name)?.to_owned();
        let aim = self.aim_of(given, trigger(&name));
        let (word, lasting) = self.options(given, &WORDS)?;
        Ok(Watched::Entities(EntityWatch {
            change: trigger(&name).map_or(Change::To(Vec::new()), |line| line.change()),
            name,
            aim: aim?,
            which: match word {
                "first" => Which::First,
                "all" | "last" => Which::Last,
                _ => Which::Any,
            },
            lasting,
        }))
    }

    pub(super) fn domain_condition(&mut self, given: &Given<'_>) -> Read<Check> {
        const WORDS: [&str; 2] = ["any", "all"];
        let name = Spot::from(self.need(given, "condition")?);
        let line = condition(self.word(name)?);
        let aim = self.aim_of(given, line);
        let (word, lasting) = self.options(given, &WORDS)?;
        Ok(Check::Entities {
            aim: aim?,
            states: line.map(|line| states(line.to)).unwrap_or_default(),
            any: word == "any",
            lasting,
        })
    }

    fn aim_of(&mut self, given: &Given<'_>, line: Option<Line<'_>>) -> Read<Aim> {
        self.target_of(given, line.map(|line| line.kinds()).unwrap_or_default())
    }

    /// The entities, rooms and devices in `target`, those of `kinds`.
    pub(super) fn target_of(&mut self, given: &Given<'_>, kinds: Vec<Kind>) -> Read<Aim> {
        let spot = Spot::from(self.need(given, "target")?);
        if !matches!(spot.node.value, Value::Fields(_)) {
            return Err(self.wrong(spot, Expected::Fields));
        }
        let target = self.given(spot.node, &AIM);
        self.need_one(&target, &["entity_id", "area_id"])?;
        let entity_ids = target
            .get("entity_id")
            .map(|field| self.entity_ids(field.into()));
        let area_ids = target.get("area_id").map(|field| {
            self.one_or_more(field.into(), |reader, spot| {
                reader.word(spot).map(str::to_owned)
            })
        });
        Ok(Aim {
            entity_ids: entity_ids.transpose()?.unwrap_or_default(),
            device_ids: Vec::new(),
            area_ids: area_ids.transpose()?.unwrap_or_default(),
            kinds,
        })
    }

    /// Which of several entities counts, the first of `words` if nobody says
    /// so, and how long it has to last.
    fn options(
        &mut self,
        given: &Given<'_>,
        words: &'static [&'static str],
    ) -> Read<(&'static str, Option<Length>)> {
        let any = words.first().copied().unwrap_or_default();
        let Some(spot) = given.get("options").map(Spot::from) else {
            return Ok((any, None));
        };
        match &spot.node.value {
            Value::Nothing => return Ok((any, None)),
            Value::Fields(_) => {}
            _ => return Err(self.wrong(spot, Expected::Fields)),
        }
        let options = self.given(spot.node, &OPTIONS);
        let lasting = self.lasting(&options);
        let Some(spot) = options.get("behavior").map(Spot::from) else {
            return Ok((any, lasting?));
        };
        let word = self.word(spot)?;
        let Some(known) = words.iter().find(|known| **known == word) else {
            let problem = ProblemKind::WrongWord {
                field: "behavior",
                word: cut(word),
                words,
                nearest: nearest(word, words.iter().copied()),
            };
            return Err(self.tell(spot.at, problem));
        };
        Ok((known, lasting?))
    }
}
