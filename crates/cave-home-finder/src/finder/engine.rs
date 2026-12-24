// SPDX-License-Identifier: Apache-2.0
//! The task that does the work: it waits for messages, for the time and for
//! orders, and everything it knows belongs to it alone.

use super::{Command, Config, Shared};
use crate::book::Book;
use crate::found::Change;
use crate::kind::Kind;
use crate::mdns::Listener;
use crate::net::{Heard, Interfaces, Link, NAMES, Sockets, Way, links, names_in};
use crate::pace::Pace;
use crate::sighting::Sighting;
use crate::ssdp::{Description, Job, Neighbours, fetch};
use crate::store::{Kept, Read, Store};
use crate::words::{FinderError, Trouble};
use crate::{knx, table, unifi};
use fastrand::Rng;
use parking_lot::Mutex;
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

/// How often to look for other networks and other sticks.
const LOOK: Duration = Duration::from_secs(3);
/// The first pause between two searches and the longest one.
const SEARCH: (Duration, Duration) = (Duration::from_secs(3), Duration::from_secs(1800));
/// How long an answer to a search counts: two searches can be lost.
const ANSWER: Duration = Duration::from_secs(75 * 60);
/// The most devices that have answered to a search, together and at one
/// address.
const MOST_ANSWERS: (usize, usize) = (300, 10);
/// The list is put in order this often at most.
const UPDATE: Duration = Duration::from_millis(100);
/// The file is written this often at most, unless somebody waits for it.
const SAVE: Duration = Duration::from_secs(30);
/// But a device that comes or goes is there soon: somebody may look for it in
/// the list.
const SAVE_SOON: Duration = Duration::from_secs(1);
/// So long after the start, and after it was there, a network may be missing
/// without a line in the log: a hub is often faster than its router.
const GRACE: Duration = Duration::from_secs(30);
/// So many messages wait for being read.
const WAITING: usize = 2048;
/// So many are read before something else has its turn.
const AT_ONCE: usize = 256;

pub(super) struct Engine {
    config: Config,
    shared: Arc<Mutex<Shared>>,
    random: Rng,

    networks: BTreeMap<u32, Network>,
    /// The ones that are away, and until when they are waited for.
    gone: BTreeMap<u32, Instant>,
    to_us: mpsc::Sender<Heard>,
    heard: mpsc::Receiver<Heard>,

    listener: Listener,
    neighbours: Neighbours,
    fetches: JoinSet<(Job, Option<Description>)>,
    answers: BTreeMap<(Kind, String), Answer>,
    sticks: Vec<Sighting>,

    book: Book,
    store: Store,
    saved: Option<Kept>,
    /// The file with what is ignored, as it was when it was read or written last.
    ignored_file: Option<Vec<u8>>,
    /// Since when there is no network.
    lonely_since: Option<Instant>,

    look_at: Instant,
    update_at: Option<Instant>,
    save_at: Option<Instant>,
    network_troubles: Vec<Trouble>,
    save_trouble: Option<Trouble>,
    /// The troubles that are in the log.
    logged: Vec<Trouble>,
    writes: Writes,
}

/// What has answered to a search.
struct Answer {
    sighting: Sighting,
    /// Who has sent it. It can name other addresses as its own.
    from: IpAddr,
    link: u32,
    ends: Instant,
}

/// Says when the file is to be written. The hub may have it on a memory card,
/// which does not last for ever, and some devices come and go all day.
struct Writes {
    last: Option<Instant>,
    /// How many can be written at once because of something new, and since when
    /// that is counted.
    quick: u32,
    since: Instant,
}

/// So many times something new is in the file at once; one more every five
/// minutes.
const QUICK: u32 = 10;
const ONE_MORE: Duration = Duration::from_secs(300);

impl Writes {
    const fn new(now: Instant) -> Self {
        Self {
            last: None,
            quick: QUICK,
            since: now,
        }
    }

    const fn is_done(&mut self, now: Instant) {
        self.last = Some(now);
    }

    /// When to write what has changed `now`: after a quiet while soon, and
    /// otherwise 30 seconds after the last time. News is for somebody who may be
    /// looking at the list.
    fn after(&mut self, is_news: bool, now: Instant) -> Instant {
        while self.quick < QUICK && self.since + ONE_MORE <= now {
            self.quick += 1;
            self.since += ONE_MORE;
        }
        if self.quick == QUICK {
            self.since = now;
        }
        let soon = now + SAVE_SOON;
        if is_news && self.quick > 0 {
            self.quick -= 1;
            return soon;
        }
        self.last.map_or(soon, |last| soon.max(last + SAVE))
    }
}

struct Network {
    sockets: Sockets,
    search: Pace,
}

impl Engine {
    pub(super) fn new(
        config: Config,
        book: Book,
        store: Store,
        shared: Arc<Mutex<Shared>>,
    ) -> Self {
        let (to_us, heard) = mpsc::channel(WAITING);
        let now = Instant::now();
        Self {
            shared,
            random: Rng::new(),
            networks: BTreeMap::new(),
            to_us,
            heard,
            listener: Listener::new(table::services(), config.away),
            config,
            gone: BTreeMap::new(),
            neighbours: Neighbours::default(),
            fetches: JoinSet::new(),
            answers: BTreeMap::new(),
            sticks: Vec::new(),
            saved: None,
            book,
            ignored_file: store.ignored_content().unwrap_or_default(),
            lonely_since: None,
            store,
            look_at: now,
            update_at: Some(now),
            // That nothing was found is something to know as well.
            save_at: Some(now + SAVE_SOON),
            network_troubles: Vec::new(),
            save_trouble: None,
            logged: Vec::new(),
            writes: Writes::new(now),
        }
    }

    pub(super) async fn run(mut self, mut orders: mpsc::UnboundedReceiver<Command>) {
        loop {
            self.tick(Instant::now()).await;
            let wake = self.wake();
            tokio::select! {
                order = orders.recv() => match order {
                    Some(order) => self.obey(order).await,
                    None => break,
                },
                Some(first) = self.heard.recv() => self.hear(&first),
                Some(done) = self.fetches.join_next() => {
                    if let Ok((job, description)) = done {
                        self.neighbours.fetched(&job, description, Instant::now());
                        self.has_news();
                    }
                }
                () = tokio::time::sleep_until(wake.into()) => {}
            }
        }
        self.networks.clear();
        self.fetches.shutdown().await;
        self.save().await;
        self.shared.lock().changes = None;
    }

    fn wake(&self) -> Instant {
        [
            self.listener.wake(),
            self.neighbours.wake(),
            self.book.wake(),
            self.update_at,
            self.save_at,
            self.answers.values().map(|answer| answer.ends).min(),
            self.networks
                .values()
                .map(|network| network.search.next())
                .min(),
        ]
        .into_iter()
        .flatten()
        .fold(self.look_at, Instant::min)
    }

    async fn tick(&mut self, now: Instant) {
        if self.look_at <= now {
            self.look_at = now + LOOK;
            self.look_at_networks(now);
            self.look_at_sticks();
            self.look_at_ignored(now);
        }
        let listener_wakes = self.listener.wake().is_some_and(|at| at <= now);
        for (link, bytes) in self.listener.due(now) {
            if let Some(network) = self.networks.get(&link) {
                network.sockets.ask(&bytes).await;
            }
        }
        for network in self.networks.values_mut() {
            if network.search.is_due(now, &mut self.random) {
                network.sockets.search().await;
            }
        }
        for job in self.neighbours.fetch(now) {
            self.fetches.spawn(async move {
                let description = fetch::description(&job).await;
                if let Err(why) = &description {
                    tracing::debug!(place = %job.place, %why, "no description");
                }
                (job, description.ok())
            });
        }
        let neighbours_wake = self.neighbours.wake().is_some_and(|at| at <= now);
        self.neighbours.forget(now);
        let count = self.answers.len();
        self.answers.retain(|_, answer| answer.ends > now);
        let is_shorter = self.answers.len() < count;
        let book_wakes = self.book.wake().is_some_and(|at| at <= now);
        if listener_wakes || neighbours_wake || is_shorter || book_wakes {
            // Something may be over, or a device has settled.
            self.update_at = Some(now);
        }
        if self.update_at.is_some_and(|at| at <= now) {
            self.update(now);
        }
        if self.save_at.is_some_and(|at| at <= now) {
            self.save().await;
        }
    }

    /// Something is new. More of it may come in the next moment.
    fn has_news(&mut self) {
        self.update_at
            .get_or_insert_with(|| Instant::now() + UPDATE);
    }

    // --- the networks --------------------------------------------------------

    fn look_at_networks(&mut self, now: Instant) {
        self.take_networks(links(&self.config.interfaces), now);
    }

    /// `there` are the networks of this computer, if the system says so.
    fn take_networks(&mut self, there: std::io::Result<Vec<Link>>, now: Instant) {
        let there = match there {
            Ok(there) => there,
            Err(error) => {
                let reason = error.to_string();
                self.network_troubles = vec![Trouble::NetworksUnknown { reason }];
                self.tell_troubles();
                return;
            }
        };
        let gone: Vec<u32> = self
            .networks
            .keys()
            .filter(|number| !there.iter().any(|link| link.number == **number))
            .copied()
            .collect();
        for number in gone {
            self.networks.remove(&number);
            self.listener.link_went(number, now);
            self.gone.insert(number, now + self.config.away);
        }
        self.gone.retain(|number, until| {
            if there.iter().any(|link| link.number == *number) {
                return false;
            }
            let is_waited_for = *until > now;
            if !is_waited_for {
                self.neighbours.link_is_gone(*number);
                self.answers.retain(|_, answer| answer.link != *number);
                self.update_at = Some(now);
            }
            is_waited_for
        });
        let mut troubles = Vec::new();
        for link in there {
            if let Err(error) = self.enter(link.clone(), now) {
                troubles.push(Trouble::CannotListen {
                    network: link.name,
                    reason: error.to_string(),
                });
            }
        }
        if self.networks.is_empty() {
            self.lonely_since.get_or_insert(now);
            troubles.extend(self.why_there_is_none(&names_in(Path::new(NAMES))));
        } else {
            self.lonely_since = None;
        }
        if self.listener.is_full() {
            troubles.push(Trouble::TooMany);
        }
        self.network_troubles = troubles;
        self.tell_troubles();
    }

    /// Why there is no network to look in, on a computer that has networks with
    /// the names `there`.
    fn why_there_is_none(&self, there: &BTreeSet<String>) -> Vec<Trouble> {
        let Interfaces::Only(names) = &self.config.interfaces else {
            return vec![Trouble::NoNetwork];
        };
        let is_nowhere = |name: &&String| !there.contains(*name);
        let mut troubles: Vec<Trouble> = names
            .iter()
            .filter(is_nowhere)
            .map(|network| Trouble::NoSuchNetwork {
                network: network.clone(),
            })
            .collect();
        if troubles.len() < names.len() || names.is_empty() {
            troubles.push(Trouble::NoNetwork);
        }
        troubles
    }

    /// A network is there: it is new, or it was there before.
    fn enter(&mut self, link: Link, now: Instant) -> std::io::Result<()> {
        let number = link.number;
        let fits = |network: &&mut Network| network.sockets.fit(&link);
        if let Some(network) = self.networks.get_mut(&number).filter(fits) {
            if network.sockets.link().nets != link.nets {
                self.listener.link_has(number, &link.nets);
                // Another address of a device may be the best one now.
                self.update_at = Some(now);
                network.sockets.set_link(link);
            }
            return network.sockets.open();
        }
        self.listener.link_came(number, &link.nets, now);
        self.update_at = Some(now);
        let mut sockets = Sockets::new(link, self.config.ports, self.to_us.clone());
        let result = sockets.open();
        let (first, longest) = SEARCH;
        let search = Pace::new(first, longest, now, &mut self.random);
        self.networks.insert(number, Network { sockets, search });
        result
    }

    fn look_at_sticks(&mut self) {
        let Some(places) = &self.config.sticks else {
            return;
        };
        // Reading these small files of the system takes less than a
        // millisecond.
        let sticks: Vec<Sighting> = places.sticks().iter().map(table::by_usb).collect();
        let ids = |sticks: &[Sighting]| -> Vec<_> {
            let id = |one: &Sighting| (one.unique_id.clone(), one.path.clone());
            sticks.iter().map(id).collect()
        };
        if ids(&sticks) != ids(&self.sticks) {
            self.sticks = sticks;
            self.has_news();
        }
    }

    /// Somebody beside the finder can have changed what is ignored.
    fn look_at_ignored(&mut self, now: Instant) {
        let Ok(content) = self.store.ignored_content() else {
            return;
        };
        if content == self.ignored_file {
            return;
        }
        self.ignored_file = content;
        match self.store.ignored() {
            Ok(Read::Content(ignored)) => self.book.set_ignored(ignored),
            Ok(Read::None) => self.book.set_ignored(Vec::new()),
            // What nobody can understand changes nothing.
            Ok(Read::Damaged) | Err(_) => return,
        }
        self.update_at = Some(now);
    }

    // --- hearing -------------------------------------------------------------

    fn hear(&mut self, first: &Heard) {
        let now = Instant::now();
        let mut has_changed = self.hear_one(first, now);
        for _ in 0..AT_ONCE {
            let Ok(next) = self.heard.try_recv() else {
                break;
            };
            has_changed |= self.hear_one(&next, now);
        }
        if has_changed {
            self.has_news();
        }
    }

    /// Says whether what is known is another than before.
    fn hear_one(&mut self, heard: &Heard, now: Instant) -> bool {
        let (from, bytes) = (heard.from, heard.bytes.as_slice());
        if heard.way == Way::Mdns {
            return self.listener.hear(heard.link, from, bytes, now);
        }
        // The others answer to this computer alone; one from another network
        // has nothing to say here.
        let is_near = self
            .networks
            .get(&heard.link)
            .is_some_and(|network| network.sockets.link().nets.iter().any(|net| net.has(from)));
        if !is_near {
            return false;
        }
        if heard.way == Way::Announcement {
            self.neighbours.hear(heard.link, from, bytes, now)
        } else if let Some(gateway) = knx::read(bytes, from) {
            self.answered(heard.link, from, table::by_knx(&gateway, now))
        } else if let Some(reply) = unifi::read(bytes) {
            table::by_unifi(&reply, from, now)
                .is_some_and(|sighting| self.answered(heard.link, from, sighting))
        } else {
            self.neighbours.hear(heard.link, from, bytes, now)
        }
    }

    /// Something has answered to a search. Says whether that is another answer
    /// than before.
    fn answered(&mut self, link: u32, from: IpAddr, sighting: Sighting) -> bool {
        let key = (sighting.kind, sighting.unique_id.clone());
        let (all, of_one) = MOST_ANSWERS;
        let before = self.answers.get(&key);
        let is_there = before.is_some();
        let is_as_before = before.is_some_and(|before| before.sighting.is_as(&sighting));
        let from_there = |answer: &&Answer| answer.from == from;
        let has_room = is_there
            || (self.answers.len() < all
                && self.answers.values().filter(from_there).count() < of_one);
        if has_room {
            let ends = sighting.heard + ANSWER;
            let answer = Answer {
                sighting,
                from,
                link,
                ends,
            };
            self.answers.insert(key, answer);
        }
        has_room && !is_as_before
    }

    // --- telling -------------------------------------------------------------

    fn update(&mut self, now: Instant) {
        self.update_at = None;
        let announced = self.listener.announced();
        let mut sightings: Vec<Sighting> = announced.iter().filter_map(table::by_service).collect();
        let seen = self.neighbours.seen();
        sightings.extend(seen.iter().filter_map(table::by_description));
        sightings.extend(self.answers.values().map(|answer| answer.sighting.clone()));
        sightings.extend(self.sticks.iter().cloned());
        let mut changes = self.book.update(sightings, now);
        changes.extend(self.book.take_news().into_iter().map(Change::New));
        if changes.is_empty() {
            return;
        }
        let comes_or_goes = |change: &Change| !matches!(change, Change::Changed(_));
        let save_at = if changes.iter().any(comes_or_goes) {
            let is_news = changes.iter().any(|one| matches!(one, Change::New(_)));
            self.writes.after(is_news, now)
        } else {
            now + SAVE
        };
        {
            let mut shared = self.shared.lock();
            shared.list = self.book.list();
            for change in changes {
                if let Some(sender) = &shared.changes {
                    // Without a reader there is nobody to tell.
                    let _ = sender.send(change);
                }
            }
        }
        self.save_at = Some(self.save_at.map_or(save_at, |at| at.min(save_at)));
    }

    fn tell_troubles(&mut self) {
        let troubles: Vec<Trouble> = self
            .network_troubles
            .iter()
            .chain(&self.save_trouble)
            .cloned()
            .collect();
        self.shared.lock().troubles.clone_from(&troubles);
        let is_too_early = self
            .lonely_since
            .is_some_and(|since| since.elapsed() < GRACE);
        let mut logged = Vec::new();
        for trouble in troubles {
            let is_no_network =
                matches!(trouble, Trouble::NoNetwork | Trouble::NoSuchNetwork { .. });
            if is_no_network && is_too_early {
                continue;
            }
            if !self.logged.contains(&trouble) {
                tracing::warn!("{trouble}");
            }
            logged.push(trouble);
        }
        self.logged = logged;
    }

    // --- orders and the file -------------------------------------------------

    async fn obey(&mut self, order: Command) {
        let now = Instant::now();
        match order {
            Command::SetKnown(known) => {
                self.book.set_known(known);
                self.update(now);
                // Whoever has taken a device in looks at the list again.
                let soon = now + SAVE_SOON;
                self.save_at = self.save_at.map(|at| at.min(soon));
            }
            Command::LookAgain => {
                self.listener.look_again(now);
                for network in self.networks.values_mut() {
                    network.search.restart(now, &mut self.random);
                }
            }
            Command::Ignore(id, ignore, answer) => {
                // What somebody else has written a moment ago counts as well.
                self.look_at_ignored(now);
                let is_done = if ignore {
                    self.book.ignore(&id)
                } else {
                    self.book.notice_again(&id)
                };
                let result = if is_done {
                    self.update(now);
                    self.save_ignored().await
                } else {
                    Err(FinderError::NotThere)
                };
                // Whoever has asked may not wait any more.
                let _ = answer.send(result);
            }
        }
    }

    async fn save_ignored(&mut self) -> Result<(), FinderError> {
        let ignored = self.book.ignored().to_vec();
        let store = self.store.clone();
        let written = tokio::task::spawn_blocking(move || {
            store.write_ignored(ignored)?;
            store.ignored_content()
        });
        let written = written.await;
        let path = self.store.ignored_path();
        match written.unwrap_or_else(|error| Err(std::io::Error::other(error))) {
            Ok(content) => {
                self.ignored_file = content;
                self.save_trouble = None;
                self.tell_troubles();
                Ok(())
            }
            Err(error) => {
                let reason = error.to_string();
                self.save_trouble = Some(Trouble::CannotSave {
                    path: path.clone(),
                    reason: reason.clone(),
                });
                self.tell_troubles();
                Err(FinderError::NotSaved { path, reason })
            }
        }
    }

    /// Have in the file what is to be there after a restart.
    async fn save(&mut self) {
        self.save_at = None;
        // What is ignored has a file of its own.
        let kept = Kept {
            ignored: Vec::new(),
            ..self.book.to_keep()
        };
        if self.saved.as_ref() == Some(&kept) {
            return;
        }
        let store = self.store.clone();
        let content = kept.clone();
        // An SD card can take its time.
        let written =
            tokio::task::spawn_blocking(move || store.write_found(content.found, content.told))
                .await;
        let result = written.unwrap_or_else(|error| Err(std::io::Error::other(error)));
        match result {
            Ok(()) => {
                self.saved = Some(kept);
                self.writes.is_done(Instant::now());
                self.save_trouble = None;
            }
            Err(error) => {
                self.saved = None;
                self.save_at = Some(Instant::now() + SAVE);
                self.save_trouble = Some(Trouble::CannotSave {
                    path: self.store.path(),
                    reason: error.to_string(),
                });
            }
        }
        self.tell_troubles();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Net;
    use crate::testing::{Answer, Folder, LINK, TestResult, at};
    use std::io;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_device_that_comes_and_goes_all_day_is_written_twice_a_minute_at_most() {
        let begin = Instant::now();
        let mut writes = Writes::new(begin);
        let mut count = 0;
        let mut next: Option<Instant> = None;
        for second in 0..600 {
            let now = begin + Duration::from_secs(second);
            if next.is_some_and(|at| at <= now) {
                writes.is_done(now);
                next = None;
                count += 1;
            }
            if second % 6 == 0 {
                let at = writes.after(false, now);
                next = Some(next.map_or(at, |before| before.min(at)));
            }
        }
        assert!((15..=20).contains(&count), "{count}");
    }

    #[test]
    fn what_is_new_is_written_at_once_unless_there_is_something_new_all_the_time() {
        let begin = Instant::now();
        let mut writes = Writes::new(begin);
        let quick = |writes: &mut Writes, now: Instant| {
            let is_quick = writes.after(true, now) <= now + SAVE_SOON;
            writes.is_done(now);
            is_quick
        };
        let count = (0..60).filter(|second| quick(&mut writes, begin + SECOND * *second));
        assert_eq!(count.count(), 10);
        let later = begin + Duration::from_secs(3600);
        assert!(quick(&mut writes, later));
        assert!(quick(&mut writes, later + SECOND));
    }

    /// An engine in `folder` that has nothing to do yet.
    fn engine(folder: &Folder, interfaces: Interfaces) -> Engine {
        let mut config = Config::new(folder.path().to_owned());
        config.sticks = None;
        config.interfaces = interfaces;
        let now = Instant::now();
        let book = Book::new(Kept::default(), config.settle, now);
        let shared = Arc::new(Mutex::new(Shared {
            list: Vec::new(),
            troubles: Vec::new(),
            changes: None,
        }));
        let store = Store::new(folder.path().to_owned());
        let mut engine = Engine::new(config, book, store, shared);
        engine.update_at = None;
        engine
    }

    #[test]
    fn the_list_is_put_in_order_when_something_has_changed() -> TestResult {
        let folder = Folder::new()?;
        let mut engine = engine(&folder, Interfaces::Home);
        let now = Instant::now();
        let near = Net::new(at("192.0.2.1"), 24);
        engine.listener.link_came(LINK, &[near], now);
        let bridge = Answer::new("_hue._tcp.local", "Hall", "hue.local", 443);
        let heard = |answer: Answer| Heard {
            link: LINK,
            way: Way::Mdns,
            from: at("192.0.2.9"),
            bytes: answer.address("192.0.2.9").bytes(),
        };
        let first = heard(bridge.clone());
        engine.hear(&first);
        assert!(engine.update_at.take().is_some());
        engine.hear(&first);
        assert_eq!(engine.update_at, None);
        // One that says something else is enough, whatever comes after it.
        let other = bridge.txt(&["a=b"]);
        engine.to_us.try_send(heard(other.clone()))?;
        engine.hear(&heard(other));
        assert!(engine.update_at.take().is_some());
        Ok(())
    }

    #[test]
    fn an_answer_to_a_search_counts_when_it_is_another_one() -> TestResult {
        let folder = Folder::new()?;
        let mut engine = engine(&folder, Interfaces::Home);
        let from = at("192.0.2.9");
        let now = Instant::now();
        let mut says_more = |name: &str, second: u32| {
            let one = Sighting::new(Kind::KnxGateway, "a", now + SECOND * second);
            engine.answered(LINK, from, one.name(Some(name.to_owned())))
        };
        assert!(says_more("Office", 0));
        assert!(!says_more("Office", 9));
        assert!(says_more("Hall", 10));
        let ends = engine.answers.values().map(|answer| answer.ends).next();
        assert_eq!(ends, Some(now + SECOND * 10 + ANSWER));
        Ok(())
    }

    /// One device has so many answers, and none of them is counted for another
    /// device whose address it names.
    #[test]
    fn an_answer_is_counted_for_the_device_that_has_sent_it() -> TestResult {
        let folder = Folder::new()?;
        let mut engine = engine(&folder, Interfaces::Home);
        let [one, other] = [at("192.0.2.9"), at("192.0.2.10")];
        let mut takes = |id: &str, from: IpAddr| {
            let both = [from, other].map(|ip| std::net::SocketAddr::new(ip, 443));
            let sighting = Sighting::new(Kind::UnifiConsole, id, Instant::now());
            engine.answered(LINK, from, sighting.at(both.to_vec()))
        };
        for number in 0..MOST_ANSWERS.1 {
            assert!(takes(&format!("one-{number}"), one));
        }
        assert!(!takes("one more", one));
        assert!(takes("other", other));
        Ok(())
    }

    /// Which address of a device is the best one depends on it.
    #[test]
    fn another_address_of_this_computer_is_a_reason_to_look_at_the_list() -> TestResult {
        let folder = Folder::new()?;
        let mut engine = engine(&folder, Interfaces::Home);
        let now = Instant::now();
        let mut take = |addresses: &[&str]| {
            let nets = addresses.iter().map(|one| Net::new(at(one), 64)).collect();
            let link = Link {
                number: LINK,
                name: "not-there".to_owned(),
                nets,
            };
            engine.take_networks(Ok(vec![link]), now);
            engine.update_at.take().is_some()
        };
        assert!(take(&["2001:db8::1"]));
        assert!(!take(&["2001:db8::1"]));
        assert!(take(&["2001:db8::1", "2001:db8:1::1"]));
        assert!(!take(&["2001:db8::1", "2001:db8:1::1"]));
        Ok(())
    }

    #[test]
    fn a_name_that_no_network_has_is_told_with_that_name() -> TestResult {
        let folder = Folder::new()?;
        let only = |names: &[&str]| {
            let names = names.iter().map(|name| (*name).to_owned());
            Interfaces::Only(names.collect())
        };
        let nobody = |network: &str| Trouble::NoSuchNetwork {
            network: network.to_owned(),
        };
        let there = ["eth0".to_owned(), "lo".to_owned()].into();
        for (interfaces, expected) in [
            (only(&["etho"]), vec![nobody("etho")]),
            (
                only(&["etho", "wlno"]),
                vec![nobody("etho"), nobody("wlno")],
            ),
            // Its cable is out.
            (only(&["eth0"]), vec![Trouble::NoNetwork]),
            (
                only(&["etho", "eth0"]),
                vec![nobody("etho"), Trouble::NoNetwork],
            ),
            (Interfaces::Home, vec![Trouble::NoNetwork]),
        ] {
            let engine = engine(&folder, interfaces);
            assert_eq!(engine.why_there_is_none(&there), expected);
        }
        Ok(())
    }

    /// The system does not say which networks there are, as in a service that
    /// may not ask. Nobody would know why nothing is found.
    #[test]
    fn a_person_hears_that_the_networks_are_not_known() -> TestResult {
        let folder = Folder::new()?;
        let mut engine = engine(&folder, Interfaces::Home);
        let now = Instant::now();
        engine.take_networks(Err(io::Error::other("not allowed")), now);
        let trouble = Trouble::NetworksUnknown {
            reason: "not allowed".to_owned(),
        };
        assert_eq!(engine.shared.lock().troubles, [trouble]);
        engine.take_networks(Ok(Vec::new()), now);
        assert_eq!(engine.shared.lock().troubles, [Trouble::NoNetwork]);
        Ok(())
    }
}
