// SPDX-License-Identifier: Apache-2.0
//! The task that does the work: it waits for messages, for the time and for
//! orders, and everything it knows belongs to it alone.

use super::{Command, Config, Shared};
use crate::book::Book;
use crate::kind::Kind;
use crate::mdns::Listener;
use crate::net::{Heard, Link, Sockets, Way, links};
use crate::pace::Pace;
use crate::sighting::Sighting;
use crate::ssdp::{Description, Job, Neighbours, fetch};
use crate::store::{Kept, Store};
use crate::words::{FinderError, Trouble};
use crate::{knx, table, unifi};
use fastrand::Rng;
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::net::IpAddr;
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

    look_at: Instant,
    update_at: Option<Instant>,
    save_at: Option<Instant>,
    network_troubles: Vec<Trouble>,
    save_trouble: Option<Trouble>,
}

/// What has answered to a search.
struct Answer {
    sighting: Sighting,
    link: u32,
    ends: Instant,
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
            saved: Some(book.to_keep()),
            book,
            store,
            look_at: now,
            update_at: Some(now),
            save_at: None,
            network_troubles: Vec::new(),
            save_trouble: None,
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
            troubles.push(Trouble::NoNetwork);
        }
        if self.listener.is_full() {
            troubles.push(Trouble::TooMany);
        }
        self.network_troubles = troubles;
        self.tell_troubles();
    }

    /// A network is there: it is new, or it was there before.
    fn enter(&mut self, link: Link, now: Instant) -> std::io::Result<()> {
        let number = link.number;
        let fits = |network: &&mut Network| network.sockets.fit(&link);
        if let Some(network) = self.networks.get_mut(&number).filter(fits) {
            if network.sockets.link().nets != link.nets {
                self.listener.link_has(number, &link.nets);
                network.sockets.set_link(link);
            }
            return network.sockets.open();
        }
        self.listener.link_came(number, &link.nets, now);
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

    // --- hearing -------------------------------------------------------------

    fn hear(&mut self, first: &Heard) {
        let now = Instant::now();
        self.hear_one(first, now);
        for _ in 0..AT_ONCE {
            let Ok(next) = self.heard.try_recv() else {
                break;
            };
            self.hear_one(&next, now);
        }
        self.has_news();
    }

    fn hear_one(&mut self, heard: &Heard, now: Instant) {
        let (from, bytes) = (heard.from, heard.bytes.as_slice());
        if heard.way == Way::Mdns {
            self.listener.hear(heard.link, from, bytes, now);
            return;
        }
        // The others answer to this computer alone; one from another network
        // has nothing to say here.
        let is_near = self
            .networks
            .get(&heard.link)
            .is_some_and(|network| network.sockets.link().nets.iter().any(|net| net.has(from)));
        if !is_near {
            return;
        }
        if heard.way == Way::Announcement {
            self.neighbours.hear(heard.link, from, bytes, now);
        } else if let Some(gateway) = knx::read(bytes, from) {
            self.answered(heard.link, from, table::by_knx(&gateway, now));
        } else if let Some(reply) = unifi::read(bytes) {
            if let Some(sighting) = table::by_unifi(&reply, from, now) {
                self.answered(heard.link, from, sighting);
            }
        } else {
            self.neighbours.hear(heard.link, from, bytes, now);
        }
    }

    fn answered(&mut self, link: u32, from: IpAddr, sighting: Sighting) {
        let key = (sighting.kind, sighting.unique_id.clone());
        let (all, of_one) = MOST_ANSWERS;
        let is_there = self.answers.contains_key(&key);
        let from_there = |answer: &&Answer| answer.sighting.ips().any(|ip| ip == from);
        if is_there
            || (self.answers.len() < all
                && self.answers.values().filter(from_there).count() < of_one)
        {
            let ends = sighting.heard + ANSWER;
            let answer = Answer {
                sighting,
                link,
                ends,
            };
            self.answers.insert(key, answer);
        }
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
        let changes = self.book.update(sightings, now);
        if changes.is_empty() {
            return;
        }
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
        self.save_at.get_or_insert(now + SAVE);
    }

    fn tell_troubles(&self) {
        let troubles: Vec<Trouble> = self
            .network_troubles
            .iter()
            .chain(&self.save_trouble)
            .cloned()
            .collect();
        let before = std::mem::replace(&mut self.shared.lock().troubles, troubles.clone());
        for trouble in troubles.iter().filter(|trouble| !before.contains(trouble)) {
            tracing::warn!("{trouble}");
        }
    }

    // --- orders and the file -------------------------------------------------

    async fn obey(&mut self, order: Command) {
        let now = Instant::now();
        match order {
            Command::SetKnown(known) => {
                self.book.set_known(known);
                self.update(now);
            }
            Command::LookAgain => {
                self.listener.look_again(now);
                for network in self.networks.values_mut() {
                    network.search.restart(now, &mut self.random);
                }
            }
            Command::Ignore(id, ignore, answer) => {
                let is_done = if ignore {
                    self.book.ignore(&id)
                } else {
                    self.book.notice_again(&id)
                };
                let result = if is_done {
                    self.update(now);
                    self.save().await;
                    match &self.save_trouble {
                        Some(Trouble::CannotSave { path, reason }) => Err(FinderError::NotSaved {
                            path: path.clone(),
                            reason: reason.clone(),
                        }),
                        _ => Ok(()),
                    }
                } else {
                    Err(FinderError::NotThere)
                };
                // Whoever has asked may not wait any more.
                let _ = answer.send(result);
            }
        }
    }

    /// Have in the file what is to be there after a restart.
    async fn save(&mut self) {
        self.save_at = None;
        let kept = self.book.to_keep();
        if self.saved.as_ref() == Some(&kept) {
            return;
        }
        let store = self.store.clone();
        let content = kept.clone();
        // An SD card can take its time.
        let written = tokio::task::spawn_blocking(move || store.write(content)).await;
        let result = written.unwrap_or_else(|error| Err(std::io::Error::other(error)));
        match result {
            Ok(()) => {
                self.saved = Some(kept);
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
    use crate::testing::{Folder, TestResult};
    use std::io;

    /// The system does not say which networks there are, as in a service that
    /// may not ask. Nobody would know why nothing is found.
    #[test]
    fn a_person_hears_that_the_networks_are_not_known() -> TestResult {
        let folder = Folder::new()?;
        let mut config = Config::new(folder.path().to_owned());
        config.sticks = None;
        let now = Instant::now();
        let book = Book::new(Kept::default(), config.settle, now);
        let shared = Arc::new(Mutex::new(Shared {
            list: Vec::new(),
            troubles: Vec::new(),
            changes: None,
        }));
        let store = Store::new(folder.path().to_owned());
        let mut engine = Engine::new(config, book, store, Arc::clone(&shared));
        engine.take_networks(Err(io::Error::other("not allowed")), now);
        let trouble = Trouble::NetworksUnknown {
            reason: "not allowed".to_owned(),
        };
        assert_eq!(shared.lock().troubles, [trouble]);
        engine.take_networks(Ok(Vec::new()), now);
        assert_eq!(shared.lock().troubles, [Trouble::NoNetwork]);
        Ok(())
    }
}
