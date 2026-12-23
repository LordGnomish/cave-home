// SPDX-License-Identifier: Apache-2.0
//! All things of a house: which telegram is for whom, what is asked when, and
//! what became of what somebody wanted.

use super::asking::Asking;
use super::orders::{Failed, Order};
use super::point::{Heard, Say};
use super::thing::Thing;
use super::{PLATFORM, Pace};
use crate::line::{LineEvent, NotSent, Trouble};
use crate::{GroupAddress, GroupService, GroupTelegram, IndividualAddress, LOG, Payload};
use cave_home_hub::{Home, Refused};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::oneshot;
use tokio::time::Instant;

/// A state nobody knows, in the words of Home Assistant.
const UNKNOWN: &str = "unknown";

/// A thing and what the home calls it.
pub struct Entity {
    pub id: String,
    pub name: String,
    pub line: usize,
    pub thing: Box<dyn Thing>,
}

/// See the [module](self).
pub struct House {
    home: Home,
    /// Where the bus is, for the log.
    way: String,
    entities: Vec<Entity>,
    /// Who listens to which group.
    listeners: HashMap<u16, Vec<usize>>,
    asking: Asking,
    pace: Pace,
    is_up: Arc<AtomicBool>,
    /// The address of the hub on the bus.
    own: IndividualAddress,
    /// What is on its way to the bus, by ticket.
    under_way: HashMap<u64, UnderWay>,
    next_ticket: u64,
    /// What people wait for, by number.
    orders: HashMap<u64, Waiting>,
    next_order: u64,
    /// What is to go to the bus.
    pub out: VecDeque<(u64, GroupTelegram)>,
    told: Told,
}

struct UnderWay {
    telegram: GroupTelegram,
    order: Option<u64>,
}

/// Somebody who waits until all their telegrams were on the bus.
struct Waiting {
    left: usize,
    failed: Option<NotSent>,
    answer: oneshot::Sender<Result<(), Failed>>,
}

/// What the log says already.
#[derive(Default)]
struct Told {
    trouble: Option<Trouble>,
    /// Groups nobody answers for, groups with values of another kind, groups
    /// that want a key.
    silent: HashSet<u16>,
    unfit: HashSet<u16>,
    secured: HashSet<Option<u16>>,
    has_lost: bool,
}

impl House {
    pub fn new(
        home: Home,
        way: String,
        entities: Vec<Entity>,
        pace: Pace,
        is_up: Arc<AtomicBool>,
    ) -> Self {
        let mut listeners: HashMap<u16, Vec<usize>> = HashMap::new();
        let mut asking = Asking::new(pace.answer);
        for (place, entity) in entities.iter().enumerate() {
            for group in entity.thing.groups() {
                let places = listeners.entry(group.raw()).or_default();
                if places.last() != Some(&place) {
                    places.push(place);
                }
            }
            for (group, sync) in entity.thing.questions() {
                asking.add(group, sync);
            }
        }
        Self {
            home,
            way,
            entities,
            listeners,
            asking,
            pace,
            is_up,
            own: IndividualAddress::from_raw(0),
            under_way: HashMap::new(),
            next_ticket: 0,
            orders: HashMap::new(),
            next_order: 0,
            out: VecDeque::new(),
            told: Told::default(),
        }
    }

    /// Something has happened on the line.
    ///
    /// # Errors
    /// The home has stopped.
    pub fn event(&mut self, event: LineEvent, now: Instant) -> Result<(), Refused> {
        match event {
            LineEvent::Up { address } => {
                self.own = address;
                self.told.trouble = None;
                tracing::info!(target: LOG, "connected to {}", self.way);
                self.is_up.store(true, Ordering::Relaxed);
                self.asking.begin(now);
                for place in 0..self.entities.len() {
                    self.show(place, now)?;
                }
            }
            LineEvent::Down(trouble) => self.down(trouble)?,
            LineEvent::Telegram(telegram) => self.hear(&telegram, false, now)?,
            LineEvent::Sent(ticket) => {
                if let Some(UnderWay { telegram, order }) = self.under_way.remove(&ticket) {
                    if telegram.service == GroupService::Read {
                        self.asking.is_asked(telegram.destination, now);
                    } else {
                        // It was on the bus like any other, and those who
                        // listen there have heard it.
                        self.hear(&telegram, true, now)?;
                    }
                    self.is_done(order, None);
                }
            }
            LineEvent::NotSent(ticket, why) => {
                if let Some(UnderWay { telegram, order }) = self.under_way.remove(&ticket) {
                    if telegram.service == GroupService::Read && why != NotSent::NoConnection {
                        self.asking.is_not_asked(telegram.destination, now);
                    }
                    self.is_done(order, Some(why));
                }
            }
            LineEvent::Secured(group) => self.tell_secured(group),
            LineEvent::RouterLost(count) => {
                if !std::mem::replace(&mut self.told.has_lost, true) {
                    tracing::warn!(
                        target: LOG,
                        "a KNX router was too slow and has lost {count} messages; what the home \
                         shows may be out of date until it is asked again"
                    );
                }
            }
        }
        Ok(())
    }

    fn down(&mut self, trouble: Trouble) -> Result<(), Refused> {
        self.is_up.store(false, Ordering::Relaxed);
        self.asking.end();
        for entity in &mut self.entities {
            entity.thing.forget();
            still(self.home.set_available(&entity.id, false))?;
        }
        if self.told.trouble.as_ref() != Some(&trouble) {
            tracing::warn!(target: LOG, "there is no connection to {}: {trouble}", self.way);
            self.told.trouble = Some(trouble);
        }
        Ok(())
    }

    /// `telegram` was on the bus.
    fn hear(
        &mut self,
        telegram: &GroupTelegram,
        is_own: bool,
        now: Instant,
    ) -> Result<(), Refused> {
        let group = telegram.destination;
        if telegram.service != GroupService::Read {
            self.asking.heard(group, now);
            self.told.silent.remove(&group.raw());
        }
        let places = self.listeners.get(&group.raw()).cloned();
        for place in places.unwrap_or_default() {
            let Some(entity) = self.entities.get_mut(place) else {
                continue;
            };
            let Heard {
                is_news,
                check,
                is_unfit,
                say,
            } = entity.thing.hear(telegram, is_own, now);
            for group in check {
                self.asking.check(group, now + self.pace.check);
            }
            for say in say {
                self.say(say, None);
            }
            if is_unfit && self.told.unfit.insert(group.raw()) {
                self.tell(
                    group,
                    place,
                    "what is told about",
                    "is of another kind than the file says",
                );
            }
            if is_news {
                self.show(place, now)?;
            }
        }
        Ok(())
    }

    /// Somebody wants something.
    pub fn order(&mut self, order: Order, now: Instant) {
        let Order {
            place,
            wish,
            answer,
        } = order;
        // Nobody waits for it any more.
        if answer.is_closed() {
            return;
        }
        let Some(entity) = self.entities.get_mut(place) else {
            return;
        };
        let say = match entity.thing.wish(&wish, now) {
            Ok(say) => say,
            Err(refusal) => {
                let _ = answer.send(Err(Failed::Refused(refusal)));
                return;
            }
        };
        if say.is_empty() {
            let _ = answer.send(Ok(()));
            return;
        }
        let number = self.next_order;
        self.next_order += 1;
        let waiting = Waiting {
            left: say.len(),
            failed: None,
            answer,
        };
        self.orders.insert(number, waiting);
        for say in say {
            self.say(say, Some(number));
        }
    }

    /// One telegram of `order` has come to its end.
    fn is_done(&mut self, order: Option<u64>, failed: Option<NotSent>) {
        let Some(number) = order else {
            return;
        };
        let Some(waiting) = self.orders.get_mut(&number) else {
            return;
        };
        waiting.left -= 1;
        waiting.failed = waiting.failed.or(failed);
        if waiting.left > 0 {
            return;
        }
        if let Some(Waiting { failed, answer, .. }) = self.orders.remove(&number) {
            let _ = answer.send(failed.map_or(Ok(()), |why| Err(Failed::NotSent(why))));
        }
    }

    fn say(&mut self, say: Say, order: Option<u64>) {
        let telegram = GroupTelegram {
            source: self.own,
            destination: say.to,
            service: say.service,
            payload: say.value,
        };
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.out.push_back((ticket, telegram.clone()));
        self.under_way.insert(ticket, UnderWay { telegram, order });
    }

    /// When something is due if nobody says anything until then.
    pub fn next_at(&self, now: Instant) -> Option<Instant> {
        if !self.is_up.load(Ordering::Relaxed) {
            return None;
        }
        let things = self.entities.iter();
        let things = things.filter_map(|entity| entity.thing.next_at(now));
        things.chain(self.asking.next_at()).min()
    }

    /// It is `now`: do what is due.
    ///
    /// # Errors
    /// The home has stopped.
    pub fn due(&mut self, now: Instant) -> Result<(), Refused> {
        if !self.is_up.load(Ordering::Relaxed) {
            return Ok(());
        }
        for place in 0..self.entities.len() {
            let thing = &mut self.entities[place].thing;
            if thing.next_at(now).is_some_and(|at| at <= now) {
                let say = thing.due(now);
                self.show(place, now)?;
                for say in say {
                    self.say(say, None);
                }
            }
        }
        for group in self.asking.due(now) {
            let question = Say {
                to: group,
                service: GroupService::Read,
                value: Payload::None,
            };
            self.say(question, None);
        }
        for group in std::mem::take(&mut self.asking.silent) {
            let place = self
                .listeners
                .get(&group.raw())
                .and_then(|places| places.first());
            if let Some(place) = place.copied() {
                if self.told.silent.insert(group.raw()) {
                    self.tell(group, place, "nothing in the house tells the state of", "");
                }
            }
        }
        Ok(())
    }

    /// Have the home show the entity at `place` as it is.
    fn show(&self, place: usize, now: Instant) -> Result<(), Refused> {
        let entity = &self.entities[place];
        let (state, attributes) = entity.thing.shown(now);
        let state = state.as_deref().unwrap_or(UNKNOWN);
        still(self.home.report(&entity.id, state, attributes))
    }

    /// One sentence about the entity at `place` and its `group`. A person finds
    /// both in the file.
    fn tell(&self, group: GroupAddress, place: usize, before: &str, after: &str) {
        let Entity { name, line, .. } = &self.entities[place];
        let about = format!("{before} \"{name}\" (address {group}, line {line} of the file)");
        tracing::warn!(target: LOG, "{}", format!("{about} {after}").trim_end());
    }

    fn tell_secured(&mut self, group: Option<GroupAddress>) {
        // Groups that are in no file are nobody's business.
        if group.is_some_and(|group| !self.listeners.contains_key(&group.raw())) {
            return;
        }
        if !self.told.secured.insert(group.map(GroupAddress::raw)) {
            return;
        }
        match group {
            Some(group) => tracing::warn!(
                target: LOG,
                "what is said at the address {group} is only for those who have a key (KNX Secure), \
                 which cave-home cannot do yet"
            ),
            None => tracing::warn!(
                target: LOG,
                "some of what {} say is only for those who have a key (KNX Secure), which cave-home \
                 cannot do yet",
                self.way
            ),
        }
    }

    /// The adapter ends: nothing of it is there any more.
    pub fn leave(&self) {
        self.is_up.store(false, Ordering::Relaxed);
        for entity in &self.entities {
            // It fails if the home has stopped, which is as good.
            let _ = self.home.set_available(&entity.id, false);
        }
    }
}

/// An entity somebody has removed from the home is no trouble. That the home has
/// stopped is.
fn still(result: Result<(), Refused>) -> Result<(), Refused> {
    match result {
        Err(Refused::Stopped) => Err(Refused::Stopped),
        Err(error) => {
            tracing::debug!(target: LOG, "{PLATFORM}: {error}");
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}
