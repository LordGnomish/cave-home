// SPDX-License-Identifier: Apache-2.0
//! What a device calls its parts: the outlets of a strip by their place or
//! their number, and others as their maker does (`semantic_tags.py` and
//! `helpers.py` in `components/matter` of Home Assistant).

use super::kinds::PLUG;
use super::picture::{BASIC, BRIDGED, FEATURES, Picture, one_line};
use super::words::{self, Language, PLACES, Place};
use crate::tlv::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The lists of numbers and of places, and the last number in the first one.
const NUMBERS: u32 = 7;
const PLACES_LIST: u32 = 8;
const LAST_NUMBER: u32 = 30;
/// The words for a row and a column. Those before them are places.
const ROW: u32 = 5;
const COLUMN: u32 = 6;

/// Where a device has the names it gives itself, and those of its owner.
const FIXED_LABELS: u32 = 0x40;
const USER_LABELS: u32 = 0x41;

/// From Matter 1.3 on, outlets have to be told apart by their tags.
const VERSION_1_3: u32 = 0x0103_0000;

/// The labels that say what a part is called, by the numbers of the maker and
/// the product. The first one that is there counts.
const LABELS: [(u16, &[u16], &[&str]); 7] = [
    (4488, &[259], &["position"]),
    (4874, &[105], &["orientation"]),
    (4961, &[1], &["inovelliname", "label", "name", "button"]),
    (4961, &[2], &["label", "devicetype", "button"]),
    (4961, &[16], &["label", "name", "button"]),
    // Devices that somebody has built himself.
    (0xFFF1, &[0x8000, 0x8001, 0x8002], &["ha_entitylabel"]),
    (0xFFF2, &[0x8000, 0x8001, 0x8002], &["ha_entitylabel"]),
];

/// What one of several outlets is called.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Name {
    Place(Place),
    Row(String),
    Column(String),
    RowAndColumn(String, String),
    Channel(String),
    /// What its maker calls it.
    Own(String),
}

impl Name {
    pub fn text(&self, language: Language) -> String {
        let with = |part: words::Part, number: &str| format!("{} {number}", part.text(language));
        match self {
            Self::Place(place) => place.name.text(language).to_owned(),
            Self::Row(row) => with(words::ROW, row),
            Self::Column(column) => with(words::COLUMN, column),
            Self::RowAndColumn(row, column) => format!(
                "{}, {}",
                with(words::ROW, row),
                with(words::THEN_COLUMN, column)
            ),
            Self::Channel(number) => with(words::CHANNEL, number),
            Self::Own(name) => name.clone(),
        }
    }

    /// The name everybody has for `label`, if that is a number or a place.
    fn known(label: &str) -> Option<Self> {
        if is_number(label) {
            return Some(Self::Channel(label.to_owned()));
        }
        let label = label.to_lowercase();
        let mut places = PLACES.iter().filter(|place| place.words.len() == 1);
        let place = places.find(|place| place.name.text(Language::English).to_lowercase() == label);
        place.copied().map(Self::Place)
    }

    /// The same for two names that nobody could tell apart.
    fn sound(&self) -> Self {
        match self {
            Self::Own(name) => Self::known(name).unwrap_or_else(|| Self::Own(name.to_lowercase())),
            name => name.clone(),
        }
    }
}

/// Whether `text` is a number that somebody has counted to: 1 and more.
fn is_number(text: &str) -> bool {
    !text.starts_with('0') && !text.is_empty() && text.bytes().all(|one| one.is_ascii_digit())
}

fn place(picture: &Picture, outlet: u16) -> Option<Name> {
    let tags = picture.tags(outlet).into_iter();
    let words: BTreeSet<u32> = tags
        .filter(|tag| !tag.is_own && tag.list == PLACES_LIST && tag.word < ROW)
        .map(|tag| tag.word)
        .collect();
    let mut places = PLACES.iter();
    let place = places.find(|place| words.iter().eq(place.words));
    place.copied().map(Name::Place)
}

fn row_and_column(picture: &Picture, outlet: u16) -> Option<Name> {
    let tags = picture.tags(outlet);
    let one = |word: u32| {
        let mut all = tags
            .iter()
            .filter(|tag| !tag.is_own && (tag.list, tag.word) == (PLACES_LIST, word));
        let first = all.next();
        // Two rows, or one without a number, are nothing to go by.
        match (first, all.next()) {
            (None, _) => Some(None),
            (Some(tag), None) => {
                let number = tag.text.as_ref().filter(|text| is_number(text));
                number.cloned().map(Some)
            }
            _ => None,
        }
    };
    match (one(ROW)?, one(COLUMN)?) {
        (Some(row), Some(column)) => Some(Name::RowAndColumn(row, column)),
        (Some(row), None) => Some(Name::Row(row)),
        (None, Some(column)) => Some(Name::Column(column)),
        (None, None) => None,
    }
}

fn channel(picture: &Picture, outlet: u16) -> Option<Name> {
    let tags = picture.tags(outlet).into_iter();
    let mut numbers = tags.filter(|tag| !tag.is_own && tag.list == NUMBERS);
    let number = numbers.next()?.word;
    let is_clear = numbers.next().is_none() && number <= LAST_NUMBER;
    is_clear.then(|| Name::Channel(number.to_string()))
}

fn own_tag(picture: &Picture, outlet: u16) -> Option<Name> {
    let mut tags = picture.tags(outlet).into_iter();
    let name = tags.find_map(|tag| tag.text.filter(|_| tag.is_own));
    name.map(Name::Own)
}

/// The first label of `endpoint` its maker is known for, in one of `lists`.
fn label(picture: &Picture, endpoint: u16, lists: &[u32]) -> Option<String> {
    let (from, cluster) = picture
        .bridged(endpoint)
        .map_or((0, BASIC), |whole| (whole, BRIDGED));
    let number = |attribute| picture.number::<u16>(from, cluster, attribute);
    let (maker, product) = (number(2)?, number(4)?);
    let mut known = LABELS.iter();
    let (.., names) = known.find(|known| known.0 == maker && known.1.contains(&product))?;
    let lists = lists
        .iter()
        .filter_map(|list| picture.get(endpoint, *list, 0)?.items());
    let labels: Vec<_> = lists
        .flatten()
        .filter_map(|label| {
            let text = one_line(label.get(1)?.text()?)?;
            Some((label.get(0)?.text()?.to_lowercase(), text))
        })
        .collect();
    names
        .iter()
        .find_map(|name| labels.iter().find(|(label, _)| label == name))
        .map(|(_, text)| text.clone())
}

/// What its maker calls the part `endpoint`.
pub fn given(picture: &Picture, endpoint: u16) -> Option<String> {
    label(picture, endpoint, &[USER_LABELS, FIXED_LABELS])
}

/// The labels of older devices. Not those that somebody can change: the name
/// of an outlet would change with them.
fn labelled(picture: &Picture, outlets: &[u16]) -> Option<Vec<Name>> {
    if picture.number(0, BASIC, 21) >= Some(VERSION_1_3) {
        return None;
    }
    let labels = outlets
        .iter()
        .map(|outlet| label(picture, *outlet, &[FIXED_LABELS]));
    let labels: Vec<String> = labels.collect::<Option<_>>()?;
    let known: Option<Vec<Name>> = labels.iter().map(|label| Name::known(label)).collect();
    let is_channel = |name: &Name| matches!(name, Name::Channel(_));
    // All of them are numbers, or all are places. A mixture stays as it is.
    let known = known.filter(|names| {
        let channels = names.iter().filter(|name| is_channel(name)).count();
        channels == 0 || channels == names.len()
    });
    Some(known.unwrap_or_else(|| labels.into_iter().map(Name::Own).collect()))
}

/// The names of the outlets of a strip. All of them have one that tells them
/// apart, or none has.
pub fn outlets(picture: &Picture) -> BTreeMap<u16, Name> {
    if picture.is_bridge() {
        return BTreeMap::new();
    }
    let endpoints = picture.endpoints().into_iter();
    let is_outlet = |one: &u16| picture.is_own_thing(*one) && picture.kinds(*one).contains(&PLUG);
    let outlets: Vec<u16> = endpoints.filter(is_outlet).collect();
    if outlets.len() < 2 {
        return BTreeMap::new();
    }
    let each = |source: fn(&Picture, u16) -> Option<Name>| {
        let names = outlets.iter().map(|outlet| source(picture, *outlet));
        names.collect::<Option<Vec<Name>>>()
    };
    let sources: [&dyn Fn() -> Option<Vec<Name>>; 5] = [
        &|| each(place),
        &|| each(row_and_column),
        &|| labelled(picture, &outlets),
        &|| each(channel),
        &|| each(own_tag),
    ];
    let differ = |names: &Vec<Name>| {
        let sounds: BTreeSet<Name> = names.iter().map(Name::sound).collect();
        sounds.len() == names.len()
    };
    let names = sources
        .iter()
        .find_map(|source| source().filter(differ))
        .unwrap_or_default();
    outlets.into_iter().zip(names).collect()
}

/// The outlet of a strip that `endpoint` belongs to, if they have names: it is
/// one, it is a part of one, or it measures exactly one.
pub fn outlet_of(picture: &Picture, names: &BTreeMap<u16, Name>, endpoint: u16) -> Option<u16> {
    const POWER_TOPOLOGY: u32 = 0x9C;
    const IS_A_SET: u32 = 0x04;
    let whole = picture.whole(endpoint);
    if names.contains_key(&whole) {
        return Some(whole);
    }
    let features: u32 = picture.number(endpoint, POWER_TOPOLOGY, FEATURES)?;
    let measured = picture.get(endpoint, POWER_TOPOLOGY, 0)?.items()?;
    let [measured] = measured else { return None };
    let measured = Value::number(measured)?;
    let is_it =
        features & IS_A_SET != 0 && picture.is_own_thing(endpoint) && names.contains_key(&measured);
    is_it.then_some(measured)
}
