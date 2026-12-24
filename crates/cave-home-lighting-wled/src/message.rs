// SPDX-License-Identifier: Apache-2.0
//! What a light strip says.
//!
//! Its answers and the messages it sends by itself have the same form
//! (<https://kno.wled.ge/interfaces/json-api/>,
//! <https://kno.wled.ge/interfaces/websocket/>). Whatever is in them has come
//! over the network: a number beyond its limits becomes the limit, a text
//! becomes one short line, and what is missing and not needed is `None`.
//!
//! [`State`](crate::State) is the same state for somebody who works one out
//! and writes it. This is for somebody who hears it: it has the white, the
//! names and the playlist, and tells what a device has not said from a
//! default.

use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Range, RangeInclusive};

/// The highest number a preset can have.
const LAST_PRESET: u64 = 250;

/// As many parts a strip can have at most, on the largest devices.
const MOST_PARTS: usize = 64;

/// How many characters of a name are kept.
const LONGEST: usize = 64;

/// What the names of effects have in them that a device does not have, and what
/// others of them are called.
const RESERVED: &str = "RSVD";
const NOT_THERE: &str = "-";

/// The numbers of the palettes that somebody has made, and of those that came
/// with an add-on. The first one has the last number, and so on downwards. Before
/// 16.0.0 there were no add-ons with palettes, and others had their numbers
/// (<https://kno.wled.ge/interfaces/json-api/#palettes>).
const OWN_PALETTES: RangeInclusive<u8> = 72..=200;
const ADDED_PALETTES: RangeInclusive<u8> = 201..=255;
const OWN_PALETTES_BEFORE: RangeInclusive<u8> = 246..=255;

/// The error of a device that has no memory left for an answer at the moment
/// (<https://kno.wled.ge/interfaces/websocket/#sending-commands>).
const NO_TIME: u64 = 3;

/// An answer of a device, or something it says by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// How it is, or what it is, or both.
    Report(Box<Report>),
    /// It has done what it was asked for.
    Done,
    /// It has not.
    Refused,
    /// It has not, and will a moment later.
    Busy,
    /// Nothing that means anything here.
    Unknown,
}

/// What a device says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub strip: Option<Strip>,
    pub info: Option<Info>,
}

/// How a strip is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Strip {
    pub on: bool,
    /// The one it has, or had when it was on last.
    pub brightness: u8,
    /// The preset it shows.
    pub preset: Option<u8>,
    /// The playlist it goes through.
    pub playlist: Option<u8>,
    pub nightlight: Option<Nightlight>,
    /// Its parts, which WLED calls segments, by their numbers.
    pub parts: BTreeMap<u8, Part>,
    /// Whether it has said which parts it has, as it always does. If it has not,
    /// only `on` and `brightness` say something.
    pub is_whole: bool,
}

/// The light on a strip that fades away, and how it does that when it is
/// started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nightlight {
    /// Whether it is fading.
    pub on: bool,
    /// How long that takes.
    pub minutes: u8,
    /// How bright the strip is at the end.
    pub brightness: u8,
}

/// How a part of a strip is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// What the household calls it.
    pub name: Option<String>,
    pub on: bool,
    /// Its own one. What the eye sees is that together with the brightness of
    /// the strip.
    pub brightness: u8,
    /// Its first color: red, green, blue and white.
    pub color: Option<[u8; 4]>,
    pub effect: u8,
    pub palette: u8,
    pub speed: u8,
    pub intensity: u8,
    /// How cold its white is: from 0 to 255, or in Kelvin if it is more.
    pub temperature: Option<u16>,
    /// What it can show, if it says that itself. Since 16.0.0 it does.
    pub abilities: Option<Abilities>,
    /// The lights it has, by their numbers on the device.
    pub lights: Range<u32>,
}

/// What a device is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// The address of its hardware, in small letters: `00005e005301`.
    pub mac: String,
    /// What the household calls it; empty if it has no name.
    pub name: String,
    pub version: Option<String>,
    pub brand: Option<String>,
    pub product: Option<String>,
    /// The kind of computer it is, in small letters.
    pub hardware: Option<String>,
    /// Whether it tells of changes by itself, over a WebSocket.
    pub pushes: bool,
    /// For how many seconds it has been running.
    pub uptime: Option<u32>,
    /// Whether its lights are an area and not a line.
    pub is_matrix: bool,
    /// When its presets were changed last.
    pub presets_changed: Option<u64>,
    /// Another one means that its effects may be others.
    pub effects_version: String,
    /// Another one means that its palettes may be others.
    pub palettes_version: String,
    /// The palettes that are not in its list.
    more_palettes: BTreeMap<u8, String>,
    each: Vec<Abilities>,
    all: Abilities,
}

/// What a part of a strip can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Abilities {
    pub color: bool,
    pub white: bool,
    /// The white can be warm and cold.
    pub temperature: bool,
}

impl Abilities {
    /// The abilities that a device calls `bits`.
    #[must_use]
    pub const fn of(bits: u8) -> Self {
        Self {
            color: bits & 1 != 0,
            white: bits & 2 != 0,
            temperature: bits & 4 != 0,
        }
    }
}

impl Message {
    /// What `text` says.
    #[must_use]
    pub fn read(text: &[u8]) -> Self {
        let Ok(Value::Object(fields)) = serde_json::from_slice(text) else {
            return Self::Unknown;
        };
        // A state can come alone or next to what the device is.
        let strip = fields.get("state").and_then(Value::as_object);
        let strip = Strip::read(strip.unwrap_or(&fields));
        let info = fields.get("info").and_then(Value::as_object);
        let info = info.and_then(Info::read);
        if strip.is_some() || info.is_some() {
            Self::Report(Box::new(Report { strip, info }))
        } else if fields.get("success") == Some(&Value::Bool(true)) {
            Self::Done
        } else if let Some(error) = fields.get("error") {
            if error.as_u64() == Some(NO_TIME) {
                Self::Busy
            } else {
                Self::Refused
            }
        } else {
            Self::Unknown
        }
    }
}

impl Strip {
    fn read(fields: &Map<String, Value>) -> Option<Self> {
        let id = |name| {
            let id = fields.get(name)?.as_u64()?;
            u8::try_from(id)
                .ok()
                .filter(|_| (1..=LAST_PRESET).contains(&id))
        };
        let parts = match fields.get("seg") {
            Some(Value::Array(parts)) => parts.as_slice(),
            Some(one @ Value::Object(_)) => std::slice::from_ref(one),
            _ => &[],
        };
        let mut read = BTreeMap::new();
        for (place, part) in parts.iter().enumerate().take(MOST_PARTS) {
            if let Some((id, part)) = part.as_object().and_then(|part| Part::read(part, place)) {
                read.entry(id).or_insert(part);
            }
        }
        Some(Self {
            on: fields.get("on")?.as_bool()?,
            brightness: byte(fields.get("bri")?)?,
            preset: id("ps"),
            playlist: id("pl"),
            nightlight: fields.get("nl").and_then(Nightlight::read),
            parts: read,
            is_whole: fields.contains_key("seg"),
        })
    }
}

impl Nightlight {
    fn read(value: &Value) -> Option<Self> {
        Some(Self {
            on: value.get("on")?.as_bool()?,
            minutes: byte(value.get("dur")?)?,
            brightness: byte(value.get("tbri")?)?,
        })
    }
}

impl Part {
    /// The part in `fields`, which is number `place` in the list, with its
    /// number. `None` for one that has no lights.
    fn read(fields: &Map<String, Value>, place: usize) -> Option<(u8, Self)> {
        let id = match fields.get("id") {
            Some(id) => usize::try_from(id.as_u64()?).ok()?,
            None => place,
        };
        let id = u8::try_from(id).ok().filter(|_| id < MOST_PARTS)?;
        let light = |name| {
            let light = fields.get(name).and_then(Value::as_u64)?;
            Some(u32::try_from(light).unwrap_or(u32::MAX))
        };
        let ends = light("start").zip(light("stop"));
        if ends.is_some_and(|(start, stop)| stop <= start) {
            return None;
        }
        let value = |name, default| fields.get(name).and_then(byte).unwrap_or(default);
        let first = fields.get("col").and_then(|colors| colors.get(0));
        let part = Self {
            name: fields.get("n").and_then(line),
            on: fields.get("on").and_then(Value::as_bool).unwrap_or(true),
            brightness: value("bri", u8::MAX),
            color: first.and_then(color),
            effect: value("fx", 0),
            palette: value("pal", 0),
            speed: value("sx", 0),
            intensity: value("ix", 0),
            temperature: fields.get("cct").and_then(number),
            abilities: fields.get("lc").and_then(byte).map(Abilities::of),
            lights: ends.map_or(0..0, |(start, stop)| start..stop),
        };
        Some((id, part))
    }
}

impl Info {
    fn read(fields: &Map<String, Value>) -> Option<Self> {
        let text = |name| fields.get(name).and_then(line);
        let mac = fields.get("mac")?.as_str()?.replace(':', "");
        if mac.len() != 12 || !mac.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return None;
        }
        let leds = fields.get("leds");
        let led = |name| leds.and_then(|leds| leds.get(name));
        let all = led("lc").and_then(byte).unwrap_or_else(|| {
            let has_white = led("rgbw") == Some(&Value::Bool(true));
            if has_white { 3 } else { 1 }
        });
        let each = led("seglc").and_then(Value::as_array);
        // As it is written: it is only compared.
        let version = |count| {
            let part = |name| fields.get(name).unwrap_or(&Value::Null);
            format!("{} {} {}", part("ver"), part("vid"), part(count))
        };
        Some(Self {
            mac: mac.to_ascii_lowercase(),
            name: text("name").unwrap_or_default(),
            version: text("ver"),
            brand: text("brand"),
            product: text("product"),
            hardware: text("arch").map(|name| name.to_lowercase()),
            pushes: fields
                .get("ws")
                .is_some_and(|clients| clients.as_u64().is_some()),
            uptime: fields.get("uptime").and_then(Value::as_u64).map(|seconds| {
                // A device counts in 32 bits.
                u32::try_from(seconds).unwrap_or(u32::MAX)
            }),
            is_matrix: led("matrix").is_some_and(Value::is_object),
            presets_changed: fields
                .get("fs")
                .and_then(|files| files.get("pmt")?.as_u64()),
            effects_version: version("fxcount"),
            palettes_version: version("palcount"),
            more_palettes: more_palettes(fields),
            each: each
                .into_iter()
                .flatten()
                .take(MOST_PARTS)
                .map(|bits| Abilities::of(byte(bits).unwrap_or(0)))
                .collect(),
            all: Abilities::of(all),
        })
    }

    /// What the part `id` of `strip` can show.
    ///
    /// Before 16.0.0 there is only a list. It has a place for every number, says
    /// the documentation (<https://kno.wled.ge/interfaces/json-api/#light-capabilities>),
    /// or one for every part that there is, as the client library has it. That is
    /// not the same where a part in the middle has been deleted.
    #[must_use]
    pub fn abilities(&self, strip: &Strip, id: u8) -> Abilities {
        let own = strip.parts.get(&id).and_then(|part| part.abilities);
        let place = if self.each.len() == strip.parts.len() {
            strip.parts.range(..id).count()
        } else {
            usize::from(id)
        };
        let of_the_list = || self.each.get(place).copied();
        own.or_else(of_the_list).unwrap_or(self.all)
    }

    /// What all of its parts can show.
    #[must_use]
    pub const fn abilities_of_all(&self) -> Abilities {
        self.all
    }

    /// All palettes of a device whose list of them is `built_in`.
    #[must_use]
    pub fn palettes(&self, built_in: Names) -> Names {
        let Names(mut palettes) = built_in;
        palettes.extend(self.more_palettes.clone());
        Names(palettes)
    }
}

/// The palettes that a device has and its list has not. Those that somebody has
/// made have no names; they and those of an add-on without a name are called as in
/// Home Assistant (`Device`, `models.py`, python-wled).
fn more_palettes(fields: &Map<String, Value>) -> BTreeMap<u8, String> {
    let has_ranges = fields.contains_key("cpalmax");
    let own = if has_ranges {
        OWN_PALETTES
    } else {
        OWN_PALETTES_BEFORE
    };
    let count = |name| fields.get(name).and_then(number).unwrap_or(0);
    let own = own.rev().zip(1..=count("cpalcount"));
    let own = own.map(|(id, place)| (id, format!("Custom {place}")));
    if !has_ranges {
        return own.collect();
    }
    let added = ADDED_PALETTES.rev().zip(1..=count("umpalcount"));
    let added = added.map(|(id, place)| {
        let names = fields.get("umpalnames");
        let name = names.and_then(|names| line(names.get(usize::from(place) - 1)?));
        (id, name.unwrap_or_else(|| format!("Usermod {place}")))
    });
    own.chain(added).collect()
}

/// Things of a device that have a number and a name: its effects, its
/// palettes, its presets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names(BTreeMap<u8, String>);

impl Names {
    /// The effects or palettes in `text`: a list, in which each one has its
    /// place for a number. A small device without palettes has `null` there.
    #[must_use]
    pub fn read(text: &[u8]) -> Option<Self> {
        let names = match serde_json::from_slice(text).ok()? {
            Value::Array(names) => names,
            Value::Null => Vec::new(),
            _ => return None,
        };
        let names = (0..=u8::MAX).zip(&names).filter_map(|(id, name)| {
            let name = line(name)?;
            (!name.contains(RESERVED) && name != NOT_THERE).then_some((id, name))
        });
        Some(Self(names.collect()))
    }

    /// The names to choose from, each of them once, in the order of their
    /// numbers.
    #[must_use]
    pub fn list(&self) -> Vec<&str> {
        let mut seen = BTreeSet::new();
        let names = self.0.values().map(String::as_str);
        names.filter(|name| seen.insert(*name)).collect()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The same in the order of the alphabet.
    #[must_use]
    pub fn sorted(&self) -> Vec<&str> {
        let mut names = self.list();
        names.sort_unstable();
        names
    }

    #[must_use]
    pub fn name(&self, id: u8) -> Option<&str> {
        self.0.get(&id).map(String::as_str)
    }

    /// The number of the one called `name`, in large letters or small ones.
    #[must_use]
    pub fn id(&self, name: &str) -> Option<u8> {
        let name = name.trim();
        let same = |other: &&String| other.to_lowercase() == name.to_lowercase();
        let exact = self.0.iter().find(|(_, other)| *other == name);
        let found = exact.or_else(|| self.0.iter().find(|(_, other)| same(other)));
        found.map(|(id, _)| *id)
    }

    /// Those in `named`, of which each can be told from the others by its
    /// name.
    fn told_apart(named: BTreeMap<u8, String>) -> Self {
        let mut times: BTreeMap<String, usize> = BTreeMap::new();
        for name in named.values() {
            *times.entry(name.to_lowercase()).or_default() += 1;
        }
        let own = |(id, name): (u8, String)| {
            let is_alone = times.get(&name.to_lowercase()) == Some(&1);
            let name = if is_alone {
                name
            } else {
                format!("{name} ({id})")
            };
            (id, name)
        };
        Self(named.into_iter().map(own).collect())
    }
}

/// What a household has saved on a device: looks, and lists of looks that it
/// goes through (<https://kno.wled.ge/features/presets/>).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Presets {
    pub presets: Names,
    pub playlists: Names,
}

impl Presets {
    /// Those in `text`, which is the file `presets.json` of a device.
    #[must_use]
    pub fn read(text: &[u8]) -> Option<Self> {
        let Ok(Value::Object(saved)) = serde_json::from_slice(text) else {
            return None;
        };
        let (mut presets, mut playlists) = (BTreeMap::new(), BTreeMap::new());
        for (id, one) in &saved {
            let (Ok(id), Some(one)) = (id.parse::<u8>(), one.as_object()) else {
                continue;
            };
            // Number 0 is there in every file and is none.
            if !(1..=LAST_PRESET).contains(&u64::from(id)) {
                continue;
            }
            let name = one.get("n").and_then(line);
            let name = name.unwrap_or_else(|| format!("Preset {id}"));
            match one.get("playlist").and_then(|list| list.get("ps")) {
                Some(Value::Array(shown)) if !shown.is_empty() => {
                    playlists.insert(id, name);
                }
                // Somebody has written one look there, and that is no list.
                Some(Value::Number(shown)) if shown.as_u64() != Some(0) => {}
                _ => {
                    presets.insert(id, name);
                }
            }
        }
        Some(Self {
            presets: Names::told_apart(presets),
            playlists: Names::told_apart(playlists),
        })
    }
}

/// `value` as one short line, without characters that are no text. `None` if
/// nothing is left.
fn line(value: &Value) -> Option<String> {
    let text = value.as_str()?.replace(turns_text, "");
    let text = text.replace(char::is_control, " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let line: String = words.join(" ").chars().take(LONGEST).collect();
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_owned())
}

/// Whether `mark` cannot be seen and says in which direction the text behind it
/// runs, also behind the end of a name
/// (<https://www.unicode.org/reports/tr9/#Directional_Formatting_Characters>).
const fn turns_text(mark: char) -> bool {
    matches!(
        mark,
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

/// `number` without what is behind the point, and with the limits of an `u16`.
pub(crate) fn whole(number: f64) -> u16 {
    // The largest one that is not beyond it.
    let (mut low, mut high) = (0, u16::MAX);
    while low < high {
        let middle = high - (high - low) / 2;
        if f64::from(middle) <= number {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    low
}

/// Red, green, blue and white in `value`: a list of numbers, a text of two digits
/// for each, or an object. The white can be missing.
///
/// Saved looks have others as well, which are no color: any one, or a white in
/// Kelvin.
fn color(value: &Value) -> Option<[u8; 4]> {
    match value {
        Value::String(text) => {
            let digits = text.strip_prefix('#').unwrap_or(text);
            let without_white = digits.len() == 6;
            if !without_white && digits.len() != 8 {
                return None;
            }
            let color = u32::from_str_radix(digits, 16).ok()?;
            let color = if without_white { color << 8 } else { color };
            Some(color.to_be_bytes())
        }
        Value::Array(values) if (1..=4).contains(&values.len()) => {
            let mut color = [0; 4];
            for (part, value) in color.iter_mut().zip(values) {
                *part = byte(value).unwrap_or(0);
            }
            Some(color)
        }
        Value::Object(values) => {
            let part = |name| values.get(name).map(byte);
            let white = part("w").unwrap_or(Some(0));
            Some([part("r")??, part("g")??, part("b")??, white?])
        }
        _ => None,
    }
}

/// The number in `value`.
fn number(value: &Value) -> Option<u16> {
    value.as_f64().map(whole)
}

/// The same with the limits of a byte.
fn byte(value: &Value) -> Option<u8> {
    number(value).map(|number| u8::try_from(number).unwrap_or(u8::MAX))
}
