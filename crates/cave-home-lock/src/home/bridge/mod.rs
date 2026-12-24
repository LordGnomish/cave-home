// SPDX-License-Identifier: Apache-2.0
//! Locks that are connected to a bridge of Nuki, which speaks HTTP in the
//! network of the home.
//!
//! The bridge can do one thing at a time. There is one task for it, which asks,
//! waits for the answer and asks the next thing.
//!
//! `/list` is what the bridge remembers of its locks. It costs the locks
//! nothing, and it says nothing about whether a lock is still there: a bridge
//! goes on with `locked` for a lock whose batteries were taken out last week. So
//! a lock counts as there only for some time after the bridge has heard it. When
//! that is over, the lock itself is asked (`/lockState`), and that is not done
//! more often than needed because it takes something from its batteries.

mod http;
pub mod listener;
mod messages;
mod token;

pub use http::Address;
pub use token::Token;

use super::bell::Bell;
use super::board::{Board, Source};
use super::codes::{Action, Fault, Kind, NukiId};
use super::orders::{Answer, Order, WAITING};
use super::story::Deed;
use super::things::Report;
use super::words::NotDone;
use super::{BridgeConfig, LOG, Pace};
use cave_home_hub::Refused;
use http::{Connection, NoAnswer, encoded};
use hyper::body::Bytes;
use messages::{Listed, Words};
use parking_lot::Mutex;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use token::Signer;
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::{Instant, sleep, sleep_until, timeout};

/// The pause before a bridge that is busy is asked once more.
const BUSY: Duration = Duration::from_millis(500);

/// A bridge that is busy says so within this time.
const AT_ONCE: Duration = Duration::from_secs(1);

/// How often a bridge that is busy is asked whether it reaches a lock.
const TRIES: usize = 3;

/// How long the stop waits for a bridge that is to forget this home.
const GOODBYE: Duration = Duration::from_secs(2);

/// Why a bridge has not said what it was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trouble {
    /// It is not there, or does not answer in time.
    Silent,
    /// It does something else, or does not reach the lock. It uses one number
    /// for both.
    Busy,
    /// It does not know the access code, or takes the time for a wrong one.
    WrongToken,
    /// Other programs may not ask it.
    SwitchedOff,
    /// It is outside of the network of the home.
    Elsewhere,
    /// Something answers that is no bridge.
    Strange,
    /// The bridge does not know the lock any more.
    NoSuchLock,
}

impl Trouble {
    /// Whether it lasts until somebody does something about it.
    const fn lasts(self) -> bool {
        matches!(self, Self::WrongToken | Self::SwitchedOff | Self::Elsewhere)
    }

    /// What the household can do about the bridge at `host`.
    fn sentence(self, host: &str) -> String {
        let bridge = format!("the bridge of your locks at `{host}`");
        match self {
            Self::Silent | Self::Busy | Self::NoSuchLock => format!(
                "{bridge} does not answer — check that it has power and is connected to your \
                 network"
            ),
            Self::WrongToken => format!(
                "{bridge} does not accept the access code your home has for it — copy the code \
                 from the Nuki app once more, and check that the clock of this computer is right"
            ),
            Self::SwitchedOff => format!(
                "{bridge} does not let your home in — switch that on in the Nuki app, in the \
                 settings of the bridge"
            ),
            Self::Elsewhere => format!(
                "{bridge} is not in the network of your home, so your home does not talk to it"
            ),
            Self::Strange => format!("what answers at `{host}` is no bridge of Nuki"),
        }
    }
}

/// What is remembered of a lock.
#[derive(Default)]
struct Seen {
    /// What the bridge has said last.
    lock: Option<Listed>,
    /// The mode it is in.
    mode: Option<u8>,
    /// When there was a sign of it last.
    heard: Option<Instant>,
    /// When it was asked in vain last.
    asked: Option<Instant>,
    bell: Bell,
}

impl Seen {
    fn is_there(&self, now: Instant, silence: Duration) -> bool {
        self.heard.is_some_and(|heard| now < heard + silence)
    }
}

/// How bridges reach this computer.
#[derive(Clone, Copy)]
pub struct Calls {
    pub port: u16,
}

/// A bridge, and what is known of its locks.
pub struct Bridge {
    source: Source,
    address: Address,
    key: String,
    signer: Signer,
    pace: Pace,
    board: Arc<Mutex<Board>>,
    calls: Option<Calls>,
    /// The way to the locks, for the home.
    orders: mpsc::Sender<Order>,
    seen: BTreeMap<NukiId, Seen>,
    /// Those that have been told something and not been asked since.
    moved: BTreeSet<NukiId>,
    /// The address of this computer that the bridge sees.
    from: Option<IpAddr>,
    /// Since when it is asked.
    begun: Instant,
    /// When it has answered last.
    answered: Option<Instant>,
    /// Whether it has been silent for so long that nobody knows how its locks
    /// are.
    is_lost: bool,
    /// What the log says about it.
    said: Option<Trouble>,
    /// When it is asked by itself.
    next: Instant,
    /// The next pause if it does not answer.
    pause: Duration,
    /// When to look whether it calls this home.
    calls_checked: Option<Instant>,
    /// Whether it may call this home, so that it has to be told goodbye.
    may_call: bool,
    /// Whether the log says that it does not.
    is_said_full: bool,
}

impl Bridge {
    /// The bridge with this `number`, and the orders for it.
    pub fn new(
        number: usize,
        config: BridgeConfig,
        pace: Pace,
        board: Arc<Mutex<Board>>,
        calls: Option<Calls>,
    ) -> (Self, mpsc::Receiver<Order>) {
        let (orders, waiting) = mpsc::channel(WAITING);
        let BridgeConfig { host, port, token } = config;
        let key = token.key(&format!("{host}:{port}"));
        let bridge = Self {
            source: Source::Bridge(number),
            address: Address { host, port },
            key,
            signer: Signer::new(token),
            pace,
            board,
            calls,
            orders,
            seen: BTreeMap::new(),
            moved: BTreeSet::new(),
            from: None,
            begun: Instant::now(),
            answered: None,
            is_lost: true,
            said: None,
            next: Instant::now(),
            pause: pace.first_pause,
            calls_checked: None,
            may_call: false,
            is_said_full: false,
        };
        (bridge, waiting)
    }

    /// What stands in the paths that this bridge calls.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Look after the locks of this bridge until `stopped` says so or the home
    /// has ended. `bell` is told when the bridge calls.
    pub async fn run(
        mut self,
        mut orders: mpsc::Receiver<Order>,
        bell: Arc<Notify>,
        mut stopped: watch::Receiver<()>,
    ) {
        loop {
            // Whatever is under way when somebody stops this is left where it
            // is, and whoever waits for it is told that nobody knows.
            let done = tokio::select! {
                biased;
                _ = stopped.changed() => break,
                done = self.step(&mut orders, &bell) => done,
            };
            if done.is_err() {
                // The home has stopped.
                break;
            }
        }
        // Whoever is about to send an order gets an answer as well.
        orders.close();
        while let Some(order) = orders.recv().await {
            order.answer(Err(NotDone::Ended));
        }
        // An error is a home that has stopped before.
        let _ = self.board.lock().hide(self.source, None);
        if self.may_call && !self.is_lost {
            let _ = timeout(GOODBYE, self.forget_calls(None)).await;
        }
    }

    async fn step(
        &mut self,
        orders: &mut mpsc::Receiver<Order>,
        bell: &Notify,
    ) -> Result<(), Refused> {
        // Somebody who wants something does not wait for a question that nobody
        // has asked. It is given up, and asked again behind the command.
        let next = self.next;
        let is_due = tokio::select! {
            biased;
            Some(order) = orders.recv() => return self.carry_out(order).await,
            () = std::future::ready(()), if !self.moved.is_empty() => {
                return tokio::select! {
                    biased;
                    Some(order) = orders.recv() => self.carry_out(order).await,
                    done = self.look_at_the_moved() => done,
                };
            }
            () = bell.notified() => false,
            () = sleep_until(next) => true,
        };
        tokio::select! {
            biased;
            Some(order) = orders.recv() => {
                self.next = Instant::now();
                self.carry_out(order).await
            }
            done = self.look(is_due) => done,
        }
    }

    /// Ask the locks that have done something how they are now.
    async fn look_at_the_moved(&mut self) -> Result<(), Refused> {
        while let Some(id) = self.moved.first().copied() {
            let lock = self.seen.get(&id).and_then(|seen| seen.lock.clone());
            if let Some(lock) = lock {
                self.look_at(&lock).await?;
            }
            self.moved.remove(&id);
        }
        Ok(())
    }

    /// Ask the bridge `what`, with everything after the first `?`.
    ///
    /// A signature that it has heard already it does not accept, as if the access
    /// code were wrong. Another program can have hit on the same one, or this hub
    /// before it was started again. Nothing has happened then, so it is asked once
    /// more, with another signature.
    async fn ask(&mut self, what: &str, with: &str, within: Duration) -> Result<Bytes, AskError> {
        self.ask_for(None, what, with, within).await
    }

    /// The same for an `order`, which does not go out any more when nobody
    /// expects it.
    async fn ask_for(
        &mut self,
        order: Option<&Order>,
        what: &str,
        with: &str,
        within: Duration,
    ) -> Result<Bytes, AskError> {
        match self.ask_once(order, what, with, within).await {
            Err(AskError::Refused(Trouble::WrongToken)) => {
                self.ask_once(order, what, with, within).await
            }
            other => other,
        }
    }

    async fn ask_once(
        &mut self,
        order: Option<&Order>,
        what: &str,
        with: &str,
        within: Duration,
    ) -> Result<Bytes, AskError> {
        let fresh = self.pace.fresh;
        let left = order.map_or(within, |order| {
            let left = order.until(fresh).saturating_duration_since(Instant::now());
            left.min(within)
        });
        let answered = match Connection::to(&self.address, left).await {
            // It can have taken long to get there.
            Ok(_) if order.is_some_and(|order| !order.is_fresh(Instant::now(), fresh)) => {
                return Err(AskError::NotAsked(Trouble::Silent));
            }
            Ok(connection) => {
                let path = format!("/{what}?{with}{}", self.signer.sign());
                connection.get(&path, within).await
            }
            Err(why) => Err(why),
        };
        let answered = answered.map_err(|why| match why {
            NoAnswer::Elsewhere => AskError::NotAsked(Trouble::Elsewhere),
            NoAnswer::Nobody => AskError::NotAsked(Trouble::Silent),
            NoAnswer::Silence => AskError::Unanswered,
        })?;
        self.from = Some(answered.from);
        let trouble = match answered.status {
            200 => return Ok(answered.body),
            401 => Trouble::WrongToken,
            403 => Trouble::SwitchedOff,
            404 => Trouble::NoSuchLock,
            503 => Trouble::Busy,
            _ => Trouble::Strange,
        };
        Err(AskError::Refused(trouble))
    }

    /// Ask the bridge how its locks are. `is_due`: this is the regular time for
    /// it, and not a call of the bridge.
    async fn look(&mut self, is_due: bool) -> Result<(), Refused> {
        if !is_due && self.said.is_some_and(Trouble::lasts) {
            return Ok(());
        }
        let body = self.ask("list", "", self.pace.answer).await;
        let listed = body.map_err(AskError::trouble).and_then(|body| {
            // A web page, say.
            messages::list(&body).ok_or(Trouble::Strange)
        });
        let now = Instant::now();
        match listed {
            Ok(listed) => {
                self.answered = Some(now);
                self.pause = self.pace.first_pause;
                self.is_back();
                self.show(listed, is_due).await?;
                if is_due {
                    self.next = Instant::now() + self.pace.poll;
                }
                self.see_to_calls().await;
                Ok(())
            }
            Err(trouble) => self.is_in(trouble, now),
        }
    }

    /// The bridge answers.
    fn is_back(&mut self) {
        self.is_lost = false;
        if self.said.take().is_some() {
            tracing::info!(
                target: LOG,
                "the bridge of your locks at `{}` works again",
                self.address.host
            );
        }
    }

    /// The bridge does not say how its locks are.
    fn is_in(&mut self, trouble: Trouble, now: Instant) -> Result<(), Refused> {
        self.next = now
            + if trouble.lasts() {
                self.pace.refused
            } else {
                self.pause
            };
        self.pause = self.pace.after(self.pause);
        // A bridge that starts again is silent for a moment, and its locks are
        // where they were.
        let since = match trouble {
            // It is there, and somebody else is before this home.
            Trouble::Busy => self.answered.or(Some(self.begun)),
            _ => self.answered,
        };
        let patience = since.map(|since| since + self.pace.trust);
        let patience = patience.filter(|until| !trouble.lasts() && now < *until);
        if let Some(until) = patience {
            // It is over then, at the latest.
            self.next = self.next.min(until);
            return Ok(());
        }
        if self.said != Some(trouble) {
            self.said = Some(trouble);
            tracing::warn!(target: LOG, "{}", trouble.sentence(&self.address.host));
        }
        if self.is_lost {
            return Ok(());
        }
        self.is_lost = true;
        self.calls_checked = None;
        for seen in self.seen.values_mut() {
            seen.heard = None;
            seen.asked = None;
            seen.lock = None;
            seen.bell.is_lost();
        }
        self.board.lock().hide(self.source, None)
    }

    /// Have the home show what the bridge has `listed`.
    async fn show(&mut self, listed: Vec<Listed>, is_due: bool) -> Result<(), Refused> {
        let ids: BTreeSet<NukiId> = listed.iter().map(|lock| lock.id).collect();
        let gone: Vec<NukiId> = self
            .seen
            .keys()
            .filter(|id| !ids.contains(id))
            .copied()
            .collect();
        for id in gone {
            self.seen.remove(&id);
            self.board.lock().hide(self.source, Some(id))?;
        }
        let in_range = if is_due && !listed.is_empty() {
            let body = self.ask("info", "", self.pace.answer).await.ok();
            body.and_then(|body| messages::in_range(&body))
        } else {
            None
        };
        let in_range = in_range.unwrap_or_default();
        for lock in listed {
            let is_ours = self.board.lock().listens_to(self.source, lock.id, true);
            if is_ours {
                self.show_one(lock, &in_range).await?;
            } else {
                // Whoever speaks for it may stop doing so.
                self.seen.remove(&lock.id);
            }
        }
        Ok(())
    }

    async fn show_one(&mut self, lock: Listed, in_range: &BTreeSet<NukiId>) -> Result<(), Refused> {
        let now = Instant::now();
        let silence = self.pace.silence;
        let is_in_range = in_range.contains(&lock.id);
        let seen = self.seen.entry(lock.id).or_default();
        // The bridge has heard it since it was asked last.
        let before = seen.lock.replace(lock.clone());
        let is_known = lock.words.state.is_some();
        let has_spoken = before
            .as_ref()
            .is_some_and(|before| before.heard != lock.heard);
        if is_known && (has_spoken || is_in_range && seen.heard.is_some()) {
            seen.heard = Some(now);
        }
        if !is_known {
            // The bridge has started again, and has not heard it since.
            seen.heard = None;
            if before.is_some_and(|before| before.words.state.is_some()) {
                seen.asked = None;
            }
        }
        let mut words = lock.words.clone();
        if !seen.is_there(now, silence) {
            seen.heard = None;
            let is_time = seen.asked.is_none_or(|asked| asked + silence <= now);
            if is_time || is_in_range {
                let heard = self.ask_itself(lock.id, lock.device_type).await;
                // Only now: the question can be given up in the middle.
                if let Some(seen) = self.seen.get_mut(&lock.id) {
                    seen.asked = Some(now);
                }
                if let Some(heard) = heard {
                    words = heard;
                    self.is_heard(lock.id);
                }
            }
        }
        self.tell(&lock, &words)
    }

    /// There is a sign of the lock `id`.
    fn is_heard(&mut self, id: NukiId) {
        if let Some(seen) = self.seen.get_mut(&id) {
            seen.heard = Some(Instant::now());
        }
    }

    /// Have the home hear the `words` of a lock.
    fn tell(&mut self, lock: &Listed, words: &Words) -> Result<(), Refused> {
        let Some(seen) = self.seen.get_mut(&lock.id) else {
            return Ok(());
        };
        let is_there = seen.is_there(Instant::now(), self.pace.silence);
        seen.mode = words.mode;
        let is_rung = if is_there {
            let now = self.board.lock().now();
            words.ring.is_some_and(|ring| seen.bell.is_told(ring, now))
        } else {
            seen.bell.is_lost();
            false
        };
        let report = Report {
            id: lock.id,
            kind: lock.kind,
            model: lock.model,
            name: lock.name.clone(),
            firmware: None,
            is_there,
            state: words.state,
            mode: words.mode,
            door: words.door,
            battery_percent: words.battery_percent,
            battery_critical: words.battery_critical,
            battery_charging: words.battery_charging,
            door_sensor_battery_critical: None,
            keypad_battery_critical: words.keypad_battery_critical,
        };
        let mut board = self.board.lock();
        board.show(self.source, report, &self.orders)?;
        if is_rung {
            board.rings(self.source, lock.id)?;
        }
        drop(board);
        Ok(())
    }

    /// Ask the lock `id` itself how it is. `None` if it does not answer.
    async fn ask_itself(&mut self, id: NukiId, device_type: u8) -> Option<Words> {
        let with = format!("nukiId={}&deviceType={device_type}&", id.0);
        for attempt in 1..=TRIES {
            let asked = Instant::now();
            match self.ask("lockState", &with, self.pace.action).await {
                Ok(body) => return messages::lock_state(&body),
                // It says so at once if it is busy. If that takes long, it has
                // looked for the lock in vain.
                Err(AskError::Refused(Trouble::Busy))
                    if attempt < TRIES && asked.elapsed() < AT_ONCE =>
                {
                    sleep(BUSY).await;
                }
                Err(_) => return None,
            }
        }
        None
    }
}

/// How a question has ended without an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AskError {
    /// It did not go out.
    NotAsked(Trouble),
    /// It is out, and nobody knows what has become of it.
    Unanswered,
    /// The bridge has said no.
    Refused(Trouble),
}

impl AskError {
    const fn trouble(self) -> Trouble {
        match self {
            Self::NotAsked(trouble) | Self::Refused(trouble) => trouble,
            Self::Unanswered => Trouble::Silent,
        }
    }
}

/// Commands.
impl Bridge {
    /// Do what somebody wants, tell them what has become of it, and have the
    /// home show how the lock is then.
    async fn carry_out(&mut self, order: Order) -> Result<(), Refused> {
        let now = Instant::now();
        if !order.is_fresh(now, self.pace.fresh) {
            order.answer(Err(NotDone::TooLate));
            return Ok(());
        }
        let id = order.id;
        let seen = self.seen.get(&id).filter(|_| !self.is_lost);
        let known = seen.and_then(|seen| Some((seen.lock.clone()?, seen.mode)));
        let Some((lock, mode)) = known else {
            order.answer(Err(NotDone::NoBridge));
            return Ok(());
        };
        let Some(action) = order.wish.action(lock.kind, mode) else {
            order.answer(Err(NotDone::CannotDoThat));
            return Ok(());
        };
        let answer = self.command(&order, lock.device_type, action).await;
        let is_begun = matches!(answer, Ok(()) | Err(NotDone::Failed));
        if is_begun {
            let deed = Deed::of_the_home(action);
            self.board.lock().hears_of(self.source, id, deed)?;
        }
        if answer != Err(NotDone::Failed) {
            order.answer(answer);
            self.moved.insert(id);
            return Ok(());
        }
        // The bridge does not say why. The lock may.
        let state = self.look_at(&lock).await?;
        let is_jammed = lock.kind == Kind::Lock && state == Some(254);
        order.answer(Err(if is_jammed {
            NotDone::Fault(Fault::Blocked)
        } else {
            NotDone::Failed
        }));
        Ok(())
    }

    /// Have the lock of `order` do `action`, and wait until the bridge says
    /// what has become of it.
    async fn command(&mut self, order: &Order, device_type: u8, action: Action) -> Answer {
        let (id, action) = (order.id.0, action.code());
        let with = format!("nukiId={id}&deviceType={device_type}&action={action}&nowait=0&");
        loop {
            let why = match self
                .ask_for(Some(order), "lockAction", &with, self.pace.action)
                .await
            {
                Ok(body) => {
                    return match messages::success(&body) {
                        Some(true) => Ok(()),
                        Some(false) => Err(NotDone::Failed),
                        None => Err(NotDone::NoAnswer),
                    };
                }
                Err(AskError::Unanswered) => return Err(NotDone::NoAnswer),
                Err(AskError::NotAsked(_)) => NotDone::NoBridge,
                Err(AskError::Refused(Trouble::Busy)) => NotDone::OutOfReach,
                Err(AskError::Refused(Trouble::NoSuchLock)) => return Err(NotDone::OutOfReach),
                Err(AskError::Refused(Trouble::WrongToken | Trouble::SwitchedOff)) => {
                    return Err(NotDone::WrongToken);
                }
                Err(AskError::Refused(_)) => return Err(NotDone::CannotDoThat),
            };
            // Nothing has happened yet, so it can be tried once more, for as
            // long as somebody expects it.
            if !order.is_fresh(Instant::now() + BUSY, self.pace.fresh) {
                return Err(why);
            }
            sleep(BUSY).await;
        }
    }

    /// Ask `lock` itself how it is after a command, and have the home show it.
    /// Returns its state.
    async fn look_at(&mut self, lock: &Listed) -> Result<Option<u8>, Refused> {
        let Some(words) = self.ask_itself(lock.id, lock.device_type).await else {
            // The regular look finds out what is the matter.
            self.next = Instant::now();
            return Ok(None);
        };
        self.is_heard(lock.id);
        let state = words.state;
        self.tell(lock, &words)?;
        Ok(state)
    }
}

/// The calls of the bridge.
impl Bridge {
    /// See to it that the bridge calls this home when something changes. It can
    /// forget that, and somebody else can take the place.
    async fn see_to_calls(&mut self) {
        let now = Instant::now();
        let is_time = self
            .calls_checked
            .is_none_or(|checked| checked + self.pace.calls <= now);
        let (Some(Calls { port }), Some(from), true) = (self.calls, self.from, is_time) else {
            return;
        };
        self.may_call = true;
        let place = listener::place_of(from, port);
        if self.forget_calls(Some(&place)).await == Some(true) {
            self.calls_checked = Some(now);
            return;
        }
        let url = encoded(&listener::url(&self.key, from, port));
        let with = format!("url={url}&");
        let added = self.ask("callback/add", &with, self.pace.answer).await;
        let is_added = added.is_ok_and(|body| messages::success(&body) == Some(true));
        self.calls_checked = Some(now);
        if !is_added && !self.is_said_full {
            tracing::warn!(
                target: LOG,
                "the bridge of your locks at `{}` does not tell your home when something \
                 changes — it can do that for three programs; until one of them is removed, \
                 changes show up to {} seconds later",
                self.address.host,
                self.pace.poll.as_secs()
            );
        }
        self.is_said_full = !is_added;
    }

    /// Have the bridge forget the addresses of this home that it calls, but the
    /// one with `place` in it. Returns whether it has that one, `None` if it
    /// does not say.
    async fn forget_calls(&mut self, place: Option<&str>) -> Option<bool> {
        let body = self.ask("callback/list", "", self.pace.answer).await.ok()?;
        let mut ours = messages::callbacks(&body)?;
        ours.retain(|(_, url)| url.contains(&self.key));
        // The last one first: the numbers of those behind it may change.
        ours.sort_unstable_by_key(|(id, _)| Reverse(*id));
        let mut is_there = false;
        for (id, url) in ours {
            if !is_there && place.is_some_and(|place| url.ends_with(place)) {
                is_there = true;
                continue;
            }
            let with = format!("id={id}&");
            let _ = self.ask("callback/remove", &with, self.pace.answer).await;
        }
        Some(is_there)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_person_reads_about_a_bridge_is_plain() {
        for trouble in [
            Trouble::Silent,
            Trouble::Busy,
            Trouble::WrongToken,
            Trouble::SwitchedOff,
            Trouble::Elsewhere,
            Trouble::Strange,
            Trouble::NoSuchLock,
        ] {
            let sentence = trouble.sentence("nuki.example.net");
            assert!(sentence.contains("nuki.example.net"), "{sentence}");
            for word in ["token", "HTTP", "API", "401", "503", "hash"] {
                assert!(!sentence.contains(word), "{sentence}");
            }
        }
    }
}
