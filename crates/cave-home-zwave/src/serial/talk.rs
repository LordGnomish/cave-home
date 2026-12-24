// SPDX-License-Identifier: Apache-2.0
//! Orders for a stick with their answers, one after the other, and its news.

use std::time::{Duration, Instant};

use cave_home_stick_port::Line;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use super::frame::{Kind, Message};
use super::link::{Link, LinkEvent};

/// The order that takes back the last [`SEND`].
const ABORT: u8 = 0x16;
/// A command for a device.
pub(super) const SEND: u8 = 0x13;

/// Why a stick has not done something.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StickError {
    /// The line has ended: the stick was pulled out, or nobody is there.
    Gone,
    /// It does not answer, or not like a Z-Wave stick. The line has ended.
    Silent,
    /// It has refused.
    Refused,
    /// What it says makes no sense.
    Odd,
}

impl std::fmt::Display for StickError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Gone => "the stick is gone",
            Self::Silent => "the stick does not answer",
            Self::Refused => "the stick has refused",
            Self::Odd => "the stick has answered something that makes no sense",
        })
    }
}

impl std::error::Error for StickError {}

/// How long a stick is given. The defaults are those of node-zwave-js.
#[derive(Clone, Copy, Debug)]
pub struct Patience {
    /// For an answer.
    pub answer: Duration,
    /// For a command to reach its device, before it is taken back …
    pub abort: Duration,
    /// … and before the stick is taken for stuck.
    pub report: Duration,
    /// For a restart, before the line is looked at …
    pub restart: Duration,
    /// … and after that.
    pub started: Duration,
    /// Between two tries, for a stick that is just coming back or is busy.
    pub again: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            answer: Duration::from_secs(10),
            abort: Duration::from_secs(20),
            report: Duration::from_secs(30),
            restart: Duration::from_millis(1500),
            started: Duration::from_secs(5),
            again: Duration::from_secs(1),
        }
    }
}

/// What has to come after an order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Wants {
    /// Only that the stick has it.
    Nothing,
    /// An answer.
    Answer,
    /// An answer, and if that is not zero a report with this number.
    Report(u8),
}

/// What came after an order: the answer or the report, or nothing.
type Reply = Result<Vec<u8>, StickError>;

struct Order {
    message: Message,
    wants: Wants,
    reply: oneshot::Sender<Reply>,
}

/// The way to give orders. The line ends with it.
#[derive(Clone, Debug)]
pub(super) struct Talk {
    orders: mpsc::Sender<Order>,
}

impl Talk {
    /// Begin to speak on `line`. What the stick says of itself goes to the
    /// receiver, which ends with the line.
    pub(super) fn on(
        line: Box<dyn Line>,
        patience: Patience,
    ) -> (Self, mpsc::UnboundedReceiver<Message>) {
        let (orders, next) = mpsc::channel(16);
        let (tell, news) = mpsc::unbounded_channel();
        let desk = Desk {
            line,
            link: Link::default(),
            patience,
            current: None,
            aborting: false,
            tell,
        };
        tokio::spawn(desk.run(next));
        (Self { orders }, news)
    }

    /// Give an order, and wait for what comes after it.
    pub(super) async fn ask(&self, message: Message, wants: Wants) -> Reply {
        let (reply, answer) = oneshot::channel();
        let order = Order {
            message,
            wants,
            reply,
        };
        let sent = self.orders.send(order).await;
        sent.map_err(|_| StickError::Gone)?;
        answer.await.map_err(|_| StickError::Gone)?
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// The stick does not have it yet.
    Sending,
    /// It has it, and has not answered.
    Answering { until: Instant },
    /// It has answered, and has not reported.
    Reporting { abort: Instant, until: Instant },
}

struct Current {
    order: Order,
    step: Step,
}

/// Where the orders are carried out.
struct Desk {
    line: Box<dyn Line>,
    link: Link,
    patience: Patience,
    current: Option<Current>,
    /// Whether the message on its way takes back the order.
    aborting: bool,
    tell: mpsc::UnboundedSender<Message>,
}

impl Desk {
    /// Until the line ends, or nobody gives orders any more, or the stick is
    /// stuck.
    async fn run(mut self, mut orders: mpsc::Receiver<Order>) {
        let ended = loop {
            if let Err(ended) = self.step(&mut orders).await {
                break ended;
            }
        };
        if let Some(current) = self.current.take() {
            // Whoever asked may have gone.
            let _ = current.order.reply.send(Err(ended));
        }
    }

    async fn step(&mut self, orders: &mut mpsc::Receiver<Order>) -> Result<(), StickError> {
        let output = self.link.output();
        if !output.is_empty() {
            let written = self.line.write_all(&output).await;
            written.map_err(|_| StickError::Gone)?;
            self.line.flush().await.map_err(|_| StickError::Gone)?;
        }
        let is_free = self.current.is_none() && self.link.is_free();
        let next = self.next_tick();
        let time = async {
            match next {
                Some(next) => tokio::time::sleep_until(next.into()).await,
                None => std::future::pending().await,
            }
        };
        let mut octets = [0; 512];
        tokio::select! {
            read = self.line.read(&mut octets) => match read {
                Ok(count @ 1..) => self.link.receive(&octets[..count], Instant::now()),
                Ok(0) | Err(_) => return Err(StickError::Gone),
            },
            order = orders.recv(), if is_free => {
                let order = order.ok_or(StickError::Gone)?;
                self.link.send(&order.message, Instant::now());
                self.current = Some(Current { order, step: Step::Sending });
            }
            () = time => {}
        }
        let now = Instant::now();
        self.link.tick(now);
        while let Some(event) = self.link.event() {
            self.take(event, now)?;
        }
        self.look_at_the_clock(now)
    }

    fn next_tick(&self) -> Option<Instant> {
        let step = self
            .current
            .as_ref()
            .and_then(|current| match current.step {
                Step::Sending => None,
                Step::Answering { until } => Some(until),
                Step::Reporting { abort, until } => Some(abort.min(until)),
            });
        self.link.next_tick().into_iter().chain(step).min()
    }

    fn take(&mut self, event: LinkEvent, now: Instant) -> Result<(), StickError> {
        match event {
            LinkEvent::Delivered if self.aborting => self.aborting = false,
            LinkEvent::Delivered => self.delivered(now),
            LinkEvent::NotDelivered => return Err(StickError::Silent),
            LinkEvent::Heard(message) => self.heard(message, now),
        }
        Ok(())
    }

    fn delivered(&mut self, now: Instant) {
        match self.current.as_mut() {
            Some(current) if current.order.wants != Wants::Nothing => {
                let until = now + self.patience.answer;
                current.step = Step::Answering { until };
            }
            _ => self.done(Ok(Vec::new())),
        }
    }

    fn heard(&mut self, message: Message, now: Instant) {
        let current = self
            .current
            .as_mut()
            .filter(|current| current.order.message.function == message.function);
        match (message.kind, current) {
            (Kind::Response, Some(current)) => {
                // It may come before the acknowledgement is through.
                match current.order.wants {
                    Wants::Report(_) if message.payload.first().is_some_and(|ok| *ok != 0) => {
                        current.step = Step::Reporting {
                            abort: now + self.patience.abort,
                            until: now + self.patience.report,
                        };
                    }
                    Wants::Report(_) => self.done(Err(StickError::Refused)),
                    Wants::Answer => self.done(Ok(message.payload)),
                    Wants::Nothing => {}
                }
            }
            (Kind::Request, Some(current))
                if matches!((current.order.wants, message.payload.first()),
                    (Wants::Report(number), Some(first)) if number == *first) =>
            {
                self.done(Ok(message.payload));
            }
            // An answer nobody waits for any more.
            (Kind::Response, None) => {}
            // Whoever listens may have gone.
            (Kind::Request, _) => drop(self.tell.send(message)),
        }
    }

    fn done(&mut self, reply: Reply) {
        if let Some(current) = self.current.take() {
            // Whoever asked may have gone.
            let _ = current.order.reply.send(reply);
        }
    }

    fn look_at_the_clock(&mut self, now: Instant) -> Result<(), StickError> {
        let Some(current) = self.current.as_mut() else {
            return Ok(());
        };
        match &mut current.step {
            Step::Answering { until } if now >= *until => Err(StickError::Silent),
            Step::Reporting { until, .. } if now >= *until => Err(StickError::Silent),
            Step::Reporting { abort, until } if now >= *abort && self.link.is_free() => {
                // Once is enough.
                *abort = *until;
                if current.order.message.function == SEND {
                    self.aborting = true;
                    self.link.send(&Message::order(ABORT, Vec::new()), now);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}
