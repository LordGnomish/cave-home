// SPDX-License-Identifier: Apache-2.0
//! The old form of a group, `group:`, which has things of every kind in it and is
//! `on` or `off`, or `home` or `not_home` if all of them are people
//! (`components/group/{entity,registry}.py`).

use super::{Member, Mode, Shown, is_true};
use cave_home_hub::{Attributes, State};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// What there is to say about the things of one domain.
struct Words {
    domain: &'static str,
    /// The states that count as on.
    on: &'static [&'static str],
    /// What a group of them is when it is on, and when it is not.
    group: Pair,
}

/// Two words that belong together, for on and off.
pub type Pair = (&'static str, &'static str);

const ON_OFF: Pair = ("on", "off");
const HOME: Pair = ("home", "not_home");

const WORDS: [Words; 10] = [
    Words {
        domain: "alarm_control_panel",
        on: &[
            "on",
            "armed_away",
            "armed_custom_bypass",
            "armed_home",
            "armed_night",
            "armed_vacation",
            "triggered",
        ],
        group: ON_OFF,
    },
    Words {
        domain: "climate",
        on: &["on", "heat", "cool", "heat_cool", "auto", "fan_only"],
        group: ON_OFF,
    },
    Words {
        domain: "cover",
        on: &["open"],
        group: ("open", "closed"),
    },
    Words {
        domain: "device_tracker",
        on: &["home"],
        group: HOME,
    },
    Words {
        domain: "lock",
        on: &["locking", "open", "opening", "unlocked", "unlocking"],
        group: ("unlocked", "locked"),
    },
    Words {
        domain: "media_player",
        on: &["on", "paused", "playing", "idle"],
        group: ON_OFF,
    },
    Words {
        domain: "person",
        on: &["home"],
        group: HOME,
    },
    Words {
        domain: "plant",
        on: &["problem"],
        group: ("problem", "ok"),
    },
    Words {
        domain: "vacuum",
        on: &["on", "cleaning", "returning", "error"],
        group: ON_OFF,
    },
    Words {
        domain: "water_heater",
        on: &[
            "on",
            "eco",
            "electric",
            "performance",
            "high_demand",
            "heat_pump",
            "gas",
        ],
        group: ON_OFF,
    },
];

/// A group of these says nothing about them.
const LEFT_OUT: [&str; 3] = ["air_quality", "sensor", "weather"];

fn domain(id: &str) -> &str {
    id.split_once('.').map_or(id, |(domain, _)| domain)
}

/// The words of a group of things of `domain`, `None` if it is of groups.
pub fn pair(domain: &str) -> Option<Pair> {
    let words = WORDS.iter().find(|words| words.domain == domain);
    words
        .map(|words| words.group)
        .or_else(|| (domain != "group").then_some(ON_OFF))
}

/// A group in the old form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Old {
    pub mode: Mode,
    /// The words that all of its members have in common, also through the groups
    /// among them.
    pub words: Option<Pair>,
    /// Where it stands among the others.
    pub order: usize,
    /// Whether a service has made it, and not the file.
    pub is_made: bool,
}

/// What such a group has seen of its members.
#[derive(Debug, Default)]
pub struct Seen {
    members: BTreeMap<String, (bool, bool)>,
    /// Which words for on there are among them.
    on: BTreeSet<String>,
    is_assumed: bool,
    state: Option<String>,
}

impl Seen {
    fn see_one(&mut self, state: &State) {
        let words = WORDS.iter().find(|words| words.domain == state.domain);
        let is_on = if let Some(words) = words {
            self.on
                .extend(words.on.iter().map(|word| (*word).to_owned()));
            words.on.contains(&state.state.as_str())
        } else {
            // Another group, or something that is on or off.
            let mut pairs = WORDS.iter().map(|words| words.group);
            let is_either = |(on, off): &Pair| state.state == *on || state.state == *off;
            let pair = pairs.find(is_either).unwrap_or(ON_OFF);
            self.on.extend(is_either(&pair).then(|| pair.0.to_owned()));
            state.state == pair.0
        };
        let is_assumed = is_true(state.attributes.get("assumed_state"));
        self.members
            .insert(state.entity_id.clone(), (is_on, is_assumed));
    }

    fn all_anew(&mut self, members: &[Member]) {
        self.members.clear();
        self.on.clear();
        let there = members.iter().filter_map(|(_, state)| state.as_ref());
        for state in there.filter(|state| !LEFT_OUT.contains(&state.domain.as_str())) {
            self.see_one(state);
        }
    }

    /// What the group `old` shows. `changed` is the member that is not as it was,
    /// `None` if the group itself is new.
    pub fn see(&mut self, old: &Old, members: &[Member], changed: Option<&str>) -> Shown {
        let changed = changed.filter(|id| !LEFT_OUT.contains(&domain(id)));
        let new = members.iter().find(|(id, _)| Some(id.as_str()) == changed);
        let new = new.and_then(|(_, state)| state.as_ref());
        match new {
            Some(new) => self.see_one(new),
            None => self.all_anew(members),
        }
        if !self.members.is_empty() {
            let is_new_assumed = new.map(|new| is_true(new.attributes.get("assumed_state")));
            let assumed = self.members.values().map(|(_, is_assumed)| *is_assumed);
            self.is_assumed = match is_new_assumed {
                Some(true) => true,
                Some(false) if !self.is_assumed => false,
                _ => old.mode.of(assumed),
            };
            self.state = self.word(old);
        }
        let mut attributes = Attributes::new();
        let ids: Vec<&String> = members.iter().map(|(id, _)| id).collect();
        attributes.insert("entity_id".to_owned(), json!(ids));
        attributes.insert("order".to_owned(), json!(old.order));
        for (name, is_so) in [("auto", old.is_made), ("assumed_state", self.is_assumed)] {
            if is_so {
                attributes.insert(name.to_owned(), json!(true));
            }
        }
        Shown {
            is_available: true,
            state: self.state.clone(),
            attributes,
        }
    }

    fn word(&self, old: &Old) -> Option<String> {
        let only = self.on.first()?;
        let on = match old.words {
            _ if self.on.len() == 1 && old.words.is_none() => only.as_str(),
            Some((on, _)) => on,
            None => "on",
        };
        let off = old.words.map_or("off", |(_, off)| off);
        let is_on = old.mode.of(self.members.values().map(|(is_on, _)| *is_on));
        Some(if is_on { on } else { off }.to_owned())
    }
}
