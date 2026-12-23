// SPDX-License-Identifier: Apache-2.0
//! A strip in the words of the home: its entities, their names, their states
//! and their attributes, and what the home wants in the words of the strip.
//!
//! The entities, their unique ids and their attributes are those of Home
//! Assistant (`components/wled/{light,select,number,switch}.py`,
//! `components/{light,number}/__init__.py`, release 2026.5.2). A value of a
//! light that is off is `null` there and here.

use super::colors::{COLDEST, WARMEST, kelvin, temperature};
use super::orders::{Effect, NotDone, Task, Wish};
use crate::Lang;
use crate::change::{Change, Target};
use crate::message::{Abilities, Info, Names, Nightlight, Part, Presets, Strip, whole};
use cave_home_hub::command::{Color, TurnOff, TurnOn};
use cave_home_hub::feature::light::{EFFECT, TRANSITION};
use cave_home_hub::{Attributes, Command, DeviceInfo, NewEntity, color};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

/// The name of this device family in the home, and of its service.
pub const PLATFORM: &str = "wled";

const UNKNOWN: &str = "unknown";

/// The longest transition, in tenths of a second
/// (<https://kno.wled.ge/interfaces/json-api/#state-object>).
const LONGEST_TRANSITION: u16 = 650;

/// Something of a strip that is an entity in the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Thing {
    /// The strip as a whole, where it has several parts.
    Strip,
    Part(u8),
    /// The colors that the effect of a part is made of.
    Palette(u8),
    /// How fast the effect of a part is.
    Speed(u8),
    /// How much there is of it.
    Intensity(u8),
    Presets,
    Playlists,
    Nightlight,
}

impl Thing {
    const fn domain(self) -> &'static str {
        match self {
            Self::Strip | Self::Part(_) => "light",
            Self::Palette(_) | Self::Presets | Self::Playlists => "select",
            Self::Speed(_) | Self::Intensity(_) => "number",
            Self::Nightlight => "switch",
        }
    }

    /// `mac` is the address of the strip.
    fn unique_id(self, mac: &str) -> String {
        match self {
            Self::Strip => mac.to_owned(),
            Self::Part(id) => format!("{mac}_{id}"),
            Self::Palette(id) => format!("{mac}_palette_{id}"),
            Self::Speed(id) => format!("{mac}_speed_{id}"),
            Self::Intensity(id) => format!("{mac}_intensity_{id}"),
            Self::Presets => format!("{mac}_preset"),
            Self::Playlists => format!("{mac}_playlist"),
            Self::Nightlight => format!("{mac}_nightlight"),
        }
    }
}

/// Everything a strip has said about itself.
#[derive(Debug, Clone, Copy)]
pub struct Known<'a> {
    pub info: &'a Info,
    pub strip: &'a Strip,
    pub effects: &'a Names,
    pub palettes: &'a Names,
    pub presets: &'a Presets,
}

impl Known<'_> {
    /// Whether the strip has one part, which is the whole then.
    pub fn is_one(&self) -> bool {
        self.strip.parts.len() == 1
    }

    /// Its entities. `address` is where a browser finds it.
    pub fn entities(&self, address: &str, language: Lang) -> BTreeMap<Thing, NewEntity> {
        let info = self.info;
        // One without a name is called like all of them.
        let name = if info.name.is_empty() {
            "WLED"
        } else {
            &info.name
        };
        let device = DeviceInfo {
            identifiers: vec![(PLATFORM.to_owned(), info.mac.clone())],
            connections: vec![("mac".to_owned(), with_colons(&info.mac))],
            manufacturer: info.brand.clone(),
            model: info.product.clone(),
            name: Some(name.to_owned()),
            sw_version: info.version.clone(),
            hw_version: info.hardware.clone(),
            configuration_url: Some(format!("http://{address}")),
            ..DeviceInfo::default()
        };
        self.things()
            .into_iter()
            .map(|thing| {
                let own = self.own_name(thing, language);
                let entity = NewEntity {
                    platform: PLATFORM.to_owned(),
                    unique_id: thing.unique_id(&info.mac),
                    domain: thing.domain().to_owned(),
                    name: own.map_or_else(|| name.to_owned(), |own| format!("{name} {own}")),
                    // A call for a room finds what belongs to a device in it, and
                    // whoever switches on everything there does not want the
                    // light to fade away. Home Assistant calls this one a
                    // setting (`EntityCategory.CONFIG`), which such a call
                    // leaves out; the home has no word for that yet.
                    device: (thing != Thing::Nightlight).then(|| device.clone()),
                };
                (thing, entity)
            })
            .collect()
    }

    fn things(&self) -> Vec<Thing> {
        let mut things = Vec::new();
        for id in self.strip.parts.keys().copied() {
            things.extend([Thing::Part(id), Thing::Speed(id), Thing::Intensity(id)]);
            if !self.palettes.is_empty() {
                things.push(Thing::Palette(id));
            }
        }
        if self.strip.parts.len() > 1 {
            things.push(Thing::Strip);
        }
        if !self.presets.presets.is_empty() {
            things.push(Thing::Presets);
        }
        if !self.presets.playlists.is_empty() {
            things.push(Thing::Playlists);
        }
        if self.strip.nightlight.is_some() {
            things.push(Thing::Nightlight);
        }
        things
    }

    /// What `thing` is called behind the name of the strip, `None` if that is
    /// its name. The words are those of Home Assistant; the name the household
    /// has given a part goes before them.
    fn own_name(&self, thing: Thing, language: Lang) -> Option<String> {
        let word = |en, de, tr| match language {
            Lang::En => en,
            Lang::De => de,
            Lang::Tr => tr,
        };
        // It stands alone, or behind the name of a part.
        let of_part = |id, alone: &str, behind: &str| {
            let part = self.part_name(id);
            part.map_or_else(|| alone.to_owned(), |part| format!("{part} {behind}"))
        };
        Some(match thing {
            Thing::Part(id) => return self.part_name(id),
            Thing::Strip => word("Main", "Haupt", "Ana").to_owned(),
            Thing::Presets => word("Preset", "Voreinstellung", "Ön ayar").to_owned(),
            Thing::Playlists => word("Playlist", "Wiedergabeliste", "Oynatma listesi").to_owned(),
            Thing::Nightlight => word("Nightlight", "Nachtlicht", "Gece lambası").to_owned(),
            Thing::Palette(id) => of_part(
                id,
                word("Color palette", "Farbpalette", "Renk paleti"),
                word("color palette", "Farbpalette", "renk paleti"),
            ),
            Thing::Speed(id) => of_part(
                id,
                word("Speed", "Geschwindigkeit", "Hız"),
                word("speed", "Geschwindigkeit", "hızı"),
            ),
            Thing::Intensity(id) => of_part(
                id,
                word("Intensity", "Intensität", "Yoğunluk"),
                word("intensity", "Intensität", "yoğunluğu"),
            ),
        })
    }

    /// What the part `id` is called, `None` if it is called like the strip: the
    /// only one, and the first one if nobody has given it a name.
    fn part_name(&self, id: u8) -> Option<String> {
        if self.is_one() {
            return None;
        }
        let given = self.strip.parts.get(&id).and_then(|part| part.name.clone());
        given.or_else(|| (id != 0).then(|| format!("Segment {id}")))
    }

    /// The state of `thing` and its attributes. `None` if it is not there.
    pub fn state(&self, thing: Thing) -> Option<(String, Attributes)> {
        let strip = self.strip;
        let part = |id: u8| strip.parts.get(&id);
        Some(match thing {
            Thing::Strip => on_or_off(
                strip.on,
                named([
                    ("supported_features", json!(TRANSITION)),
                    ("supported_color_modes", json!(["brightness"])),
                    ("color_mode", of_light(strip.on, "brightness")),
                    ("brightness", of_light(strip.on, strip.brightness.max(1))),
                ]),
            ),
            Thing::Part(id) => {
                let part = part(id)?;
                let is_on = part.on && (strip.on || !self.is_one());
                on_or_off(is_on, self.part(part, id, is_on))
            }
            Thing::Palette(id) => choice(self.palettes, Some(part(id)?.palette)),
            Thing::Speed(id) => number(part(id)?.speed),
            Thing::Intensity(id) => number(part(id)?.intensity),
            Thing::Presets => choice(&self.presets.presets, strip.preset),
            Thing::Playlists => choice(&self.presets.playlists, strip.playlist),
            Thing::Nightlight => {
                let Nightlight {
                    on,
                    minutes,
                    brightness,
                } = strip.nightlight?;
                on_or_off(
                    on,
                    named([
                        ("duration", json!(minutes)),
                        ("target_brightness", json!(brightness)),
                    ]),
                )
            }
        })
    }

    /// The attributes of a light that is the part `id`.
    fn part(&self, part: &Part, id: u8, is_on: bool) -> Attributes {
        let abilities = self.info.abilities(id);
        let mode = color_mode(abilities, part.color);
        let mut attributes = named([
            ("supported_features", json!(EFFECT | TRANSITION)),
            ("supported_color_modes", json!(color_modes(abilities))),
            ("color_mode", of_light(is_on, mode)),
            ("effect_list", json!(self.effects.list())),
            ("effect", of_light(is_on, self.effects.name(part.effect))),
        ]);
        if mode != "onoff" {
            // What the eye sees of the only part is both together.
            let brightness = if self.is_one() {
                let both = u16::from(part.brightness) * u16::from(self.strip.brightness);
                u8::try_from(both / u16::from(u8::MAX)).unwrap_or(u8::MAX)
            } else {
                part.brightness
            };
            let brightness = of_light(is_on, brightness.max(1));
            attributes.extend(named([("brightness", brightness)]));
        }
        let white = part.temperature.filter(|_| mode == "color_temp");
        let white = white.map(kelvin);
        if has_temperature(abilities) {
            attributes.extend(named([
                ("min_color_temp_kelvin", json!(WARMEST)),
                ("max_color_temp_kelvin", json!(COLDEST)),
                ("color_temp_kelvin", of_light(is_on, white)),
            ]));
        }
        let shown = part.color.filter(|_| mode != "color_temp");
        if abilities.color && abilities.white {
            attributes.extend(named([("rgbw_color", of_light(is_on, shown))]));
        }
        if abilities.color || has_temperature(abilities) {
            let has_white = abilities.white;
            let color = || shown.map(|color| Seen::color(color, has_white));
            let seen = white.map(Seen::white).or_else(color);
            attributes.extend(named([
                ("hs_color", of_light(is_on, seen.map(|seen| seen.hs))),
                ("rgb_color", of_light(is_on, seen.map(|seen| seen.rgb))),
                ("xy_color", of_light(is_on, seen.map(|seen| seen.xy))),
            ]));
        }
        attributes
    }

    /// What the strip is to do so that `thing` is as somebody wants it.
    ///
    /// # Errors
    /// The strip cannot do that.
    pub fn task(&self, thing: Thing, wish: &Wish) -> Result<Task, NotDone> {
        let command = match (thing, wish) {
            (Thing::Part(id), Wish::Effect(effect)) => {
                return Ok(Task::Change(Target::Part(id), self.effect(effect)?));
            }
            (_, Wish::Effect(_)) => return Err(NotDone::CannotDoThat),
            (_, Wish::Command(command)) => command,
        };
        let nothing = Change::default();
        let (target, change) = match (thing, command) {
            (Thing::Presets, Command::Select(name)) => return saved(&self.presets.presets, name),
            (Thing::Playlists, Command::Select(name)) => {
                return saved(&self.presets.playlists, name);
            }
            (Thing::Nightlight, Command::TurnOn(_)) => return Ok(Task::Nightlight(true)),
            (Thing::Nightlight, Command::TurnOff(_)) => return Ok(Task::Nightlight(false)),
            // The home asks for no color and no effect of the whole strip, which
            // has not said that it has any.
            (Thing::Strip, Command::TurnOn(on)) => (Target::Strip, turn_on(on)),
            (Thing::Strip, Command::TurnOff(off)) => (Target::Strip, turn_off(*off)),
            (Thing::Part(id), Command::TurnOn(on)) => (Target::Part(id), self.light_up(id, on)?),
            (Thing::Part(id), Command::TurnOff(off)) => (Target::Part(id), turn_off(*off)),
            (Thing::Palette(id), Command::Select(name)) => {
                let palette = Some(self.palette_called(name)?);
                (Target::Part(id), Change { palette, ..nothing })
            }
            (Thing::Speed(id), Command::Number(value)) => {
                let speed = Some(byte(*value));
                (Target::Part(id), Change { speed, ..nothing })
            }
            (Thing::Intensity(id), Command::Number(value)) => {
                let intensity = Some(byte(*value));
                (
                    Target::Part(id),
                    Change {
                        intensity,
                        ..nothing
                    },
                )
            }
            _ => return Err(NotDone::CannotDoThat),
        };
        Ok(Task::Change(target, change))
    }

    /// The part `id` goes on.
    fn light_up(&self, id: u8, on: &TurnOn) -> Result<Change, NotDone> {
        let (color, temperature) = match on.color {
            None => (None, None),
            Some(Color::Kelvin(kelvin)) => {
                let now = self.strip.parts.get(&id).and_then(|part| part.temperature);
                let kelvin = u16::try_from(kelvin).unwrap_or(u16::MAX);
                // A strip that shows a color shows its white only when the color
                // goes.
                let has_white = self.info.abilities(id).white;
                let color = has_white.then_some([0, 0, 0, u8::MAX]);
                (color, Some(temperature(kelvin, now)))
            }
            Some(Color::Rgb(red, green, blue)) => (Some([red, green, blue, 0]), None),
            Some(Color::Rgbw(red, green, blue, white)) => (Some([red, green, blue, white]), None),
            // The home converts them into one that is in the attributes.
            Some(Color::Hs(..) | Color::Xy(..) | Color::Rgbww(..) | Color::White) => {
                return Err(NotDone::CannotDoThat);
            }
        };
        let effect = on.effect.as_deref().map(|name| self.effect_called(name));
        Ok(Change {
            color,
            temperature,
            effect: effect.transpose()?,
            ..turn_on(on)
        })
    }

    /// `wanted` in the numbers of the strip.
    fn effect(&self, wanted: &Effect) -> Result<Change, NotDone> {
        let effect = wanted.name.as_deref().map(|name| self.effect_called(name));
        let palette = wanted.palette.as_deref();
        let palette = palette.map(|name| self.palette_called(name));
        Ok(Change {
            effect: effect.transpose()?,
            palette: palette.transpose()?,
            speed: wanted.speed,
            intensity: wanted.intensity,
            ..Change::default()
        })
    }

    fn effect_called(&self, name: &str) -> Result<u8, NotDone> {
        let id = self.effects.id(name);
        id.ok_or_else(|| NotDone::NoEffect(name.to_owned()))
    }

    fn palette_called(&self, name: &str) -> Result<u8, NotDone> {
        let id = self.palettes.id(name);
        id.ok_or_else(|| NotDone::NoPalette(name.to_owned()))
    }
}

/// What the eye sees of a light, in the three ways a state has it
/// (`_light_internal_convert_color`, `components/light/__init__.py`).
#[derive(Clone, Copy)]
struct Seen {
    hs: (f64, f64),
    rgb: (u8, u8, u8),
    xy: (f64, f64),
}

impl Seen {
    fn white(kelvin: u16) -> Self {
        let (hue, saturation) = color::kelvin_to_hs(kelvin.into());
        Self {
            hs: (hue, saturation),
            rgb: color::hs_to_rgb(hue, saturation),
            xy: color::hs_to_xy(hue, saturation),
        }
    }

    /// `has_white` says that the light has white lamps as well.
    fn color([red, green, blue, white]: [u8; 4], has_white: bool) -> Self {
        let white = if has_white { white } else { 0 };
        let (red, green, blue) = color::rgbw_to_rgb(red, green, blue, white);
        Self {
            hs: color::rgb_to_hs(red, green, blue),
            rgb: (red, green, blue),
            xy: color::rgb_to_xy(red, green, blue),
        }
    }
}

fn turn_on(on: &TurnOn) -> Change {
    Change {
        on: Some(true),
        brightness: on.brightness.map(u8::from),
        transition: on.transition.map(tenths),
        ..Change::default()
    }
}

fn turn_off(off: TurnOff) -> Change {
    Change {
        on: Some(false),
        transition: off.transition.map(tenths),
        ..Change::default()
    }
}

/// `time` in tenths of a second, as Python rounds: from the middle to the even
/// neighbour. A strip takes no longer than it can.
fn tenths(time: Duration) -> u16 {
    whole((time.as_secs_f64() * 10.0).round_ties_even()).min(LONGEST_TRANSITION)
}

fn byte(value: f64) -> u8 {
    u8::try_from(whole(value)).unwrap_or(u8::MAX)
}

/// The preset or the playlist called `name`.
fn saved(names: &Names, name: &str) -> Result<Task, NotDone> {
    let id = names.id(name).map(Task::Preset);
    id.ok_or_else(|| NotDone::NoOption(name.to_owned()))
}

fn on_or_off(is_on: bool, attributes: Attributes) -> (String, Attributes) {
    (if is_on { "on" } else { "off" }.to_owned(), attributes)
}

/// `value` of a light that is on, `null` of one that is not.
fn of_light<T: serde::Serialize>(is_on: bool, value: T) -> Value {
    json!(is_on.then_some(value))
}

fn choice(names: &Names, chosen: Option<u8>) -> (String, Attributes) {
    let state = chosen.and_then(|id| names.name(id)).unwrap_or(UNKNOWN);
    let options = named([("options", json!(names.sorted()))]);
    (state.to_owned(), options)
}

/// `value` of something from 0 to 255.
fn number(value: u8) -> (String, Attributes) {
    let limits = named([
        ("min", json!(0)),
        ("max", json!(u8::MAX)),
        ("step", json!(1)),
        ("mode", json!("auto")),
    ]);
    (value.to_string(), limits)
}

fn named<const N: usize>(attributes: [(&str, Value); N]) -> Attributes {
    attributes
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// `00:00:5e:00:53:01` for `00005e005301`.
fn with_colons(mac: &str) -> String {
    let digits: Vec<char> = mac.chars().collect();
    let pairs: Vec<String> = digits.chunks(2).map(|pair| pair.iter().collect()).collect();
    pairs.join(":")
}

/// What a light with these abilities can be told to show
/// (`LIGHT_CAPABILITIES_COLOR_MODE_MAPPING`, `components/wled/const.py`), in
/// the order of the alphabet.
const fn color_modes(abilities: Abilities) -> &'static [&'static str] {
    match (abilities.color, abilities.white, abilities.temperature) {
        (false, false, false) => &["onoff"],
        (true, false, _) => &["rgb"],
        (false, true, false) => &["brightness"],
        (true, true, false) => &["rgbw"],
        (false, _, true) => &["color_temp"],
        (true, true, true) => &["color_temp", "rgbw"],
    }
}

/// Whether the white of a light can be warm and cold. Home Assistant leaves that
/// out for one that has colors and no white of its own.
const fn has_temperature(abilities: Abilities) -> bool {
    abilities.temperature && (abilities.white || !abilities.color)
}

/// What a light shows. One that has both shows its white if it has no color.
const fn color_mode(abilities: Abilities, color: Option<[u8; 4]>) -> &'static str {
    match color_modes(abilities) {
        [only] => only,
        _ if matches!(color, Some([0, 0, 0, _])) => "color_temp",
        _ => "rgbw",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::Message;
    use cave_home_hub::ControlError;

    /// The home has more commands than a strip has words for, and may ask for all of
    /// them one day.
    #[test]
    fn what_a_strip_has_no_word_for_it_cannot_do() -> Result<(), &'static str> {
        let state = json!({ "on": true, "bri": 9, "seg": [{ "id": 0 }] });
        let said = json!({ "state": state, "info": { "mac": "00005e005301" } });
        let Message::Report(report) = Message::read(said.to_string().as_bytes()) else {
            return Err("no report");
        };
        let (info, strip) = report.info.zip(report.strip).ok_or("half a report")?;
        let (names, presets) = (Names::default(), Presets::default());
        let known = Known {
            info: &info,
            strip: &strip,
            effects: &names,
            palettes: &names,
            presets: &presets,
        };
        let faster = Effect {
            name: None,
            palette: None,
            speed: Some(200),
            intensity: None,
        };
        for (thing, wish) in [
            (Thing::Part(0), Wish::Command(Command::Press)),
            (Thing::Speed(0), Wish::Command(Command::OFF)),
            (Thing::Strip, Wish::Effect(faster)),
        ] {
            let why = known.task(thing, &wish).err().ok_or("it can do that")?;
            assert_eq!(ControlError::from(why), ControlError::NotSupported);
        }
        Ok(())
    }
}
