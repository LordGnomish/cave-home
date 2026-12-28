// SPDX-License-Identifier: Apache-2.0
//! What the home has of a bridge, and how it becomes what the bridge says.

use super::claims::{Claims, Fate};
use super::light::Now;
use super::link::{Link, Switch, Target, Way};
use super::scenes::{SceneWay, Scenes, ToChoose};
use super::view::{PLATFORM, Press, Switched, Thing, View};
use cave_home_core::AreaRegistry;
use cave_home_hub::{
    AreaEntry, Attributes, Context, Control, DeviceInfo, Event, EventOrigin, Home, NewEntity,
    OwnEntity, Refused,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use time::macros::format_description;
use time::{OffsetDateTime, UtcOffset};
use tokio::time::Instant;

/// The event of the home for a button, as in Home Assistant
/// (`ATTR_HUE_EVENT`, `components/hue/const.py`).
const HUE_EVENT: &str = "hue_event";

/// What tells an entity from all others: its domain and the id of its
/// resource.
pub type Key = (String, String);

/// The entities of a bridge in the home.
pub struct Shown {
    home: Home,
    link: Arc<Link>,
    scenes: Scenes,
    /// What each bridge has, and the id of this one.
    claims: Claims,
    bridge: String,
    /// How long something may be missing before it is taken for gone.
    patience: Duration,
    entities: BTreeMap<Key, Entity>,
    /// The Hue room of each device, `None` for one that is in none.
    places: HashMap<String, Option<String>>,
    /// The names of the Hue rooms.
    rooms: BTreeMap<String, String>,
    /// Since when something has been missing.
    missing: HashMap<Key, Instant>,
    /// Whether the home has only just told two devices apart that were one.
    is_told_apart: bool,
}

struct Entity {
    own: OwnEntity,
    /// What the home was told when it was added last.
    name: String,
    device: DeviceInfo,
    target: Option<Target>,
    switched: Option<Switched>,
    choices: Vec<(String, String)>,
    /// How it was when the bridge spoke of it last. Commands go by it.
    now: Arc<Mutex<Now>>,
    /// What was reported last, `None` while it is not available.
    reported: Option<(String, Attributes)>,
    /// When a button was pressed last, and how.
    pressed: Option<(String, Attributes)>,
}

/// What has come of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Outcome {
    /// Whether the home shows something else than before.
    pub has_changed: bool,
    /// Whether something is missing that may still come back.
    pub is_missing: bool,
}

impl Shown {
    pub fn new(
        home: Home,
        link: Arc<Link>,
        scenes: Scenes,
        claims: Claims,
        bridge: String,
        patience: Duration,
    ) -> Self {
        Self {
            home,
            link,
            scenes,
            claims,
            bridge,
            patience,
            entities: BTreeMap::new(),
            places: HashMap::new(),
            rooms: BTreeMap::new(),
            missing: HashMap::new(),
            is_told_apart: false,
        }
    }

    /// Have the home show `view`. The bridge has said that what has one of the
    /// ids in `deleted` is gone.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn show(&mut self, view: &View, deleted: &HashSet<String>) -> Result<Outcome, Refused> {
        let mut outcome = Outcome::default();
        // An earlier version has taken two devices with one address for one, and the
        // bridge may name the second one later than the first.
        let is_new = |thing: &Thing| {
            let key = (thing.domain.to_owned(), thing.id.clone());
            !self.entities.contains_key(&key)
        };
        self.is_told_apart = view.things.iter().any(is_new) && {
            let devices = view.things.iter();
            let devices = devices.flat_map(|thing| thing.device.identifiers.iter().cloned());
            self.home.devices().tell_apart(&devices.collect())?
        };
        let to_place = self.rename_rooms(&view.rooms)?;
        for thing in &view.things {
            match self.show_one(thing, &view.rooms, &to_place) {
                Ok(has_changed) => outcome.has_changed |= has_changed,
                Err(Refused::Stopped) => return Err(Refused::Stopped),
                Err(error) => {
                    tracing::warn!(
                        target: "cave_home_hue",
                        "`{}` is left out: {error} — start your home again, and update it if that \
                         does not help",
                        thing.name
                    );
                }
            }
        }
        let there = view.things.iter();
        let there = there.map(|thing| (thing.domain.to_owned(), thing.id.clone()));
        let things = there.chain(self.entities.keys().cloned()).collect();
        let rooms = view.rooms.values().cloned().collect();
        self.claims.has(&self.bridge, things, rooms);
        outcome.is_missing = self.remove_missing(view, deleted)?;
        Ok(outcome)
    }

    /// What is shown next is everything the bridge knows by now.
    pub fn has_looked(&self) {
        self.claims.has_looked(&self.bridge);
    }

    /// Remove everything the bridge has brought into the home.
    pub fn forget(&mut self) {
        for (_, entity) in std::mem::take(&mut self.entities) {
            self.scenes.lock().remove(entity.own.unique_id());
            // Somebody may have removed it already.
            let _ = entity.own.remove();
        }
    }

    /// The bridge cannot be reached: nobody knows how anything is.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn nothing_is_known(&mut self) -> Result<(), Refused> {
        self.claims.is_away(&self.bridge);
        for entity in self.entities.values_mut() {
            entity.unavailable()?;
        }
        Ok(())
    }

    /// Have the home hear of `press`.
    pub fn press(&mut self, press: &Press) -> Result<(), Refused> {
        let key = ("event".to_owned(), press.id.clone());
        let Some(entity) = self.entities.get_mut(&key) else {
            return Ok(());
        };
        if let Some(mut data) = press.data.clone() {
            data["device_id"] = json!(entity.device_id(&self.home));
            let (origin, context) = (EventOrigin::Local, Context::new());
            self.home
                .bus()
                .fire(Event::new(HUE_EVENT.to_owned(), data, origin, context));
        }

        let mut details = press.details.clone();
        details.insert("event_type".to_owned(), json!(press.event_type));
        entity.pressed = Some((written(OffsetDateTime::now_utc()), details));
        if let Some((_, attributes)) = entity.reported.clone() {
            let (state, attributes) = entity.state(None, &attributes);
            entity.report(state, attributes)?;
        }
        Ok(())
    }

    /// Have the areas follow the Hue rooms that have got another name. Returns
    /// the rooms whose devices have to go to another area for that. An area with
    /// things of another bridge keeps its name.
    fn rename_rooms(
        &mut self,
        rooms: &BTreeMap<String, String>,
    ) -> Result<BTreeSet<String>, Refused> {
        let mut to_place = BTreeSet::new();
        for (id, name) in rooms {
            let before = self.rooms.insert(id.clone(), name.clone());
            let Some(before) = before.filter(|before| before != name) else {
                continue;
            };
            // A person may have called the area something else long ago. Then
            // it stays as it is.
            let Some(area) = self.area(&before) else {
                continue;
            };
            let is_other = self.area(name).is_some_and(|other| other.id != area.id);
            let of_others = self.claims.rooms_of_others(&self.bridge).into_iter();
            let is_shared = of_others
                .filter_map(|name| self.area(&name))
                .any(|other| other.id == area.id);
            let renamed = if is_other || is_shared {
                Err(Refused::RoomExists(name.clone()))
            } else {
                self.home.areas().rename(&area.id, name)
            };
            match renamed {
                Ok(_) => {}
                Err(Refused::Stopped) => return Err(Refused::Stopped),
                Err(_) => {
                    to_place.insert(id.clone());
                }
            }
        }
        self.rooms.retain(|id, _| rooms.contains_key(id));
        Ok(to_place)
    }

    /// The area with the name `name`, as the registry tells names apart.
    fn area(&self, name: &str) -> Option<AreaEntry> {
        self.home.areas().list().into_iter().find(|area| {
            let one = AreaRegistry::new();
            one.create(area.name.as_str()).is_ok() && one.get_by_name(name).is_some()
        })
    }

    fn show_one(
        &mut self,
        thing: &Thing,
        rooms: &BTreeMap<String, String>,
        to_place: &BTreeSet<String>,
    ) -> Result<bool, Refused> {
        let key = (thing.domain.to_owned(), thing.id.clone());
        self.missing.remove(&key);
        let mut has_changed = false;
        let is_as_before = self.entities.get(&key).is_some_and(|entity| {
            entity.name == thing.name
                && entity.device == thing.device
                && entity.target == thing.target
                && entity.switched == thing.switched
                && entity.choices == thing.choices
        });
        // What was shown before may belong to the device that is a new one now.
        if !is_as_before || self.is_told_apart {
            self.add(&key, thing)?;
            has_changed = true;
        }
        let Some(entity) = self.entities.get(&key) else {
            return Ok(has_changed);
        };

        // Where it was when this program started stays as it is: a person may
        // have moved it in the home. From then on it follows the Hue app.
        let before = self.places.insert(thing.owner.clone(), thing.room.clone());
        let has_moved = before.is_some_and(|before| before != thing.room)
            || thing
                .room
                .as_ref()
                .is_some_and(|room| to_place.contains(room));
        if has_moved {
            let name = thing.room.as_ref().and_then(|room| rooms.get(room));
            self.place(entity, name)?;
        }

        let mut attributes = thing.attributes.clone();
        if let Some(lamps) = &thing.lamps {
            let ids: BTreeSet<String> = lamps
                .iter()
                .filter_map(|lamp| self.entities.get(&("light".to_owned(), lamp.clone())))
                .filter_map(|entity| entity.own.id())
                .collect();
            attributes.insert("entity_id".to_owned(), json!(ids));
        }
        if let Some(entity) = self.entities.get_mut(&key) {
            if let Some(look) = &thing.look {
                entity.now.lock().see(look);
            }
            has_changed |= if thing.is_available {
                let (state, attributes) = if thing.is_scene() {
                    let mut now = entity.now.lock();
                    if let Some(time) = &thing.state {
                        now.choice.by_the_bridge(time);
                    }
                    (now.choice.state(), attributes)
                } else {
                    entity.state(thing.state.as_deref(), &attributes)
                };
                entity.report(state, attributes)?
            } else {
                entity.unavailable()?
            };
        }
        Ok(has_changed)
    }

    /// Add `thing` to the home, or tell the home what is new about it.
    fn add(&mut self, key: &Key, thing: &Thing) -> Result<(), Refused> {
        let before = self.entities.get(key);
        let now = before.map_or_else(Arc::default, |entity| entity.now.clone());
        let link = self.link.clone();
        let control = if thing.is_scene() {
            let way = SceneWay {
                link,
                id: thing.id.clone(),
                is_smart: thing.is_smart,
                now: now.clone(),
            };
            self.scenes.lock().insert(thing.id.clone(), way.clone());
            Some(Arc::new(way) as Arc<dyn Control>)
        } else if let Some(switched) = thing.switched {
            let id = thing.id.clone();
            Some(Arc::new(Switch { link, switched, id }) as Arc<dyn Control>)
        } else if thing.domain == "select" {
            let (scenes, choices) = (self.scenes.clone(), thing.choices.clone());
            Some(Arc::new(ToChoose { scenes, choices }) as Arc<dyn Control>)
        } else {
            thing.target.clone().map(|target| {
                let now = now.clone();
                let lamps = thing.lamps.iter().flatten();
                let lamps = lamps.filter_map(|lamp| {
                    let lamp = self.entities.get(&("light".to_owned(), lamp.clone()))?;
                    Some(lamp.now.clone())
                });
                let lamps = lamps.collect();
                Arc::new(Way {
                    link,
                    target,
                    now,
                    lamps,
                }) as Arc<dyn Control>
            })
        };
        let new = NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: thing.id.clone(),
            domain: thing.domain.to_owned(),
            name: thing.name.clone(),
            device: Some(thing.device.clone()),
        };
        // The home has forgotten how it was if somebody has removed it.
        let is_there = before.is_some_and(|entity| entity.own.id().is_some());
        let own = if thing.switched.is_some() {
            if thing.is_available {
                self.home.add_setting(new, control)?
            } else {
                self.home.add_unavailable_setting(new, control)?
            }
        } else if thing.is_available {
            self.home.add(new, control)?
        } else {
            self.home.add_unavailable(new, control)?
        };
        let before = self.entities.remove(key);
        let (reported, pressed) = before
            .map(|entity| (entity.reported.filter(|_| is_there), entity.pressed))
            .unwrap_or_default();
        let entity = Entity {
            own,
            now,
            name: thing.name.clone(),
            device: thing.device.clone(),
            target: thing.target.clone(),
            switched: thing.switched,
            choices: thing.choices.clone(),
            reported,
            pressed,
        };
        self.entities.insert(key.clone(), entity);
        Ok(())
    }

    /// Have the device of `entity` in the area `name`, which is made if it
    /// is not there, or in none.
    fn place(&self, entity: &Entity, name: Option<&String>) -> Result<(), Refused> {
        let Some(device) = entity.device_id(&self.home) else {
            return Ok(());
        };
        let area = match name {
            Some(name) => match self.area(name) {
                Some(area) => Some(area),
                None => Some(self.home.areas().create(name)?),
            },
            None => None,
        };
        let area = area.as_ref().map(|area| area.id.as_str());
        self.home.devices().set_area(&device, area)?;
        Ok(())
    }

    /// Remove what the bridge does not know any more, also what the home knows
    /// from before this start if no other bridge has it. Returns whether something is missing that is
    /// not removed yet.
    ///
    /// What the bridge says is gone, is gone. What is only not there when
    /// somebody looks may come back: a bridge that has just started does not
    /// know everything yet. The home remembers the name and the room that a
    /// person has given to what is removed.
    fn remove_missing(&mut self, view: &View, deleted: &HashSet<String>) -> Result<bool, Refused> {
        let there: HashSet<(&str, &str)> = view
            .things
            .iter()
            .map(|thing| (thing.domain, thing.id.as_str()))
            .collect();
        let mut is_missing = false;
        for own in self.home.own_entities(PLATFORM) {
            if there.contains(&(own.domain(), own.unique_id())) {
                continue;
            }
            let key = (own.domain().to_owned(), own.unique_id().to_owned());
            let Some(entity) = self.entities.get(&key) else {
                match self.claims.fate(Some(&self.bridge), &key, self.patience) {
                    Fate::Stays => {}
                    Fate::Waits => is_missing = true,
                    Fate::Goes => {
                        unless_stopped(own.remove())?;
                        self.scenes.lock().remove(own.unique_id());
                    }
                }
                continue;
            };
            let since = *self.missing.entry(key.clone()).or_insert_with(Instant::now);
            let owner = {
                let identifier = entity.device.identifiers.first();
                identifier.map(|(_, owner)| owner)
            };
            let is_deleted =
                deleted.contains(&key.1) || owner.is_some_and(|owner| deleted.contains(owner));
            if is_deleted || since.elapsed() >= self.patience {
                unless_stopped(own.remove())?;
                self.scenes.lock().remove(own.unique_id());
                self.entities.remove(&key);
                self.missing.remove(&key);
            } else {
                is_missing = true;
                if let Some(entity) = self.entities.get_mut(&key) {
                    entity.unavailable()?;
                }
            }
        }
        Ok(is_missing)
    }
}

impl Entity {
    /// The device it belongs to, as the home calls it.
    fn device_id(&self, home: &Home) -> Option<String> {
        home.entities().get(&self.own.id()?)?.device_id
    }

    /// The state and the attributes to report: those of the bridge, or for a
    /// button those of its last press.
    fn state(&self, state: Option<&str>, attributes: &Attributes) -> (String, Attributes) {
        let mut attributes = attributes.clone();
        let state = state.map_or_else(
            || {
                attributes.insert("event_type".to_owned(), Value::Null);
                let (time, details) = self.pressed.clone()?;
                attributes.extend(details);
                Some(time)
            },
            |state| Some(state.to_owned()),
        );
        (state.unwrap_or_else(|| "unknown".to_owned()), attributes)
    }

    /// Returns whether that is something new.
    fn report(&mut self, state: String, attributes: Attributes) -> Result<bool, Refused> {
        let new = Some((state, attributes));
        if self.reported == new {
            return Ok(false);
        }
        if let Some((state, attributes)) = &new {
            unless_stopped(self.own.report(state, attributes.clone()))?;
        }
        self.reported = new;
        Ok(true)
    }

    /// Returns whether that is something new.
    fn unavailable(&mut self) -> Result<bool, Refused> {
        unless_stopped(self.own.set_available(false))?;
        Ok(self.reported.take().is_some())
    }
}

/// An error only if the home has stopped. Anything else is about one entity,
/// which somebody has removed: it stays away, and the others stay as they are.
fn unless_stopped(told: Result<(), Refused>) -> Result<(), Refused> {
    match told {
        Err(Refused::Stopped) => Err(Refused::Stopped),
        Err(refused) => {
            tracing::debug!(target: "cave_home_hue", "{refused}");
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

/// `time` as Home Assistant writes it in the state of an event.
pub fn written(time: OffsetDateTime) -> String {
    let form = format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]+00:00"
    );
    time.to_offset(UtcOffset::UTC)
        .format(form)
        .unwrap_or_default()
}
