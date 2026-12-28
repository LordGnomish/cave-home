// SPDX-License-Identifier: Apache-2.0
//! Orders for a stick with their answers, one after the other, and its news.

use std::convert::Infallible;
use std::time::{Duration, Instant};

use cave_home_stick_port::Line;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot};

use super::frame::{Kind, Message};
use super::link::{Link, LinkEvent};

/// The order that takes back the last [`SEND`].
const ABORT: u8 = 0x16;
/// A command for a device.
pub(super) const SEND: u8 = 0x13;
/// How much news waits for whoever reads it.
const NEWS: usize = 1024;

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
    /// The same, if the answer is zero: this one counts what is in the way.
    ReportAfterZero(u8),
}

impl Wants {
    /// The number of the report that comes after `answer`.
    fn report_after(self, answer: &[u8]) -> Option<u8> {
        let is_zero = *answer.first()? == 0;
        match self {
            Self::Report(number) if !is_zero => Some(number),
            Self::ReportAfterZero(number) if is_zero => Some(number),
            _ => None,
        }
    }

    const fn number(self) -> Option<u8> {
        match self {
            Self::Report(number) | Self::ReportAfterZero(number) => Some(number),
            Self::Nothing | Self::Answer => None,
        }
    }
}

/// What came after an order: the answer or the report, or nothing.
type Reply = Result<Vec<u8>, StickError>;

struct Order {
    message: Message,
    wants: Wants,
    reply: oneshot::Sender<Reply>,
}

/// The way to give orders. The line ends with it, whatever is on its way.
#[derive(Clone, Debug)]
pub(super) struct Talk {
    orders: mpsc::Sender<Order>,
    /// Nothing is sent here: it ends with the last one who may give orders.
    _open: mpsc::Sender<Infallible>,
}

impl Talk {
    /// Begin to speak on `line`. What the stick says of itself goes to the
    /// receiver, which ends with the line.
    pub(super) fn on(line: Box<dyn Line>, patience: Patience) -> (Self, mpsc::Receiver<Message>) {
        let (orders, next) = mpsc::channel(16);
        let (open, mut closed) = mpsc::channel(1);
        let (tell, news) = mpsc::channel(NEWS);
        let desk = Desk {
            line,
            link: Link::default(),
            patience,
            current: None,
            aborting: false,
            tell,
        };
        tokio::spawn(async move {
            tokio::select! {
                () = desk.run(next) => {}
                _ = closed.recv() => {}
            }
        });
        let talk = Self {
            orders,
            _open: open,
        };
        (talk, news)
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
    tell: mpsc::Sender<Message>,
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
            let writing = async {
                self.line.write_all(&output).await?;
                self.line.flush().await
            };
            let written = tokio::time::timeout(self.patience.answer, writing).await;
            let written = written.map_err(|_| StickError::Silent)?;
            written.map_err(|_| StickError::Gone)?;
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
            LinkEvent::Heard(message) => self.heard(message, now)?,
        }
        Ok(())
    }

    fn delivered(&mut self, now: Instant) {
        match self.current.as_mut() {
            Some(current) if current.order.wants != Wants::Nothing => {
                // The answer may have been faster.
                if current.step == Step::Sending {
                    let until = now + self.patience.answer;
                    current.step = Step::Answering { until };
                }
            }
            _ => self.done(Ok(Vec::new())),
        }
    }

    fn heard(&mut self, message: Message, now: Instant) -> Result<(), StickError> {
        let current = self
            .current
            .as_mut()
            .filter(|current| current.order.message.function == message.function);
        match (message.kind, current) {
            (Kind::Response, Some(current)) => {
                // It may come before the acknowledgement is through.
                let wants = current.order.wants;
                match wants {
                    // The first one counts.
                    _ if matches!(current.step, Step::Reporting { .. }) => {}
                    _ if wants.report_after(&message.payload).is_some() => {
                        current.step = Step::Reporting {
                            abort: now + self.patience.abort,
                            until: now + self.patience.report,
                        };
                    }
                    Wants::Report(_) | Wants::ReportAfterZero(_) => {
                        self.done(Err(StickError::Refused));
                    }
                    Wants::Answer => self.done(Ok(message.payload)),
                    Wants::Nothing => {}
                }
            }
            (Kind::Request, Some(current))
                if current
                    .order
                    .wants
                    .number()
                    .is_some_and(|number| message.payload.first() == Some(&number)) =>
            {
                self.done(Ok(message.payload));
            }
            // An answer nobody waits for any more.
            (Kind::Response, None) => {}
            // Whoever listens may have gone. If they do not read, the line ends:
            // nothing is left out without a word.
            (Kind::Request, _) => {
                if let Err(TrySendError::Full(_)) = self.tell.try_send(message) {
                    return Err(StickError::Silent);
                }
            }
        }
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::DuplexStream;
    use tokio::time::timeout;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const ACK: [u8; 1] = [0x06];
    const WAIT: Duration = Duration::from_secs(5);

    fn ms(count: u64) -> Duration {
        Duration::from_millis(count)
    }

    /// A desk, its news, and the end of the stick, which has got the order.
    async fn asked(
        room: usize,
    ) -> Result<(tokio::task::JoinHandle<Reply>, DuplexStream), Box<dyn std::error::Error>> {
        let patience = Patience {
            answer: ms(200),
            abort: ms(300),
            report: ms(600),
            ..Patience::default()
        };
        let (line, mut stick) = tokio::io::duplex(room);
        let (talk, _news) = Talk::on(Box::new(line), patience);
        let order = Message::order(SEND, vec![5, 1, 0x20, 0x25, 1]);
        let asking = tokio::spawn(async move { talk.ask(order, Wants::Report(1)).await });
        // What begins the line, and the order.
        let mut octets = [0; 1 + 10];
        timeout(WAIT, stick.read_exact(&mut octets)).await??;
        Ok((asking, stick))
    }

    fn frame(kind: Kind, payload: Vec<u8>) -> Vec<u8> {
        let message = Message {
            kind,
            ..Message::order(SEND, payload)
        };
        message.frame().unwrap_or_default()
    }

    #[tokio::test]
    async fn an_answer_before_the_acknowledgement_counts() -> TestResult {
        let (asking, mut stick) = asked(4096).await?;
        stick.write_all(&frame(Kind::Response, vec![1])).await?;
        stick.write_all(&ACK).await?;
        tokio::time::sleep(ms(250)).await;
        // The report on another order is not the one it waits for.
        for number in [2, 1] {
            let report = frame(Kind::Request, vec![number, 0]);
            stick.write_all(&report).await?;
        }
        assert_eq!(timeout(WAIT, asking).await??, Ok(vec![1, 0]));
        Ok(())
    }

    #[tokio::test]
    async fn an_answer_said_again_and_again_gives_no_more_time() -> TestResult {
        let (asking, mut stick) = asked(1 << 20).await?;
        stick.write_all(&ACK).await?;
        let begin = Instant::now();
        while !asking.is_finished() && begin.elapsed() < ms(1500) {
            let _ = stick.write_all(&frame(Kind::Response, vec![1])).await;
            tokio::time::sleep(ms(20)).await;
        }
        assert!(asking.is_finished());
        Ok(())
    }

    #[tokio::test]
    async fn the_line_ends_at_once_with_whoever_uses_it() -> TestResult {
        let (asking, mut stick) = asked(4096).await?;
        stick.write_all(&ACK).await?;
        stick.write_all(&frame(Kind::Response, vec![1])).await?;
        tokio::time::sleep(ms(50)).await;
        asking.abort();
        timeout(ms(300), stick.read_to_end(&mut Vec::new())).await??;
        Ok(())
    }

    #[tokio::test]
    async fn a_line_that_takes_nothing_ends() -> TestResult {
        let (line, _stick) = tokio::io::duplex(4);
        let patience = Patience {
            answer: ms(200),
            ..Patience::default()
        };
        let (talk, _news) = Talk::on(Box::new(line), patience);
        let order = Message::order(SEND, vec![5, 1, 0x20, 0x25, 1]);
        let said = timeout(WAIT, talk.ask(order, Wants::Report(1))).await?;
        assert_eq!(said, Err(StickError::Silent));
        Ok(())
    }

    /// What waits is kept, and the end says that there was more.
    #[tokio::test]
    async fn news_nobody_reads_end_the_line() -> TestResult {
        let (line, mut stick) = tokio::io::duplex(1 << 20);
        let (_talk, mut news) = Talk::on(Box::new(line), Patience::default());
        let said = Message::order(0x04, vec![0; 200]);
        for _ in 0..=NEWS {
            stick.write_all(&said.frame().unwrap_or_default()).await?;
        }
        timeout(WAIT, stick.read_to_end(&mut Vec::new())).await??;
        for _ in 0..NEWS {
            assert_eq!(news.recv().await.as_ref(), Some(&said));
        }
        assert_eq!(news.recv().await, None);
        Ok(())
    }
}
