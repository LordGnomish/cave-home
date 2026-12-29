// SPDX-License-Identifier: Apache-2.0
//! What a device has said about itself, all of it.

use super::tell::known;
use super::things::{LOCKS, SWITCHES};
use crate::im::{Attribute, AttributePath, AttributeReport};
use crate::tlv::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The clusters that say what a device is.
pub const DESCRIPTOR: u32 = 0x1D;
pub const BASIC: u32 = 0x28;
pub const BRIDGED: u32 = 0x39;

/// The features of a cluster, and the commands it understands: attributes that
/// every cluster has (7.13).
pub const FEATURES: u32 = 0xFFFC;
pub const COMMANDS: u32 = 0xFFF9;

/// The kinds of endpoints that are not a thing themselves.
const ROOT: u32 = 0x16;
const AGGREGATOR: u32 = 0x0E;
const BRIDGED_NODE: u32 = 0x13;

/// How many attributes are kept of one device, and how many things in a list. A
/// bridge with 200 lamps has 15000 of them.
const MOST_ATTRIBUTES: usize = 50_000;
const LONGEST_LIST: usize = 5_000;

/// How much is kept of what a device could not say.
const MOST_OPEN: usize = 1000;
/// So many can be above a part, each of them a part of the next. A device in which
/// more of them list the same one contradicts itself.
const DEEPEST: usize = 16;
/// For how much a device can be asked at once: every one understands nine (2.11).
const IN_ONE_QUESTION: usize = 9;

/// What a device answers when it does not have something, or does not show it to
/// us: the access (also by a rule of its maker), the endpoint, the attribute or
/// the cluster (8.10).
const IS_NOT_THERE: [u8; 5] = [0x7E, 0x7F, 0x86, 0x9D, 0xC3];
/// What it answers when it cannot say something now, and can later: it has no
/// room for it, it takes too long, or it is busy.
const NOT_NOW: [u8; 3] = [0x89, 0x94, 0x9C];
/// How often it is asked for something in one session. Many bridges have what
/// they can never say, and a device with a battery wakes up for a question.
const MOST_QUESTIONS: u8 = 8;

/// Whether `at` says what the device is made of: its parts and their kinds, who
/// has made it, and what its locks and buttons can do.
fn is_about_parts(at: Attribute) -> bool {
    match at.cluster {
        DESCRIPTOR => [0, 3].contains(&at.attribute),
        BASIC | BRIDGED => [2, 3].contains(&at.attribute),
        SWITCHES | LOCKS => at.attribute == FEATURES,
        _ => false,
    }
}

/// Whether `at` says what there is, how it is called, or what belongs together.
const fn is_about_all(at: Attribute) -> bool {
    matches!(at.cluster, DESCRIPTOR | BASIC | BRIDGED) || at.attribute >= COMMANDS
}

/// Whether `reports` leaves open what the device is made of. Whoever took it for
/// an answer would remove what the device has. Its parts and their kinds have to
/// be said, whatever the reason is that they are not. Of the rest, what it can
/// never say, or not why, leaves nothing open: the others are there.
pub fn is_incomplete(reports: &[AttributeReport]) -> bool {
    let is_open = |report: &AttributeReport| {
        let status = report.value.as_ref().err();
        status.is_some_and(|status| {
            if report.at.cluster == DESCRIPTOR {
                !IS_NOT_THERE.contains(status)
            } else {
                NOT_NOW.contains(status)
            }
        })
    };
    let mut reports = reports.iter();
    reports.any(|report| is_about_parts(report.at) && is_open(report))
}

#[derive(Debug, Clone, Default)]
pub struct Picture {
    all: BTreeMap<Attribute, Value>,
    /// What it has and could not say, and how often it was asked for that.
    open: BTreeMap<Attribute, u8>,
    /// The endpoints that are a part of something, and the one that stands for
    /// the whole.
    wholes: BTreeMap<u16, u16>,
    /// In which mode each thermostat was last when it was not off.
    last_modes: BTreeMap<u16, u8>,
}

/// A word from a list that says what an endpoint is, or which one of several
/// (`TagList`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    /// Whether the list is one of the maker, which nobody else knows.
    pub is_own: bool,
    pub list: u32,
    pub word: u32,
    pub text: Option<String>,
}

/// What has changed in a picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Changes {
    /// What these endpoints say, and nothing about what there is.
    Of(BTreeSet<u16>),
    All,
}

impl Changes {
    fn add(&mut self, at: Attribute) {
        if is_about_all(at) {
            *self = Self::All;
        } else if let Self::Of(endpoints) = self {
            endpoints.insert(at.endpoint);
        }
    }
}

impl Picture {
    /// Take in what the device says. Returns what is new.
    pub fn take(&mut self, reports: Vec<AttributeReport>) -> Changes {
        let mut changes = Changes::Of(BTreeSet::new());
        for report in reports {
            let is_open = report
                .value
                .as_ref()
                .is_err_and(|status| !IS_NOT_THERE.contains(status));
            if !is_open {
                self.open.remove(&report.at);
            } else if self.open.len() < MOST_OPEN {
                self.open.entry(report.at).or_default();
            }
            let value = match report.value {
                Ok(value) => value,
                // It does not have it. What it has told before stays.
                Err(status) if IS_NOT_THERE.contains(&status) => continue,
                // It has it, and cannot say at the moment how it is.
                Err(_) if self.all.contains_key(&report.at) => continue,
                Err(_) => Value::Null,
            };
            if report.is_added {
                if let Some(Value::Array(items)) = self.all.get_mut(&report.at) {
                    if items.len() < LONGEST_LIST {
                        items.push(value);
                        changes.add(report.at);
                    }
                }
                continue;
            }
            if self.all.get(&report.at) == Some(&value) {
                continue;
            }
            if self.all.len() < MOST_ATTRIBUTES || self.all.contains_key(&report.at) {
                if let Some(mode) = mode_in(report.at, &value) {
                    self.last_modes.insert(report.at.endpoint, mode);
                }
                // An entity can hang on whether something is there.
                match self.all.insert(report.at, value) {
                    Some(before) if before != Value::Null => changes.add(report.at),
                    _ => changes = Changes::All,
                }
            }
        }
        if changes == Changes::All {
            self.wholes = self.find_wholes();
        }
        changes
    }

    /// The device says everything again. What it had before and does not say
    /// any more it has not got any more. What it did is still what it did.
    pub fn begin_again(&mut self) {
        *self = Self {
            last_modes: std::mem::take(&mut self.last_modes),
            ..Self::default()
        };
    }

    /// In which mode the thermostat `endpoint` was last when it was not off.
    pub fn last_mode(&self, endpoint: u16) -> Option<u8> {
        self.last_modes.get(&endpoint).copied()
    }

    /// Whether there is something the device could not say that is still worth
    /// a question.
    pub fn is_open(&self) -> bool {
        self.open.values().any(|asked| *asked < MOST_QUESTIONS)
    }

    /// What to ask the device for next, as much of it as fits into one question,
    /// and whether everything has had its turn with that.
    pub fn next_questions(&mut self) -> (Vec<AttributePath>, bool) {
        let fewest = self.open.values().min().copied().unwrap_or_default();
        let is_next = |asked: &u8| *asked == fewest && fewest < MOST_QUESTIONS;
        let mut paths = Vec::new();
        for (at, asked) in self.open.iter_mut().filter(|(_, asked)| is_next(asked)) {
            if paths.len() == IN_ONE_QUESTION {
                return (paths, false);
            }
            *asked += 1;
            paths.push(AttributePath::from(*at));
        }
        (paths, true)
    }

    /// What the device was asked for and still does not say is not known any
    /// more, whatever it was before: a lock that was locked can be open. Returns
    /// what is new.
    pub fn let_go(&mut self) -> Changes {
        let mut changes = Changes::Of(BTreeSet::new());
        for (at, _) in self.open.iter().filter(|(_, asked)| **asked > 0) {
            // What there is does not go by itself.
            if is_about_all(*at) {
                continue;
            }
            let value = self.all.get_mut(at);
            if let Some(value) = value.filter(|value| **value != Value::Null) {
                *value = Value::Null;
                changes.add(*at);
            }
        }
        changes
    }

    /// Whether the device has not said what `endpoint` can do, or who has made
    /// it. Then nobody knows whether something of it has gone.
    pub fn is_unsure(&self, endpoint: u16) -> bool {
        let mut open = self.open.keys();
        open.any(|at| at.endpoint == endpoint && is_about_parts(*at))
    }

    /// Whether the device has said nothing yet.
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    pub fn get(&self, endpoint: u16, cluster: u32, attribute: u32) -> Option<&Value> {
        self.all.get(&Attribute {
            endpoint,
            cluster,
            attribute,
        })
    }

    pub fn number<N: TryFrom<i128>>(
        &self,
        endpoint: u16,
        cluster: u32,
        attribute: u32,
    ) -> Option<N> {
        self.get(endpoint, cluster, attribute)?.number()
    }

    /// A text as one short line, `None` if there is nothing in it.
    pub fn line(&self, endpoint: u16, cluster: u32, attribute: u32) -> Option<String> {
        one_line(self.get(endpoint, cluster, attribute)?.text()?)
    }

    /// The numbers in a list, or the first ones of the structures in it.
    fn numbers<N: TryFrom<i128>>(&self, endpoint: u16, attribute: u32) -> Vec<N> {
        let items = self.get(endpoint, DESCRIPTOR, attribute);
        let items = items.and_then(Value::items).unwrap_or_default();
        let number = |item: &Value| item.get(0).unwrap_or(item).number();
        items.iter().filter_map(number).collect()
    }

    /// What kinds of things `endpoint` says it is.
    pub fn kinds(&self, endpoint: u16) -> Vec<u32> {
        self.numbers(endpoint, 0)
    }

    pub fn parts(&self, endpoint: u16) -> Vec<u16> {
        self.numbers(endpoint, 3)
    }

    /// The endpoints the device has now. A bridge may have had others before.
    pub fn endpoints(&self) -> BTreeSet<u16> {
        self.parts(0).into_iter().chain([0]).collect()
    }

    pub fn is_bridged(&self, endpoint: u16) -> bool {
        self.kinds(endpoint).contains(&BRIDGED_NODE)
    }

    /// Whether the device has others behind it.
    pub fn is_bridge(&self) -> bool {
        let mut endpoints = self.endpoints().into_iter();
        endpoints.any(|endpoint| self.kinds(endpoint).contains(&AGGREGATOR))
    }

    /// The endpoint that stands for the thing `endpoint` is a part of, which is
    /// itself for most (`get_compose_parent` of Home Assistant).
    pub fn whole(&self, endpoint: u16) -> u16 {
        self.wholes.get(&endpoint).copied().unwrap_or(endpoint)
    }

    /// The endpoints that belong to `whole`, without itself.
    pub fn parts_of(&self, whole: u16) -> Vec<u16> {
        let parts = self.wholes.iter().filter(|(_, top)| **top == whole);
        parts.map(|(part, _)| *part).collect()
    }

    /// All endpoints that have this attribute.
    pub fn with(&self, (cluster, attribute): (u32, u32)) -> impl Iterator<Item = u16> {
        let endpoints = self.endpoints().into_iter();
        endpoints.filter(move |one| self.get(*one, cluster, attribute).is_some())
    }

    /// See [`whole`](Self::whole). An endpoint may list all that is below it or
    /// only what is next, so the closest of those that list a part is the one
    /// that lists none of the others (`_derive_endpoint_parents` of the client
    /// of Home Assistant).
    fn find_wholes(&self) -> BTreeMap<u16, u16> {
        let there = self.endpoints();
        let mut families: BTreeMap<u16, BTreeSet<u16>> = BTreeMap::new();
        let mut listed_by: BTreeMap<u16, BTreeSet<u16>> = BTreeMap::new();
        for endpoint in &there {
            let parts = self.parts(*endpoint).into_iter();
            let family: BTreeSet<u16> = parts
                .filter(|part| part != endpoint && there.contains(part))
                .collect();
            for part in &family {
                listed_by.entry(*part).or_default().insert(*endpoint);
            }
            families.insert(*endpoint, family);
        }
        let mut above: BTreeMap<u16, u16> = BTreeMap::new();
        for (part, listing) in &listed_by {
            // The closest ones have the smallest families.
            let mut near: Vec<&u16> = listing.iter().collect();
            near.sort_by_key(|one| families.get(one).map(BTreeSet::len));
            near.truncate(DEEPEST);
            let mut listing: Vec<_> = near
                .iter()
                .filter_map(|one| {
                    let family = families.get(one)?;
                    let others = near.iter().filter(|other| family.contains(other));
                    Some((others.count(), family.len(), **one))
                })
                .collect();
            listing.sort_unstable();
            // Nobody is a part of himself, whatever the lists say.
            let closest = listing
                .into_iter()
                .map(|(.., one)| one)
                .find(|one| !way_up(&above, *one).any(|one| one == *part));
            above.extend(closest.map(|closest| (*part, closest)));
        }
        // What is next to the root or behind a bridge stands for itself.
        above.retain(|_, above| {
            let kinds = self.kinds(*above);
            *above != 0 && !kinds.contains(&ROOT) && !kinds.contains(&AGGREGATOR)
        });
        let top = |part: &u16| Some((*part, way_up(&above, *part).last()?));
        above.keys().filter_map(top).collect()
    }

    /// Whether `endpoint` belongs to a device behind this one, and to which.
    pub fn bridged(&self, endpoint: u16) -> Option<u16> {
        let whole = self.whole(endpoint);
        self.is_bridged(whole).then_some(whole)
    }

    /// Whether `endpoint` is something of the device itself, and neither its
    /// root nor a part of something else.
    pub fn is_own_thing(&self, endpoint: u16) -> bool {
        endpoint != 0 && self.whole(endpoint) == endpoint && !self.is_bridged(endpoint)
    }

    /// The words that say more about `endpoint`.
    pub fn tags(&self, endpoint: u16) -> Vec<Tag> {
        let tag = |tag: &Value| {
            Some(Tag {
                is_own: tag.get(0).is_some_and(|maker| *maker != Value::Null),
                list: tag.get(1)?.number()?,
                word: tag.get(2)?.number()?,
                text: tag.get(3).and_then(Value::text).and_then(one_line),
            })
        };
        let tags = self.get(endpoint, DESCRIPTOR, 4).and_then(Value::items);
        tags.unwrap_or_default().iter().filter_map(tag).collect()
    }

    /// The room `whole` is in, if its bridge knows exactly one
    /// (`get_suggested_area` of Home Assistant).
    pub fn room(&self, whole: u16) -> Option<String> {
        const ACTIONS: u32 = 0x25;
        const IS_ROOM: u8 = 1;
        let mut ids = self.parts_of(whole);
        ids.push(whole);
        let is_here = |id: &Value| id.number().is_some_and(|id: u16| ids.contains(&id));
        let endpoints = self.endpoints().into_iter();
        let lists = endpoints.filter_map(|one| self.get(one, ACTIONS, 1)?.items());
        let rooms = lists.flatten().filter(|list| {
            let kind = list.get(2).and_then(Value::number);
            let members = list.get(3).and_then(Value::items).unwrap_or_default();
            kind == Some(IS_ROOM) && members.iter().any(is_here)
        });
        let names: BTreeSet<String> = rooms
            .filter_map(|room| one_line(room.get(1)?.text()?))
            .collect();
        let mut names = names.into_iter();
        names.next().filter(|_| names.next().is_none())
    }
}

/// `endpoint` and everything it is a part of, from the bottom to the top.
fn way_up(above: &BTreeMap<u16, u16>, endpoint: u16) -> impl Iterator<Item = u16> {
    std::iter::successors(Some(endpoint), |one| above.get(one).copied())
}

/// The mode in `value`, if `at` is where a thermostat says it and it is not
/// off, nor one that the home has no word for.
fn mode_in(at: Attribute, value: &Value) -> Option<u8> {
    let is_mode = (at.cluster, at.attribute) == (0x201, 0x1C);
    let is_on = |mode: &u8| *mode != 0 && known(*mode).is_some();
    value.number().filter(|mode| is_mode && is_on(mode))
}

/// How many characters of a name are kept. A page breaks a name into lines
/// however long it is, and with this one a tile is still a tile among others.
const LONGEST: usize = 64;

/// `text` without line breaks and other characters that are no text, cut to
/// [`LONGEST`]. `None` if nothing is left.
pub fn one_line(text: &str) -> Option<String> {
    let text = text.replace(char::is_control, " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let line: String = words.join(" ").chars().take(LONGEST).collect();
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device can add to a list for ever, and it is not kept for ever.
    #[test]
    fn a_list_has_an_end() {
        let at = Attribute {
            endpoint: 1,
            cluster: 2,
            attribute: 3,
        };
        let report = |value, is_added| AttributeReport {
            at,
            value: Ok(value),
            is_added,
        };
        let mut picture = Picture::default();
        assert_eq!(
            picture.take(vec![report(Value::Array(vec![]), false)]),
            Changes::All
        );
        let more = || report(Value::from(1_u8), true);
        let one = Changes::Of([1].into());
        let taken = picture.take((0..LONGEST_LIST).map(|_| more()).collect());
        assert_eq!(taken, one);
        assert_eq!(picture.take(vec![more()]), Changes::Of([].into()));
        let items = picture.get(1, 2, 3).and_then(Value::items);
        assert_eq!(items.map(<[Value]>::len), Some(LONGEST_LIST));
    }

    /// Without an answer the home would remove what it knows of the device. What
    /// the device does not have is an answer.
    #[test]
    fn what_a_device_is_made_of_has_to_be_said() {
        let is_open = |cluster, attribute, status| {
            is_incomplete(&[AttributeReport {
                at: Attribute {
                    endpoint: 1,
                    cluster,
                    attribute,
                },
                value: Err(status),
                is_added: false,
            }])
        };
        let of_parts = [
            (DESCRIPTOR, 0),
            (DESCRIPTOR, 3),
            (BASIC, 2),
            (BRIDGED, 3),
            (LOCKS, FEATURES),
            (SWITCHES, FEATURES),
        ];
        for (cluster, attribute) in of_parts {
            for status in NOT_NOW {
                assert!(is_open(cluster, attribute, status), "{cluster} {status}");
            }
            // What it says when it does not know itself why. That can be so for
            // the first minute after a power cut, and nothing goes for it.
            let decides = cluster == DESCRIPTOR;
            assert_eq!(is_open(cluster, attribute, 0x01), decides, "{cluster}");
            for status in IS_NOT_THERE {
                assert!(!is_open(cluster, attribute, status), "{cluster} {status}");
            }
        }
        for (cluster, attribute) in [(6, 0), (LOCKS, 0), (DESCRIPTOR, 1)] {
            assert!(!is_open(cluster, attribute, 0x9C), "{cluster}");
        }
    }

    /// If everything is a part of everything, nobody looks at all of it for minutes. It
    /// takes a second or two here, and it was fifty.
    #[test]
    fn a_device_that_contradicts_itself_is_soon_done_with() {
        let all: Vec<Value> = (1..=800_u16).map(Value::from).collect();
        let lists_all = |endpoint| AttributeReport {
            at: Attribute {
                endpoint,
                cluster: DESCRIPTOR,
                attribute: 3,
            },
            value: Ok(Value::Array(all.clone())),
            is_added: false,
        };
        let begun = std::time::Instant::now();
        let mut picture = Picture::default();
        assert_eq!(
            picture.take((0..=800).map(lists_all).collect()),
            Changes::All
        );
        assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
    }

    /// The status 0x9D came with Matter 1.4: the device has it, and its maker
    /// has decided that we may not see it.
    #[test]
    fn what_we_may_not_see_is_not_there() {
        let at = Attribute {
            endpoint: 1,
            cluster: LOCKS,
            attribute: FEATURES,
        };
        let report = AttributeReport {
            at,
            value: Err(0x9D),
            is_added: false,
        };
        assert!(!is_incomplete(std::slice::from_ref(&report)));
        let mut picture = Picture::default();
        assert_eq!(picture.take(vec![report]), Changes::Of([].into()));
        assert!(!picture.is_open());
        assert!(picture.get(1, LOCKS, FEATURES).is_none());
    }

    /// It is asked for until it is said, or until it turns out not to be there.
    #[test]
    fn what_a_device_could_not_say_is_open() {
        let at = |attribute| Attribute {
            endpoint: 1,
            cluster: 6,
            attribute,
        };
        let report = |attribute, value| AttributeReport {
            at: at(attribute),
            value,
            is_added: false,
        };
        let mut picture = Picture::default();
        picture.take((0..20).map(|one| report(one, Err(0x9C))).collect());
        picture.take(vec![report(0, Ok(Value::Bool(true))), report(1, Err(0x86))]);
        let some = |from: u32, to: u32| -> Vec<AttributePath> {
            (from..to).map(|one| at(one).into()).collect()
        };
        // Everything has its turn before anything has a second one.
        assert_eq!(picture.next_questions(), (some(2, 11), false));
        assert_eq!(picture.next_questions(), (some(11, 20), true));
        assert_eq!(picture.next_questions(), (some(2, 11), false));
        picture.take((2..20).map(|one| report(one, Err(0x7F))).collect());
        assert!(!picture.is_open());
        assert_eq!(picture.next_questions(), (vec![], true));
    }

    #[test]
    fn a_device_is_not_asked_for_ever() {
        let at = Attribute {
            endpoint: 1,
            cluster: 6,
            attribute: 0,
        };
        let never = || {
            vec![AttributeReport {
                at,
                value: Err(0x01),
                is_added: false,
            }]
        };
        let mut picture = Picture::default();
        picture.take(never());
        let mut count = 0;
        while picture.is_open() {
            assert_eq!(picture.next_questions(), (vec![at.into()], true));
            picture.take(never());
            count += 1;
        }
        assert_eq!(count, 8);
        assert_eq!(picture.next_questions(), (vec![], true));
    }

    #[test]
    fn a_device_has_only_so_many_attributes() {
        let report = |attribute| AttributeReport {
            at: Attribute {
                endpoint: 1,
                cluster: 2,
                attribute,
            },
            value: Ok(Value::from(attribute)),
            is_added: false,
        };
        let mut picture = Picture::default();
        let most = u32::try_from(MOST_ATTRIBUTES).unwrap_or(u32::MAX);
        assert_eq!(picture.take((0..most).map(report).collect()), Changes::All);
        assert_eq!(picture.take(vec![report(most)]), Changes::Of([].into()));
        assert!(picture.get(1, 2, most).is_none());
    }
}
