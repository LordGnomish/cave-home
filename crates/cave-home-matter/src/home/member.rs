// SPDX-License-Identifier: Apache-2.0
//! One device: a task that keeps a session with it and a subscription, shows
//! the home what it says, and passes on what the home wants of it.
//!
//! The device says how long it is silent at most. If it is silent for longer,
//! or does not answer, a new session is made. Only when that does not work is
//! the device not available: a state that goes and comes back would start
//! automations. Then it is called again after a while, later each time, and
//! when something is announced about it in the network.
//!
//! Everybody can announce something. So a session that is there stays until
//! the device has shown in a new one that it is the device, and the task waits
//! for nothing: while a new session is made, everything else goes on.

use super::picture::{Changes, Picture, is_incomplete};
use super::tell::{Tell, Way, has_open_door, tell};
use super::things::{LOCKS, SWITCHES, Things};
use super::{Device, LOG, Shared};
use crate::case::Resumption;
use crate::cert::Member as Who;
use crate::client::{Subscription, answer, receive_report, refuse};
use crate::commissioner::leave;
use crate::discovery::Announcement;
use crate::error::MatterError;
use crate::handshake::with_member;
use crate::im::{AttributePath, EventPath, Report, SUCCESS, SubscribeRequest};
use crate::link::{Exchange, Session};
use crate::session::Timing;
use crate::store::{Known, Remembered};
use cave_home_hub::{BoxFuture, Command as Asked, ControlError, Refused};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep_until, timeout};

/// How many seconds a device may be silent, and one that sleeps to save its
/// battery. Home Assistant has the same numbers for its Matter server.
const LATEST: u16 = 60;
const LATEST_ASLEEP: u16 = 600;
/// A device that has to be waited for as long as this sleeps.
const SLEEPS: u32 = 2000;

/// How long after the last word that was due a device counts as silent. It
/// sends that a few times itself.
const GRACE: Duration = Duration::from_secs(6);

/// How long to wait before a device is called again: the first time, and at
/// most.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(300);
/// A session that has lasted for as long as this was a good one.
const LASTS: Duration = Duration::from_secs(60);

/// How long a device that says how it is keeps others from doing that. A large
/// bridge has more to say, and goes on beside them.
const TURN: Duration = Duration::from_secs(60);
/// When a device is asked again for what it was too busy to say. Each pause is
/// twice as long as the one before, up to [`LONGEST_PAUSE`].
const FIRST_QUESTION: Duration = Duration::from_secs(5);
/// In how many places a device is looked for. Everybody can announce more.
const MOST_PLACES: usize = 8;
/// After what time somebody is told that a device does not answer.
const MISSED: Duration = Duration::from_secs(180);
/// How long a device that is removed is waited for.
const FAREWELL: Duration = Duration::from_secs(10);

/// What the home wants of one entity of a device.
pub struct Order {
    pub endpoint: u16,
    pub way: Way,
    pub asked: Asked,
    /// Set as soon as the device may have heard of it.
    pub is_out: Arc<AtomicBool>,
    pub answer: oneshot::Sender<Result<(), ControlError>>,
}

/// What the adapter wants of the task.
pub enum Request {
    /// Leave the home, and say whether the device has heard that.
    Leave(oneshot::Sender<bool>),
    /// What the device is called, and its entities. With it goes whether there
    /// is something it could not say yet.
    Describe(oneshot::Sender<(Device, bool)>),
}

/// A session with the device, and what it has said at its beginning.
struct Met {
    session: Session,
    /// Where the device was then.
    address: SocketAddr,
    /// `None` if it is known already.
    remembered: Option<Remembered>,
    subscription: Subscription,
    report: Report,
    calls: mpsc::Receiver<Exchange>,
}

/// What the task has to do with the session it has.
struct Connection {
    session: Session,
    address: SocketAddr,
    subscription: Subscription,
    calls: mpsc::Receiver<Exchange>,
    since: Instant,
    /// When the device has to have said something.
    due: Instant,
}

/// Why the task looks up.
enum Next {
    Order(Order),
    Request(Request),
    Done(Order, Result<(), Failed>),
    /// The device begins to say something.
    Call(Exchange),
    /// It has said it, or stopped in the middle.
    Heard(Exchange, Option<Report>),
    Met(Result<Met, MatterError>),
    /// It is time to ask for what the device could not say.
    Ask,
    /// What it has said about that in the session with this number.
    Told(u16, Option<Report>),
    Silent,
    /// Something in the network has changed.
    Network,
    /// It is time for a new session.
    Again,
}

/// Why an order was not carried out.
enum Failed {
    /// The device does not want to.
    Refused(ControlError),
    /// It does not answer in this session. It may in a new one.
    Lost(u16),
    /// Nobody waits for it any more.
    GivenUp,
}

pub struct Member {
    pub shared: Arc<Shared>,
    pub known: Known,
    pub instance: String,
    pub things: Things,
    pub orders: mpsc::Receiver<Order>,
    pub requests: mpsc::Receiver<Request>,
    pub stop: watch::Receiver<bool>,
    /// Whether it is leaving the home.
    pub is_leaving: bool,
    /// Told once, when the home has the device for the first time.
    pub ready: Option<oneshot::Sender<()>>,
}

/// What the task is at. At most one of each is going on.
#[derive(Default)]
struct Work {
    picture: Picture,
    connection: Option<Connection>,
    /// A new session that is being made.
    meeting: Option<BoxFuture<'static, Result<Met, MatterError>>>,
    /// Where the device is called now.
    calling: Option<SocketAddr>,
    /// Whether a call has ended early in this round, because the device was
    /// announced somewhere else. That is done once: everybody can announce it.
    has_turned: bool,
    /// Where else the device can be, if it is not where it is called now.
    places: VecDeque<(SocketAddr, Timing)>,
    /// How often it was looked for in vain.
    round: usize,
    /// Since when it has not been there, `None` if somebody has been told.
    missed_since: Option<Instant>,
    /// When to make a new session, `None` if there is no need to.
    again: Option<Instant>,
    /// When that was done last, and how long to wait after that.
    tried: Option<Instant>,
    pause: Duration,
    /// One order at a time, so that they reach the device as they were given.
    order: Option<BoxFuture<'static, (Order, Result<(), Failed>)>>,
    /// One that waits for a new session.
    waiting: Option<Order>,
    /// What the device is saying.
    hearing: Option<BoxFuture<'static, (Exchange, Option<Report>)>>,
    /// When to ask for what the device could not say.
    question: Option<Question>,
    asking: Option<BoxFuture<'static, (u16, Option<Report>)>>,
}

/// A question to a device that is busy, which is asked later each time.
#[derive(Debug, Clone, Copy)]
struct Question {
    at: Instant,
    /// How long was waited after everything had had its turn.
    pause: Duration,
}

impl Question {
    fn after(pause: Duration) -> Self {
        let at = Instant::now() + pause;
        Self { at, pause }
    }

    /// The one after this. Only when everything has had its turn the device is
    /// left alone for longer.
    fn again(self, had_all_a_turn: bool) -> Self {
        if had_all_a_turn {
            return Self::after((self.pause * 2).min(LONGEST_PAUSE));
        }
        let at = Instant::now() + self.pause.min(FIRST_QUESTION);
        Self { at, ..self }
    }
}

impl Member {
    /// Look after the device until somebody stops it, or it leaves the home.
    /// `first` is a session with a device that has just been added.
    pub async fn run(mut self, first: Option<(Session, mpsc::Receiver<Exchange>)>) {
        let mut work = Work {
            pause: FIRST_PAUSE,
            missed_since: Some(Instant::now()),
            ..Work::default()
        };
        match first {
            Some((session, calls)) => {
                work.tried = Some(Instant::now());
                let address = session.address().or(self.known.address);
                let first = address.map(|address| self.introduce(session, address, calls));
                work.meeting = first;
            }
            None => work.again = Some(Instant::now()),
        }
        // Whatever it waits for, it does not go on with that when it has to
        // stop. The home has stopped if it ends by itself with an error.
        let mut stop = self.stop.clone();
        tokio::select! {
            _ = stop.wait_for(|stop| *stop) => {}
            _ = self.look_after(&mut work) => {}
        }
        // A session that is being made ends with this.
        work.meeting = None;
        if let Some(connection) = &work.connection {
            connection.session.close().await;
        }
        let _ = if self.is_leaving {
            self.things.remove()
        } else {
            self.things.hide()
        };
    }

    async fn look_after(&mut self, work: &mut Work) -> Result<(), Refused> {
        let mut changes = self.shared.hub.network.changes();
        let mut announced = self.shared.hub.network.member(&self.instance);
        loop {
            let due = work.connection.as_ref().map(|connection| connection.due);
            // Without a session an order waits for the one that is being made.
            let takes_orders = work.order.is_none() && work.waiting.is_none() && !work.is_calling();
            let is_listening = work.hearing.is_none();
            let is_free = work.meeting.is_none();
            let next = tokio::select! {
                biased;
                Some(request) = self.requests.recv() => Next::Request(request),
                (order, done) = whenever(&mut work.order) => Next::Done(order, done),
                (call, report) = whenever(&mut work.hearing) => Next::Heard(call, report),
                call = calls(&mut work.connection), if is_listening => {
                    call.map_or(Next::Silent, Next::Call)
                }
                met = whenever(&mut work.meeting) => Next::Met(met),
                (session, report) = whenever(&mut work.asking) => Next::Told(session, report),
                () = until(work.question.map(|question| question.at)) => Next::Ask,
                Some(order) = self.orders.recv(), if takes_orders => Next::Order(order),
                () = until(due) => Next::Silent,
                Ok(()) = changes.changed() => Next::Network,
                () = until(work.again), if is_free => Next::Again,
            };
            match next {
                Next::Request(Request::Leave(told)) => {
                    self.is_leaving = true;
                    let has_heard = self.leave(work).await;
                    self.things.remove()?;
                    let _ = told.send(has_heard);
                    return Ok(());
                }
                Next::Request(Request::Describe(answer)) => {
                    let device = Device {
                        id: super::id(self.known.node),
                        name: self.things.name(&work.picture),
                        entities: self.things.ids(),
                        is_there: work.connection.is_some(),
                    };
                    let _ = answer.send((device, work.picture.is_open()));
                }
                Next::Order(order) => work.take(order),
                Next::Done(order, Ok(())) => {
                    let _ = order.answer.send(Ok(()));
                }
                Next::Done(order, Err(Failed::Refused(error))) => {
                    let _ = order.answer.send(Err(error));
                }
                Next::Done(_, Err(Failed::GivenUp)) => {}
                Next::Done(order, Err(Failed::Lost(session))) => {
                    // The device may have started again and know nothing of the
                    // session, and whoever wants something of it does not have
                    // to care about that. There can be a new one already.
                    work.waiting = Some(order);
                    if work.is_with(session) {
                        self.lose(work).await?;
                    }
                    work.go_on();
                }
                Next::Call(mut call) => {
                    work.hearing = Some(Box::pin(async move {
                        let report = receive_report(&mut call).await.ok();
                        (call, report)
                    }));
                }
                Next::Heard(call, report) => self.hear(work, call, report).await?,
                Next::Met(met) => self.met(work, met).await?,
                Next::Ask => work.ask(),
                Next::Told(session, report) => {
                    if work.is_with(session) {
                        if let Some(report) = report {
                            self.show(report, &mut work.picture)?;
                        }
                        let changes = work.picture.let_go();
                        self.things.show(&work.picture, &changes)?;
                    }
                    if !work.picture.is_open() {
                        work.question = None;
                    }
                }
                Next::Silent => self.lose(work).await?,
                Next::Again => self.begin(work)?,
                Next::Network => self.look_around(work, &mut announced)?,
            }
        }
    }

    /// Something was announced in the network. `announced` is what was said
    /// about this device before.
    fn look_around(
        &mut self,
        work: &mut Work,
        announced: &mut Option<Announcement>,
    ) -> Result<(), Refused> {
        let now = self.shared.hub.network.member(&self.instance);
        let before = std::mem::replace(announced, now);
        let Some(now) = announced else {
            return Ok(());
        };
        if before.as_ref() == Some(now) {
            return Ok(());
        }
        if work.meeting.is_some() {
            // What is said last counts, also while it is called.
            work.places = self.places(work.round);
            let is_elsewhere = work
                .calling
                .is_some_and(|address| !now.addresses.contains(&address));
            if is_elsewhere && !std::mem::replace(&mut work.has_turned, true) {
                work.meeting = None;
                self.next_place(work)?;
            }
        }
        match &work.connection {
            // It is where it was, and has not been away.
            Some(connection) if before.is_some() && now.addresses.contains(&connection.address) => {
            }
            Some(_) => work.again = Some(work.next_time()),
            // A power cut can have been a long one.
            None if work.meeting.is_none() => {
                let soon = work.tried.map(|tried| tried + FIRST_PAUSE);
                let soon = soon.map_or_else(Instant::now, |at| at.max(Instant::now()));
                work.again = Some(work.again.map_or(soon, |again| again.min(soon)));
            }
            None => {}
        }
        Ok(())
    }

    /// The session has ended, or the device does not answer in it.
    async fn lose(&mut self, work: &mut Work) -> Result<(), Refused> {
        let Some(connection) = work.connection.take() else {
            return Ok(());
        };
        connection.session.close().await;
        work.missed_since = Some(Instant::now());
        work.hearing = None;
        work.question = None;
        work.asking = None;
        if connection.since.elapsed() >= LASTS {
            work.pause = FIRST_PAUSE;
        }
        // Nobody who wants something of it waits for a pause.
        let is_wanted = work.order.is_some() || work.waiting.is_some();
        let again = if is_wanted {
            Instant::now()
        } else {
            work.next_time()
        };
        work.again = Some(again);
        // One that is called again at once is not shown as gone.
        if again > Instant::now() + FIRST_PAUSE {
            self.things.hide()?;
        }
        Ok(())
    }

    /// Look for the device in all places where it can be.
    fn begin(&mut self, work: &mut Work) -> Result<(), Refused> {
        work.again = None;
        work.tried = Some(Instant::now());
        work.pause = (work.pause * 2).min(LONGEST_PAUSE);
        work.has_turned = false;
        work.places = self.places(work.round);
        work.round = work.round.wrapping_add(1);
        self.next_place(work)
    }

    /// Call the device in the next place.
    fn next_place(&mut self, work: &mut Work) -> Result<(), Refused> {
        if let Some(place) = work.places.pop_front() {
            work.calling = Some(place.0);
            work.meeting = Some(self.meet(place));
            return Ok(());
        }
        if work.connection.is_none() {
            work.again = Some(Instant::now() + work.pause);
            if let Some(order) = work.waiting.take() {
                let _ = order.answer.send(Err(away()));
            }
            self.things.hide()?;
            if work.is_missed() {
                tracing::warn!(target: LOG, "{}", missed(&self.things.name(&work.picture)));
            }
        }
        Ok(())
    }

    /// The device has answered in a new session, or it has not.
    async fn met(&mut self, work: &mut Work, met: Result<Met, MatterError>) -> Result<(), Refused> {
        let met = match met {
            Ok(met) => met,
            Err(error) => {
                tracing::debug!(target: LOG, instance = self.instance, "{error}");
                if work.connection.is_none() {
                    self.things.hide()?;
                }
                return self.next_place(work);
            }
        };
        work.places.clear();
        work.round = 0;
        work.again = None;
        work.hearing = None;
        work.asking = None;
        if let Some(old) = work.connection.take() {
            if old.since.elapsed() >= LASTS {
                work.pause = FIRST_PAUSE;
            }
            old.session.close().await;
        }
        work.picture.begin_again();
        work.picture.take(met.report.attributes);
        work.question = None;
        work.wonder();
        // What has happened while nobody was listening is over: a press from an
        // hour ago is not to switch a lamp now.
        let last = met.report.events.iter().map(|event| event.number).max();
        self.known.last_event = last.max(self.known.last_event);
        self.known.address = Some(met.address);
        self.known.last_session = met.remembered.or(self.known.last_session);
        self.remember();
        let latest = met.subscription.latest;
        let now = Instant::now();
        work.connection = Some(Connection {
            session: met.session,
            address: met.address,
            subscription: met.subscription,
            calls: met.calls,
            since: now,
            due: now + latest + GRACE.min(latest),
        });
        self.things.show(&work.picture, &Changes::All)?;
        if let Some(ready) = self.ready.take() {
            let _ = ready.send(());
        }
        work.go_on();
        Ok(())
    }

    /// Where the device can be.
    fn places(&self, round: usize) -> VecDeque<(SocketAddr, Timing)> {
        let said = self.shared.hub.network.member(&self.instance);
        let said = said.map(|device| (device.in_order(), device.timing()));
        let (addresses, timing) = said.unwrap_or_default();
        in_turn(addresses, timing, self.known.address, round)
    }

    /// Make a session with the device at `place`, and have it say how it is.
    fn meet(
        &self,
        (address, timing): (SocketAddr, Timing),
    ) -> BoxFuture<'static, Result<Met, MatterError>> {
        let shared = self.shared.clone();
        let node = self.known.node;
        let known = self.known.last_session.map(|last| Resumption {
            id: last.id,
            secret: last.secret,
            peer: Who {
                node,
                fabric: shared.hub.us.fabric(),
                tags: Vec::new(),
            },
        });
        let request = self.request();
        Box::pin(async move {
            let (calls, called) = mpsc::channel(super::WAITING_REPORTS);
            let hub = &shared.hub;
            let way = (address, timing);
            let met = with_member(&hub.link, way, &hub.us, node, known.as_ref(), calls);
            let (session, resumption) = met.await?;
            let remembered = Remembered {
                id: resumption.id,
                secret: resumption.secret,
            };
            introduce(
                &shared,
                session,
                address,
                Some(remembered),
                called,
                &request,
            )
            .await
        })
    }

    /// Have the device in `session` say how it is.
    fn introduce(
        &self,
        session: Session,
        address: SocketAddr,
        calls: mpsc::Receiver<Exchange>,
    ) -> BoxFuture<'static, Result<Met, MatterError>> {
        let (shared, request) = (self.shared.clone(), self.request());
        Box::pin(async move { introduce(&shared, session, address, None, calls, &request).await })
    }

    /// What the device is to say, and from then on what changes.
    fn request(&self) -> SubscribeRequest {
        let device = self.shared.hub.network.member(&self.instance);
        let is_asleep = device.is_some_and(|device| device.timing().idle_ms > SLEEPS);
        let every = |cluster| EventPath {
            endpoint: None,
            cluster: Some(cluster),
        };
        SubscribeRequest {
            soonest: 0,
            latest: if is_asleep { LATEST_ASLEEP } else { LATEST },
            attributes: vec![AttributePath::ALL],
            events: vec![every(SWITCHES), every(LOCKS)],
            first_event: self.known.last_event.map(|last| last.saturating_add(1)),
        }
    }

    /// Keep what is known of the device for the next start.
    fn remember(&self) {
        self.shared.keeper.note(self.known.clone());
    }

    /// The device has said something.
    async fn hear(
        &mut self,
        work: &mut Work,
        call: Exchange,
        report: Option<Report>,
    ) -> Result<(), Refused> {
        let Some(report) = report else {
            // The rest of it is missing, and with it nobody knows what.
            return self.lose(work).await;
        };
        let Some(connection) = &mut work.connection else {
            return Ok(());
        };
        if report.subscription != Some(connection.subscription.id) {
            let _ = refuse(&call).await;
            return Ok(());
        }
        let latest = connection.subscription.latest;
        connection.due = Instant::now() + latest + GRACE.min(latest);
        self.show(report, &mut work.picture)?;
        work.wonder();
        // It has been shown before the device hears that: what it says next
        // comes after it.
        tokio::spawn(async move {
            let _ = answer(&call, SUCCESS).await;
        });
        Ok(())
    }

    fn show(&mut self, report: Report, picture: &mut Picture) -> Result<(), Refused> {
        let changes = picture.take(report.attributes);
        self.things.show(picture, &changes)?;
        for event in report.events {
            if self.known.last_event.is_none_or(|last| event.number > last) {
                self.known.last_event = Some(event.number);
                self.things.happened(picture, &event)?;
            }
        }
        Ok(())
    }

    /// Have the device forget the home. Returns whether it has.
    async fn leave(&self, work: &mut Work) -> bool {
        let mut places = self.places(0).into_iter();
        // It is being called at this moment, or it is called now.
        let mut meeting = work.meeting.take();
        if meeting.is_none() && work.connection.is_none() {
            meeting = places.next().map(|place| self.meet(place));
        }
        let farewell = async {
            if let Some(Connection { session, .. }) = &work.connection {
                if leave(session).await {
                    return true;
                }
                // It may have started again, and know nothing of the session.
                if meeting.is_none() {
                    meeting = places.next().map(|place| self.meet(place));
                }
            }
            while let Some(calling) = meeting.take() {
                if let Ok(met) = calling.await {
                    let has_left = leave(&met.session).await;
                    met.session.close().await;
                    return has_left;
                }
                meeting = places.next().map(|place| self.meet(place));
            }
            false
        };
        timeout(FAREWELL, farewell).await.unwrap_or(false)
    }
}

impl Work {
    /// Whether there is no session, and one is being made or about to be.
    fn is_calling(&self) -> bool {
        let is_due = self.again.is_some_and(|again| again <= Instant::now());
        self.connection.is_none() && (self.meeting.is_some() || is_due)
    }

    /// Whether it is time to say that nobody has heard of the device for a
    /// while. That is said once.
    fn is_missed(&mut self) -> bool {
        let is_time = |since: &mut Instant| since.elapsed() >= MISSED;
        self.missed_since.take_if(is_time).is_some()
    }

    fn is_with(&self, session: u16) -> bool {
        let connection = self.connection.as_ref();
        connection.is_some_and(|connection| connection.session.id() == session)
    }

    /// When a new session can be made without calling the device all the time.
    fn next_time(&self) -> Instant {
        let now = Instant::now();
        let lasts = |connection: &Connection| connection.since.elapsed() >= LASTS;
        if self.connection.as_ref().is_some_and(lasts) {
            return now;
        }
        self.tried
            .map_or(now, |tried| (tried + self.pause).max(now))
    }

    /// If there is something the device could not say, it is asked for soon.
    fn wonder(&mut self) {
        if self.question.is_none() && self.picture.is_open() {
            self.question = Some(Question::after(FIRST_QUESTION));
        }
    }

    /// Ask for what the device could not say, in the session there is. While it
    /// is asked, the pause after that begins.
    fn ask(&mut self) {
        let question = self.question.take().filter(|_| self.picture.is_open());
        let (Some(connection), Some(question)) = (&self.connection, question) else {
            return;
        };
        if self.asking.is_some() {
            self.question = Some(question.again(true));
        } else {
            let (open, is_last) = self.picture.next_questions();
            self.question = Some(question.again(is_last));
            let session = connection.session.clone();
            self.asking = Some(Box::pin(async move {
                let report = session.read(&open).await.ok();
                (session.id(), report)
            }));
        }
    }

    fn take(&mut self, order: Order) {
        match &self.connection {
            Some(connection) => {
                let session = connection.session.clone();
                self.order = Some(carry_out(session, order, &self.picture));
            }
            None => {
                let _ = order.answer.send(Err(away()));
            }
        }
    }

    /// Go on with an order that has waited for a new session, if there is one.
    /// It is tried only once more.
    fn go_on(&mut self) {
        let Some(connection) = &self.connection else {
            // It is called at once, if it is not being called.
            if self.waiting.is_some() && self.meeting.is_none() {
                self.again = Some(Instant::now());
            }
            return;
        };
        let Some(order) = self.waiting.take() else {
            return;
        };
        let session = connection.session.clone();
        let again = carry_out(session, order, &self.picture);
        self.order = Some(Box::pin(async move {
            let (order, done) = again.await;
            let done = done.map_err(|failed| match failed {
                Failed::Lost(_) => Failed::Refused(away()),
                failed => failed,
            });
            (order, done)
        }));
    }
}

/// The places in which to look for a device that has announced `addresses` and
/// was at `known` the last time, the most likely ones first. If there are more
/// than are tried at once, others come in the next `round`.
fn in_turn(
    addresses: Vec<SocketAddr>,
    timing: Timing,
    known: Option<SocketAddr>,
    round: usize,
) -> VecDeque<(SocketAddr, Timing)> {
    // It has said this one, and it has worked before.
    let sure = known.filter(|known| addresses.contains(known));
    let others = addresses
        .into_iter()
        .filter(|address| Some(*address) != sure);
    let mut others: Vec<_> = others.collect();
    if others.len() >= MOST_PLACES {
        let count = others.len();
        // One of the places is for the last one that has worked.
        others.rotate_left(round * (MOST_PLACES - 1) % count);
    }
    let all = sure.into_iter().chain(others);
    let mut places: VecDeque<_> = all.map(|address| (address, timing)).collect();
    // It may not have said where it is, or somebody else has.
    if let Some(last) = known.filter(|_| sure.is_none()) {
        places.insert(places.len().min(1), (last, Timing::default()));
    }
    places.truncate(MOST_PLACES);
    places
}

/// Have the device in `session` say how it is, and from then on what changes.
async fn introduce(
    shared: &Shared,
    session: Session,
    address: SocketAddr,
    remembered: Option<Remembered>,
    calls: mpsc::Receiver<Exchange>,
    request: &SubscribeRequest,
) -> Result<Met, MatterError> {
    let unfinished = session.clone().unless_kept();
    // After a power cut all devices come back at once, and a small hub computes
    // for a while for each of them. Only those that have answered take a turn.
    let turn = shared.turns.acquire().await;
    let asking = session.clone();
    let mut subscribing = std::pin::pin!(asking.subscribe(request));
    let soon = timeout(TURN, &mut subscribing).await;
    drop(turn);
    let subscribed = match soon {
        Ok(subscribed) => subscribed,
        // It has an end: the device may not be silent in between.
        Err(_) => subscribing.await,
    };
    match subscribed {
        Ok((_, report)) if is_incomplete(&report.attributes) => {
            session.close().await;
            Err(MatterError::IncorrectState(
                "it is too busy to say what it is".into(),
            ))
        }
        Ok((subscription, report)) => {
            unfinished.keep();
            Ok(Met {
                session,
                address,
                remembered,
                subscription,
                report,
                calls,
            })
        }
        Err(error) => {
            session.close().await;
            Err(error)
        }
    }
}

/// Tell the device what it has to do for `order`, one thing after the other.
fn carry_out(
    session: Session,
    mut order: Order,
    picture: &Picture,
) -> BoxFuture<'static, (Order, Result<(), Failed>)> {
    let tells = tell(picture, order.endpoint, order.way, &order.asked);
    let has_open_door = has_open_door(picture, order.endpoint, &order.asked);
    order.is_out.fetch_or(tells.is_ok(), Ordering::Relaxed);
    Box::pin(async move {
        let done = match tells {
            // A lamp that goes on after somebody has given up would do so for
            // no reason that can be seen.
            Ok(tells) => tokio::select! {
                biased;
                () = order.answer.closed() => Err(Failed::GivenUp),
                done = say(&session, tells) => done.map_err(|failed| match failed {
                    Failed::Refused(_) if has_open_door => Failed::Refused(open_door()),
                    failed => failed,
                }),
            },
            Err(error) => Err(Failed::Refused(error)),
        };
        (order, done)
    })
}

async fn say(session: &Session, tells: Vec<Tell>) -> Result<(), Failed> {
    for tell in tells {
        let told = match tell {
            Tell::Do(command, fields) => session.invoke(command, fields).await.map(|_| ()),
            Tell::DoAtOnce(command, fields) => {
                session.invoke_timed(command, fields).await.map(|_| ())
            }
            Tell::Set(at, value) => session.write(at, value).await,
        };
        told.map_err(|error| match error {
            MatterError::Status { .. } => {
                tracing::debug!(target: LOG, "{error}");
                Failed::Refused(ControlError::NotDone(
                    "it is there and does not want to".to_owned(),
                ))
            }
            _ => Failed::Lost(session.id()),
        })?;
    }
    Ok(())
}

/// The error for a device that cannot be told anything at the moment.
pub fn away() -> ControlError {
    ControlError::Unreachable("it is not connected to your home".to_owned())
}

/// The error for a lock that cannot be locked while its door is open.
fn open_door() -> ControlError {
    let why = "the door is open — close it all the way, and lock it again";
    ControlError::Unsuitable(why.to_owned())
}

/// The error for a lock that may have done what it was told, or not.
pub fn unsure() -> ControlError {
    ControlError::Unreachable(
        "it has not answered, and nobody knows whether it has done that. Look at the door"
            .to_owned(),
    )
}

/// What somebody reads in the log about a device that is not there.
fn missed(name: &str) -> String {
    format!(
        "`{name}`, a Matter device, has not answered for some minutes. Check that it has power and \
         is in your home network. Your home goes on looking for it"
    )
}

/// Resolves when there is something and it is ready.
async fn whenever<T>(current: &mut Option<BoxFuture<'static, T>>) -> T {
    match current {
        Some(future) => {
            let done = future.await;
            *current = None;
            done
        }
        None => std::future::pending().await,
    }
}

/// What the device begins, `None` if the session has ended.
async fn calls(connection: &mut Option<Connection>) -> Option<Exchange> {
    match connection {
        Some(connection) => connection.calls.recv().await,
        None => std::future::pending().await,
    }
}

async fn until(time: Option<Instant>) {
    match time {
        Some(time) => sleep_until(time).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// It does not help a busy device to be asked all the time, and one that is
    /// busy for an hour is still asked every few minutes.
    #[test]
    fn a_busy_device_is_asked_later_each_time() {
        let begin = Instant::now();
        let first = Question::after(FIRST_QUESTION);
        let all = std::iter::successors(Some(first), |one| Some(one.again(true)));
        let all: Vec<Question> = all.take(9).collect();
        let pauses: Vec<u64> = all.iter().map(|one| one.pause.as_secs()).collect();
        assert_eq!(pauses, [5, 10, 20, 40, 80, 160, 300, 300, 300]);
        for one in all {
            let wait = one.at - begin;
            assert!(wait >= one.pause && wait < one.pause + Duration::from_secs(5));
        }
        // The same if it takes three questions until everything has had its turn:
        // a bridge that is busy for ten minutes has more than nine open values.
        let turns = [false, false, true].into_iter().cycle().take(24);
        let mut question = first;
        let mut wait = Duration::ZERO;
        for is_last in turns {
            let asked = Instant::now();
            question = question.again(is_last);
            wait += question.at - asked;
        }
        assert!(wait > Duration::from_secs(20 * 60), "{wait:?}");
    }

    /// Whoever wants something of a device in the moment in which it is called
    /// is not told that it is away.
    #[test]
    fn a_device_that_is_about_to_be_called_is_waited_for() {
        let mut work = Work::default();
        assert!(!work.is_calling());
        work.again = Some(Instant::now() + LONGEST_PAUSE);
        assert!(!work.is_calling());
        work.again = Some(Instant::now());
        assert!(work.is_calling());
    }

    /// A lamp may be without power for a year.
    #[test]
    fn a_device_that_does_not_answer_is_a_line_once() {
        let mut work = Work::default();
        assert!(!work.is_missed());
        work.missed_since = Some(Instant::now());
        assert!(!work.is_missed());
        work.missed_since = Instant::now().checked_sub(MISSED);
        assert!(work.is_missed());
        assert!(!work.is_missed());
    }

    #[test]
    fn the_place_that_has_worked_comes_soon() {
        let at = |port| SocketAddr::from(([192, 0, 2, 1], port));
        let ports = |said: &[u16], known: Option<u16>| -> Vec<u16> {
            let said = said.iter().copied().map(at).collect();
            let places = in_turn(said, Timing::default(), known.map(at), 0);
            places.iter().map(|(address, _)| address.port()).collect()
        };
        assert_eq!(ports(&[1, 2, 3], Some(3)), [3, 1, 2]);
        assert_eq!(ports(&[1, 2, 3], Some(4)), [1, 4, 2, 3]);
        assert_eq!(ports(&[], Some(4)), [4]);
        assert_eq!(ports(&[1], None), [1]);
        // Nobody looks in a hundred places.
        let many: Vec<u16> = (1..=100).collect();
        assert_eq!(ports(&many, Some(200)), [1, 200, 2, 3, 4, 5, 6, 7]);
        let later = |round| -> Vec<u16> {
            let said = many.iter().copied().map(at).collect();
            let places = in_turn(said, Timing::default(), Some(at(200)), round);
            places.iter().map(|(address, _)| address.port()).collect()
        };
        // The next ones come later, and the one that has worked every time.
        assert_eq!(later(1), [8, 200, 9, 10, 11, 12, 13, 14]);
        assert_eq!(later(15), [6, 200, 7, 8, 9, 10, 11, 12]);
    }
}
