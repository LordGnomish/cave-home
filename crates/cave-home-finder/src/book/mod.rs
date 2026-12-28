// SPDX-License-Identifier: Apache-2.0
//! The list of what is there: from sightings to devices, and from one moment
//! to the next.

mod at_home;
mod group;

use crate::found::{Change, Found, Known, Place, Standing};
use crate::kind::Kind;
use crate::sighting::Sighting;
use crate::store::{Kept, KeptDevice, KeptIgnored};
use crate::text::word;
use at_home::{AtHome, bare};
use group::groups;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

/// How long a device from before the restart has to show itself.
const PATIENCE: Duration = Duration::from_secs(600);
/// The most ids of devices that were news once. The oldest ones go first.
const MOST_TOLD: usize = 10_000;
/// The most ids of one device. More than a dozen has none.
const MOST_IDS: usize = 64;

#[derive(Debug)]
struct Entry {
    found: Found,
    /// All it was recognised by so far.
    ids: BTreeSet<String>,
    /// The same without what is written between their digits, as the home may
    /// have them, and its unique id with them.
    bare: BTreeSet<String>,
    /// When it is mentioned; none once it was.
    told_at: Option<Instant>,
    /// Until when it is waited for, after a restart.
    waits_until: Option<Instant>,
    /// The addresses that were said to be new.
    moved_to: Option<BTreeSet<IpAddr>>,
}

#[derive(Debug)]
pub struct Book {
    entries: Vec<Entry>,
    known: AtHome,
    ignored: Vec<KeptIgnored>,
    /// The ids of the devices that were news, the oldest ones first.
    told: VecDeque<String>,
    /// The same ones.
    is_told: HashSet<String>,
    news: Vec<Found>,
    settle: Duration,
}

impl Book {
    /// `settle` is how long a device has to say everything about itself before
    /// it is mentioned.
    pub fn new(kept: Kept, settle: Duration, now: Instant) -> Self {
        let entries = kept
            .found
            .into_iter()
            .map(|kept| Entry {
                bare: all_bare(&kept.ids, &kept.unique_id),
                ids: kept.ids,
                found: Found {
                    id: kept.id,
                    kind: kept.kind,
                    name: kept.name,
                    model: kept.model,
                    unique_id: kept.unique_id,
                    place: kept.place,
                    details: kept.details,
                    also: kept.also,
                    standing: kept.standing,
                    is_here: false,
                },
                told_at: None,
                waits_until: Some(now + PATIENCE),
                moved_to: None,
            })
            .collect();
        let mut book = Self {
            entries,
            known: AtHome::default(),
            ignored: kept.ignored,
            is_told: kept.told.iter().cloned().collect(),
            told: kept.told.into(),
            news: Vec::new(),
            settle,
        };
        book.judge();
        book
    }

    /// Everything that was mentioned.
    pub fn list(&self) -> Vec<Found> {
        self.entries
            .iter()
            .filter(|entry| entry.told_at.is_none())
            .map(|entry| entry.found.clone())
            .collect()
    }

    /// What the home has. The next [`update`](Self::update) tells what this
    /// changes.
    pub fn set_known(&mut self, known: Vec<Known>) {
        self.known = AtHome::new(known);
    }

    /// The devices that are of no interest.
    pub fn ignored(&self) -> &[KeptIgnored] {
        &self.ignored
    }

    /// Somebody else has changed which ones these are.
    pub fn set_ignored(&mut self, ignored: Vec<KeptIgnored>) {
        self.ignored = ignored;
    }

    /// The devices of which nobody has heard before, since the last time.
    pub fn take_news(&mut self) -> Vec<Found> {
        std::mem::take(&mut self.news)
    }

    /// Whether there is such a device; it is of no interest from now on.
    pub fn ignore(&mut self, id: &str) -> bool {
        let Some(entry) = self.entries.iter().find(|entry| entry.found.id == id) else {
            return false;
        };
        self.ignored.retain(|ignored| ignored.id != id);
        self.ignored.push(KeptIgnored {
            id: id.to_owned(),
            kind: entry.found.kind,
            name: entry.found.name.clone(),
            ids: entry.ids.clone(),
        });
        true
    }

    /// Whether it was ignored; it is not any more.
    pub fn notice_again(&mut self, id: &str) -> bool {
        let before = self.ignored.len();
        let device = self.entries.iter().find(|entry| entry.found.id == id);
        let ids = device.map(|entry| entry.ids.clone()).unwrap_or_default();
        self.ignored
            .retain(|ignored| ignored.id != id && ignored.ids.is_disjoint(&ids));
        self.ignored.len() != before
    }

    /// When [`update`](Self::update) has something to say without anything
    /// new being seen.
    pub fn wake(&self) -> Option<Instant> {
        self.entries
            .iter()
            .flat_map(|entry| [entry.told_at, entry.waits_until])
            .flatten()
            .min()
    }

    /// `sightings` is all that is seen now. What has changed since the last
    /// time?
    pub fn update(&mut self, sightings: Vec<Sighting>, now: Instant) -> Vec<Change> {
        let before: HashMap<String, Found> = self
            .entries
            .iter()
            .filter(|entry| entry.told_at.is_none())
            .map(|entry| (entry.found.id.clone(), entry.found.clone()))
            .collect();
        let old = std::mem::take(&mut self.entries);
        let mut places: HashMap<String, usize> = HashMap::new();
        for (at, entry) in old.iter().enumerate() {
            for id in &entry.ids {
                places.entry(id.clone()).or_insert(at);
            }
        }
        let mut taken: BTreeMap<usize, Entry> = BTreeMap::new();
        let mut new = Vec::new();
        for group in groups(sightings) {
            // The entry that is there the longest goes on.
            let ids = group.iter().flat_map(|one| &one.ids);
            let place = ids
                .filter_map(|id| places.get(id))
                .filter(|place| !taken.contains_key(place))
                .min()
                .copied();
            let entry = self.entry(&group, place.and_then(|at| old.get(at)), now);
            match place {
                Some(at) => {
                    taken.insert(at, entry);
                }
                None => new.push(entry),
            }
        }
        for (at, entry) in old.into_iter().enumerate() {
            if let Some(entry) = taken.remove(&at) {
                self.entries.push(entry);
            } else if entry.waits_until.is_some_and(|until| until > now) {
                self.entries.push(entry);
            }
        }
        for mut entry in new {
            let is_taken = |id: &str| self.entries.iter().any(|one| one.found.id == id);
            if is_taken(&entry.found.id) {
                let numbered = (2..).map(|number| format!("{}-{number}", entry.found.id));
                let free = numbered.into_iter().find(|id| !is_taken(id));
                entry.found.id = free.unwrap_or_default();
            }
            self.entries.push(entry);
        }
        self.judge();
        self.changes(&before, now)
    }

    /// The entry for what was seen of one device, going on from `old`.
    fn entry(&self, group: &[Sighting], old: Option<&Entry>, now: Instant) -> Entry {
        // The kind that counts, what is known best, what is newest.
        let mut order: Vec<&Sighting> = group.iter().collect();
        order.sort_by(|one, other| {
            one.kind
                .cmp(&other.kind)
                .then(other.trust.cmp(&one.trust))
                .then(other.heard.cmp(&one.heard))
                .then(one.unique_id.cmp(&other.unique_id))
        });
        let best: Vec<&Sighting> = order
            .iter()
            .copied()
            .filter(|one| Some(one.kind) == order.first().map(|first| first.kind))
            .collect();
        let kind = best.first().map_or(Kind::SerialStick, |one| one.kind);
        let mut details = BTreeMap::new();
        for one in &order {
            for (key, value) in &one.details {
                details.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        let also: BTreeSet<Kind> = order.iter().map(|one| one.kind).collect();
        let had = old.map(|entry| entry.found.unique_id.as_str());
        let unique_id = best
            .iter()
            .find(|one| Some(one.unique_id.as_str()) == had)
            .or_else(|| best.first())
            .map(|one| one.unique_id.clone())
            .unwrap_or_default();
        let mut ids: BTreeSet<String> = group.iter().flat_map(|one| one.ids.clone()).collect();
        for id in old.iter().flat_map(|entry| &entry.ids) {
            if ids.len() < MOST_IDS {
                ids.insert(id.clone());
            }
        }
        let is_as_before = |old: &&Entry| old.ids == ids && old.found.unique_id == unique_id;
        let bare = old
            .filter(is_as_before)
            .map_or_else(|| all_bare(&ids, &unique_id), |old| old.bare.clone());
        let id = old.map_or_else(
            || {
                let kind = serde_json::to_value(kind).ok();
                let kind = kind.as_ref().and_then(|kind| kind.as_str());
                word(&format!("{}:{unique_id}", kind.unwrap_or_default()))
            },
            |entry| entry.found.id.clone(),
        );
        Entry {
            found: Found {
                id,
                kind,
                name: order.iter().find_map(|one| one.name.clone()),
                model: order.iter().find_map(|one| one.model.clone()),
                unique_id,
                place: place(&best, old),
                details,
                also: also.into_iter().filter(|other| *other != kind).collect(),
                standing: Standing::New,
                is_here: true,
            },
            ids,
            bare,
            told_at: {
                let default = Some(now + self.settle);
                old.map_or(default, |entry| entry.told_at)
            },
            waits_until: None,
            moved_to: old.and_then(|entry| entry.moved_to.clone()),
        }
    }

    /// Give each device its standing.
    fn judge(&mut self) {
        let ignored = self.ignored.iter().flat_map(|ignored| &ignored.ids);
        let ignored: HashSet<&String> = ignored.collect();
        for entry in &mut self.entries {
            entry.found.standing = if self.known.has(&entry.found, &entry.bare) {
                Standing::AtHome
            } else if entry.ids.iter().any(|id| ignored.contains(id)) {
                Standing::Ignored
            } else {
                Standing::New
            };
        }
    }

    fn changes(&mut self, before: &HashMap<String, Found>, now: Instant) -> Vec<Change> {
        let there: BTreeSet<&str> = self
            .entries
            .iter()
            .map(|one| one.found.id.as_str())
            .collect();
        let mut gone: Vec<&Found> = before
            .values()
            .filter(|found| !there.contains(found.id.as_str()))
            .collect();
        gone.sort_by(|one, other| one.id.cmp(&other.id));
        let mut changes: Vec<Change> = gone.into_iter().cloned().map(Change::Gone).collect();
        for entry in &mut self.entries {
            if let Some(at) = entry.told_at {
                if at > now {
                    continue;
                }
                entry.told_at = None;
                changes.push(Change::Came(entry.found.clone()));
            } else if before.get(&entry.found.id) != Some(&entry.found) {
                changes.push(Change::Changed(entry.found.clone()));
            }
            let move_ = self.known.moved(&entry.found, &entry.bare);
            if let Some((from, to)) = move_ {
                if entry.moved_to.as_ref() != Some(&to) {
                    entry.moved_to = Some(to);
                    changes.push(Change::Moved {
                        found: entry.found.clone(),
                        from,
                    });
                }
            } else {
                entry.moved_to = None;
            }
        }
        self.look_for_news();
        changes
    }

    fn look_for_news(&mut self) {
        for entry in &self.entries {
            if entry.told_at.is_some() || !entry.found.is_new() {
                continue;
            }
            if entry.ids.iter().all(|id| !self.is_told.contains(id)) {
                self.news.push(entry.found.clone());
            }
            // What it is known by grows, and may be all that is left one day.
            for id in &entry.ids {
                if !self.is_told.contains(id) {
                    self.is_told.insert(id.clone());
                    self.told.push_back(id.clone());
                }
            }
        }
        self.forget_told();
    }

    /// Leave out the oldest ids when there are too many, but none of a device
    /// that is in the list: it would be news once more.
    fn forget_told(&mut self) {
        let mut too_many = self.told.len().saturating_sub(MOST_TOLD);
        if too_many == 0 {
            return;
        }
        let in_use = self.entries.iter().flat_map(|entry| &entry.ids);
        let in_use: HashSet<&String> = in_use.collect();
        let is_told = &mut self.is_told;
        self.told.retain(|id| {
            let stays = too_many == 0 || in_use.contains(id);
            if !stays {
                too_many -= 1;
                is_told.remove(id);
            }
            stays
        });
    }

    /// What has to be there after a restart.
    pub fn to_keep(&self) -> Kept {
        let found = self
            .entries
            .iter()
            .filter(|entry| entry.told_at.is_none())
            .map(|entry| KeptDevice {
                id: entry.found.id.clone(),
                kind: entry.found.kind,
                name: entry.found.name.clone(),
                model: entry.found.model.clone(),
                unique_id: entry.found.unique_id.clone(),
                place: entry.found.place.clone(),
                details: entry.found.details.clone(),
                also: entry.found.also.clone(),
                standing: entry.found.standing,
                ids: entry.ids.clone(),
            })
            .collect();
        Kept {
            found,
            ignored: self.ignored.clone(),
            told: self.told.iter().cloned().collect(),
        }
    }
}

/// Where a device is: what the best of its sightings say. An answer over mDNS
/// is better than the others, because it says when an address is over.
fn place(best: &[&Sighting], old: Option<&Entry>) -> Place {
    if let Some(path) = best.iter().find_map(|one| one.path.clone()) {
        return Place::Stick(path);
    }
    let trust = best.iter().map(|one| one.trust).max();
    let mut addresses: Vec<SocketAddr> = Vec::new();
    for one in best.iter().filter(|one| Some(one.trust) == trust) {
        for address in &one.addresses {
            if !addresses.contains(address) {
                addresses.push(*address);
            }
        }
    }
    // Two ways that are heard in turn are no change.
    if let Some(Place::Network(had)) = old.map(|entry| &entry.found.place) {
        let is_same = |address| had.contains(address);
        if had.len() == addresses.len() && addresses.iter().all(is_same) {
            addresses.clone_from(had);
        }
    }
    Place::Network(addresses)
}

/// All that a device with these ids can be known by at home.
fn all_bare(ids: &BTreeSet<String>, unique_id: &str) -> BTreeSet<String> {
    let own = ids.iter().filter_map(|id| Some(id.split_once(':')?.1));
    own.chain([unique_id])
        .map(bare)
        .filter(|id| !id.is_empty())
        .collect()
}

#[cfg(test)]
mod tests;
