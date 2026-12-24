// SPDX-License-Identifier: Apache-2.0
//! What the tests share: the home of `tests/compared/home.json`, which runs, and
//! notes what its devices are asked for.

use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, Home, HomeConfig, NewEntity,
};
use cave_home_voice::Lang;
use cave_home_voice::home::{Call, Heard, Told};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

#[derive(Deserialize)]
struct Written {
    rooms: Vec<WrittenRoom>,
    things: Vec<WrittenThing>,
}

#[derive(Deserialize)]
struct WrittenRoom {
    id: String,
    /// The names of it by language, the one that is shown first.
    #[serde(flatten)]
    names: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct WrittenThing {
    id: String,
    room: String,
    state: String,
    attributes: Attributes,
    #[serde(flatten)]
    names: BTreeMap<String, String>,
}

/// A new folder, removed when the test is over.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A device that notes what it is asked for.
struct Notes(String, UnboundedSender<(String, Command)>);

impl Control for Notes {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let noted = self.1.send((self.0.clone(), command));
        Box::pin(async move {
            noted.map_err(|_| ControlError::Unreachable("the test is over".to_owned()))
        })
    }
}

/// A home that runs, and what its devices are asked for.
pub struct Family {
    pub home: Home,
    pub asked: UnboundedReceiver<(String, Command)>,
    notes: UnboundedSender<(String, Command)>,
    _scratch: Scratch,
}

impl Family {
    /// A home with nothing in it.
    pub fn new() -> Result<Self, TestError> {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-voice-test-{}-{number}", std::process::id());
        let scratch = Scratch(std::env::temp_dir().join(name));
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&scratch.0);
        std::fs::create_dir_all(&scratch.0)?;
        let (notes, asked) = unbounded_channel();
        Ok(Self {
            home: Home::start(HomeConfig {
                data_dir: scratch.0.clone(),
            })?,
            asked,
            notes,
            _scratch: scratch,
        })
    }

    /// The home of `home.json`, whose names are those of `lang`.
    pub fn speaking(lang: Lang) -> Result<Self, TestError> {
        let family = Self::new()?;
        let written: Written = serde_json::from_str(include_str!("../compared/home.json"))?;
        let areas = family.home.areas();
        for room in &written.rooms {
            assert_eq!(areas.create(&room.id)?.id, room.id);
            let names = room.names.get(lang.code()).ok_or("a room without a name")?;
            let (name, others) = names.split_first().ok_or("a room without a name")?;
            areas.rename(&room.id, name)?;
            areas.set_other_names(&room.id, others.iter().map(String::as_str))?;
        }
        for thing in written.things {
            let (domain, id) = thing.id.split_once('.').ok_or("no id")?;
            family.add(domain, id, &thing.state, thing.attributes)?;
            let entities = family.home.entities();
            let name = thing
                .names
                .get(lang.code())
                .ok_or("a thing without a name")?;
            entities.rename(&thing.id, Some(name))?;
            entities.set_area(&thing.id, Some(&thing.room))?;
        }
        Ok(family)
    }

    /// Add something called `name` that has said how it is. Returns its id.
    pub fn add(
        &self,
        domain: &str,
        name: &str,
        state: &str,
        attributes: Attributes,
    ) -> Result<String, TestError> {
        let entity = NewEntity {
            platform: "test".to_owned(),
            unique_id: name.to_owned(),
            domain: domain.to_owned(),
            name: name.to_owned(),
            device: None,
        };
        self.add_entity(entity, state, attributes)
    }

    pub fn add_entity(
        &self,
        entity: NewEntity,
        state: &str,
        attributes: Attributes,
    ) -> Result<String, TestError> {
        let told = Notes(entity.name.clone(), self.notes.clone());
        let id = self.home.add_entity(entity, Some(Arc::new(told)))?;
        self.home.report(&id, state, attributes)?;
        Ok(id)
    }

    /// Everything the devices have been asked for since the last time.
    pub fn asked(&mut self) -> Vec<String> {
        let mut asked = Vec::new();
        while let Ok((name, command)) = self.asked.try_recv() {
            asked.push(format!("{name}: {command:?}"));
        }
        asked.sort();
        asked
    }
}

/// Attributes of a state.
pub fn attributes<const N: usize>(pairs: [(&str, serde_json::Value); N]) -> Attributes {
    pairs
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// `heard` in one line, as `said.json` has it.
pub fn in_short(heard: &Heard) -> String {
    let calls = |calls: &[Call]| {
        let calls = calls.iter().map(|call| {
            let mut things = call.entities.clone();
            things.sort();
            let data = call
                .data
                .iter()
                .map(|(name, value)| format!("{name}={value}"));
            let service = format!("{}.{}", call.domain, call.service);
            let words: Vec<String> = std::iter::once(service).chain(things).chain(data).collect();
            words.join(" ")
        });
        calls.collect::<Vec<_>>().join(", ")
    };
    match heard {
        Heard::Do(plan) => calls(&plan.calls),
        Heard::AskFirst(plan) => format!("ask first: {}", calls(&plan.calls)),
        Heard::Told(told) => {
            let told = told.iter().map(|told| match told {
                Told::Is { thing, so } => {
                    let so = so.map_or("unknown", |so| if so { "yes" } else { "no" });
                    format!("{thing} {so}")
                }
                Told::Warm {
                    thing,
                    degrees,
                    unit,
                } => format!("{thing} {degrees} {unit}"),
            });
            format!("told: {}", told.collect::<Vec<_>>().join(", "))
        }
        Heard::Which(things) => format!("which: {}", things.join(" ")),
        Heard::CannotDo(things) => format!("cannot: {}", things.join(" ")),
        Heard::OutOfReach(things) => format!("out of reach: {}", things.join(" ")),
        Heard::NoneThere => "none there".to_owned(),
        Heard::NotUnderstood => "not understood".to_owned(),
    }
}
