// SPDX-License-Identifier: Apache-2.0
//! What a person can set on the page of a device.
//!
//! A light, a fan, a cover, a lock, a thermostat and a player say what they can do
//! or want to know, in the attributes Home Assistant has for that. The page offers
//! this and nothing else, by the rules of its frontend (`src/data/light.ts`,
//! `src/data/fan.ts`, `src/data/cover.ts`, `src/data/lock.ts`,
//! `src/data/climate.ts`, `src/data/media-player.ts` and
//! `src/dialogs/more-info/controls`; `parity.manifest.toml` says of which
//! release). A form is read by the same rules, so nobody can ask a device for
//! what its page does not offer.
//!
//! The numbers are those of a slider: percent, and for a white how far it is
//! from the warmest to the coldest one the light has.

use crate::area::Domain;
use crate::guard;
use crate::label::{Lang, Phrase};
use crate::palette::Colour;
use crate::player::{self, Volume};
use crate::viewmodel::{self, ActionKind, EntityState};
use crate::warmth::{Warm, Warmth};
use crate::words::{self, Words};

/// Something that can be set, and how it is now.
///
/// `None` is what the device does not say: a light that shows a colour has no
/// white, and one may be on without saying how bright.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    /// How bright a light is, from 1 to 100, or 0 when it is off.
    Brightness(Option<u8>),
    /// Which white it shows: 0 is the warmest one it has, 100 the coldest.
    White(Option<u8>),
    /// Which colour it shows.
    Colour(Option<Colour>),
    /// Which of its effects it plays, and what it calls them.
    Effect {
        now: Option<String>,
        all: Vec<String>,
    },
    /// The buttons that move something.
    Move(Part, Moves),
    /// How far something is open, from 0 to 100.
    Position(Part, Option<u8>),
    /// Something that people come in by and that can stop on its way: a second
    /// answer to the question before it opens.
    ALittle,
    /// How warm it is, and is to be.
    Warmth(Warmth),
    /// One of a list, as the device calls them.
    Choice {
        of: Choice,
        now: Option<String>,
        all: Vec<String>,
    },
    /// The code of a lock.
    Code {
        /// Whether it has digits alone.
        is_of_digits: bool,
        /// What the lock can be asked for with it.
        actions: Vec<ActionKind>,
    },
    /// An alarm: what it can be asked for, and whether each of it needs the code.
    Alarm {
        /// Whether the code has digits alone, `None` if nothing needs one.
        is_of_digits: Option<bool>,
        actions: Vec<(ActionKind, bool)>,
        /// What is still open.
        open: Vec<String>,
    },
    /// How fast a fan is, from 1 to 100, or 0 when it is off.
    Speed(Option<u8>),
    /// The same for one with a few speeds: which one it has now, and which there
    /// are, in percent.
    Speeds { now: Option<u8>, all: Vec<u8> },
    /// The buttons of something that plays.
    Player(Vec<ActionKind>),
    /// How loud it is.
    Volume(Volume),
}

/// What there is a list for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// What a thermostat does: heat, cool, nothing.
    Mode,
    /// Something that a device has settings of its own for: away, sleep.
    Programme,
    /// How fast the fan of a thermostat runs.
    FanSpeed,
    /// Where the sound of a player comes from.
    Source,
}

/// What of a cover moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// All of it.
    Cover,
    /// The slats of a blind, which only turn.
    Slats,
}

/// The buttons there are, `None` for one the cover does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moves {
    /// Whether it can be opened further.
    pub open: Option<bool>,
    /// Whether it can be stopped, always when there is such a button: what the
    /// cover says about itself may be late.
    pub stop: Option<bool>,
    /// Whether it can be closed further.
    pub close: Option<bool>,
}

/// What a person wants of a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    /// A light, so bright in percent.
    Brightness(u8),
    /// A light with the white of so many kelvin.
    Kelvin(u32),
    /// A light with the white lamp it has besides the coloured ones.
    WhiteLamp,
    /// A light in this colour.
    Colour(Colour),
    /// A light that plays this effect.
    Effect(String),
    Open(Part),
    Stop(Part),
    Close(Part),
    /// A cover, so far open in percent.
    Position(Part, u8),
    /// Something that people come in by, open as far as [`A_LITTLE`].
    ALittle,
    /// A thermostat that makes it so warm.
    Warmth(Warm),
    /// This one of a list.
    Choice(Choice, String),
    /// A fan, so fast in percent.
    Speed(u8),
    /// A player that plays, waits, stops, or goes to another track.
    Player(ActionKind),
    /// A player, so loud in percent.
    Volume(u8),
    /// Louder by a step of its own.
    Louder,
    Quieter,
    /// Silent, or not any more.
    Mute(bool),
    /// A lock that wants a code, locked or unlocked. The code is in a field of
    /// its own ([`crate::serving::field::CODE`]) and not in here, so that
    /// nobody prints it with this.
    WithCode(ActionKind),
    /// An alarm, turned on or off, and whether it needs its code for that. The code
    /// is where that of a lock is.
    Alarm(ActionKind, bool),
}

/// How far a garage is open that is open a little, in percent: a cat comes in, and
/// some fresh air.
pub const A_LITTLE: u8 = 10;

/// The words for all this in a form, in [`crate::serving::field::ACTION`]. The
/// first five come with a value, and there are more with the parts of a cover,
/// the lists and the temperatures.
pub(crate) const BRIGHTNESS: &str = "brightness";
pub(crate) const WHITE: &str = "white";
pub(crate) const COLOUR: &str = "colour";
pub(crate) const EFFECT: &str = "effect";
pub(crate) const OPEN_A_LITTLE: &str = "a_little";
pub(crate) const SPEED: &str = "speed";
pub(crate) const VOLUME: &str = "volume";
pub(crate) const LOUDER: &str = "louder";
pub(crate) const QUIETER: &str = "quieter";
pub(crate) const MUTE: &str = "mute";
pub(crate) const UNMUTE: &str = "unmute";

impl Choice {
    /// The word for it in a form, which comes with a value.
    pub(crate) const fn word(self) -> &'static str {
        match self {
            Self::Mode => "mode",
            Self::Programme => "programme",
            Self::FanSpeed => "fan_speed",
            Self::Source => "source",
        }
    }

    /// What the page calls `name`, one of the list, if it is a word of Home
    /// Assistant (`homeassistant/components/climate/const.py`).
    /// Everything else is a name that the device has given it.
    pub(crate) fn says(self, name: &str, lang: Lang) -> Option<&'static str> {
        let words = match (self, name) {
            (Self::Mode | Self::FanSpeed, "off") => return Some(Phrase::Off.text(lang)),
            (Self::FanSpeed, "on") => return Some(Phrase::On.text(lang)),
            (Self::Mode | Self::FanSpeed | Self::Programme, "auto") => words::AUTOMATIC,
            (Self::Mode, "heat_cool") => words::HEATING_AND_COOLING,
            (Self::Mode, "heat") => words::HEATING,
            (Self::Mode, "cool") => words::COOLING,
            (Self::Mode, "dry") => words::DRYING,
            (Self::Mode, "fan_only") => words::FAN_ONLY,
            (Self::Programme, "none") => words::NO_PROGRAMME,
            (Self::Programme, "eco") => words::SAVING_ENERGY,
            (Self::Programme, "away") => words::AWAY,
            (Self::Programme, "boost") => words::FULL_POWER,
            (Self::Programme, "comfort") => words::COMFORT,
            (Self::Programme, "home") => words::AT_HOME,
            (Self::Programme, "sleep") => words::SLEEP,
            (Self::Programme, "activity") => words::BY_MOVEMENT,
            (Self::FanSpeed, "low") => words::LOW,
            (Self::FanSpeed, "medium") => words::MEDIUM,
            (Self::FanSpeed, "high") => words::HIGH,
            _ => return None,
        };
        Some(words.text(lang))
    }
}

impl Part {
    /// The word for how far it is open, which comes with a value.
    pub(crate) const fn position(self) -> &'static str {
        match self {
            Self::Cover => "position",
            Self::Slats => "slats",
        }
    }

    /// The words for opening, stopping and closing it.
    pub(crate) const fn moves(self) -> [&'static str; 3] {
        match self {
            Self::Cover => ["open", "stop", "close"],
            Self::Slats => ["open_slats", "stop_slats", "close_slats"],
        }
    }
}

/// The colours of a page: what a lamp shows well, all around the circle.
pub(crate) const COLOURS: [(Words, Colour); 8] = [
    (words::RED, Colour::new(0xff, 0x00, 0x00)),
    (words::ORANGE, Colour::new(0xff, 0x80, 0x00)),
    (words::YELLOW, Colour::new(0xff, 0xd0, 0x00)),
    (words::GREEN, Colour::new(0x00, 0xff, 0x00)),
    (words::TURQUOISE, Colour::new(0x00, 0xff, 0xd0)),
    (words::BLUE, Colour::new(0x00, 0x00, 0xff)),
    (words::PURPLE, Colour::new(0x90, 0x00, 0xff)),
    (words::PINK, Colour::new(0xff, 0x00, 0x90)),
];

/// For a light that has no whites from warm to cold to choose from.
pub(crate) const PLAIN_WHITE: Colour = Colour::new(0xff, 0xff, 0xff);

/// The modes of a light in which it has a colour, and not only a white
/// (`modesSupportingColor`).
const COLOURED: [&str; 5] = ["hs", "xy", "rgb", "rgbw", "rgbww"];

/// `LightEntityFeature.EFFECT`.
const HAS_EFFECTS: u32 = 4;

/// The whites of a light that does not say which it has, in kelvin
/// (`homeassistant/components/light/const.py`).
const USUAL_WHITES: [f64; 2] = [2000.0, 6535.0];

/// What can be set of a device of `domain` in this `state`, in the order of
/// its page. Nothing of one that does not answer.
#[must_use]
pub fn controls(domain: Domain, state: &EntityState) -> Vec<Control> {
    if !state.answers(domain) {
        return Vec::new();
    }
    match domain {
        Domain::Light => of_a_light(state),
        Domain::Cover => of_a_cover(state),
        Domain::Lock => of_a_lock(state).into_iter().collect(),
        Domain::Alarm => vec![of_an_alarm(state)],
        Domain::Climate => of_a_thermostat(state),
        Domain::Fan => of_a_fan(state),
        Domain::MediaPlayer => of_a_player(state),
        _ => Vec::new(),
    }
}

/// The buttons for all of a cover, `None` if it has said that it can be moved in
/// other ways or in none.
pub(crate) fn moves_of_a_cover(state: &EntityState) -> Option<Moves> {
    let controls = of_a_cover(state).into_iter();
    let mut moves = controls.filter_map(|control| match control {
        Control::Move(Part::Cover, moves) => Some(moves),
        _ => None,
    });
    moves.next()
}

fn of_a_light(state: &EntityState) -> Vec<Control> {
    let modes = state.list("supported_color_modes");
    let has = |mode: &str| modes.iter().any(|known| known == mode);
    let has_colours = COLOURED.into_iter().any(has);
    let is_on = state.token() == "on";
    let shows = state.text("color_mode").filter(|_| is_on);

    let mut controls = Vec::new();
    if has_colours || ["brightness", "color_temp", "white"].into_iter().any(has) {
        let level = match &*state.token() {
            "off" => Some(0),
            "on" => {
                let level = state.number("brightness");
                level.map(|of_255| nearest(of_255 / 255.0 * 100.0).max(1))
            }
            _ => None,
        };
        controls.push(Control::Brightness(level));
    }
    if has("color_temp") {
        let kelvin = state.number("color_temp_kelvin");
        let kelvin = kelvin.filter(|kelvin| shows == Some("color_temp") && *kelvin > 0.0);
        let [warmest, coldest] = mireds(state);
        let way = kelvin.map(|kelvin| (1e6 / kelvin - warmest) / (coldest - warmest));
        controls.push(Control::White(way.map(|way| nearest(way * 100.0))));
    }
    if has_colours {
        let is_colour = shows.is_some_and(|mode| COLOURED.contains(&mode));
        controls.push(Control::Colour(state.colour().filter(|_| is_colour)));
    }
    let effects = state.list("effect_list");
    if features(state).unwrap_or(0) & HAS_EFFECTS != 0 && !effects.is_empty() {
        let now = state.text("effect").filter(|_| is_on);
        let now = now.filter(|now| effects.iter().any(|effect| effect == now));
        controls.push(Control::Effect {
            now: now.map(str::to_owned),
            all: effects.to_vec(),
        });
    }
    controls
}

/// The warmest and the coldest white of a light in mireds, a million divided
/// by the kelvin. On this scale equal steps look equal.
fn mireds(state: &EntityState) -> [f64; 2] {
    let said = ["min_color_temp_kelvin", "max_color_temp_kelvin"].map(|name| state.number(name));
    let [warmest, coldest] = match said {
        [Some(warmest), Some(coldest)] if 0.0 < warmest && warmest < coldest => [warmest, coldest],
        _ => USUAL_WHITES,
    };
    [1e6 / warmest, 1e6 / coldest]
}

fn of_a_cover(state: &EntityState) -> Vec<Control> {
    let (position, tilt) = (state.number("position"), state.number("tilt_position"));
    let features = features(state).unwrap_or_else(|| {
        // The rule of `CoverEntity.supported_features`
        // (`homeassistant/components/cover/entity.py`).
        let all = |part: Option<f64>, features| part.map_or(0, |_| features);
        1 + 2 + 8 + all(position, 4) + all(tilt, 16 + 32 + 64 + 128)
    });
    // It may be somewhere else than it says.
    let is_a_guess = state.text("assumed_state").is_some();
    let token = state.token();
    let moves = |bits: [u32; 3], opens: bool, closes: bool| {
        let has = |bit: u32| features & bit != 0;
        let [open, close, stop] = bits;
        Moves {
            open: has(open).then_some(is_a_guess || opens),
            stop: has(stop).then_some(true),
            close: has(close).then_some(is_a_guess || closes),
        }
    };
    // One that is open and does not say how far may be open a little.
    let opens = position != Some(100.0) && token != "opening";
    let closes = !viewmodel::is_closed(state) && token != "closing";
    // Slats are level in the middle of many blinds, and closed on either side.
    let level = state.number("open_tilt_position").unwrap_or(100.0);
    let shut = state.list("closed_tilt_positions").iter();
    let shut: Vec<f64> = shut.filter_map(|at| at.parse().ok()).collect();
    let is_shut = |tilt| match &*shut {
        [] => tilt == 0.0,
        shut => shut.contains(&tilt),
    };
    let slats = moves(
        [16, 32, 64],
        tilt != Some(level),
        !tilt.is_some_and(is_shut),
    );
    let part = |part, moves: Moves, has_position: bool, now: Option<f64>| {
        let has_buttons = moves.open.or(moves.stop).or(moves.close).is_some();
        let buttons = has_buttons.then_some(Control::Move(part, moves));
        let slider = has_position.then(|| Control::Position(part, now.map(nearest)));
        buttons.into_iter().chain(slider)
    };
    let whole = moves([1, 2, 8], opens, closes);
    // The slider of a door would open it without a question.
    let can_stop_anywhere = features & 4 != 0;
    let is_an_entrance = viewmodel::is_an_entrance(Domain::Cover, state);
    let is_shut = position.map_or(token == "closed", |now| now < f64::from(A_LITTLE));
    let opens_a_little = is_an_entrance && can_stop_anywhere && is_shut && whole.open == Some(true);
    let has_slider = can_stop_anywhere && !is_an_entrance;
    let cover = part(Part::Cover, whole, has_slider, position);
    // What an actuator for blinds calls slats moves a door as well, a little with
    // each press. A door has none.
    let slats = (!is_an_entrance).then(|| part(Part::Slats, slats, features & 128 != 0, tilt));
    let a_little = opens_a_little.then_some(Control::ALittle);
    let slats = slats.into_iter().flatten();
    cover.chain(slats).chain(a_little).collect()
}

/// What a thermostat does, in the order of Home Assistant (`climate.ts`,
/// `HVAC_MODES`).
const MODES: [&str; 7] = [
    "auto",
    "heat_cool",
    "heat",
    "cool",
    "dry",
    "fan_only",
    "off",
];

/// `ClimateEntityFeature.FAN_MODE` and `PRESET_MODE`.
const HAS_FAN_MODES: u32 = 8;
const HAS_PRESET_MODES: u32 = 16;

fn of_a_thermostat(state: &EntityState) -> Vec<Control> {
    let token = state.token();
    let modes = state.list("hvac_modes");
    let modes = MODES
        .into_iter()
        .filter(|mode| modes.iter().any(|one| one == mode));
    let modes: Vec<String> = modes.map(str::to_owned).collect();
    let has = |feature: u32| features(state).unwrap_or(0) & feature != 0;
    let list = |name: &str, feature: u32| {
        let all = state.list(name).to_vec();
        if has(feature) { all } else { Vec::new() }
    };
    let choices = [
        (Choice::Mode, Some(&*token), modes),
        (
            Choice::Programme,
            state.text("preset_mode"),
            list("preset_modes", HAS_PRESET_MODES),
        ),
        (
            Choice::FanSpeed,
            state.text("fan_mode"),
            list("fan_modes", HAS_FAN_MODES),
        ),
    ];
    let warmth = Warmth::of(state).map(Control::Warmth);
    let choices = choices
        .into_iter()
        .filter_map(|(of, now, all)| choice(of, now, all));
    warmth.into_iter().chain(choices).collect()
}

/// `FanEntityFeature.SET_SPEED` and `PRESET_MODE`
/// (`homeassistant/components/fan/const.py`).
const HAS_SPEEDS: u32 = 1;
const HAS_PROGRAMMES: u32 = 8;

/// So many speeds are a list, and more a slider (`src/data/fan.ts`,
/// `FAN_SPEED_COUNT_MAX_FOR_DISCRETE_SPEEDS`, which counts "off" as well).
const SPEEDS_OF_A_LIST: u8 = 10;

fn of_a_fan(state: &EntityState) -> Vec<Control> {
    let has_programmes = has(state, HAS_PROGRAMMES);
    let programmes = state.list("preset_modes").to_vec();
    let programmes = if has_programmes {
        programmes
    } else {
        Vec::new()
    };
    let now = state.text("preset_mode");
    let programme = choice(Choice::Programme, now, programmes);
    let speed = has(state, HAS_SPEEDS).then(|| speed_of_a_fan(state));
    speed.flatten().into_iter().chain(programme).collect()
}

/// How fast it is, `None` for one that is on or off and no more.
fn speed_of_a_fan(state: &EntityState) -> Option<Control> {
    let percent = match &*state.token() {
        "off" => Some(0.0),
        "on" => state.number("percentage"),
        _ => None,
    };
    // How far its speeds are from one another. Home Assistant takes one percent
    // for it when a fan does not say so.
    let step = state.number("percentage_step").filter(|step| *step > 0.0);
    let count = nearest(100.0 / step.unwrap_or(1.0));
    if count > SPEEDS_OF_A_LIST {
        return Some(Control::Speed(percent.map(nearest)));
    }
    let all = (1..=count).map(|number| nearest(whole_percent(number, count)));
    let all: Vec<u8> = all.collect();
    let now = percent.map(|percent| nearest(percent * f64::from(count) / 100.0));
    let now = now.filter(|number| *number > 0);
    let now = now.and_then(|number| all.get(usize::from(number) - 1).copied());
    (count > 1).then_some(Control::Speeds { now, all })
}

/// The speed `number` of `count` in percent, without what is behind the point
/// (`fanSpeedToPercentage`).
fn whole_percent(number: u8, count: u8) -> f64 {
    (f64::from(number) * 100.0 / f64::from(count)).floor()
}

fn of_a_player(state: &EntityState) -> Vec<Control> {
    let buttons = Some(player::buttons(state)).filter(|buttons| !buttons.is_empty());
    let volume = player::volume(state).map(Control::Volume);
    let source = choice(Choice::Source, state.text("source"), player::sources(state));
    let controls = [buttons.map(Control::Player), volume, source];
    controls.into_iter().flatten().collect()
}

/// A list of `all`, `None` if there is nothing to choose from.
fn choice(of: Choice, now: Option<&str>, all: Vec<String>) -> Option<Control> {
    let now = all.iter().find(|one| Some(&***one) == now).cloned();
    (all.len() > 1).then_some(Control::Choice { of, now, all })
}

/// Whether a lock wants a code for `kind`. One that can be asked without a code
/// has it for what lets people in.
pub(crate) fn needs_a_code(state: &EntityState, kind: ActionKind) -> bool {
    let may_be_empty = state.text("code_may_be_empty").is_some();
    state.text("code_format").is_some() && (kind == ActionKind::Unlock || !may_be_empty)
}

/// The field of a lock that wants a code, `None` while there is nothing to ask
/// it for with one.
fn of_a_lock(state: &EntityState) -> Option<Control> {
    let format = state.text("code_format")?;
    let mut actions = viewmodel::next_actions(Domain::Lock, state);
    actions.retain(|kind| needs_a_code(state, *kind));
    (!actions.is_empty()).then(|| Control::Code {
        is_of_digits: is_of_digits(format),
        actions,
    })
}

fn of_an_alarm(state: &EntityState) -> Control {
    let actions = guard::next_actions(state).into_iter();
    let actions = actions.map(|kind| (kind, guard::needs_a_code(state, kind)));
    let actions: Vec<_> = actions.collect();
    let needs_a_code = actions.iter().any(|(_, needs)| *needs);
    let format = state.text("code_format").unwrap_or_default();
    let is_of_digits = needs_a_code.then(|| format == "number" || is_of_digits(format));
    Control::Alarm {
        is_of_digits,
        actions,
        open: guard::open(state).to_vec(),
    }
}

/// Whether what fits `format`, a regular expression, has digits alone for sure.
/// Only then a phone may show its number keys, which have no letters.
fn is_of_digits(format: &str) -> bool {
    let without = |rest: String, digit: &str| rest.replace(digit, "");
    let rest = ["\\d", "[0-9]", "(?:"]
        .into_iter()
        .fold(format.to_owned(), without);
    let is_plain = |one: char| one.is_ascii_digit() || "^(){},+*?|$".contains(one);
    // Without an end it says only how a code begins.
    rest.ends_with('$') && rest.chars().all(is_plain)
}

/// Whether a device has said that it has one of the features in `feature`.
pub(crate) fn has(state: &EntityState, feature: u32) -> bool {
    features(state).is_some_and(|features| features & feature != 0)
}

/// `supported_features`, `None` if the device does not say.
pub(crate) fn features(state: &EntityState) -> Option<u32> {
    whole(state.number("supported_features")?)
}

impl Wish {
    /// What a form of the page of a device wants, `None` if the device does not
    /// offer it.
    #[must_use]
    pub fn read(domain: Domain, state: &EntityState, word: &str, value: &str) -> Option<Self> {
        Self::read_with(domain, state, word, value, "")
    }

    /// The same for a form that has the `other` one of two temperatures in it
    /// ([`crate::serving::field::OTHER`]).
    #[must_use]
    pub fn read_with(
        domain: Domain,
        state: &EntityState,
        word: &str,
        value: &str,
        other: &str,
    ) -> Option<Self> {
        let percent = |least: u8| {
            let percent: Option<u8> = value.parse().ok();
            percent.filter(|percent| (least..=100).contains(percent))
        };
        let read = |control: &Control| match control {
            Control::Brightness(_) if word == BRIGHTNESS => percent(1).map(Self::Brightness),
            Control::White(_) if word == WHITE => {
                let [warmest, coldest] = mireds(state);
                let way = f64::from(percent(0)?) / 100.0;
                let mired = (coldest - warmest).mul_add(way, warmest);
                whole(1e6 / mired).map(Self::Kelvin)
            }
            Control::Colour(_) if word == COLOUR => {
                let colour = Colour::from_hex(value)?;
                let modes = state.list("supported_color_modes");
                let has_a_white_lamp = modes.iter().any(|mode| mode == "white");
                Some(if colour == PLAIN_WHITE && has_a_white_lamp {
                    Self::WhiteLamp
                } else {
                    Self::Colour(colour)
                })
            }
            Control::Effect { all, .. } if word == EFFECT => {
                let effect = all.iter().find(|effect| *effect == value);
                effect.cloned().map(Self::Effect)
            }
            Control::Move(part, moves) => {
                let [open, stop, close] = part.moves();
                [
                    (open, moves.open, Self::Open(*part)),
                    (stop, moves.stop, Self::Stop(*part)),
                    (close, moves.close, Self::Close(*part)),
                ]
                .into_iter()
                .find_map(|(name, has, wish)| (has.is_some() && name == word).then_some(wish))
            }
            Control::Position(part, _) if word == part.position() => {
                percent(0).map(|percent| Self::Position(*part, percent))
            }
            Control::ALittle if word == OPEN_A_LITTLE => Some(Self::ALittle),
            Control::Warmth(warmth) => warmth.read(word, value, other).map(Self::Warmth),
            Control::Choice { of, all, .. } if word == of.word() => {
                let one = all.iter().find(|one| *one == value);
                one.cloned().map(|one| Self::Choice(*of, one))
            }
            Control::Code { actions, .. } => {
                let mut actions = actions.iter().copied();
                let wanted = actions.find(|action| action.word() == word);
                wanted.map(Self::WithCode)
            }
            Control::Alarm { actions, .. } => {
                let mut actions = actions.iter();
                let wanted = actions.find(|(kind, _)| kind.word() == word);
                wanted.map(|(kind, needs)| Self::Alarm(*kind, *needs))
            }
            Control::Speed(_) if word == SPEED => percent(1).map(Self::Speed),
            Control::Speeds { all, .. } if word == SPEED => {
                percent(1).filter(|one| all.contains(one)).map(Self::Speed)
            }
            Control::Player(buttons) => {
                let mut buttons = buttons.iter().copied();
                let wanted = buttons.find(|kind| kind.word() == word);
                wanted.map(Self::Player)
            }
            Control::Volume(volume) => match word {
                VOLUME if volume.can_be_set => percent(0).map(Self::Volume),
                LOUDER if !volume.can_be_set => Some(Self::Louder),
                QUIETER if !volume.can_be_set => Some(Self::Quieter),
                MUTE | UNMUTE => volume.is_muted.map(|_| Self::Mute(word == MUTE)),
                _ => None,
            },
            _ => None,
        };
        controls(domain, state).iter().find_map(read)
    }

    /// Whether the device is as wanted already, or on its way there: it need
    /// not be asked.
    #[must_use]
    pub fn is_done(&self, state: &EntityState) -> bool {
        let moves = |of: Part| {
            let mut controls = of_a_cover(state).into_iter();
            controls.find_map(|control| match control {
                Control::Move(part, moves) if part == of => Some(moves),
                _ => None,
            })
        };
        let more = match self {
            Self::Mute(is_wanted) => {
                let volume = player::volume(state);
                return volume.and_then(|volume| volume.is_muted) == Some(*is_wanted);
            }
            Self::Open(part) => moves(*part).and_then(|moves| moves.open),
            Self::Close(part) => moves(*part).and_then(|moves| moves.close),
            _ => return false,
        };
        more == Some(false)
    }
}

/// What a slider is moved to by its two buttons: the next multiple of `step` below
/// and above, or where it is at the end. `None` where nobody knows from where.
pub(crate) fn steps(now: Option<u8>, least: u8, step: u8) -> [Option<u8>; 2] {
    now.map_or([None; 2], |now| {
        let less = now.saturating_sub(1) / step * step;
        let more = (now / step + 1).saturating_mul(step);
        [Some(less.max(least)), Some(more.min(100))]
    })
}

/// What a white of so many kelvin is called. The borders are those of
/// EN 12464-1 for light that looks warm, neither and cool.
pub(crate) fn white(kelvin: f64) -> Words {
    if kelvin < 3300.0 {
        words::WARM_WHITE
    } else if kelvin <= 5300.0 {
        words::PLAIN_WHITE
    } else {
        words::COLD_WHITE
    }
}

/// What a colour is called: by the part of the circle it is in, or white if
/// there is hardly a colour in it.
pub(crate) fn name(colour: Colour) -> Words {
    let [red, green, blue] = colour.parts().map(f64::from);
    let (most, least) = (red.max(green).max(blue), red.min(green).min(blue));
    let range = most - least;
    if range <= most * 0.2 {
        return words::PLAIN_WHITE;
    }
    // The hue, as in the model HSV.
    let hue = if most <= red {
        ((green - blue) / range).rem_euclid(6.0)
    } else if most <= green {
        (blue - red) / range + 2.0
    } else {
        (red - green) / range + 4.0
    } * 60.0;
    [
        (15.0, words::RED),
        (40.0, words::ORANGE),
        (70.0, words::YELLOW),
        (150.0, words::GREEN),
        (195.0, words::TURQUOISE),
        (255.0, words::BLUE),
        (300.0, words::PURPLE),
        (345.0, words::PINK),
    ]
    .into_iter()
    .find_map(|(end, name)| (hue < end).then_some(name))
    .unwrap_or(words::RED)
}

/// The number from 0 to 100 that is next to `value`.
pub(crate) fn nearest(value: f64) -> u8 {
    let far = |number: &u8| (f64::from(*number) - value).abs();
    let numbers = 0..=100;
    numbers
        .min_by(|one, other| far(one).total_cmp(&far(other)))
        .unwrap_or_default()
}

/// `value` as a whole number, `None` if it is none from 0 on.
fn whole(value: f64) -> Option<u32> {
    // Written and read, because a cast would say nothing about what is beyond.
    format!("{value:.0}").parse().ok()
}
