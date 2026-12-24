// SPDX-License-Identifier: Apache-2.0
//! From a sentence to what it means in this home.

use super::can::{Task, can, degrees, knows};
use super::kinds::{Count, Is, Kind, is_first_part, kind_in};
use super::sentences::{Act, Meaning, Question, asks_nicely, sentences, suits};
use super::tokens::{forms, number_in, tokens};
use super::{Call, House, Thing};
use crate::label::Lang;
use crate::matcher::fits;
use std::collections::{BTreeMap, BTreeSet};

/// What a sentence means in a home. The ids are those of entities.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// This is to be done.
    Do(Plan),
    /// This is to be done when somebody has said yes: a door, a gate or a
    /// garage opens, or something closes that has not said that it is a blind.
    AskFirst(Plan),
    /// This is the answer to a question.
    Told(Vec<Told>),
    /// It could be any of these, so nothing is done.
    Which(Vec<String>),
    /// These are meant, and none of them can do that.
    CannotDo(Vec<String>),
    /// These are meant, and none of them answers.
    OutOfReach(Vec<String>),
    /// There is nothing of that kind where somebody has looked for it.
    NoneThere,
    /// Nothing is done.
    NotUnderstood,
}

/// What is to be done.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// One for each service and what it is told.
    pub calls: Vec<Call>,
    /// The ones that do something.
    pub things: Vec<String>,
    /// The ones that are meant as well and do not answer.
    pub out_of_reach: Vec<String>,
}

/// What a thing says.
#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    /// Whether it is so. `None`: it has not said.
    Is { thing: String, so: Option<bool> },
    /// How warm it is there, and the unit.
    Warm {
        thing: String,
        degrees: f64,
        unit: String,
    },
}

/// No wish has more words than this. Every way to divide them is tried, and there
/// are ever more of those the longer a text is.
const MOST_WORDS: usize = 40;

/// The things that a sentence is about.
struct Meant<'h> {
    things: Vec<&'h Thing>,
    /// Somebody has said one of them, or some, and not which.
    is_open: bool,
    /// Somebody has said a blind, and these have not said that they are one.
    is_guess: bool,
}

/// How well a sentence fits, the best first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    /// It has the name of a thing in it.
    Name,
    /// It has the name of a kind in it, or only that of a room.
    Kind,
}

impl House {
    /// What `text` means in this home, in the language `lang`.
    #[must_use]
    pub fn hear(&self, text: &str, lang: Lang) -> Heard {
        let mut words = tokens(text, lang);
        for nicely in asks_nicely(lang) {
            if words.len() > nicely.len() && words.iter().zip(*nicely).all(|(a, b)| a == b) {
                words.drain(..nicely.len());
            }
        }
        if words.len() > MOST_WORDS {
            return Heard::NotUnderstood;
        }
        let names = Names::of(self, lang);
        let mut heard: Vec<(bool, Rank, Heard)> = Vec::new();
        for sentence in sentences(lang) {
            let suits = |slot: &str, said: &str| {
                let is_known = match slot {
                    "thing" => names.things.contains_key(said) || names.devices.contains_key(said),
                    "room" => names.rooms.contains_key(said),
                    _ => suits(slot, said, lang),
                };
                is_known.then(|| said.to_owned())
            };
            let Some(slots) = fits(&sentence.template, &words, &suits) else {
                continue;
            };
            let slots = Slots { slots, lang };
            let rank = match slots.get("thing") {
                Some(_) => Rank::Name,
                None => Rank::Kind,
            };
            let meant = match sentence.meaning {
                Meaning::Do(acts) => self.acts(&names, &slots, acts),
                Meaning::Tell(questions) => self.tells(&names, &slots, questions),
            };
            if let Some(meant) = meant {
                heard.push((!says_something(&meant), rank, meant));
            }
        }
        // What can be done comes before what cannot, and a name before a kind.
        let best = heard.iter().map(|(fails, rank, _)| (*fails, *rank)).min();
        let mut heard = heard
            .into_iter()
            .filter(|(fails, rank, _)| Some((*fails, *rank)) == best)
            .map(|(_, _, heard)| heard);
        let Some(first) = heard.next() else {
            return Heard::NotUnderstood;
        };
        // Two ways to read it, and they are not the same: nobody guesses.
        let others: Vec<Heard> = heard.filter(|heard| *heard != first).collect();
        if best.is_none_or(|(fails, _)| fails) || others.is_empty() {
            return first;
        }
        let all = std::iter::once(&first).chain(&others);
        let things: BTreeSet<String> = all.flat_map(things_of).collect();
        Heard::Which(things.into_iter().collect())
    }

    fn acts(&self, names: &Names<'_>, slots: &Slots, acts: &[Act]) -> Option<Heard> {
        let level = match slots.get("level") {
            Some(said) => Some(number_in(said, slots.lang)?),
            None => None,
        };
        let implied = match acts {
            [Act::Brighter | Act::Darker, ..] => Kind::Light,
            _ => Kind::Heating,
        };
        let task = |thing: &Thing| acts.iter().find_map(|act| can(thing, *act, level));
        let meant = self.meant(names, slots, implied, &|thing| task(thing).is_some())?;
        if meant.things.is_empty() {
            return Some(Heard::NoneThere);
        }
        let (there, away): (Vec<&Thing>, Vec<&Thing>) =
            meant.things.iter().partition(|thing| thing.is_there());
        let tasks: Vec<(&Thing, Task)> = there
            .iter()
            .filter_map(|thing| Some((*thing, task(thing)?)))
            .collect();
        if tasks.is_empty() {
            return Some(if there.is_empty() {
                Heard::OutOfReach(ids(&away))
            } else {
                Heard::CannotDo(ids(&there))
            });
        }
        if meant.is_open && tasks.len() > 1 {
            return Some(Heard::Which(ids(tasks.iter().map(|(thing, _)| thing))));
        }
        let asks = meant.is_guess || tasks.iter().any(|(_, task)| task.opens_entrance);
        let plan = Plan {
            things: ids(tasks.iter().map(|(thing, _)| thing)),
            calls: calls(&tasks),
            out_of_reach: ids(&away),
        };
        Some(if asks {
            Heard::AskFirst(plan)
        } else {
            Heard::Do(plan)
        })
    }

    fn tells(&self, names: &Names<'_>, slots: &Slots, questions: &[Question]) -> Option<Heard> {
        if questions == [Question::Warm] {
            return Some(self.warmth(names, slots));
        }
        let answer = |thing: &Thing| {
            let mut questions = questions.iter();
            questions.find_map(|question| knows(thing, *question))
        };
        let meant = self.meant(names, slots, Kind::Heating, &|thing| {
            answer(thing).is_some()
        })?;
        let told = |thing: &&Thing| {
            let thing_id = thing.entity_id.clone();
            Some(Told::Is {
                thing: thing_id,
                so: answer(thing)?.so(),
            })
        };
        let told: Vec<Told> = meant.things.iter().filter_map(told).collect();
        Some(match (told.is_empty(), meant.things.is_empty()) {
            (false, _) => Heard::Told(told),
            (true, true) => Heard::NoneThere,
            (true, false) => Heard::CannotDo(ids(&meant.things)),
        })
    }

    /// How warm it is in a room: what its thermometers say, or else its heating.
    fn warmth(&self, names: &Names<'_>, slots: &Slots) -> Heard {
        let there = |thing: &&Thing| slots.is_in_room(names, thing);
        let told = |domain: &str| -> Vec<Told> {
            let things = self.things.iter().filter(there);
            things
                .filter(|thing| thing.domain == domain)
                .filter_map(|thing| {
                    let (degrees, unit) = degrees(thing)?;
                    let thing = thing.entity_id.clone();
                    Some(Told::Warm {
                        thing,
                        degrees,
                        unit,
                    })
                })
                .collect()
        };
        let measured = told("sensor");
        let told = if measured.is_empty() {
            told("climate")
        } else {
            measured
        };
        if told.is_empty() {
            Heard::NoneThere
        } else {
            Heard::Told(told)
        }
    }

    /// The things that a sentence with `slots` in it is about. `is_able` says
    /// which can do what it wants; `implied` is the kind of a sentence that has
    /// only a room in it. `None` if it is no such sentence.
    fn meant<'h>(
        &'h self,
        names: &Names<'h>,
        slots: &Slots,
        implied: Kind,
        is_able: &dyn Fn(&Thing) -> bool,
    ) -> Option<Meant<'h>> {
        let kind = match slots.get("kind") {
            Some(said) => Some(slots.kind(names, said)?),
            None => None,
        };
        let there = |thing: &&Thing| slots.is_in_room(names, thing);
        if let Some(said) = slots.get("thing") {
            let of_kind = |thing: &&Thing| {
                kind.as_ref()
                    .is_none_or(|(kind, _, _)| kind.is(thing) != Is::No)
            };
            // The lamp called so, and only then what belongs to a device that is.
            let called = |names: &BTreeMap<String, Vec<&'h Thing>>| -> Vec<&'h Thing> {
                let things = names.get(said).into_iter().flatten().copied();
                things.filter(there).filter(of_kind).collect()
            };
            let (things, of_device) = (called(&names.things), called(&names.devices));
            let able = |things: &[&'h Thing]| -> Vec<&'h Thing> {
                things
                    .iter()
                    .copied()
                    .filter(|thing| is_able(thing))
                    .collect()
            };
            let (by_name, by_device) = (able(&things), able(&of_device));
            if !by_name.is_empty() {
                return Some(Meant {
                    is_open: by_name.len() > 1,
                    things: by_name,
                    is_guess: false,
                });
            }
            if !by_device.is_empty() {
                // All of one device: a strip of lamps is several.
                let device = |thing: &&Thing| thing.device.clone().map(|device| device.id);
                let first = by_device.first().and_then(device);
                return Some(Meant {
                    is_open: by_device.iter().any(|thing| device(thing) != first),
                    things: by_device,
                    is_guess: false,
                });
            }
            let all = if things.is_empty() { of_device } else { things };
            // Another sentence may fit: it is only the name of something else.
            return (!all.is_empty()).then_some(Meant {
                things: all,
                is_open: false,
                is_guess: false,
            });
        }
        let (kind, count, own_rooms) = kind.unwrap_or((implied, Count::One, None));
        let is_there = |thing: &&'h Thing| {
            let in_own = |rooms: &BTreeSet<&str>| {
                let room = thing.room.as_deref();
                room.is_some_and(|room| rooms.contains(room))
            };
            there(thing) && own_rooms.as_ref().is_none_or(in_own)
        };
        let of = |is: Is| -> Vec<&'h Thing> {
            let things = self.things.iter().filter(is_there);
            things.filter(|thing| kind.is(thing) == is).collect()
        };
        let (sure, unsaid) = (of(Is::Yes), of(Is::Unsaid));
        let is_guess = sure.is_empty() && !unsaid.is_empty();
        let things = if is_guess { unsaid } else { sure };
        // The contact of a door is a door, and does not lock.
        let able: Vec<&Thing> = things
            .iter()
            .copied()
            .filter(|thing| is_able(thing))
            .collect();
        let things = if able.is_empty() { things } else { able };
        let has_place = slots.get("room").is_some() || own_rooms.is_some();
        // "The lights", and they are in one room: those. All of the home only if
        // somebody says so.
        let in_rooms: BTreeSet<_> = things.iter().map(|thing| &thing.room).collect();
        let is_open = match count {
            _ if has_place => slots.rooms(names).is_some_and(|rooms| rooms.len() > 1),
            _ if slots.get("all").is_some() => false,
            Count::One => things.len() > 1,
            Count::Many => in_rooms.len() > 1,
        };
        Some(Meant {
            things,
            is_open,
            is_guess,
        })
    }
}

/// What stands in the places of a sentence.
struct Slots {
    slots: BTreeMap<String, String>,
    lang: Lang,
}

impl Slots {
    fn get(&self, slot: &str) -> Option<&str> {
        self.slots.get(slot).map(String::as_str)
    }

    /// The rooms that are called as somebody has said, if there is a room in the
    /// sentence.
    fn rooms<'n>(&self, names: &'n Names<'_>) -> Option<&'n BTreeSet<&'n str>> {
        names.rooms.get(self.get("room")?)
    }

    fn is_in_room(&self, names: &Names<'_>, thing: &Thing) -> bool {
        self.rooms(names).is_none_or(|rooms| {
            let room = thing.room.as_deref();
            room.is_some_and(|room| rooms.contains(room))
        })
    }

    /// The kind that `said` is the word for, and the rooms that a German word
    /// has in front. `None` if that is no room.
    fn kind<'h>(
        &self,
        names: &Names<'h>,
        said: &str,
    ) -> Option<(Kind, Count, Option<BTreeSet<&'h str>>)> {
        let (kind, count, first) = kind_in(said, self.lang)?;
        let Some(first) = first else {
            return Some((kind, count, None));
        };
        let called = names.rooms.iter();
        let rooms: BTreeSet<&str> = called
            .filter(|(room, _)| is_first_part(&first, room))
            .flat_map(|(_, ids)| ids.iter().copied())
            .collect();
        (!rooms.is_empty()).then_some((kind, count, Some(rooms)))
    }
}

/// What is called how, in every form of the language.
struct Names<'h> {
    rooms: BTreeMap<String, BTreeSet<&'h str>>,
    things: BTreeMap<String, Vec<&'h Thing>>,
    /// The things of a device, by the name of that.
    devices: BTreeMap<String, Vec<&'h Thing>>,
}

impl<'h> Names<'h> {
    fn of(house: &'h House, lang: Lang) -> Self {
        let mut names = Self {
            rooms: BTreeMap::new(),
            things: BTreeMap::new(),
            devices: BTreeMap::new(),
        };
        for room in &house.rooms {
            for form in room.names.iter().flat_map(|name| forms(name, lang)) {
                names.rooms.entry(form).or_default().insert(&room.id);
            }
        }
        for thing in &house.things {
            for form in forms(&thing.name, lang) {
                names.things.entry(form).or_default().push(thing);
            }
            let device = thing.device.iter();
            for form in device.flat_map(|device| forms(&device.name, lang)) {
                names.devices.entry(form).or_default().push(thing);
            }
        }
        names
    }
}

/// Whether something comes of `heard`.
const fn says_something(heard: &Heard) -> bool {
    matches!(
        heard,
        Heard::Do(_) | Heard::AskFirst(_) | Heard::Told(_) | Heard::Which(_)
    )
}

fn things_of(heard: &Heard) -> Vec<String> {
    match heard {
        Heard::Do(plan) | Heard::AskFirst(plan) => plan.things.clone(),
        Heard::Which(things) | Heard::CannotDo(things) | Heard::OutOfReach(things) => {
            things.clone()
        }
        Heard::Told(told) => told
            .iter()
            .map(|(Told::Is { thing, .. } | Told::Warm { thing, .. })| thing.clone())
            .collect(),
        Heard::NoneThere | Heard::NotUnderstood => Vec::new(),
    }
}

fn ids<'t>(things: impl IntoIterator<Item = &'t &'t Thing>) -> Vec<String> {
    let things = things.into_iter();
    things.map(|thing| thing.entity_id.clone()).collect()
}

/// One call for all that are told the same.
fn calls(tasks: &[(&Thing, Task)]) -> Vec<Call> {
    let mut calls: Vec<Call> = Vec::new();
    for (thing, task) in tasks {
        let call = task.call(&thing.domain, &thing.entity_id);
        let same = calls.iter_mut().find(|other| {
            (&other.domain, &other.service, &other.data)
                == (&call.domain, &call.service, &call.data)
        });
        match same {
            Some(same) => same.entities.extend(call.entities),
            None => calls.push(call),
        }
    }
    calls
}
