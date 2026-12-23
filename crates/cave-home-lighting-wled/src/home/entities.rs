// SPDX-License-Identifier: Apache-2.0
//! A strip in the words of the home: its entities, their names, their states
//! and their attributes, and what the home wants in the words of the strip.
//!
//! The entities, their unique ids and the attributes of a light are those of
//! Home Assistant (`components/wled/{light,select}.py`,
//! `components/light/__init__.py`, release 2026.5.2). A value of a light that
//! is off is `null` there and here.

use super::colors::{COLDEST, WARMEST, kelvin, temperature, with_white, without_white};
use super::orders::{Color, NotDone, Wanted};
use crate::Lang;
use crate::change::Change;
use crate::message::{Abilities, Info, Names, Part, Presets, Strip};
use cave_home_hub::{Attributes, DeviceInfo, NewEntity};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The name of this device family in the home, and of its services.
pub const PLATFORM: &str = "wled";

const LIGHT: &str = "light";
const SELECT: &str = "select";
const UNKNOWN: &str = "unknown";

/// Something of a strip that is an entity in the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Thing {
    /// The strip as a whole, where it has several parts.
    Strip,
    Part(u8),
    Presets,
    Playlists,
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
                let mac = &info.mac;
                let (domain, unique_id) = match thing {
                    Thing::Strip => (LIGHT, mac.clone()),
                    Thing::Part(id) => (LIGHT, format!("{mac}_{id}")),
                    Thing::Presets => (SELECT, format!("{mac}_preset")),
                    Thing::Playlists => (SELECT, format!("{mac}_playlist")),
                };
                let own = self.own_name(thing, language);
                let entity = NewEntity {
                    platform: PLATFORM.to_owned(),
                    unique_id,
                    domain: domain.to_owned(),
                    name: own.map_or_else(|| name.to_owned(), |own| format!("{name} {own}")),
                    device: Some(device.clone()),
                };
                (thing, entity)
            })
            .collect()
    }

    fn things(&self) -> Vec<Thing> {
        let mut things: Vec<Thing> = self.strip.parts.keys().copied().map(Thing::Part).collect();
        if self.strip.parts.len() > 1 {
            things.push(Thing::Strip);
        }
        if !self.presets.presets.is_empty() {
            things.push(Thing::Presets);
        }
        if !self.presets.playlists.is_empty() {
            things.push(Thing::Playlists);
        }
        things
    }

    /// What `thing` is called behind the name of the strip, `None` if that is
    /// its name. The words are those of Home Assistant; the name the household
    /// has given a part goes before them.
    fn own_name(&self, thing: Thing, language: Lang) -> Option<String> {
        let word = |en: &str, de: &str, tr: &str| {
            let word = match language {
                Lang::En => en,
                Lang::De => de,
                Lang::Tr => tr,
            };
            Some(word.to_owned())
        };
        match thing {
            Thing::Strip => word("Main", "Haupt", "Ana"),
            Thing::Presets => word("Preset", "Voreinstellung", "Ön ayar"),
            Thing::Playlists => word("Playlist", "Wiedergabeliste", "Oynatma listesi"),
            Thing::Part(_) if self.is_one() => None,
            Thing::Part(id) => {
                let given = self.strip.parts.get(&id).and_then(|part| part.name.clone());
                given.or_else(|| (id != 0).then(|| format!("Segment {id}")))
            }
        }
    }

    /// The state of `thing` and its attributes. `None` if it is not there.
    pub fn state(&self, thing: Thing) -> Option<(String, Attributes)> {
        let strip = self.strip;
        match thing {
            Thing::Strip => Some(light(
                strip.on,
                named([
                    ("supported_color_modes", json!(["brightness"])),
                    ("color_mode", of_light(strip.on, "brightness")),
                    ("brightness", of_light(strip.on, strip.brightness.max(1))),
                ]),
            )),
            Thing::Part(id) => {
                let part = strip.parts.get(&id)?;
                let is_on = part.on && (strip.on || !self.is_one());
                Some(light(is_on, self.part(part, id, is_on)))
            }
            Thing::Presets => Some(choice(&self.presets.presets, strip.preset)),
            Thing::Playlists => Some(choice(&self.presets.playlists, strip.playlist)),
        }
    }

    fn part(&self, part: &Part, id: u8, is_on: bool) -> Attributes {
        let abilities = self.info.abilities(id);
        let color = part.color;
        let mode = color_mode(abilities, color);
        let mut attributes = named([
            ("supported_color_modes", json!(color_modes(abilities))),
            ("color_mode", of_light(is_on, mode)),
            ("effect_list", json!(self.effects.list())),
            ("effect", of_light(is_on, self.effects.name(part.effect))),
            ("palette_list", json!(self.palettes.list())),
            ("palette", of_light(is_on, self.palettes.name(part.palette))),
            ("speed", of_light(is_on, part.speed)),
            ("intensity", of_light(is_on, part.intensity)),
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
        if abilities.color {
            let shown = color.filter(|_| mode != "color_temp");
            let has_white = abilities.white;
            let seen = shown.map(|[red, green, blue, white]| {
                without_white([red, green, blue, if has_white { white } else { 0 }])
            });
            attributes.extend(named([("rgb_color", of_light(is_on, seen))]));
            if has_white {
                attributes.extend(named([("rgbw_color", of_light(is_on, shown))]));
            }
        }
        if has_temperature(abilities) {
            let white = part.temperature.filter(|_| mode == "color_temp");
            attributes.extend(named([
                ("min_color_temp_kelvin", json!(WARMEST)),
                ("max_color_temp_kelvin", json!(COLDEST)),
                ("color_temp_kelvin", of_light(is_on, white.map(kelvin))),
            ]));
        }
        attributes
    }

    /// `wanted` of `thing` in the words of the strip.
    ///
    /// # Errors
    /// The strip cannot do that.
    pub fn change(&self, thing: Thing, wanted: &Wanted) -> Result<Change, NotDone> {
        let mut change = Change {
            on: wanted.on,
            brightness: wanted.brightness.map(u8::from),
            speed: wanted.speed,
            intensity: wanted.intensity,
            transition: wanted.transition,
            ..Change::default()
        };
        let id = match thing {
            Thing::Part(id) => id,
            Thing::Strip => {
                // A color or an effect is that of a part.
                let is_plain = wanted.color.is_none()
                    && wanted.effect.is_none()
                    && wanted.palette.is_none()
                    && wanted.speed.is_none()
                    && wanted.intensity.is_none();
                return is_plain.then_some(change).ok_or(NotDone::CannotDoThat);
            }
            Thing::Presets | Thing::Playlists => return Err(NotDone::CannotDoThat),
        };
        let part = self.strip.parts.get(&id).ok_or(NotDone::PartIsGone)?;
        let abilities = self.info.abilities(id);
        if let Some(color) = wanted.color {
            let (color, white) = match color {
                Color::White(_) if !has_temperature(abilities) => return Err(NotDone::OneWhite),
                Color::White(kelvin) => {
                    // A strip that shows a color shows its white only when the
                    // color goes.
                    let color = abilities.white.then_some([0, 0, 0, u8::MAX]);
                    (color, Some(temperature(kelvin, part.temperature)))
                }
                _ if !abilities.color => return Err(NotDone::NoColors),
                Color::Rgb(color) if abilities.white => (Some(with_white(color)), None),
                Color::Rgb([red, green, blue]) => (Some([red, green, blue, 0]), None),
                Color::Rgbw(color) if abilities.white => (Some(color), None),
                Color::Rgbw(color) => {
                    let [red, green, blue] = without_white(color);
                    (Some([red, green, blue, 0]), None)
                }
            };
            change.color = color;
            change.temperature = white;
        }
        if let Some(name) = &wanted.effect {
            let id = self.effects.id(name);
            change.effect = Some(id.ok_or_else(|| NotDone::NoEffect(name.clone()))?);
        }
        if let Some(name) = &wanted.palette {
            let id = self.palettes.id(name);
            change.palette = Some(id.ok_or_else(|| NotDone::NoPalette(name.clone()))?);
        }
        Ok(change)
    }

    /// The number of the preset or the playlist called `name`.
    ///
    /// # Errors
    /// There is none, or `thing` is a light.
    pub fn choose(&self, thing: Thing, name: &str) -> Result<u8, NotDone> {
        let names = match thing {
            Thing::Presets => &self.presets.presets,
            Thing::Playlists => &self.presets.playlists,
            Thing::Strip | Thing::Part(_) => return Err(NotDone::CannotDoThat),
        };
        names
            .id(name)
            .ok_or_else(|| NotDone::NoOption(name.to_owned()))
    }
}

fn light(is_on: bool, attributes: Attributes) -> (String, Attributes) {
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
fn color_mode(abilities: Abilities, color: Option<[u8; 4]>) -> &'static str {
    match color_modes(abilities) {
        [only] => only,
        _ if matches!(color, Some([0, 0, 0, _])) => "color_temp",
        _ => "rgbw",
    }
}
