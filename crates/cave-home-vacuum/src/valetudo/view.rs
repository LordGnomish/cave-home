// SPDX-License-Identifier: Apache-2.0
//! What is known of a robot, as things of the home.
//!
//! The states, attributes and features of `vacuum` are those of Home Assistant
//! (`components/vacuum/entity.py`, `const.py`), and which state Valetudo's words
//! stand for is what Valetudo itself tells Home Assistant
//! (`HA_STATE_MAPPINGS`, `backend/lib/mqtt/status/StatusStateMqttHandle.js`).

use super::control::Does;
use super::facts::{Ability, Can, Facts, Room, Says, Unit};
use super::order::Order;
use super::words::{Label, Plight, no_problem};
use crate::error::ErrorCode;
use crate::label::Lang;
use cave_home_core::util::slugify;
use cave_home_hub::Attributes;
use cave_home_hub::feature::vacuum::{FAN_SPEED, LOCATE, PAUSE, RETURN_HOME, START, STOP};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// `VacuumEntityFeature.STATE` and `CLEAN_AREA`, `components/vacuum/const.py`.
const STATE: u32 = 4096;
pub const CLEAN_AREA: u32 = 16384;

/// One thing in the home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thing {
    pub domain: &'static str,
    /// What tells it from the other things of the robot, for ever. Empty for
    /// the robot itself.
    pub part: String,
    /// How it is called behind the name of the robot.
    pub label: Option<Label>,
    /// `None` is `unknown`.
    pub state: Option<String>,
    pub attributes: Attributes,
    pub does: Option<Does>,
}

/// The part of the thing that is there as soon as the robot has said something
/// about its dock. It may say so later, so it is not gone when it does not.
pub const DOCK: &str = "dock";

/// What the part of a room begins with that is known by its name, and that of one
/// that is known by its number.
const NAMED: &str = "room_";
const NUMBERED: &str = "segment_";

/// Whether this `part` of a robot is a room on its map.
pub fn is_room(part: &str) -> bool {
    part.starts_with(NAMED) || part.starts_with(NUMBERED)
}

fn attributes<const N: usize>(list: [(&str, Value); N]) -> Attributes {
    let list = list.map(|(name, value)| (name.to_owned(), value));
    Attributes::from(list)
}

fn on_or_off(is_on: bool) -> String {
    if is_on { "on" } else { "off" }.to_owned()
}

impl Thing {
    fn new(domain: &'static str, part: &str, label: Label) -> Self {
        Self {
            domain,
            part: part.to_owned(),
            label: Some(label),
            state: None,
            attributes: Attributes::new(),
            does: None,
        }
    }

    fn is(self, state: Option<String>) -> Self {
        Self { state, ..self }
    }

    fn with<const N: usize>(self, list: [(&str, Value); N]) -> Self {
        Self {
            attributes: attributes(list),
            ..self
        }
    }

    fn does(self, does: Does) -> Self {
        Self {
            does: Some(does),
            ..self
        }
    }

    fn sensor(part: &str, label: Label, state: Option<String>) -> Self {
        Self::new("sensor", part, label).is(state)
    }

    fn yes_or_no(part: &str, label: Label, is_so: Option<bool>) -> Self {
        Self::new("binary_sensor", part, label).is(is_so.map(on_or_off))
    }

    fn button(part: &str, label: Label, order: Order) -> Self {
        Self::new("button", part, label).does(Does::Press(order))
    }
}

/// The word of Home Assistant for a status of Valetudo.
fn activity(status: &str) -> Option<&'static str> {
    Some(match status {
        "error" => "error",
        "docked" => "docked",
        "idle" => "idle",
        "returning" => "returning",
        "cleaning" | "manual_control" | "moving" => "cleaning",
        "paused" => "paused",
        _ => return None,
    })
}

/// Everything the home shows of a robot. `offset` is how many minutes the clock
/// of the home is ahead of UTC.
pub fn things(facts: &Facts, lang: Lang, offset: i32) -> Vec<Thing> {
    let (can, says) = (&facts.can, &facts.says);
    let mut things = vec![itself(facts, lang)];
    things.extend(how_it_is(says, lang));
    things.extend(bins(facts));
    things.extend(choices(can, says));
    things.extend(work(facts));
    things.extend(parts(facts));
    things.extend(quiet(facts, offset));
    things.extend(rooms(facts));
    if can.has(Ability::Carpet) {
        let carpet = Thing::new("switch", "carpet", Label::Carpet);
        things.push(
            carpet
                .is(facts.told.carpet.map(on_or_off))
                .does(Does::Carpet),
        );
    }
    let orders = [
        (
            Ability::EmptyDock,
            "empty",
            Label::EmptyDock,
            Order::EmptyDock,
        ),
        (
            Ability::WashMop,
            "wash",
            Label::WashMop,
            Order::WashMop(true),
        ),
        (
            Ability::WashMop,
            "stop_washing",
            Label::StopWashing,
            Order::WashMop(false),
        ),
        (Ability::DryMop, "dry", Label::DryMop, Order::DryMop(true)),
        (
            Ability::DryMop,
            "stop_drying",
            Label::StopDrying,
            Order::DryMop(false),
        ),
    ];
    let orders = orders.into_iter().filter(|(ability, ..)| can.has(*ability));
    things.extend(orders.map(|(_, part, label, order)| Thing::button(part, label, order)));
    things
}

fn features(facts: &Facts) -> u32 {
    let can = &facts.can;
    let mut features = STATE;
    if can.has(Ability::Control) {
        features |= START | PAUSE | STOP | RETURN_HOME;
    }
    if can.has(Ability::Locate) {
        features |= LOCATE;
    }
    if !can.fan.is_empty() {
        features |= FAN_SPEED;
    }
    if can.has(Ability::Rooms) && !facts.rooms.is_empty() {
        features |= CLEAN_AREA;
    }
    features
}

/// The robot: `vacuum`.
fn itself(facts: &Facts, lang: Lang) -> Thing {
    let says = &facts.says;
    let mut attributes = attributes([("supported_features", json!(features(facts)))]);
    let mut add = |name: &str, value| drop(attributes.insert(name.to_owned(), value));
    if !facts.can.fan.is_empty() {
        add("fan_speed_list", json!(facts.can.fan));
        add("fan_speed", json!(says.fan));
    }
    if facts.can.has(Ability::Rooms) {
        let rooms = facts.rooms.iter();
        let rooms: Attributes = rooms
            .map(|room| (room.id.clone(), json!(room.shown())))
            .collect();
        add("rooms", json!(rooms));
    }
    if let Some(trouble) = &says.trouble {
        add("error", json!(Plight::of(trouble).sentence(lang)));
    }
    let state = says.status.as_deref().and_then(activity);
    Thing {
        domain: "vacuum",
        part: String::new(),
        label: None,
        state: state.map(str::to_owned),
        attributes,
        does: Some(Does::Clean),
    }
}

fn how_it_is(says: &Says, lang: Lang) -> Vec<Thing> {
    let status = says.status.as_deref();
    let battery = says.battery.map(|battery| battery.to_string());
    let charging = says.charge.as_deref().map(|charge| charge == "charging");
    let (state, kind, message) = says.trouble.as_ref().map_or_else(
        || (no_problem(lang).to_owned(), "none", ""),
        |trouble| {
            let plight = Plight::of(trouble);
            (plight.sentence(lang), plight.word(), &*trouble.message)
        },
    );
    let mut things = vec![
        Thing::sensor("battery", Label::Battery, battery).with([
            ("device_class", json!("battery")),
            ("state_class", json!("measurement")),
            ("unit_of_measurement", json!("%")),
        ]),
        Thing::yes_or_no("charging", Label::Charging, charging)
            .with([("device_class", json!("battery_charging"))]),
        Thing::yes_or_no(
            "docked",
            Label::OnDock,
            status.map(|status| status == "docked"),
        ),
        // The sentence is in the language of the home, so a rule goes by the
        // word next to it.
        Thing::sensor("problem", Label::Problem, status.map(|_| state))
            .with([("kind", json!(kind)), ("message", json!(message))]),
    ];
    if says.dock.is_some() {
        things.push(Thing::sensor(DOCK, Label::Dock, says.dock.clone()).with([
            ("device_class", json!("enum")),
            (
                "options",
                json!(["error", "idle", "pause", "emptying", "cleaning", "drying"]),
            ),
        ]));
    }
    things
}

/// What is full, empty or missing.
fn bins(facts: &Facts) -> Vec<Thing> {
    let (can, says) = (&facts.can, &facts.says);
    let plight = says.trouble.as_ref().map(Plight::of);
    let is_full = plight == Some(Plight::Known(ErrorCode::BinFull));
    let is_full = match (is_full, facts.told.is_bin_full) {
        (true, _) => Some(true),
        (false, Some(is_full)) => Some(is_full),
        (false, None) => says.status.is_some().then_some(false),
    };
    let problem = || [("device_class", json!("problem"))];
    let mut things = vec![Thing::yes_or_no("bin_full", Label::BinFull, is_full).with(problem())];
    for kind in &can.attachments {
        things.push(Thing::yes_or_no(
            &format!("has_{kind}"),
            Label::InPlace(kind.clone()),
            says.attachments.get(kind).copied(),
        ));
    }
    for kind in &can.dock_parts {
        let value = says.dock_parts.get(kind).map(String::as_str);
        let is_wrong = match value {
            None | Some("unknown") => None,
            Some(value) => Some(value != "ok"),
        };
        let part = format!("dock_{kind}");
        things.push(
            Thing::yes_or_no(&part, Label::DockPart(kind.clone()), is_wrong)
                .with([("device_class", json!("problem")), ("reason", json!(value))]),
        );
    }
    things
}

/// Something to choose: its part, its name, the words there are, the one it is,
/// and what the robot is asked for.
type Choice<'f> = (
    &'static str,
    Label,
    &'f Vec<String>,
    &'f Option<String>,
    fn(String) -> Order,
);

/// What there is to choose from.
fn choices(can: &Can, says: &Says) -> Vec<Thing> {
    let choices: [Choice<'_>; 3] = [
        ("fan", Label::Fan, &can.fan, &says.fan, Order::Fan),
        ("water", Label::Water, &can.water, &says.water, Order::Water),
        ("mode", Label::Mode, &can.mode, &says.mode, Order::Mode),
    ];
    let choices = choices.into_iter();
    let choices = choices.filter(|(_, _, options, ..)| !options.is_empty());
    choices
        .map(|(part, label, options, now, order)| {
            let now = now.clone().filter(|now| options.contains(now));
            Thing::new("select", part, label)
                .is(now)
                .with([("options", json!(options))])
                .does(Does::Choose(order))
        })
        .collect()
}

/// How much it has cleaned.
fn work(facts: &Facts) -> Vec<Thing> {
    let mut things = Vec::new();
    if facts.can.has(Ability::Area) {
        // In square metres with one place behind the point.
        let area = facts.told.area.map(|area| {
            let tenths = area.saturating_add(500) / 1000;
            format!("{}.{}", tenths / 10, tenths % 10)
        });
        things.push(Thing::sensor("area", Label::Area, area).with([
            ("device_class", json!("area")),
            ("state_class", json!("measurement")),
            ("unit_of_measurement", json!("m²")),
        ]));
    }
    if facts.can.has(Ability::Time) {
        let time = facts.told.time.map(|seconds| (seconds / 60).to_string());
        things.push(Thing::sensor("time", Label::Time, time).with(minutes()));
    }
    things
}

/// A button for each room. A robot counts its rooms anew when it makes its map
/// anew, so a room is the one with its name: whoever wants the kitchen clean does
/// not get the bath. Its number only counts as well where the name does not say
/// which room it is.
fn rooms(facts: &Facts) -> Vec<Thing> {
    if !facts.can.has(Ability::Rooms) {
        return Vec::new();
    }
    let slug = |room: &Room| room.name.as_deref().map(slugify).unwrap_or_default();
    let mut times = BTreeMap::<String, usize>::new();
    for room in &facts.rooms {
        *times.entry(slug(room)).or_default() += 1;
    }
    let rooms = facts.rooms.iter().map(|room| {
        let (id, slug) = (&room.id, slug(room));
        let is_the_only_one = !slug.is_empty() && times.get(&slug) == Some(&1);
        let (part, label) = match &room.name {
            Some(name) if is_the_only_one => {
                (format!("{NAMED}{slug}"), Label::CleanRoom(name.clone()))
            }
            // With the name as well: when another room gets the number, that is
            // another button.
            Some(name) => (
                format!("{NUMBERED}{id}_{slug}"),
                Label::CleanRoom(format!("{name} ({id})")),
            ),
            None => (format!("{NUMBERED}{id}"), Label::CleanNumber(id.clone())),
        };
        let order = Order::Rooms {
            ids: vec![id.clone()],
            rounds: 1,
            in_order: false,
        };
        Thing::button(&part, label, order)
    });
    rooms.collect()
}

fn minutes() -> [(&'static str, Value); 3] {
    [
        ("device_class", json!("duration")),
        ("state_class", json!("measurement")),
        ("unit_of_measurement", json!("min")),
    ]
}

/// What wears out, and the buttons for whoever has seen to it.
fn parts(facts: &Facts) -> Vec<Thing> {
    let parts = facts.can.parts.iter();
    let parts = parts.flat_map(|(part, unit)| {
        let left = facts.told.parts.get(part).map(ToString::to_string);
        let sensor = Thing::sensor(
            &format!("left_{}", part.word()),
            Label::Left(part.clone()),
            left,
        );
        let sensor = match unit {
            Unit::Minutes => sensor.with(minutes()),
            Unit::Percent => sensor.with([
                ("state_class", json!("measurement")),
                ("unit_of_measurement", json!("%")),
            ]),
        };
        let button = Thing::button(
            &format!("reset_{}", part.word()),
            Label::Renewed(part.clone()),
            Order::Reset(part.clone()),
        );
        [sensor, button]
    });
    parts.collect()
}

/// `minutes` after midnight, `offset` minutes later.
pub fn shifted(minutes: u16, offset: i32) -> u16 {
    let shifted = (i32::from(minutes) + offset).rem_euclid(24 * 60);
    u16::try_from(shifted).unwrap_or_default()
}

/// When it is to be quiet.
fn quiet(facts: &Facts, offset: i32) -> Vec<Thing> {
    if !facts.can.has(Ability::Quiet) {
        return Vec::new();
    }
    let quiet = facts.told.quiet;
    let time = |minutes: u16| {
        let minutes = shifted(minutes, offset);
        format!("{:02}:{:02}:00", minutes / 60, minutes % 60)
    };
    vec![
        Thing::new("switch", "quiet", Label::Quiet)
            .is(quiet.map(|quiet| on_or_off(quiet.is_on)))
            .does(Does::Quiet),
        Thing::new("time", "quiet_from", Label::QuietFrom)
            .is(quiet.map(|quiet| time(quiet.from)))
            .does(Does::QuietFrom),
        Thing::new("time", "quiet_until", Label::QuietUntil)
            .is(quiet.map(|quiet| time(quiet.until)))
            .does(Does::QuietUntil),
    ]
}
