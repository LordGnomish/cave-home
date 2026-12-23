// SPDX-License-Identifier: Apache-2.0
//! The connection to one application of a console, from its start to its stop.
//!
//! Everything is looked at once, and from then on the console says by itself
//! what changes. When the connection is lost it is made again, and everything
//! is looked at again. The home keeps the last states for a moment, so that no
//! rule takes a short gap for something that has happened; after that they are
//! not available.

use super::hands::has_ended;
use super::report::Report;
use crate::error::{Result, UnifiError};
use crate::ws::{WsConnection, WsMessage};
use async_trait::async_trait;
use cave_home_hub::Refused;
use futures_util::future::{BoxFuture, FutureExt, select_all};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, sleep, sleep_until};

/// How long the home keeps what it knows when the connection is lost.
const GRACE: Duration = Duration::from_secs(5);

/// How long to wait before the next attempt to connect: the first pause, and
/// the longest. Each one is twice as long as the one before.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(15);

/// How long to wait before the next look when one has failed.
const LOOK_PAUSE: Duration = Duration::from_secs(2);

/// How long after a look something unknown may lead to the next one. There may
/// be things at the console that it tells about and does not list.
const LOOK_GAP: Duration = Duration::from_secs(10);

/// How long after a look for no reason the next one may come. A console that
/// has too much to do does not get more to do because of it.
const IDLE_GAP: Duration = Duration::from_secs(30);

/// How much the console may say during a look, in bytes. When it is more, the
/// home looks once more instead.
const MOST_MEANWHILE: usize = 4 * 1024 * 1024;

/// What the console has said since a look has begun. The answer may be older.
#[derive(Default)]
struct Meanwhile {
    messages: Vec<WsMessage>,
    size: usize,
}

impl Meanwhile {
    fn add(&mut self, message: WsMessage) {
        self.size += match &message {
            WsMessage::Text(text) => text.len(),
            WsMessage::Binary(bytes) => bytes.len(),
            _ => return,
        };
        if self.is_too_much() {
            self.messages = Vec::new();
        } else {
            self.messages.push(message);
        }
    }

    const fn is_too_much(&self) -> bool {
        self.size > MOST_MEANWHILE
    }
}

/// The streams of messages of one application.
pub struct Ears(Vec<Box<dyn WsConnection>>);

impl Ears {
    pub fn new(streams: impl IntoIterator<Item = Box<dyn WsConnection>>) -> Self {
        Self(streams.into_iter().collect())
    }

    /// The next message. It loses none when it is dropped.
    ///
    /// # Errors
    /// One of the streams is over.
    async fn next(&mut self) -> Result<WsMessage> {
        let streams = self.0.iter_mut().map(|stream| stream.recv());
        let (message, _, _) = select_all(streams).await;
        match message? {
            Some(WsMessage::Close) | None => {
                let closed = "the console has closed the stream";
                Err(UnifiError::WebSocket(closed.to_owned()))
            }
            Some(message) => Ok(message),
        }
    }
}

/// The way to one application of the console.
#[async_trait]
pub trait Wire: Send + Sync + 'static {
    /// Everything it knows that the home wants to know.
    type All: Send;

    /// Connect, and look at everything. No change is lost between the two.
    async fn open(&self) -> Result<(Ears, Self::All)>;

    /// Look at everything once more.
    async fn look(&self) -> Result<Self::All>;

    /// The connection is there: remember what is worth it.
    fn is_open(&self) {}
}

/// What to do after a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Listen,
    /// It was about something that is not known yet.
    LookAgain,
}

/// What the home has of one application.
pub trait Side: Send {
    type All;

    /// Have the home show `all`. `is_new`: the connection has just been made.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    fn show(&mut self, all: Self::All, is_new: bool) -> std::result::Result<(), Refused>;

    /// Work a message into `all`, which may be older than it. Only what it
    /// says about the state of things matters: what has happened is told once.
    fn catch_up(all: &mut Self::All, message: &WsMessage);

    /// Take in a message.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    fn hear(&mut self, message: &WsMessage) -> std::result::Result<Next, Refused>;

    /// Nobody can say how anything is.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    fn away(&mut self) -> std::result::Result<(), Refused>;

    /// When something changes although nobody says anything.
    fn next_moment(&self) -> Option<Instant> {
        None
    }

    /// That moment has come.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    fn moment(&mut self) -> std::result::Result<(), Refused> {
        Ok(())
    }

    /// When the console is to be asked how everything is although it has said
    /// nothing. `None`: it says by itself whatever changes.
    fn next_look(&self) -> Option<Instant> {
        None
    }
}

/// Why listening has ended.
enum End {
    Lost(UnifiError),
    /// The adapter or the home has stopped.
    Stopped,
}

impl From<Refused> for End {
    fn from(_: Refused) -> Self {
        Self::Stopped
    }
}

/// One application of the console and its things in the home.
pub struct Line<W, S> {
    pub wire: Arc<W>,
    pub side: S,
    /// Told when a command has gone to the console.
    pub look: Arc<Notify>,
    pub stop: watch::Receiver<bool>,
    pub report: Report,
}

impl<W: Wire, S: Side<All = W::All>> Line<W, S> {
    /// Connect, listen, and connect again, until the adapter or the home stops.
    pub async fn run(mut self) {
        // When the home stops knowing how things are, `None` if it does not
        // know already.
        let mut forgets_at = None;
        let mut pause = Duration::ZERO;
        loop {
            let opened = match self.open(pause, &mut forgets_at).await {
                Ok(opened) => opened,
                Err(End::Stopped) => break,
                Err(End::Lost(error)) => {
                    self.report.trouble(&error, forgets_at.is_none());
                    pause = (pause * 2).clamp(FIRST_PAUSE, LONGEST_PAUSE);
                    continue;
                }
            };
            let (ears, all) = opened;
            self.wire.is_open();
            self.report.is_fine();
            let since = Instant::now();
            match self.listen(ears, all).await {
                End::Stopped => break,
                End::Lost(error) => {
                    self.report.trouble(&error, false);
                    forgets_at = Some(Instant::now() + GRACE);
                }
            }
            // At once if it was a good connection. One that is lost again and
            // again is given time.
            pause = if since.elapsed() > GRACE {
                Duration::ZERO
            } else {
                (pause * 2).clamp(FIRST_PAUSE, LONGEST_PAUSE)
            };
        }
        // If the home has stopped there is nobody to tell.
        let _ = self.side.away();
    }

    /// Wait for `pause` and connect. Meanwhile the home forgets how things are
    /// when it is time.
    async fn open(
        &mut self,
        pause: Duration,
        forgets_at: &mut Option<Instant>,
    ) -> std::result::Result<(Ears, W::All), End> {
        let wire = self.wire.clone();
        let mut opening = async move {
            sleep(pause).await;
            wire.open().await
        }
        .boxed();
        loop {
            tokio::select! {
                biased;
                () = has_ended(&mut self.stop) => return Err(End::Stopped),
                () = until(*forgets_at) => {
                    *forgets_at = None;
                    self.side.away()?;
                    self.report.is_away();
                }
                opened = &mut opening => return opened.map_err(End::Lost),
            }
        }
    }

    /// Have the home show `all`, and then what the console says, until the
    /// connection is lost.
    async fn listen(&mut self, mut ears: Ears, all: W::All) -> End {
        if self.side.show(all, true).is_err() {
            return End::Stopped;
        }
        let wire = self.wire.clone();
        let mut looking: Option<BoxFuture<'_, Result<W::All>>> = None;
        let mut look_at = None;
        // Whether somebody needs the look that is on its way.
        let mut is_needed = false;
        let mut may_wonder_at = Instant::now();
        let mut may_idle_at = Instant::now();
        let mut meanwhile = Meanwhile::default();
        loop {
            let idle_at = self.side.next_look().map(|at| at.max(may_idle_at));
            let told = tokio::select! {
                biased;
                () = has_ended(&mut self.stop) => return End::Stopped,
                // What the console has said before it answers comes first.
                heard = ears.next() => match heard {
                    Err(error) => return End::Lost(error),
                    Ok(message) => {
                        let next = self.side.hear(&message);
                        if looking.is_some() {
                            meanwhile.add(message);
                        }
                        next.map(|next| {
                            if next == Next::LookAgain {
                                let soon = may_wonder_at.max(Instant::now());
                                look_at = look_at.or(Some(soon));
                            }
                        })
                    }
                },
                all = found(&mut looking) => {
                    looking = None;
                    let said = std::mem::take(&mut meanwhile);
                    match all {
                        Ok(_) if said.is_too_much() => {
                            look_at = Some(Instant::now() + LOOK_PAUSE);
                            Ok(())
                        }
                        Ok(mut all) => {
                            for message in &said.messages {
                                S::catch_up(&mut all, message);
                            }
                            self.side.show(all, false)
                        }
                        Err(error) => {
                            tracing::debug!(target: "cave_home_unifi", "a look has failed: {error}");
                            if is_needed {
                                look_at = Some(Instant::now() + LOOK_PAUSE);
                            }
                            Ok(())
                        }
                    }
                }
                () = self.look.notified() => {
                    look_at = Some(Instant::now());
                    Ok(())
                }
                // One look at a time. Whoever wants another one has it after
                // this one, which may be too old for that.
                () = until(look_at), if looking.is_none() => {
                    look_at = None;
                    is_needed = true;
                    may_wonder_at = Instant::now() + LOOK_GAP;
                    looking = Some(wire.look());
                    Ok(())
                }
                () = until(idle_at), if looking.is_none() && look_at.is_none() => {
                    is_needed = false;
                    may_idle_at = Instant::now() + IDLE_GAP;
                    looking = Some(wire.look());
                    Ok(())
                }
                () = until(self.side.next_moment()) => self.side.moment(),
            };
            if told.is_err() {
                return End::Stopped;
            }
        }
    }
}

/// Wait until `moment`, for ever if there is none.
async fn until(moment: Option<Instant>) {
    match moment {
        Some(moment) => sleep_until(moment).await,
        None => std::future::pending().await,
    }
}

/// What `looking` finds, never if nobody looks.
async fn found<T>(looking: &mut Option<BoxFuture<'_, T>>) -> T {
    match looking {
        Some(looking) => looking.await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::super::report::Application;
    use super::*;
    use crate::testing::TestResult;
    use crate::tls::ConsoleCertificate;
    use parking_lot::Mutex;

    /// A console that never says a word by itself. It answers, if it does not
    /// have too much to do.
    #[derive(Default)]
    struct Quiet {
        looks: Mutex<usize>,
        is_busy: Mutex<bool>,
    }

    struct Silence;

    #[async_trait]
    impl WsConnection for Silence {
        async fn recv(&mut self) -> Result<Option<WsMessage>> {
            std::future::pending().await
        }
        async fn send(&mut self, _: WsMessage) -> Result<()> {
            Ok(())
        }
    }

    #[async_trait]
    impl Wire for Quiet {
        type All = ();
        async fn open(&self) -> Result<(Ears, ())> {
            let stream: Box<dyn WsConnection> = Box::new(Silence);
            Ok((Ears::new([stream]), ()))
        }
        async fn look(&self) -> Result<()> {
            *self.looks.lock() += 1;
            if *self.is_busy.lock() {
                return Err(UnifiError::from_status(503, "busy"));
            }
            Ok(())
        }
    }

    /// Wants to know every half minute.
    struct Curious(Instant);

    impl Side for Curious {
        type All = ();
        fn show(&mut self, (): (), _: bool) -> std::result::Result<(), Refused> {
            self.0 = Instant::now();
            Ok(())
        }
        fn catch_up((): &mut (), _: &WsMessage) {}
        fn hear(&mut self, _: &WsMessage) -> std::result::Result<Next, Refused> {
            Ok(Next::Listen)
        }
        fn away(&mut self) -> std::result::Result<(), Refused> {
            Ok(())
        }
        fn next_look(&self) -> Option<Instant> {
            Some(self.0 + Duration::from_secs(30))
        }
    }

    /// How often it is looked at in the next `seconds`.
    async fn looks(wire: &Quiet, seconds: u64) -> usize {
        sleep(Duration::from_secs(seconds)).await;
        std::mem::take(&mut *wire.looks.lock())
    }

    #[tokio::test(start_paused = true)]
    async fn a_console_that_says_nothing_is_asked_now_and_then() -> TestResult {
        let wire = Arc::new(Quiet::default());
        let (stop, stopped) = watch::channel(false);
        let certificate = ConsoleCertificate::first();
        let address = "192.0.2.1".to_owned();
        let line = Line {
            wire: wire.clone(),
            side: Curious(Instant::now()),
            look: Arc::default(),
            stop: stopped,
            report: Report::new(Application::Network, address, certificate, None),
        };
        let running = tokio::spawn(line.run());
        assert_eq!(looks(&wire, 29).await, 0);
        assert_eq!(looks(&wire, 2).await, 1);
        assert_eq!(looks(&wire, 90).await, 3);
        // One that has too much to do is not asked more often because of that.
        *wire.is_busy.lock() = true;
        assert_eq!(looks(&wire, 90).await, 3);
        *wire.is_busy.lock() = false;
        assert_eq!(looks(&wire, 90).await, 3);
        stop.send_replace(true);
        Ok(running.await?)
    }
}
