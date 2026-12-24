// SPDX-License-Identifier: Apache-2.0
//! All things of a house: which telegram is for whom, what is asked when, and
//! what became of what somebody wanted.

use super::asking::Asking;
use super::orders::{Failed, Order};
use super::point::{Content, Heard, Say};
use super::thing::{Thing, Voice, Words};
use super::{PLATFORM, Pace};
use crate::installation::Sync;
use crate::line::{LineEvent, NotSent, Trouble};
use crate::value::is_invalid;
use crate::{GroupAddress, GroupService, GroupTelegram, IndividualAddress, LOG};
use cave_home_hub::{OwnEntity, Refused};
use std::collections::{HashMap, HashSet, VecDeque};
use tokio::sync::oneshot;
use tokio::time::Instant;

/// A state nobody knows, in the words of Home Assistant.
const UNKNOWN: &str = "unknown";

/// How often something urgent is said that does not get to the bus.
const TIMES: u8 = 3;

/// How many steps or scenes wait for one group: as many as a group has scenes.
const MOST: usize = 64;

/// A thing, and what it is in the home.
pub struct Entity {
    pub own: OwnEntity,
    pub name: String,
    /// Where it stands in the file of the household.
    pub place: String,
    pub sync: Sync,
    pub thing: Box<dyn Thing>,
}

/// See the [module](self).
pub struct House {
    /// Where the bus is, for the log.
    way: String,
    entities: Vec<Entity>,
    /// Who listens to which group.
    listeners: HashMap<u16, Vec<usize>>,
    asking: Asking,
    pace: Pace,
    /// Whether the bus is there.
    is_up: bool,
    /// The address of the hub on the bus.
    own: IndividualAddress,
    /// What is on its way to the bus, by ticket.
    under_way: HashMap<u64, UnderWay>,
    /// Those of them that wait here, and the one that the line has. As long as
    /// they are here, a newer value can take the place of an older one.
    waiting: VecDeque<u64>,
    in_line: Option<u64>,
    /// The last one that nobody has confirmed in time, and whose it was.
    late: Option<(u64, GroupTelegram, Option<Author>)>,
    /// The newest order that each thing goes by, its own or one for others that it
    /// listens to as well.
    newest: Vec<u64>,
    next_ticket: u64,
    /// What people wait for, by number.
    orders: HashMap<u64, Waiting>,
    next_order: u64,
    told: Told,
}

struct UnderWay {
    say: Say,
    by: By,
    /// It is said for the so many-th time.
    times: u8,
}

/// The thing that has said something, and the order it is for.
#[derive(Debug, Clone, Copy)]
struct Author {
    place: usize,
    order: Option<u64>,
}

/// On whose behalf something is said.
enum By {
    /// These orders, one if none has taken the place of another, each for the
    /// thing at its place.
    Orders(Vec<(u64, usize)>),
    /// The thing at this place by itself.
    Thing(usize),
    /// A question or an answer.
    House,
}

/// Somebody who waits until all their telegrams were on the bus.
struct Waiting {
    left: usize,
    /// Whether some of them were given to the line.
    has_begun: bool,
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
    unfit: HashSet<(u16, bool)>,
    secured: HashSet<Option<u16>>,
    has_lost: bool,
}

impl By {
    /// The thing that has said it. With several orders it is the one of the
    /// newest, whose value it is.
    fn author(&self) -> Option<Author> {
        match self {
            Self::Orders(orders) => orders.first().map(|(order, place)| Author {
                place: *place,
                order: Some(*order),
            }),
            Self::Thing(place) => Some(Author {
                place: *place,
                order: None,
            }),
            Self::House => None,
        }
    }
}

impl Author {
    /// Whose voice that is for the thing at `place`, which goes by the order
    /// `newest`.
    const fn voice(self, place: usize, newest: u64) -> Voice {
        match self.order {
            Some(_) if self.place == place => Voice::Order,
            Some(order) if order < newest => Voice::Outdated,
            Some(_) => Voice::Other,
            None if self.place == place => Voice::Own,
            None => Voice::Neighbour,
        }
    }
}

impl House {
    pub fn new(way: String, entities: Vec<Entity>, pace: Pace) -> Self {
        let mut listeners: HashMap<u16, Vec<usize>> = HashMap::new();
        let mut asking = Asking::new(pace.answer);
        for (place, entity) in entities.iter().enumerate() {
            for group in entity.thing.groups() {
                let places = listeners.entry(group.raw()).or_default();
                if places.last() != Some(&place) {
                    places.push(place);
                }
            }
            for group in entity.thing.questions() {
                asking.add(group, entity.sync);
            }
        }
        Self {
            way,
            newest: vec![0; entities.len()],
            entities,
            listeners,
            asking,
            pace,
            is_up: false,
            own: IndividualAddress::from_raw(0),
            under_way: HashMap::new(),
            next_ticket: 0,
            orders: HashMap::new(),
            next_order: 1,
            waiting: VecDeque::new(),
            in_line: None,
            late: None,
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
                // Whoever was told that there is none is told this as well.
                if self.told.trouble.take().is_some() {
                    tracing::warn!(target: LOG, "connected to {}", self.way);
                } else {
                    tracing::info!(target: LOG, "connected to {}", self.way);
                }
                self.is_up = true;
                self.asking.begin(now);
                for place in 0..self.entities.len() {
                    if let Some((group, words)) = self.entities[place].thing.is_back(now) {
                        self.tell(group, place, words);
                    }
                    self.show(place, now)?;
                }
            }
            LineEvent::Down(trouble) => self.down(trouble, now)?,
            LineEvent::Telegram(telegram) => self.hear(&telegram, None, now)?,
            LineEvent::Sent(ticket) => {
                if let Some(UnderWay { say, by, .. }) = self.take(ticket) {
                    if say.service == GroupService::Read {
                        self.asking.is_asked(say.to, now);
                    } else {
                        // It was on the bus like any other, and those who
                        // listen there have heard it.
                        self.is_over(&by, say.to);
                        self.hear(&self.telegram(say), by.author(), now)?;
                    }
                    self.is_done(&by, None);
                }
            }
            LineEvent::NotSent(ticket, why) => {
                if let Some(sent) = self.take(ticket) {
                    self.is_not_sent(ticket, sent, why, now)?;
                }
            }
            LineEvent::Late(ticket) => {
                let late = self.late.take_if(|(late, ..)| *late == ticket);
                if let Some((_, telegram, author)) = late {
                    if telegram.service != GroupService::Read {
                        self.hear(&telegram, author, now)?;
                    }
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

    fn down(&mut self, trouble: Trouble, now: Instant) -> Result<(), Refused> {
        // It is said again each time a new connection does not work either.
        if std::mem::take(&mut self.is_up) {
            self.asking.end();
            // What waits is still given to the line, which refuses it at once: no
            // command waits for a new connection.
            for entity in &mut self.entities {
                entity.thing.forget(now);
                still(entity.own.set_available(false))?;
            }
        }
        if self.told.trouble.as_ref() != Some(&trouble) {
            tracing::warn!(target: LOG, "there is no connection to {}: {trouble}", self.way);
            self.told.trouble = Some(trouble);
        }
        Ok(())
    }

    /// `telegram` was on the bus, and the thing `author` has said it, if it is from
    /// the hub.
    fn hear(
        &mut self,
        telegram: &GroupTelegram,
        author: Option<Author>,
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
            let newest = &mut self.newest[place];
            let voice = author.map_or(Voice::Other, |author| author.voice(place, *newest));
            *newest = author
                .and_then(|author| author.order)
                .map_or(*newest, |order| order.max(*newest));
            let Heard {
                is_news,
                check,
                is_unfit,
                say,
            } = entity.thing.hear(telegram, voice, now);
            for group in check {
                self.asking.check(group, now + self.pace.check);
            }
            for say in say {
                self.answer(say);
            }
            let is_missing = is_invalid(&telegram.payload);
            if is_unfit && self.told.unfit.insert((group.raw(), is_missing)) {
                let words = if is_missing {
                    (
                        "the device behind",
                        "says that it has no value at the moment",
                    )
                } else {
                    (
                        "what is told about",
                        "is of another kind than the file says",
                    )
                };
                self.tell(group, place, words);
            }
            if is_news {
                self.show(place, now)?;
            }
        }
        Ok(())
    }

    /// Somebody has asked. One answer is enough for all who ask before it is on the
    /// bus, with the value of that moment.
    fn answer(&mut self, say: Say) {
        let is_same =
            |sent: &UnderWay| sent.say.service == say.service && sent.say.to.raw() == say.to.raw();
        let mut waiting = self.waiting.iter();
        let same = waiting.find(|ticket| self.under_way.get(ticket).is_some_and(is_same));
        match same.and_then(|ticket| self.under_way.get_mut(ticket)) {
            Some(sent) => sent.say = say,
            None => self.say(say, By::House, 1),
        }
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
        if !self.is_up {
            let _ = answer.send(Err(Failed::NotSent(NotSent::NoConnection)));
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
        if say.iter().any(|say| self.is_one_too_many(say)) {
            let _ = answer.send(Err(Failed::TooMany));
            return;
        }
        let number = self.next_order;
        self.next_order += 1;
        let waiting = Waiting {
            left: say.len(),
            has_begun: false,
            failed: None,
            answer,
        };
        self.orders.insert(number, waiting);
        for say in say {
            self.say(say, By::Orders(vec![(number, place)]), 1);
        }
    }

    /// Whether so many of these wait for the bus that another one would only make
    /// everybody wait longer.
    fn is_one_too_many(&self, say: &Say) -> bool {
        let is_same = |sent: &UnderWay| {
            sent.say.content == Content::Each && sent.say.to.raw() == say.to.raw()
        };
        let waiting = self.waiting.iter();
        let waiting = waiting.filter_map(|ticket| self.under_way.get(ticket));
        say.content == Content::Each && waiting.filter(|sent| is_same(sent)).count() >= MOST
    }

    /// What the line has had is through, or not.
    fn take(&mut self, ticket: u64) -> Option<UnderWay> {
        self.in_line = self.in_line.filter(|own| *own != ticket);
        self.under_way.remove(&ticket)
    }

    /// One telegram has come to its end.
    fn is_done(&mut self, by: &By, failed: Option<NotSent>) {
        if let By::Orders(orders) = by {
            for (number, _) in orders {
                self.is_done_for(*number, failed);
            }
        }
    }

    /// The thing that wanted something of `group` does not wait for it any more.
    fn is_over(&mut self, by: &By, group: GroupAddress) {
        if let Some(Author { place, .. }) = by.author() {
            self.entities[place].thing.is_over(group);
        }
    }

    /// `sent` did not get to the bus.
    fn is_not_sent(
        &mut self,
        ticket: u64,
        sent: UnderWay,
        why: NotSent,
        now: Instant,
    ) -> Result<(), Refused> {
        let UnderWay { say, by, times } = sent;
        let is_there = why != NotSent::NoConnection;
        if say.service == GroupService::Read && is_there {
            self.asking.is_not_asked(say.to, now);
        }
        self.is_over(&by, say.to);
        if why == NotSent::NotConfirmed {
            self.late = Some((ticket, self.telegram(say.clone()), by.author()));
        }
        // What is urgent is said once more, whoever waits for it.
        let urgent = by.author().filter(|_| say.is_urgent && is_there);
        if let Some(Author { place, .. }) = urgent {
            let thing = &mut self.entities[place].thing;
            if times < TIMES {
                if let Some(say) = thing.once_more(&say, now) {
                    self.say(say, by, times + 1);
                    return Ok(());
                }
            } else if let Some(words) = thing.gives_up(now) {
                self.tell(say.to, place, words);
                self.show(place, now)?;
            }
        }
        self.is_done(&by, Some(why));
        Ok(())
    }

    fn is_done_for(&mut self, number: u64, failed: Option<NotSent>) {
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

    /// Have `say` wait for its turn, for the so many-th time.
    fn say(&mut self, say: Say, mut by: By, times: u8) {
        // What is said once more is older than all that waits.
        if let (By::Orders(orders), 1) = (&mut by, times) {
            self.replace(&say, orders);
        }
        let is_urgent = |ticket: &&u64| {
            let sent = self.under_way.get(ticket);
            sent.is_some_and(|sent| sent.say.is_urgent)
        };
        let place = if say.is_urgent {
            self.waiting.iter().take_while(is_urgent).count()
        } else {
            self.waiting.len()
        };
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.waiting.insert(place, ticket);
        self.under_way.insert(ticket, UnderWay { say, by, times });
    }

    /// Only the newest value counts, and what a blind was told before it is told to
    /// stop does not count either. Whoever wanted that hears what becomes of `say`,
    /// which these `orders` are for.
    fn replace(&mut self, say: &Say, orders: &mut Vec<(u64, usize)>) {
        let thing = orders.first().map(|(_, place)| *place);
        let is_older = |sent: &UnderWay| {
            let By::Orders(older) = &sent.by else {
                return false;
            };
            let is_same_group = sent.say.to.raw() == say.to.raw();
            let is_same_thing = older.first().map(|(_, place)| *place) == thing;
            let is_stopped = say.content == Content::Stop
                && matches!(sent.say.content, Content::Whole | Content::Way(_));
            (is_same_group && say.content.replaces(sent.say.content))
                || (is_stopped && is_same_thing)
        };
        let waiting = self.waiting.iter().copied();
        let (older, others): (VecDeque<u64>, _) =
            waiting.partition(|ticket| self.under_way.get(ticket).is_some_and(is_older));
        self.waiting = others;
        for ticket in older {
            let Some(UnderWay { say, by, .. }) = self.under_way.remove(&ticket) else {
                continue;
            };
            self.is_over(&by, say.to);
            if let By::Orders(older) = by {
                orders.extend(older);
            }
        }
    }

    /// `say` as it goes to the bus.
    fn telegram(&self, say: Say) -> GroupTelegram {
        GroupTelegram {
            source: self.own,
            destination: say.to,
            service: say.service,
            payload: say.value,
        }
    }

    /// The next telegram for the line, if it is through with the one before.
    pub fn next_out(&mut self, now: Instant) -> Option<(u64, GroupTelegram)> {
        while self.in_line.is_none() {
            let ticket = self.waiting.pop_front()?;
            let Some(mut sent) = self.under_way.remove(&ticket) else {
                continue;
            };
            // Nobody waits for it any more, and nothing of it is on the bus.
            let is_wanted = match &sent.by {
                By::Orders(orders) => orders.iter().any(|(number, _)| {
                    let waiting = self.orders.get(number);
                    waiting.is_some_and(|one| one.has_begun || !one.answer.is_closed())
                }),
                By::Thing(_) | By::House => true,
            };
            let author = sent.by.author();
            if let Some(Author { place, .. }) = author.filter(|_| !is_wanted) {
                let thing = &mut self.entities[place].thing;
                thing.is_over(sent.say.to);
                if sent.say.is_urgent {
                    thing.gives_up(now);
                }
                self.is_done(&sent.by, Some(NotSent::NoConnection));
                continue;
            }
            if let Some(Author { place, order }) = author.filter(|_| self.is_up) {
                let Some(say) = self.say_now(sent.say, place, order, now) else {
                    self.is_done(&sent.by, None);
                    continue;
                };
                sent.say = say;
            }
            if let By::Orders(orders) = &sent.by {
                for (number, _) in orders {
                    if let Some(waiting) = self.orders.get_mut(number) {
                        waiting.has_begun = true;
                    }
                }
            }
            self.in_line = Some(ticket);
            let telegram = self.telegram(sent.say.clone());
            self.under_way.insert(ticket, sent);
            return Some((ticket, telegram));
        }
        None
    }

    /// It is the turn of `say`, which the thing at `place` has for the `order`. What
    /// is it by now?
    fn say_now(&mut self, say: Say, place: usize, order: Option<u64>, now: Instant) -> Option<Say> {
        let thing = &mut self.entities[place].thing;
        let Some(order) = order else {
            return thing.say_now(say, Voice::Own, now);
        };
        // What was urgent has overtaken it.
        let newest = &mut self.newest[place];
        if order < *newest {
            thing.is_over(say.to);
            return None;
        }
        let said = thing.say_now(say, Voice::Order, now);
        if said.is_none() {
            // It is so already, and stays so whatever was wanted before.
            *newest = order;
        }
        said
    }

    /// When something is due if nobody says anything until then.
    pub fn next_at(&self, now: Instant) -> Option<Instant> {
        if !self.is_up {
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
        if !self.is_up {
            return Ok(());
        }
        for place in 0..self.entities.len() {
            let thing = &mut self.entities[place].thing;
            if thing.next_at(now).is_some_and(|at| at <= now) {
                let say = thing.due(now);
                self.show(place, now)?;
                for say in say {
                    if say.service == GroupService::Read {
                        self.asking.check(say.to, now + self.pace.check);
                    } else {
                        self.say(say, By::Thing(place), 1);
                    }
                }
            }
        }
        for group in self.asking.due(now) {
            self.say(Say::question(group), By::House, 1);
        }
        for group in std::mem::take(&mut self.asking.silent) {
            let place = self
                .listeners
                .get(&group.raw())
                .and_then(|places| places.first());
            if let Some(place) = place.copied() {
                if self.told.silent.insert(group.raw()) {
                    self.tell(
                        group,
                        place,
                        ("nothing in the house tells the state of", ""),
                    );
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
        still(entity.own.report(state, attributes))
    }

    /// One sentence about the entity at `place` and its `group`. A person finds
    /// both in the file.
    fn tell(&self, group: GroupAddress, place: usize, (before, after): Words) {
        let Entity { name, place, .. } = &self.entities[place];
        let about = format!("{before} \"{name}\" (address {group}, {place})");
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
        let what = group.map_or_else(
            || format!("some of what {} say", self.way),
            |group| format!("what is said at the address {group}"),
        );
        tracing::warn!(
            target: LOG,
            "{what} is only for those who have a key (KNX Secure), which cave-home cannot do yet"
        );
    }

    /// Whether the line has something of which nobody knows yet what became.
    pub const fn is_saying(&self) -> bool {
        self.in_line.is_some()
    }

    /// The adapter ends: what is to be said before that, with tickets. Nothing
    /// that waits goes any more.
    pub fn last_words(&mut self) -> Vec<(u64, GroupTelegram)> {
        let things = self.entities.iter();
        let say: Vec<Say> = things
            .flat_map(|entity| entity.thing.last_words())
            .collect();
        self.waiting.clear();
        for say in say {
            self.say(say, By::House, 1);
        }
        let tickets = self.waiting.iter();
        let words = tickets.filter_map(|ticket| {
            let sent = self.under_way.get(ticket)?;
            Some((*ticket, self.telegram(sent.say.clone())))
        });
        words.collect()
    }

    /// The adapter ends: nothing of it is there any more.
    pub fn leave(&mut self) {
        self.is_up = false;
        for entity in &self.entities {
            // It fails if the home has stopped, which is as good.
            let _ = entity.own.set_available(false);
        }
    }
}

/// An entity somebody has removed from the home is no trouble. That the home has
/// stopped is.
fn still(result: Result<(), Refused>) -> Result<(), Refused> {
    if result == Err(Refused::Stopped) {
        return result;
    }
    if let Err(error) = result {
        tracing::debug!(target: LOG, "{PLATFORM}: {error}");
    }
    Ok(())
}
