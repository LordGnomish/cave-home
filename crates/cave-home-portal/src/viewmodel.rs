// SPDX-License-Identifier: Apache-2.0
//! Raw entity state → grandma-friendly tile view-model.
//!
//! The rest of cave-home reports a device as a raw `state` string plus a handful
//! of attributes (e.g. a light is `"on"` with `brightness=200`, a thermostat is
//! `"heat"` with `current_temperature=21.0`). The resident must never see any of
//! that. This module maps a [`crate::area::Entity`] + an [`EntityState`] to a
//! [`Tile`]: a friendly name, one short human status line ("On", "21°",
//! "Locked"), an icon, and the action(s) the resident can take — localised
//! EN / DE / TR.

use crate::area::{Domain, Entity};
use crate::control;
use crate::guard;
use crate::label::{Lang, Phrase};
use crate::moment::Moment;
use crate::palette::Colour;
use crate::player;
use crate::words::{self, Words};

/// A raw device reading as the rest of cave-home reports it. Deliberately
/// loose (a string state + named numeric/string attributes) so any backend can
/// produce one without depending on the Portal.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EntityState {
    /// The raw state token, e.g. `"on"`, `"off"`, `"locked"`, `"heat"`,
    /// `"open"`, or empty/`"unavailable"` when the device has not reported.
    pub state: String,
    /// Named numeric attributes (brightness 0..=255, temperature, position %, …).
    pub numbers: Vec<(String, f64)>,
    /// Named string attributes (`unit`; `device_class` for what a sensor means
    /// by on and off; `colour` for the one a light shows, as `#rrggbb`, …).
    pub strings: Vec<(String, String)>,
    /// Named lists (`supported_color_modes`, `effect_list`).
    pub lists: Vec<(String, Vec<String>)>,
    /// When something was or will be, for a sensor that says that. The server
    /// reads it by the clock of the home.
    pub moment: Option<Moment>,
    /// Whether the device is currently reachable.
    pub available: bool,
}

impl EntityState {
    /// A reachable device with the given raw state and no attributes.
    #[must_use]
    pub fn on_off(state: &str) -> Self {
        Self {
            state: state.to_string(),
            numbers: Vec::new(),
            strings: Vec::new(),
            lists: Vec::new(),
            moment: None,
            available: true,
        }
    }

    /// An unreachable device (renders the "Not responding" status).
    #[must_use]
    pub const fn unavailable() -> Self {
        Self {
            state: String::new(),
            numbers: Vec::new(),
            strings: Vec::new(),
            lists: Vec::new(),
            moment: None,
            available: false,
        }
    }

    /// Attach a numeric attribute (builder style).
    #[must_use]
    pub fn with_number(mut self, key: &str, value: f64) -> Self {
        self.numbers.push((key.to_string(), value));
        self
    }

    /// Attach a string attribute (builder style).
    #[must_use]
    pub fn with_string(mut self, key: &str, value: &str) -> Self {
        self.strings.push((key.to_string(), value.to_string()));
        self
    }

    /// Attach the moment that a sensor says (builder style).
    #[must_use]
    pub const fn with_moment(mut self, moment: Moment) -> Self {
        self.moment = Some(moment);
        self
    }

    /// Attach a list (builder style).
    #[must_use]
    pub fn with_list<T: Into<String>>(
        mut self,
        key: &str,
        values: impl IntoIterator<Item = T>,
    ) -> Self {
        let values = values.into_iter().map(Into::into).collect();
        self.lists.push((key.to_string(), values));
        self
    }

    pub(crate) fn number(&self, key: &str) -> Option<f64> {
        self.numbers.iter().find(|(k, _)| k == key).map(|(_, v)| *v)
    }

    pub(crate) fn text(&self, key: &str) -> Option<&str> {
        self.strings
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// A list, an empty one if there is none.
    pub(crate) fn list(&self, key: &str) -> &[String] {
        self.lists
            .iter()
            .find(|(k, _)| k == key)
            .map_or(&[], |(_, v)| v.as_slice())
    }

    /// The colour a light shows.
    pub(crate) fn colour(&self) -> Option<Colour> {
        Colour::from_hex(self.text("colour")?)
    }

    /// Whether a device of `domain` answers, as far as a person can tell.
    ///
    /// What can be told something does as soon as the home reaches it, also
    /// before it has said how it is. What only says something has to have said
    /// it: where the tile shows a number, the number is enough.
    pub(crate) fn answers(&self, domain: Domain) -> bool {
        self.can_be_reached()
            && match domain {
                Domain::Light
                | Domain::Switch
                | Domain::Fan
                | Domain::Lock
                | Domain::Cover
                | Domain::MediaPlayer
                | Domain::Alarm
                | Domain::Scene => true,
                Domain::Climate => self.has_state() || self.number("current_temperature").is_some(),
                Domain::Sensor => {
                    self.has_state() || self.number("value").is_some() || self.is_a_moment()
                }
                Domain::BinarySensor | Domain::Camera => self.has_state(),
            }
    }

    /// Whether a sensor says when something was, or will be. As long as nothing
    /// was nothing is wrong with it either.
    fn is_a_moment(&self) -> bool {
        let class = self.text("device_class");
        matches!(class, Some("timestamp" | "uptime"))
    }

    /// Whether the home can ask the device, even if that has not said how it is.
    pub(crate) fn can_be_reached(&self) -> bool {
        self.available && !self.state.eq_ignore_ascii_case("unavailable")
    }

    /// Whether the state token says anything. The home core says `unknown`
    /// for a device that has not reported and `unavailable` for one that does
    /// not answer.
    pub(crate) fn has_state(&self) -> bool {
        let nothing = ["", "unknown", "unavailable"];
        !nothing.contains(&self.token().as_str())
    }

    /// The state token in small letters.
    pub(crate) fn token(&self) -> String {
        self.state.to_ascii_lowercase()
    }

    fn is_truthy(&self) -> bool {
        matches!(
            self.token().as_str(),
            "on" | "open" | "unlocked" | "playing" | "home" | "detected" | "true"
        )
    }
}

/// An action the resident can trigger from a tile. The string captions are
/// localised; the `kind` is what the (deferred) backend dispatches on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    /// What the action does.
    pub kind: ActionKind,
}

/// The closed set of resident-facing actions a tile can offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    /// Turn a light / switch / media player on.
    TurnOn,
    /// Turn it off.
    TurnOff,
    /// Open a cover.
    Open,
    /// Close a cover.
    Close,
    /// Lock a lock.
    Lock,
    /// Unlock a lock.
    Unlock,
    /// Run a scene.
    Run,
    /// Let a player play.
    Play,
    /// Let it wait where it is.
    Pause,
    /// End what it plays.
    Stop,
    /// Go on with what comes next.
    Next,
    /// Go back to what was before.
    Previous,
    /// Turn an alarm off.
    Disarm,
    /// Turn it on: everybody leaves.
    ArmAway,
    /// … somebody is at home.
    ArmHome,
    /// … everybody sleeps.
    ArmNight,
    /// … nobody is there for longer.
    ArmVacation,
    /// … without a part of it.
    ArmCustom,
}

impl ActionKind {
    /// Every action, for exhaustive iteration.
    pub const ALL: [Self; 18] = [
        Self::TurnOn,
        Self::TurnOff,
        Self::Open,
        Self::Close,
        Self::Lock,
        Self::Unlock,
        Self::Run,
        Self::Play,
        Self::Pause,
        Self::Stop,
        Self::Next,
        Self::Previous,
        Self::Disarm,
        Self::ArmAway,
        Self::ArmHome,
        Self::ArmNight,
        Self::ArmVacation,
        Self::ArmCustom,
    ];

    /// The word for the action in a form. It is the same in every language and
    /// is not shown to anybody.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::TurnOn => "turn_on",
            Self::TurnOff => "turn_off",
            Self::Open => "open",
            Self::Close => "close",
            Self::Lock => "lock",
            Self::Unlock => "unlock",
            Self::Run => "run",
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Stop => "stop",
            Self::Next => "next",
            Self::Previous => "previous",
            Self::Disarm => "disarm",
            Self::ArmAway => "arm_away",
            Self::ArmHome => "arm_home",
            Self::ArmNight => "arm_night",
            Self::ArmVacation => "arm_vacation",
            Self::ArmCustom => "arm_custom",
        }
    }

    /// The action a word of a form stands for, `None` if it is none of them.
    ///
    /// The word comes from outside. Whether the device of the form has this
    /// action at all is for the home to say.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.word() == word)
    }

    /// The localised button caption.
    #[must_use]
    pub const fn caption(self, lang: Lang) -> &'static str {
        match self {
            Self::TurnOn => Phrase::ActionTurnOn.text(lang),
            Self::TurnOff => Phrase::ActionTurnOff.text(lang),
            Self::Open => Phrase::ActionOpen.text(lang),
            Self::Close => Phrase::ActionClose.text(lang),
            Self::Lock => Phrase::ActionLock.text(lang),
            Self::Unlock => Phrase::ActionUnlock.text(lang),
            Self::Run => Phrase::ActionRun.text(lang),
            Self::Play => words::PLAY.text(lang),
            Self::Pause => words::PAUSE.text(lang),
            Self::Stop => words::STOP.text(lang),
            Self::Next => words::NEXT.text(lang),
            Self::Previous => words::PREVIOUS.text(lang),
            Self::Disarm => words::ALARM_TURN_OFF.text(lang),
            Self::ArmAway => words::ARM_AWAY.text(lang),
            Self::ArmHome => words::ARM_HOME.text(lang),
            Self::ArmNight => words::ARM_NIGHT.text(lang),
            Self::ArmVacation => words::ARM_VACATION.text(lang),
            Self::ArmCustom => words::ARM_CUSTOM.text(lang),
        }
    }
}

/// The grandma-friendly tile: everything needed to render one device, with no
/// implementation detail. Built by [`tile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    /// Friendly device name ("Ceiling light").
    pub name: String,
    /// One short human status line ("On", "21°", "Locked", "Not responding").
    pub status: String,
    /// Logical icon name the frontend maps to a glyph.
    pub icon: String,
    /// Whether the tile should render as "active" (light on, door open, …).
    pub active: bool,
    /// The actions the resident may take, in display order.
    pub actions: Vec<Action>,
}

/// Map a raw `(entity, state)` pair to a localised [`Tile`].
///
/// This is the function the (deferred) live-state stream feeds, once per update.
/// It is total: an unknown state or a missing attribute degrades to a safe,
/// jargon-free status rather than erroring. A device that has not reported is
/// shown like one that does not answer, without an action.
#[must_use]
pub fn tile(entity: &Entity, state: &EntityState, lang: Lang) -> Tile {
    if !state.answers(entity.domain) {
        return Tile {
            name: entity.name.clone(),
            status: Phrase::Unavailable.text(lang).to_string(),
            icon: icon_for(entity.domain),
            active: false,
            actions: Vec::new(),
        };
    }

    let (status, active) = render_domain(entity.domain, state, lang);
    let mut kinds = next_actions(entity.domain, state);
    kinds.retain(|kind| can(entity.domain, state, *kind));
    if entity.domain == Domain::MediaPlayer {
        // The first one that it can do. The others are on its page.
        kinds.truncate(1);
    }
    Tile {
        name: entity.name.clone(),
        status,
        icon: icon_for(entity.domain),
        active,
        actions: kinds.into_iter().map(|kind| Action { kind }).collect(),
    }
}

/// What a device of `domain` in this `state` could be asked for next.
///
/// That is whatever it is not already, and both ways as long as it has not said
/// how it is. This goes by the state alone. [`tile`] has only those the device
/// can do.
#[must_use]
pub fn next_actions(domain: Domain, state: &EntityState) -> Vec<ActionKind> {
    if !state.answers(domain) {
        return Vec::new();
    }
    match domain {
        Domain::Light | Domain::Switch | Domain::Fan if !state.has_state() => {
            vec![ActionKind::TurnOn, ActionKind::TurnOff]
        }
        Domain::Light | Domain::Switch | Domain::Fan if is_on(domain, state) => {
            vec![ActionKind::TurnOff]
        }
        Domain::Light | Domain::Switch | Domain::Fan => vec![ActionKind::TurnOn],
        Domain::MediaPlayer if !is_on(domain, state) => vec![ActionKind::TurnOn],
        Domain::MediaPlayer => match &*state.token() {
            "playing" => vec![ActionKind::TurnOff, ActionKind::Pause],
            "paused" | "idle" | "on" => vec![ActionKind::TurnOff, ActionKind::Play],
            _ => vec![ActionKind::TurnOff],
        },
        Domain::Lock => lock(&state.token(), Lang::En).1.to_vec(),
        Domain::Cover => cover(state, Lang::En).2.to_vec(),
        Domain::Scene => vec![ActionKind::Run],
        Domain::Alarm => guard::next_actions(state),
        Domain::Climate | Domain::Sensor | Domain::BinarySensor | Domain::Camera => Vec::new(),
    }
}

/// `FanEntityFeature.TURN_ON` and `TURN_OFF`
/// (`homeassistant/components/fan/const.py`).
const FAN_GOES_ON: u32 = 32;
const FAN_GOES_OFF: u32 = 16;

/// Whether the button for `kind` on the tile of a device of `domain` would do
/// something, as the device says itself. For a light, a switch and a scene there
/// is nothing to say. What a lock wants a code for has its field on the page of
/// the lock: a tile has no room for one.
fn can(domain: Domain, state: &EntityState, kind: ActionKind) -> bool {
    let moves = || control::moves_of_a_cover(state);
    match (domain, kind) {
        (Domain::MediaPlayer, kind) => player::can(state, kind),
        (Domain::Fan, ActionKind::TurnOn) => control::has(state, FAN_GOES_ON),
        (Domain::Fan, ActionKind::TurnOff) => control::has(state, FAN_GOES_OFF),
        (Domain::Lock, _) => !control::needs_a_code(state, kind),
        // Its page has all of it: a tile has no room for so many buttons.
        (Domain::Alarm, _) => false,
        (Domain::Cover, ActionKind::Open) => moves().is_some_and(|has| has.open.is_some()),
        (Domain::Cover, ActionKind::Close) => moves().is_some_and(|has| has.close.is_some()),
        _ => true,
    }
}

/// The covers that nobody comes in by, of the device classes of Home Assistant
/// (`homeassistant/components/cover/const.py`, `CoverDeviceClass`, release
/// 2026.12.3). The others are door, garage and gate.
const NO_ENTRANCES: [&str; 7] = [
    "awning", "blind", "curtain", "damper", "shade", "shutter", "window",
];

/// Whether people come in by a device: every lock, and every cover that has not
/// said it is one of these. A garage door on a relay often says nothing.
#[must_use]
pub fn is_an_entrance(domain: Domain, state: &EntityState) -> bool {
    match domain {
        Domain::Lock => true,
        Domain::Cover => {
            let class = state.text("device_class");
            class.is_none_or(|class| !NO_ENTRANCES.contains(&class))
        }
        _ => false,
    }
}

/// Whether a page asks before a device of `domain` does `kind`: it would let
/// people in, or move a heavy door above them.
///
/// To close, to lock and to stop is always one press. A scene does several
/// things at once, and asks if one of them is that ([`OPENS`]).
#[must_use]
pub fn asks_first(domain: Domain, state: &EntityState, kind: ActionKind) -> bool {
    match kind {
        ActionKind::Open | ActionKind::Unlock => is_an_entrance(domain, state),
        ActionKind::Run => !state.list(OPENS).is_empty(),
        _ => false,
    }
}

/// A text of a device that has said nothing since the home was started.
pub const UNHEARD: &str = "unheard";

/// The list of a scene with the names of what it opens that people come in by.
pub const OPENS: &str = "opens";

/// Whether a light, a switch, a fan, a player or a thermostat is on.
pub(crate) fn is_on(domain: Domain, state: &EntityState) -> bool {
    match domain {
        // One that is paused is on (Home Assistant, state_active.ts).
        Domain::MediaPlayer => state.has_state() && !["off", "standby"].contains(&&*state.token()),
        Domain::Climate => state.has_state() && state.token() != "off",
        _ => state.is_truthy(),
    }
}

/// What a reachable device of `domain` says about itself, and whether it is
/// active. Split out of [`tile`] to keep each piece readable.
fn render_domain(domain: Domain, state: &EntityState, lang: Lang) -> (String, bool) {
    match domain {
        Domain::Light | Domain::Switch | Domain::Fan | Domain::MediaPlayer => {
            let on = is_on(domain, state);
            let status = match (domain, &*state.token()) {
                _ if !state.has_state() => words::UNKNOWN.text(lang),
                (Domain::MediaPlayer, "playing") => words::PLAYING.text(lang),
                (Domain::MediaPlayer, "paused") => words::PAUSED.text(lang),
                _ if on => Phrase::On.text(lang),
                _ => Phrase::Off.text(lang),
            };
            (status.to_string(), on)
        }
        Domain::Lock => {
            let (status, _) = lock(&state.token(), lang);
            // A lock counts as "active" (drawing attention) when it is *open*.
            let open = state.has_state() && state.token() != "locked";
            (status.to_string(), open)
        }
        Domain::Cover => {
            let (status, open, _) = cover(state, lang);
            (status.to_string(), open)
        }
        Domain::Climate => {
            // Show the current room temperature, not the mode token.
            let warm = state.number("current_temperature");
            let warm = warm.map(format_temperature);
            let status = warm.unwrap_or_else(|| does(state, lang).to_owned());
            (status, is_on(domain, state))
        }
        Domain::Sensor => {
            if let Some(moment) = state.moment {
                return (moment.alone(lang), false);
            }
            // A sensor shows its value + unit, e.g. "62 %", "415 W".
            let status = match state.number("value") {
                None if !state.has_state() => words::UNKNOWN.text(lang).to_owned(),
                Some(v) => {
                    let unit = state.text("unit");
                    let number = trim_float(v, unit, lang);
                    match unit {
                        Some(unit) => format!("{number} {unit}"),
                        None => number,
                    }
                }
                None if !state.state.is_empty() => state.state.clone(),
                None => Phrase::Unavailable.text(lang).to_string(),
            };
            (status, false)
        }
        Domain::BinarySensor => {
            let detected = state.is_truthy();
            let [on, off] = on_and_off(state.text("device_class"), lang);
            let status = if detected { on } else { off };
            (status.to_string(), detected)
        }
        Domain::Camera => {
            // Cameras render a live thumbnail; the status line is just "On".
            (Phrase::On.text(lang).to_string(), true)
        }
        Domain::Scene => (String::new(), false),
        Domain::Alarm => (
            guard::says(state).text(lang).to_owned(),
            state.has_state() && state.token() != "disarmed",
        ),
    }
}

/// What a lock in the state `token` says, and what it can be asked for.
///
/// As in Home Assistant (frontend, src/data/lock.ts): nothing while it is on
/// its way, and otherwise whatever it is not already.
fn lock(token: &str, lang: Lang) -> (&'static str, &'static [ActionKind]) {
    use ActionKind::{Lock, Unlock};
    match token {
        "locked" => (Phrase::Locked.text(lang), &[Unlock]),
        "locking" => (words::LOCKING.text(lang), &[]),
        "unlocking" => (words::UNLOCKING.text(lang), &[]),
        "opening" => (words::OPENING.text(lang), &[]),
        "open" => (Phrase::Open.text(lang), &[Lock, Unlock]),
        "jammed" => (words::JAMMED.text(lang), &[Lock, Unlock]),
        "" | "unknown" => (words::UNKNOWN.text(lang), &[Lock, Unlock]),
        // A state without a word is never "Locked".
        _ => (Phrase::Unlocked.text(lang), &[Lock]),
    }
}

/// What a thermostat does at this moment, if it says so, and otherwise whether it
/// is on (`HVACAction`, `homeassistant/components/climate/const.py`).
pub(crate) fn does(state: &EntityState, lang: Lang) -> &'static str {
    let on = is_on(Domain::Climate, state);
    match state.text("hvac_action").filter(|_| on) {
        Some("heating" | "preheating") => words::HEATS.text(lang),
        Some("cooling") => words::COOLS.text(lang),
        Some("drying") => words::DRIES.text(lang),
        _ if on => Phrase::On.text(lang),
        _ => Phrase::Off.text(lang),
    }
}

/// What a door or a blind says, whether it counts as open, and what it can be
/// asked for.
///
/// The state says whether it moves, and the position (0 closed .. 100 open) how
/// far it is open. Only `closed` is closed, as in Home Assistant (frontend,
/// `state_active.ts`), and what moves can be sent back.
fn cover(state: &EntityState, lang: Lang) -> (&'static str, bool, &'static [ActionKind]) {
    use ActionKind::{Close, Open};
    let is_up = state.number("position").is_some_and(|now| now > 0.0);
    match (&*state.token(), is_closed(state)) {
        ("opening", _) => (words::OPENING.text(lang), true, &[Close]),
        ("closing", _) => (words::CLOSING.text(lang), true, &[Open]),
        (_, true) => (Phrase::Closed.text(lang), false, &[Open]),
        _ if is_up || state.has_state() => (Phrase::Open.text(lang), true, &[Close]),
        _ => (words::UNKNOWN.text(lang), false, &[Open, Close]),
    }
}

/// Whether a cover is closed. A blind is when it is at the bottom, and so is one that
/// has not said what it is. A door, a garage or a gate is when it says so and is not
/// somewhere else: one that says it is open, or that it does not know, may still have
/// the position of before.
pub(crate) fn is_closed(state: &EntityState) -> bool {
    let says_so = state.token() == "closed";
    let is_down = state.number("position").map(|now| now <= 0.0);
    let is_a_door = state.text("device_class").is_some() && is_an_entrance(Domain::Cover, state);
    if is_a_door {
        says_so && is_down != Some(false)
    } else {
        is_down.unwrap_or(says_so)
    }
}

/// What a sensor calls `on` and `off`, in this order.
///
/// That depends on its class: a window is open, a battery that is `on` is
/// nearly empty, and safety that is `on` is danger. The classes and what they
/// mean are those of Home Assistant
/// (`homeassistant/components/binary_sensor/strings.json`); the words are
/// ours, and fewer.
fn on_and_off(class: Option<&str>, lang: Lang) -> [&'static str; 2] {
    let phrases = |pair: [Phrase; 2]| pair.map(|phrase| phrase.text(lang));
    let words = |pair: [Words; 2]| pair.map(|words| words.text(lang));
    match class.unwrap_or_default() {
        "door" | "garage_door" | "opening" | "window" => phrases([Phrase::Open, Phrase::Closed]),
        "lock" => phrases([Phrase::Unlocked, Phrase::Locked]),
        "carbon_monoxide" | "cold" | "gas" | "glass_break" | "heat" | "light" | "moisture"
        | "motion" | "moving" | "occupancy" | "problem" | "smoke" | "sound" | "tamper"
        | "vibration" => words([words::DETECTED, words::NOTHING_DETECTED]),
        "battery" => words([words::NEARLY_EMPTY, words::GOOD]),
        "safety" => words([words::NOT_SAFE, words::SAFE]),
        "presence" => words([words::AT_HOME, words::AWAY]),
        _ => phrases([Phrase::On, Phrase::Off]),
    }
}

/// Format a temperature for a tile: rounded to the nearest degree with the
/// degree sign, e.g. `21.4 -> "21°"`. No unit jargon, no decimal noise.
fn format_temperature(celsius: f64) -> String {
    if !celsius.is_finite() {
        return String::new();
    }
    format!("{}°", rounded(celsius, 0))
}

/// Render a measured value with as many decimals as say something ("62" not
/// "62.0"): "4.2" in English, "4,2" in German and Turkish.
fn trim_float(v: f64, unit: Option<&str>, lang: Lang) -> String {
    if !v.is_finite() {
        return String::new();
    }
    let number = rounded(v, decimals(v, unit));
    match lang {
        Lang::En => number,
        Lang::De | Lang::Tr => number.replace('.', ","),
    }
}

/// How many decimals a measured value has at most.
///
/// One, but an amount below one has two digits that say something, down to a
/// thousandth: a plug that has used 0.045 kWh has not used nothing. A
/// temperature close to zero is no small amount.
fn decimals(v: f64, unit: Option<&str>) -> usize {
    let is_a_temperature = unit.is_some_and(|unit| ["°C", "°F", "K"].contains(&unit));
    match v.abs() {
        amount if is_a_temperature || amount >= 1.0 => 1,
        amount if amount >= 0.1 => 2,
        _ => 3,
    }
}

/// `v` with at most `decimals` decimals.
///
/// It is rounded first and shortened then: 61.97 is 62 and not 62.0, and what
/// is just below zero is 0 and not -0.
pub(crate) fn rounded(v: f64, decimals: usize) -> String {
    let number = format!("{v:.decimals$}");
    let short = if number.contains('.') {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        &number
    };
    if short == "-0" { "0" } else { short }.to_owned()
}

/// The logical icon name for a domain, as an owned string (frontend-agnostic).
#[must_use]
pub fn icon_for(domain: Domain) -> String {
    icon_name(domain).to_string()
}

/// The logical icon name for a domain. Frontend maps this to a glyph.
#[must_use]
pub const fn icon_name(domain: Domain) -> &'static str {
    match domain {
        Domain::Light => "lightbulb",
        Domain::Switch => "power-plug",
        Domain::Fan => "fan",
        Domain::Lock => "lock",
        Domain::Cover => "blinds",
        Domain::Climate => "thermostat",
        Domain::Camera => "camera",
        Domain::Sensor => "gauge",
        Domain::BinarySensor => "motion-sensor",
        Domain::Scene => "palette",
        Domain::MediaPlayer => "speaker",
        Domain::Alarm => "shield",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::label::BANNED_JARGON;
    use crate::moment::Moment;

    fn ent(domain: Domain) -> Entity {
        Entity::new("e", "Device", domain, Some("living"))
    }

    #[test]
    fn light_on_off_maps_to_human_status_and_toggle_action() {
        let e = Entity::new("l", "Ceiling light", Domain::Light, Some("living"));
        let on = tile(&e, &EntityState::on_off("on"), Lang::En);
        assert_eq!(on.name, "Ceiling light");
        assert_eq!(on.status, "On");
        assert!(on.active);
        assert_eq!(
            on.actions,
            vec![Action {
                kind: ActionKind::TurnOff
            }]
        );

        let off = tile(&e, &EntityState::on_off("off"), Lang::En);
        assert_eq!(off.status, "Off");
        assert!(!off.active);
        assert_eq!(
            off.actions,
            vec![Action {
                kind: ActionKind::TurnOn
            }]
        );
    }

    #[test]
    fn lock_state_text_localised() {
        let e = ent(Domain::Lock);
        assert_eq!(
            tile(&e, &EntityState::on_off("locked"), Lang::En).status,
            "Locked"
        );
        assert_eq!(
            tile(&e, &EntityState::on_off("locked"), Lang::De).status,
            "Verriegelt"
        );
        assert_eq!(
            tile(&e, &EntityState::on_off("locked"), Lang::Tr).status,
            "Kilitli"
        );
        let unlocked = tile(&e, &EntityState::on_off("unlocked"), Lang::En);
        assert_eq!(unlocked.status, "Unlocked");
        assert_eq!(unlocked.actions[0].kind, ActionKind::Lock);
    }

    #[test]
    fn climate_shows_rounded_temperature_not_mode() {
        let e = ent(Domain::Climate);
        let s = EntityState::on_off("heat").with_number("current_temperature", 21.4);
        let t = tile(&e, &s, Lang::En);
        assert_eq!(t.status, "21°");
        assert!(t.active, "heating mode marks the tile active");
        // The raw mode token never leaks into the status line.
        assert!(!t.status.contains("heat"));
    }

    #[test]
    fn cover_uses_position_attribute() {
        let e = ent(Domain::Cover);
        let open = tile(
            &e,
            &EntityState::on_off("open").with_number("position", 80.0),
            Lang::En,
        );
        assert_eq!(open.status, "Open");
        assert!(open.active);
        assert_eq!(open.actions[0].kind, ActionKind::Close);

        let closed = tile(
            &e,
            &EntityState::on_off("open").with_number("position", 0.0),
            Lang::En,
        );
        assert_eq!(closed.status, "Closed");
        assert_eq!(closed.actions[0].kind, ActionKind::Open);
    }

    #[test]
    fn cover_falls_back_to_state_when_no_position() {
        let e = ent(Domain::Cover);
        assert_eq!(
            tile(&e, &EntityState::on_off("open"), Lang::En).status,
            "Open"
        );
        assert_eq!(
            tile(&e, &EntityState::on_off("closed"), Lang::En).status,
            "Closed"
        );
    }

    /// What a device in a state says, whether it looks active, and what it
    /// offers.
    fn says(domain: Domain, state: &EntityState) -> (String, bool, Vec<ActionKind>) {
        let tile = tile(&ent(domain), state, Lang::En);
        let actions = tile.actions.iter().map(|action| action.kind).collect();
        (tile.status, tile.active, actions)
    }

    /// Home Assistant, frontend: everything but `closed` is active
    /// (`src/common/entity/state_active.ts`), and what moves can be sent back
    /// (`src/data/cover.ts`: `canOpen`, `canClose`).
    #[test]
    fn a_cover_that_moves_is_not_closed() {
        for position in [None, Some(0.0), Some(40.0), Some(100.0)] {
            for (state, expected, back) in [
                ("opening", "Opening", ActionKind::Close),
                ("closing", "Closing", ActionKind::Open),
            ] {
                let mut cover = EntityState::on_off(state);
                if let Some(position) = position {
                    cover = cover.with_number("position", position);
                }
                let expected = (expected.to_owned(), true, vec![back]);
                assert_eq!(says(Domain::Cover, &cover), expected, "{cover:?}");
            }
        }
        // It stopped somewhere on its way.
        let stopped = says(Domain::Cover, &EntityState::on_off("stopped"));
        assert_eq!(stopped, ("Open".to_owned(), true, vec![ActionKind::Close]));
    }

    /// Home Assistant, frontend, src/data/lock.ts: nothing while it waits, and
    /// otherwise what it is not already (`canLock`, `canUnlock`).
    #[test]
    fn a_lock_says_what_it_is_doing_and_that_it_is_jammed() {
        use ActionKind::{Lock, Unlock};
        for (state, expected, offers) in [
            ("locked", "Locked", vec![Unlock]),
            ("unlocked", "Unlocked", vec![Lock]),
            ("locking", "Locking", vec![]),
            ("unlocking", "Unlocking", vec![]),
            ("opening", "Opening", vec![]),
            ("open", "Open", vec![Lock, Unlock]),
            ("jammed", "Jammed", vec![Lock, Unlock]),
            ("Jammed", "Jammed", vec![Lock, Unlock]),
        ] {
            let expected = (expected.to_owned(), state != "locked", offers);
            let lock = EntityState::on_off(state);
            assert_eq!(says(Domain::Lock, &lock), expected, "{state}");
        }
    }

    /// `MediaPlayerEntityFeature` of Home Assistant: `TURN_ON` and `TURN_OFF`.
    const ON_AND_OFF: f64 = 128.0 + 256.0;

    /// Home Assistant, frontend, `state_active.ts`: a player that is paused is
    /// on.
    #[test]
    fn a_player_is_off_when_it_says_so() {
        for (state, word, on) in [
            ("playing", "Playing", true),
            ("paused", "Paused", true),
            ("idle", "On", true),
            ("buffering", "On", true),
            ("on", "On", true),
            ("off", "Off", false),
            ("standby", "Off", false),
        ] {
            let player = EntityState::on_off(state).with_number("supported_features", ON_AND_OFF);
            let (status, active, offers) = says(Domain::MediaPlayer, &player);
            let action = if on {
                ActionKind::TurnOff
            } else {
                ActionKind::TurnOn
            };
            assert_eq!(
                (&*status, active, offers),
                (word, on, vec![action]),
                "{state}"
            );
        }
    }

    /// Many a loudspeaker is always on. A button that does nothing would be there
    /// for nobody.
    #[test]
    fn a_player_has_a_button_for_what_it_has_said_it_can_do() {
        use ActionKind::{Pause, TurnOff, TurnOn};
        for (features, when_on, when_off) in [
            (None, None, None),
            (Some(0.0), None, None),
            // It can play and be made louder.
            (Some(16384.0 + 4.0), None, None),
            (Some(128.0), None, Some(TurnOn)),
            (Some(256.0), Some(TurnOff), None),
            (Some(ON_AND_OFF), Some(TurnOff), Some(TurnOn)),
        ] {
            for (state, expected) in [("playing", when_on), ("off", when_off)] {
                let mut player = EntityState::on_off(state);
                if let Some(features) = features {
                    player = player.with_number("supported_features", features);
                }
                let (_, _, offers) = says(Domain::MediaPlayer, &player);
                let expected: Vec<ActionKind> = expected.into_iter().collect();
                assert_eq!(offers, expected, "{features:?} {state}");
                // What is next goes by the state alone.
                let next = match state {
                    "off" => &[TurnOn][..],
                    _ => &[TurnOff, Pause],
                };
                assert_eq!(next_actions(Domain::MediaPlayer, &player), next);
            }
        }
    }

    /// `CoverEntityFeature` of Home Assistant: `OPEN` is 1, `CLOSE` 2 and
    /// `SET_POSITION` 4. A cover that does not say can do both.
    #[test]
    fn a_cover_has_a_button_for_what_it_has_said_it_can_do() {
        use ActionKind::{Close, Open};
        for (features, when_open, when_closed) in [
            (None, Some(Close), Some(Open)),
            (Some(3.0), Some(Close), Some(Open)),
            // The gate that has one button for "open".
            (Some(1.0), None, Some(Open)),
            (Some(2.0), Some(Close), None),
            // Its page has a slider for it.
            (Some(4.0), None, None),
            (Some(0.0), None, None),
        ] {
            for (state, expected) in [("open", when_open), ("closed", when_closed)] {
                let mut cover = EntityState::on_off(state);
                if let Some(features) = features {
                    cover = cover.with_number("supported_features", features);
                }
                let (status, _, offers) = says(Domain::Cover, &cover);
                let expected: Vec<ActionKind> = expected.into_iter().collect();
                assert_eq!(offers, expected, "{features:?} {state}");
                assert_eq!(status.to_lowercase(), state);
            }
        }
    }

    /// Every class of Home Assistant
    /// (`homeassistant/components/binary_sensor/const.py`), and what `on` and
    /// `off` mean there (`strings.json` next to it).
    #[test]
    fn a_sensor_that_is_on_or_off_says_what_that_means() {
        for (classes, on, off) in [
            ("door garage_door opening window", "Open", "Closed"),
            ("lock", "Unlocked", "Locked"),
            (
                "carbon_monoxide cold gas glass_break heat light moisture motion moving \
                 occupancy problem smoke sound tamper vibration",
                "Detected",
                "Nothing detected",
            ),
            ("battery", "Nearly empty", "Good"),
            ("safety", "Not safe", "Safe"),
            ("presence", "At home", "Away"),
            (
                "battery_charging connectivity plug power running update something_new",
                "On",
                "Off",
            ),
        ] {
            for class in classes.split_whitespace() {
                for (state, expected) in [("on", on), ("off", off)] {
                    let sensor = EntityState::on_off(state).with_string("device_class", class);
                    let expected = (expected.to_owned(), state == "on", vec![]);
                    assert_eq!(says(Domain::BinarySensor, &sensor), expected, "{class}");
                }
            }
        }
        // Without a class nobody knows what it is.
        for (state, expected) in [("on", "On"), ("off", "Off")] {
            let expected = (expected.to_owned(), state == "on", vec![]);
            let sensor = EntityState::on_off(state);
            assert_eq!(says(Domain::BinarySensor, &sensor), expected);
        }
    }

    #[test]
    fn a_state_has_its_word_in_every_language() {
        let smoke = EntityState::on_off("on").with_string("device_class", "smoke");
        for (domain, state, expected) in [
            (
                Domain::Cover,
                EntityState::on_off("opening"),
                ["Opening", "Öffnet sich", "Açılıyor"],
            ),
            (
                Domain::Cover,
                EntityState::on_off("closing"),
                ["Closing", "Schließt sich", "Kapanıyor"],
            ),
            (
                Domain::Lock,
                EntityState::on_off("jammed"),
                ["Jammed", "Klemmt", "Sıkıştı"],
            ),
            (
                Domain::BinarySensor,
                smoke,
                ["Detected", "Erkannt", "Algılandı"],
            ),
        ] {
            let shown = Lang::ALL.map(|lang| tile(&ent(domain), &state, lang).status);
            assert_eq!(shown, expected);
        }
    }

    #[test]
    fn sensor_shows_value_with_unit() {
        let e = ent(Domain::Sensor);
        let humidity = EntityState::on_off("")
            .with_number("value", 62.0)
            .with_string("unit", "%");
        assert_eq!(tile(&e, &humidity, Lang::En).status, "62 %");
        let power = EntityState::on_off("")
            .with_number("value", 4.2)
            .with_string("unit", "W");
        assert_eq!(tile(&e, &power, Lang::En).status, "4.2 W");
    }

    #[test]
    fn unavailable_device_renders_friendly_status_no_actions() {
        let e = ent(Domain::Light);
        let t = tile(&e, &EntityState::unavailable(), Lang::En);
        assert_eq!(t.status, "Not responding");
        assert_eq!(t.actions, [] as [Action; 0]);
        assert_eq!(
            tile(&e, &EntityState::unavailable(), Lang::De).status,
            "Keine Antwort"
        );
        assert_eq!(
            tile(&e, &EntityState::unavailable(), Lang::Tr).status,
            "Yanıt vermiyor"
        );
    }

    #[test]
    fn a_device_that_has_not_reported_is_not_shown_in_a_state() {
        let says_something = [
            Domain::Climate,
            Domain::Sensor,
            Domain::BinarySensor,
            Domain::Camera,
        ];
        let cases = Domain::ALL.into_iter().flat_map(|domain| {
            // What can be told something has its buttons all the same.
            let is_silent = says_something.contains(&domain);
            let states = is_silent.then_some(["", "unknown"]);
            let states = states.into_iter().flatten();
            let states = states.chain(["unavailable", "Unavailable"]);
            states.map(move |state| (domain, EntityState::on_off(state)))
        });
        for (domain, state) in cases {
            let t = tile(&ent(domain), &state, Lang::En);
            assert_eq!(t.status, "Not responding", "{domain:?}, {state:?}");
            assert!(!t.active, "{domain:?}, {state:?}");
            assert_eq!(t.actions, [] as [Action; 0], "{domain:?}, {state:?}");
        }
    }

    /// A lamp or a gate on KNX that has no address for its state says nothing
    /// before somebody has used it. Home Assistant has the buttons for both ways
    /// then (frontend, `ha-entity-toggle.ts`, `cover.ts`, `lock.ts`), and for a
    /// player the one that turns it on (`media-player.ts`).
    #[test]
    fn what_can_be_told_something_has_its_buttons_before_it_says_how_it_is() {
        use ActionKind::{Close, Lock, Open, TurnOff, TurnOn, Unlock};
        for (domain, features, kinds) in [
            (Domain::Light, None, &[TurnOn, TurnOff][..]),
            (Domain::Switch, None, &[TurnOn, TurnOff]),
            (Domain::Lock, None, &[Lock, Unlock]),
            (Domain::Cover, None, &[Open, Close]),
            // This gate only opens.
            (Domain::Cover, Some(1.0), &[Open]),
            (Domain::Fan, Some(48.0), &[TurnOn, TurnOff]),
            (Domain::Fan, None, &[]),
            (Domain::MediaPlayer, Some(384.0), &[TurnOn]),
            (Domain::MediaPlayer, None, &[]),
        ] {
            for (state, lang, says) in [
                ("", Lang::En, "Unknown"),
                ("unknown", Lang::De, "Unbekannt"),
                ("Unknown", Lang::Tr, "Bilinmiyor"),
            ] {
                let mut state = EntityState::on_off(state);
                if let Some(features) = features {
                    state = state.with_number("supported_features", features);
                }
                let t = tile(&ent(domain), &state, lang);
                assert_eq!(t.status, says, "{domain:?}");
                assert!(!t.active, "{domain:?}");
                let offered: Vec<ActionKind> = t.actions.iter().map(|one| one.kind).collect();
                assert_eq!(offered, kinds, "{domain:?}, {features:?}");
            }
        }
    }

    #[test]
    fn a_scene_that_never_ran_can_be_run() {
        // The state of a scene is when it ran last, and nobody knows that of
        // a new one.
        for state in ["", "unknown"] {
            let t = tile(&ent(Domain::Scene), &EntityState::on_off(state), Lang::En);
            assert_eq!(t.actions.len(), 1, "{state:?}");
            assert_eq!(t.status, "", "{state:?}");
        }
        let gone = tile(
            &ent(Domain::Scene),
            &EntityState::on_off("unavailable"),
            Lang::En,
        );
        assert_eq!(gone.status, "Not responding");
        assert_eq!(gone.actions, [] as [Action; 0]);
    }

    #[test]
    fn a_number_is_written_the_way_its_language_writes_it() {
        let e = ent(Domain::Sensor);
        let power = EntityState::on_off("")
            .with_number("value", 4.25)
            .with_string("unit", "kW");
        assert_eq!(tile(&e, &power, Lang::En).status, "4.2 kW");
        assert_eq!(tile(&e, &power, Lang::De).status, "4,2 kW");
        assert_eq!(tile(&e, &power, Lang::Tr).status, "4,2 kW");
        let whole = EntityState::on_off("").with_number("value", 62.0);
        for lang in Lang::ALL {
            assert_eq!(tile(&e, &whole, lang).status, "62");
        }
    }

    /// The home writes a moment for programs. A person reads when that was, or
    /// will be.
    #[test]
    fn a_sensor_says_a_moment_in_words() {
        let at = |days_ago, year, month, day| Moment {
            days_ago,
            year,
            month,
            day,
            hour: 2,
            minute: 10,
        };
        let sensor = |state: &str| {
            let sensor = EntityState::on_off(state);
            sensor.with_string("device_class", "timestamp")
        };
        let written = sensor("2026-12-24T02:10:00+00:00");
        for (moment, expected) in [
            (at(0, 2026, 12, 24), ["2:10", "2:10", "2:10"]),
            (
                at(1, 2026, 12, 23),
                ["Yesterday, 2:10", "Gestern, 2:10", "Dün, 2:10"],
            ),
            (
                at(-1, 2026, 12, 25),
                ["Tomorrow, 2:10", "Morgen, 2:10", "Yarın, 2:10"],
            ),
            (
                at(3, 2026, 12, 21),
                ["21 December, 2:10", "21. Dezember, 2:10", "21 Aralık, 2:10"],
            ),
            (
                at(-20, 2027, 1, 13),
                ["13 January, 2:10", "13. Januar, 2:10", "13 Ocak, 2:10"],
            ),
            (
                at(-365, 2027, 12, 24),
                [
                    "24 December 2027, 2:10",
                    "24. Dezember 2027, 2:10",
                    "24 Aralık 2027, 2:10",
                ],
            ),
        ] {
            let state = written.clone().with_moment(moment);
            let shown = Lang::ALL.map(|lang| tile(&ent(Domain::Sensor), &state, lang).status);
            assert_eq!(shown, expected);
        }
        // It has not happened yet, and nothing is wrong with the sensor.
        let never = ["unknown", ""].map(sensor);
        for state in never {
            let shown = Lang::ALL.map(|lang| tile(&ent(Domain::Sensor), &state, lang).status);
            assert_eq!(shown, ["Unknown", "Unbekannt", "Bilinmiyor"]);
        }
        let gone = tile(&ent(Domain::Sensor), &sensor("unavailable"), Lang::En);
        assert_eq!(gone.status, "Not responding");
        // Nobody could read it.
        let other = tile(&ent(Domain::Sensor), &sensor("soon"), Lang::En);
        assert_eq!(other.status, "soon");
    }

    /// What matters is the number that is shown, not the one that was
    /// measured.
    #[test]
    fn a_number_that_rounds_to_a_whole_one_is_written_as_one() {
        let e = ent(Domain::Sensor);
        let cases = [
            (61.97, "62", "62"),
            (62.04, "62", "62"),
            (61.94, "61.9", "61,9"),
            (99.95, "100", "100"),
            (0.04, "0", "0"),
            (-0.06, "-0.1", "-0,1"),
            (-3.97, "-4", "-4"),
            (-3.94, "-3.9", "-3,9"),
            // Neither of these is less than zero once it is rounded.
            (-0.04, "0", "0"),
            (-0.0, "0", "0"),
        ];
        for (measured, english, others) in cases {
            let state = EntityState::on_off("")
                .with_number("value", measured)
                .with_string("unit", "°C");
            let shown = Lang::ALL.map(|lang| tile(&e, &state, lang).status);
            let expected = [english, others, others].map(|number| format!("{number} °C"));
            assert_eq!(shown, expected, "{measured}");
        }
    }

    /// "1.1 Wh should be rendered as 0.0011 kWh, not 0.0 kWh" is what Home
    /// Assistant says about it (`homeassistant/components/sensor/entity.py`). Here
    /// two digits that say something are enough, and nothing is finer than a
    /// thousandth.
    #[test]
    fn a_small_amount_is_not_nothing() {
        let e = ent(Domain::Sensor);
        let cases = [
            (0.045, "0.045", "0,045"),
            (0.0456, "0.046", "0,046"),
            (0.25, "0.25", "0,25"),
            (0.4, "0.4", "0,4"),
            (0.0999, "0.1", "0,1"),
            (0.999, "1", "1"),
            (-0.045, "-0.045", "-0,045"),
            (0.0004, "0", "0"),
            (-0.0004, "0", "0"),
            // From one on, one digit behind the point.
            (1.045, "1", "1"),
            (1.25, "1.2", "1,2"),
        ];
        for (used, english, others) in cases {
            let state = EntityState::on_off("")
                .with_number("value", used)
                .with_string("unit", "kWh");
            let shown = Lang::ALL.map(|lang| tile(&e, &state, lang).status);
            let expected = [english, others, others].map(|number| format!("{number} kWh"));
            assert_eq!(shown, expected, "{used}");
        }
    }

    /// Zero degrees are not nothing, so a temperature close to it is no small
    /// amount. One digit is what Home Assistant gives it (`UNITS_PRECISION` in
    /// `homeassistant/components/sensor/const.py`).
    #[test]
    fn a_temperature_has_one_digit_behind_the_point() {
        let e = ent(Domain::Sensor);
        for (measured, unit, expected) in [
            (0.45, "°C", "0.5 °C"),
            (0.04, "°C", "0 °C"),
            (-0.04, "°C", "0 °C"),
            (-0.46, "°F", "-0.5 °F"),
            (0.04, "K", "0 K"),
        ] {
            let state = EntityState::on_off("")
                .with_number("value", measured)
                .with_string("unit", unit);
            assert_eq!(tile(&e, &state, Lang::En).status, expected);
        }
    }

    #[test]
    fn a_room_that_is_just_below_zero_has_zero_degrees() {
        let e = ent(Domain::Climate);
        for (measured, expected) in [(-0.4, "0°"), (-0.0, "0°"), (0.4, "0°"), (-0.6, "-1°")] {
            let state = EntityState::on_off("heat").with_number("current_temperature", measured);
            for lang in Lang::ALL {
                assert_eq!(tile(&e, &state, lang).status, expected, "{measured}");
            }
        }
    }

    #[test]
    fn scene_offers_only_a_run_action() {
        let e = ent(Domain::Scene);
        let t = tile(&e, &EntityState::on_off("idle"), Lang::Tr);
        assert_eq!(
            t.actions,
            vec![Action {
                kind: ActionKind::Run
            }]
        );
        assert_eq!(t.actions[0].kind.caption(Lang::Tr), "Başlat");
    }

    #[test]
    fn action_captions_localised() {
        assert_eq!(ActionKind::TurnOn.caption(Lang::De), "Einschalten");
        assert_eq!(ActionKind::Lock.caption(Lang::Tr), "Kilitle");
        assert_eq!(ActionKind::Open.caption(Lang::En), "Open");
    }

    #[test]
    fn each_domain_has_a_non_empty_icon() {
        for d in Domain::ALL {
            assert!(!icon_for(d).is_empty(), "{d:?} has no icon");
        }
    }

    #[test]
    fn no_tile_status_or_icon_leaks_jargon() {
        // Exercise every domain across every state/language; assert the
        // resident-facing strings are jargon-free (Charter §6.3).
        let states = [
            EntityState::on_off("on"),
            EntityState::on_off("off"),
            EntityState::on_off("locked"),
            EntityState::on_off("open"),
            EntityState::unavailable(),
            EntityState::on_off("heat").with_number("current_temperature", 19.0),
            EntityState::on_off("")
                .with_number("value", 7.0)
                .with_string("unit", "W"),
        ];
        for d in Domain::ALL {
            let e = ent(d);
            for lang in Lang::ALL {
                for s in &states {
                    let t = tile(&e, s, lang);
                    let bag = format!("{} {} {}", t.name, t.status, t.icon);
                    for banned in BANNED_JARGON {
                        assert!(
                            !bag.contains(banned),
                            "{d:?}/{lang:?} leaks {banned:?}: {bag}"
                        );
                    }
                }
            }
        }
    }
}
