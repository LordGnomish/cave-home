// SPDX-License-Identifier: Apache-2.0
//! What the home has of one garden, and how it becomes what the controller says.

use super::orders::{Orders, Target, Way};
use super::{LOG, PLATFORM};
use cave_home_hub::{Attributes, Control, Home, NewEntity, OwnEntity, Refused};
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// What tells an entity from all others: its domain and its unique id.
type Key = (String, String);

/// The way to each entity that takes commands.
pub type Ways = Mutex<HashMap<Key, Arc<Way>>>;

/// What becomes an entity of the home.
pub struct Thing {
    pub entity: NewEntity,
    pub state: String,
    pub attributes: Attributes,
    /// `None` for what only tells something.
    pub target: Option<Target>,
}

struct Shown {
    added: NewEntity,
    target: Option<Target>,
    entity: OwnEntity,
    /// What was reported last, `None` while it is not available.
    reported: Option<(String, Attributes)>,
}

/// The entities of one garden.
pub struct Entities {
    home: Home,
    orders: Arc<Orders>,
    ways: Arc<Ways>,
    shown: BTreeMap<Key, Shown>,
}

impl Entities {
    pub const fn new(home: Home, orders: Arc<Orders>, ways: Arc<Ways>) -> Self {
        Self {
            home,
            orders,
            ways,
            shown: BTreeMap::new(),
        }
    }

    /// Have the home show `things`. What was there before and is not among them
    /// is not available.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn show(&mut self, things: Vec<Thing>) -> Result<(), Refused> {
        let mut before = std::mem::take(&mut self.shown);
        for thing in things {
            let key = (thing.entity.domain.clone(), thing.entity.unique_id.clone());
            let name = thing.entity.name.clone();
            match self.one(thing, before.remove(&key)) {
                Ok(shown) => {
                    self.shown.insert(key, shown);
                }
                Err(Refused::Stopped) => return Err(Refused::Stopped),
                Err(error) => {
                    tracing::warn!(
                        target: LOG,
                        "`{name}` is left out: {error} — start your home again, and update it if \
                         that does not help"
                    );
                }
            }
        }
        for shown in before.values_mut() {
            shown.hide()?;
        }
        self.shown.append(&mut before);
        Ok(())
    }

    fn one(&self, thing: Thing, before: Option<Shown>) -> Result<Shown, Refused> {
        let Thing {
            entity: new,
            state,
            attributes,
            target,
        } = thing;
        let mut shown = match before {
            Some(shown) if shown.added == new && shown.target == target => shown,
            before => {
                let way = target.clone().map(|target| {
                    let orders = self.orders.clone();
                    Arc::new(Way { target, orders })
                });
                let control = way.clone().map(|way| way as Arc<dyn Control>);
                let entity = self.home.add(new.clone(), control)?;
                let key = (new.domain.clone(), new.unique_id.clone());
                match way {
                    Some(way) => self.ways.lock().insert(key, way),
                    None => self.ways.lock().remove(&key),
                };
                Shown {
                    added: new,
                    target,
                    entity,
                    reported: before.and_then(|before| before.reported),
                }
            }
        };
        let said = Some((state, attributes));
        if shown.reported != said {
            if let Some((state, attributes)) = &said {
                heard(shown.entity.report(state, attributes.clone()))?;
            }
            shown.reported = said;
        }
        Ok(shown)
    }

    /// Remove from the home what belongs to this family, begins with `start` and
    /// is not in `there`, also if it is from before the last start.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn forget(&mut self, start: &str, there: &HashSet<String>) -> Result<(), Refused> {
        for entity in self.home.own_entities(PLATFORM) {
            let id = entity.unique_id();
            if !id.starts_with(start) || there.contains(id) {
                continue;
            }
            let key = (entity.domain().to_owned(), id.to_owned());
            self.shown.remove(&key);
            self.ways.lock().remove(&key);
            heard(entity.remove())?;
        }
        Ok(())
    }

    /// Nobody knows how anything is.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn hide(&mut self) -> Result<(), Refused> {
        self.shown.values_mut().try_for_each(Shown::hide)
    }

    /// Hide everything and know nothing of it any more: another garden is there
    /// now.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn clear(&mut self) -> Result<(), Refused> {
        self.hide()?;
        self.shown.clear();
        Ok(())
    }
}

impl Shown {
    fn hide(&mut self) -> Result<(), Refused> {
        self.reported = None;
        heard(self.entity.set_available(false))
    }
}

/// Somebody can have removed it from the home. Then it stays away until the next
/// start.
fn heard(answer: Result<(), Refused>) -> Result<(), Refused> {
    match answer {
        Err(Refused::Removed(_)) => Ok(()),
        answer => answer,
    }
}
