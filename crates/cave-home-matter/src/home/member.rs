// SPDX-License-Identifier: Apache-2.0
//! One device: a task that keeps a session with it and a subscription, shows
//! the home what it says, and passes on what the home wants of it.
//!
//! The device says how long it is silent at most. If it is silent for longer,
//! or does not answer, a new session is made at once. Only when that does not
//! work is the device not available: a state that goes and comes back would
//! start automations. Then it is called again after a while, later each time,
//! and as soon as it says in the network that it is there.

use super::picture::Picture;
use super::things::{LOCKS, SWITCHES, Things};
use super::wish::{Tell, Way, Wish, tell};
use super::{LOG, Shared};
use crate::case::Resumption;
use crate::cert::Member as Who;
use crate::client::{Subscription, answer, receive_report, refuse};
use crate::error::MatterError;
use crate::handshake::with_member;
use crate::im::{AttributePath, Command, EventPath, Report, SUCCESS, SubscribeRequest};
use crate::link::{Exchange, Session};
use crate::session::Timing;
use crate::store::{Known, Remembered};
use crate::tlv::Value;
use cave_home_hub::{ControlError, Refused};
use futures::future::BoxFuture;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep_until};

/// How many seconds a device may be silent, and one that sleeps to save its
/// battery. Home Assistant has the same numbers for its Matter server.
const LATEST: u16 = 60;
const LATEST_ASLEEP: u16 = 600;
/// A device that has to be waited for as long as this sleeps.
const SLEEPS: u32 = 2000;

/// How long after the last word that was due a device counts as silent. It
/// sends that a few times itself.
const GRACE: Duration = Duration::from_secs(6);

/// How long to wait before a device that does not answer is called again: the
/// first time, and at most.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(300);

/// What the home wants of one entity of a device.
pub struct Order {
    pub endpoint: u16,
    pub way: Way,
    pub wish: Wish,
    pub answer: oneshot::Sender<Result<(), ControlError>>,
}

/// What the adapter wants of the task.
pub enum Request {
    /// Leave the home, and say whether the device has heard that.
    Leave(oneshot::Sender<bool>),
    /// Which entity is told something how.
    Way(String, oneshot::Sender<Option<Found>>),
    /// What the device is called, and its entities.
    Names(oneshot::Sender<(String, Vec<String>)>),
}

/// An entity: its endpoint, and how it is told something.
pub type Found = (u16, Option<Way>);

/// What the task has to do with the session it has.
struct Connection {
    session: Session,
    /// Where the device was when the session began.
    address: Option<SocketAddr>,
    subscription: Subscription,
    calls: mpsc::Receiver<Exchange>,
    /// When the device has to have said something.
    due: Instant,
}

/// Why the task looks up.
enum Next {
    Order(Order),
    Request(Request),
    Done(Order, Result<(), Failed>),
    Call(Exchange),
    Silent,
    /// Something in the network has changed.
    Network,
    /// It is time to try again.
    Again,
}

/// Why an order was not carried out.
enum Failed {
    /// The device does not want to.
    Refused(ControlError),
    /// It does not answer in this session. It may in a new one.
    Lost(u16),
}

pub struct Member {
    pub shared: Arc<Shared>,
    pub known: Known,
    pub instance: String,
    pub things: Things,
    pub orders: mpsc::Receiver<Order>,
    pub requests: mpsc::Receiver<Request>,
    pub stop: watch::Receiver<bool>,
    /// Told once, when the home has the device for the first time.
    pub ready: Option<oneshot::Sender<()>>,
}

impl Member {
    /// Look after the device until somebody stops it, or it leaves the home.
    /// `first` is a session with a device that has just been added.
    pub async fn run(mut self, first: Option<(Session, mpsc::Receiver<Exchange>)>) {
        let mut picture = Picture::default();
        let mut connection = match first {
            Some((session, calls)) => self.watch(session, calls, &mut picture).await.ok(),
            None => None,
        };
        // Whatever it waits for, it does not go on with that when it has to
        // stop. The home has stopped if it ends by itself with an error.
        let mut stop = self.stop.clone();
        tokio::select! {
            _ = stop.wait_for(|stop| *stop) => {}
            _ = self.look_after(&mut picture, &mut connection) => {}
        }
        if let Some(connection) = &connection {
            connection.session.close().await;
        }
        let _ = self.things.hide();
    }

    async fn look_after(
        &mut self,
        picture: &mut Picture,
        connection: &mut Option<Connection>,
    ) -> Result<(), Refused> {
        let mut changes = self.shared.hub.network.changes();
        let mut pause = FIRST_PAUSE;
        // When to call a device that is not there.
        let mut again = Instant::now();
        // One order at a time, so that they reach the device as they were given.
        let mut current: Option<BoxFuture<'static, (Order, Result<(), Failed>)>> = None;
        let mut address = self.shared.hub.network.member(&self.instance);
        loop {
            let due = connection.as_ref().map(|connection| connection.due);
            let next = tokio::select! {
                biased;
                Some(request) = self.requests.recv() => Next::Request(request),
                (order, done) = whenever(&mut current) => Next::Done(order, done),
                call = calls(connection) => call.map_or(Next::Silent, Next::Call),
                Some(order) = self.orders.recv(), if current.is_none() => Next::Order(order),
                () = silence(due) => Next::Silent,
                Ok(()) = changes.changed() => Next::Network,
                () = sleep_until(again), if connection.is_none() => Next::Again,
            };
            let mut is_lost = false;
            match next {
                Next::Request(Request::Leave(told)) => {
                    let has_heard = self.leave(connection).await;
                    self.things.remove()?;
                    let _ = told.send(has_heard);
                    return Ok(());
                }
                Next::Request(Request::Way(id, answer)) => {
                    let _ = answer.send(self.things.way(&id));
                }
                Next::Request(Request::Names(answer)) => {
                    let _ = answer.send((self.things.name(picture), self.things.ids()));
                }
                // A lamp that goes on after somebody has given up would do so
                // for no reason that can be seen.
                Next::Order(order) if order.answer.is_closed() => {}
                Next::Order(order) => {
                    if let Some(connection) = connection {
                        let session = connection.session.clone();
                        current = Some(carry_out(session, order, picture));
                    } else {
                        let _ = order.answer.send(Err(away()));
                    }
                }
                Next::Done(order, Ok(())) => {
                    let _ = order.answer.send(Ok(()));
                }
                Next::Done(order, Err(Failed::Refused(error))) => {
                    let _ = order.answer.send(Err(error));
                }
                Next::Done(order, Err(Failed::Lost(session))) => {
                    self.once_more(order, session, picture, connection).await?;
                }
                Next::Call(call) => {
                    is_lost = !self.hear(call, picture, connection).await?;
                }
                Next::Silent | Next::Again => is_lost = true,
                Next::Network => {
                    let now = self.shared.hub.network.member(&self.instance);
                    let before = std::mem::replace(&mut address, now);
                    let Some(now) = &address else { continue };
                    if before.as_ref() == Some(now) {
                        continue;
                    }
                    pause = FIRST_PAUSE;
                    again = Instant::now();
                    if let Some(connection) = connection {
                        // One that had said goodbye has forgotten the session,
                        // and at an address it has left nobody answers.
                        let old = connection.address;
                        let has_stayed =
                            before.is_some() && old.is_some_and(|old| now.addresses.contains(&old));
                        is_lost = !has_stayed || !is_alive(&connection.session).await;
                    }
                }
            }
            if is_lost {
                self.connect_again(picture, connection).await?;
                if connection.is_some() {
                    pause = FIRST_PAUSE;
                } else {
                    again = Instant::now() + pause;
                    pause = (pause * 2).min(LONGEST_PAUSE);
                }
            }
        }
    }

    /// Carry out an order in a new session. The device may have started again
    /// and know nothing of the old one, and whoever wants something of it does
    /// not have to care about that.
    async fn once_more(
        &mut self,
        order: Order,
        old: u16,
        picture: &mut Picture,
        connection: &mut Option<Connection>,
    ) -> Result<(), Refused> {
        // There can be a new one already.
        if connection
            .as_ref()
            .is_none_or(|one| one.session.id() == old)
        {
            self.connect_again(picture, connection).await?;
        }
        if order.answer.is_closed() {
            return Ok(());
        }
        let Some(connection) = connection else {
            let _ = order.answer.send(Err(away()));
            return Ok(());
        };
        let session = connection.session.clone();
        let (order, done) = carry_out(session, order, picture).await;
        let done = done.map_err(|failed| match failed {
            Failed::Refused(error) => error,
            Failed::Lost(_) => away(),
        });
        let _ = order.answer.send(done);
        Ok(())
    }

    /// Make a new session in the place of the one there was, and hide the
    /// device if that is not possible.
    async fn connect_again(
        &mut self,
        picture: &mut Picture,
        connection: &mut Option<Connection>,
    ) -> Result<(), Refused> {
        if let Some(old) = connection.take() {
            old.session.close().await;
        }
        match self.connect(picture).await {
            Ok(new) => {
                *connection = Some(new);
                Ok(())
            }
            Err(error) => {
                tracing::debug!(target: LOG, instance = self.instance, "{error}");
                self.things.hide()
            }
        }
    }

    /// Where the device can be, those places first that it has said itself.
    fn places(&self) -> Vec<(SocketAddr, Timing)> {
        let said = self.shared.hub.network.member(&self.instance);
        let mut places: Vec<_> = said
            .iter()
            .flat_map(|device| {
                let timing = device.timing();
                device
                    .in_order()
                    .into_iter()
                    .map(move |address| (address, timing))
            })
            .collect();
        if let Some(last) = self.known.address {
            if !places.iter().any(|(address, _)| *address == last) {
                places.push((last, Timing::default()));
            }
        }
        places
    }

    async fn connect(&mut self, picture: &mut Picture) -> Result<Connection, MatterError> {
        // After a power cut all devices come back at once, and a small hub
        // computes for a while for each of them.
        let shared = self.shared.clone();
        let _turn = shared.turns.acquire().await;
        let mut error = MatterError::Timeout;
        for (address, timing) in self.places() {
            let (calls, called) = mpsc::channel(super::WAITING_REPORTS);
            let known = self.known.last_session.map(|last| Resumption {
                id: last.id,
                secret: last.secret,
                peer: Who {
                    node: self.known.node,
                    fabric: self.shared.hub.us.fabric(),
                    tags: Vec::new(),
                },
            });
            let hub = &self.shared.hub;
            let way = (address, timing);
            let node = self.known.node;
            let met = with_member(&hub.link, way, &hub.us, node, known.as_ref(), calls).await;
            match met {
                Ok((session, resumption)) => {
                    self.known.address = Some(address);
                    self.known.last_session = Some(Remembered {
                        id: resumption.id,
                        secret: resumption.secret,
                    });
                    self.remember();
                    match self.watch(session, called, picture).await {
                        Ok(connection) => return Ok(connection),
                        Err(other) => error = other,
                    }
                }
                Err(other) => error = other,
            }
        }
        Err(error)
    }

    /// Keep what is known of the device for the next start.
    fn remember(&self) {
        let kept = self.shared.store.lock().put(self.known.clone());
        if let Err(error) = kept {
            tracing::error!(target: LOG, "{error}");
        }
    }

    /// Have the device say how it is, and from then on what changes.
    async fn watch(
        &mut self,
        session: Session,
        calls: mpsc::Receiver<Exchange>,
        picture: &mut Picture,
    ) -> Result<Connection, MatterError> {
        let timing = self.shared.hub.network.member(&self.instance);
        let is_asleep = timing.is_some_and(|device| device.timing().idle_ms > SLEEPS);
        let every = |cluster| EventPath {
            endpoint: None,
            cluster: Some(cluster),
        };
        let request = SubscribeRequest {
            soonest: 0,
            latest: if is_asleep { LATEST_ASLEEP } else { LATEST },
            attributes: vec![AttributePath::ALL],
            events: vec![every(SWITCHES), every(LOCKS)],
            first_event: self.known.last_event.map(|last| last.saturating_add(1)),
        };
        let subscribed = session.subscribe(&request).await;
        let (subscription, report) = match subscribed {
            Ok(subscribed) => subscribed,
            Err(error) => {
                session.close().await;
                return Err(error);
            }
        };
        // All of it is new. What the device had before and does not say any
        // more it has not got any more.
        *picture = Picture::default();
        picture.take(report.attributes);
        // What has happened while nobody was listening is over: a press from an
        // hour ago is not to switch a lamp now.
        let last = report.events.iter().map(|event| event.number).max();
        self.known.last_event = last.max(self.known.last_event);
        self.remember();
        let shown = self.things.show(picture);
        shown.map_err(|error| MatterError::IncorrectState(error.to_string()))?;
        if let Some(ready) = self.ready.take() {
            let _ = ready.send(());
        }
        Ok(Connection {
            address: self.known.address,
            due: Instant::now() + subscription.latest + GRACE.min(subscription.latest),
            session,
            subscription,
            calls,
        })
    }

    /// The device begins to say something. Returns whether the connection is as
    /// it was.
    async fn hear(
        &mut self,
        mut call: Exchange,
        picture: &mut Picture,
        connection: &mut Option<Connection>,
    ) -> Result<bool, Refused> {
        let Some(connection) = connection else {
            return Ok(true);
        };
        let Ok(report) = receive_report(&mut call).await else {
            // The rest of it is missing, and with it nobody knows what.
            return Ok(false);
        };
        if report.subscription != Some(connection.subscription.id) {
            let _ = refuse(&call).await;
            return Ok(true);
        }
        let latest = connection.subscription.latest;
        connection.due = Instant::now() + latest + GRACE.min(latest);
        self.show(report, picture)?;
        // It has been shown before the device hears that: what it says next
        // comes after it.
        tokio::spawn(async move {
            let _ = answer(&call, SUCCESS).await;
        });
        Ok(true)
    }

    fn show(&mut self, report: Report, picture: &mut Picture) -> Result<(), Refused> {
        if picture.take(report.attributes) {
            self.things.show(picture)?;
        }
        for event in report.events {
            if self.known.last_event.is_none_or(|last| event.number > last) {
                self.known.last_event = Some(event.number);
                self.things.happened(picture, &event)?;
            }
        }
        Ok(())
    }

    /// Have the device forget the home.
    async fn leave(&self, connection: &mut Option<Connection>) -> bool {
        let Some(Connection { session, .. }) = connection else {
            return false;
        };
        let own = |cluster, attribute| crate::im::Attribute {
            endpoint: 0,
            cluster,
            attribute,
        };
        // Which of the homes of the device we are.
        let index = session.read_one(own(0x3E, 5)).await.ok();
        let index = index.and_then(|index| index.number::<u8>()).unwrap_or(1);
        let forget = Command {
            endpoint: 0,
            cluster: 0x3E,
            command: 0x0A,
        };
        let fields = Value::structure([(0, Some(Value::from(index)))]);
        session.invoke(forget, fields).await.is_ok()
    }
}

/// Whether the device still knows the session.
async fn is_alive(session: &Session) -> bool {
    let node = crate::im::Attribute {
        endpoint: 0,
        cluster: super::picture::BASIC,
        attribute: 2,
    };
    session.read_one(node).await.is_ok()
}

/// Tell the device what it has to do for `order`, one thing after the other.
fn carry_out(
    session: Session,
    order: Order,
    picture: &Picture,
) -> BoxFuture<'static, (Order, Result<(), Failed>)> {
    let tells = tell(picture, order.endpoint, order.way, &order.wish);
    Box::pin(async move {
        let done = match tells {
            Ok(tells) => say(&session, tells).await,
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
                Failed::Refused(ControlError::Unreachable(
                    "it is there and does not want to".to_owned(),
                ))
            }
            _ => Failed::Lost(session.id()),
        })?;
    }
    Ok(())
}

/// The error for a device that cannot be told anything at the moment.
fn away() -> ControlError {
    ControlError::Unreachable("it is not connected to your home".to_owned())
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

async fn silence(due: Option<Instant>) {
    match due {
        Some(due) => sleep_until(due).await,
        None => std::future::pending().await,
    }
}
