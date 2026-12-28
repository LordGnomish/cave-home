// SPDX-License-Identifier: Apache-2.0
//! What takes time: pauses, a device that says nothing, one that is slow. The
//! clock stands still here and moves on when everybody waits, so that an hour
//! takes no time. The network is a pipe.

use super::{Claims, Device, Dial, TARGET};
use crate::adapter::channel::Channel;
use crate::adapter::entities::ThingKey;
use crate::adapter::line::Way;
use crate::adapter::{DeviceConfig, FILE_NAME, Key, Password};
use crate::messages::{
    DeviceInfoRequest, DeviceInfoResponse, DisconnectRequest, DisconnectResponse, FromDevice,
    HelloRequest, HelloResponse, ListEntitiesDoneResponse, ListEntitiesRequest,
    ListEntitiesSwitchResponse, Numbered, PingRequest, PingResponse, State, SubscribeStatesRequest,
    SwitchCommandRequest, SwitchStateResponse,
};
use cave_home_hub::{Command, Control, ControlError, Home, HomeConfig};
use futures::FutureExt;
use parking_lot::Mutex;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Once};
use std::time::Duration;
use tokio::io::{AsyncWriteExt, DuplexStream, duplex};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{set_default, set_global_default};
use tracing::{Metadata, Subscriber};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

const PLUG: &str = "switch.plug";

/// An attempt to connect, and who decides what becomes of it. One that nobody
/// decides about has failed.
type Attempt = oneshot::Sender<DuplexStream>;

struct Pipes(mpsc::UnboundedSender<Attempt>);

impl Dial for Pipes {
    type Stream = DuplexStream;

    async fn dial(&self) -> io::Result<DuplexStream> {
        let (attempt, decided) = oneshot::channel();
        let gone = |()| io::Error::from(io::ErrorKind::ConnectionRefused);
        self.0.send(attempt).map_err(|_| gone(()))?;
        decided.await.map_err(|_| gone(()))
    }
}

/// The task of one device, and a home for it.
struct Bench {
    home: Home,
    folder: PathBuf,
    /// What the home asks the plug by.
    way: Way,
    attempts: mpsc::UnboundedReceiver<Attempt>,
    stop: watch::Sender<()>,
    running: JoinHandle<()>,
}

impl Bench {
    fn new(name: &str, key: Option<Key>) -> Result<Self, TestError> {
        let config = DeviceConfig {
            key,
            ..DeviceConfig::new("plug.example.com")
        };
        Self::with(name, config)
    }

    fn with(name: &str, config: DeviceConfig) -> Result<Self, TestError> {
        Self::among(name, config, Arc::default())
    }

    /// The same, with `claims` that others have as well.
    fn among(name: &str, config: DeviceConfig, claims: Arc<Claims>) -> Result<Self, TestError> {
        everybody_listens();
        let folder = format!("cave-home-esphome-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(folder);
        // Left over from an earlier process with the same number, if at all.
        let _ = std::fs::remove_dir_all(&folder);
        let home = Home::start(HomeConfig {
            data_dir: folder.clone(),
        })?;
        let (sender, attempts) = mpsc::unbounded_channel();
        let device = Device::new(0, config, Pipes(sender), home.clone(), claims);
        let line = device.line.clone();
        let key = ThingKey::of(&State::Switch(SwitchStateResponse {
            key: 1,
            ..SwitchStateResponse::default()
        }));
        let (stop, stopped) = watch::channel(());
        Ok(Self {
            home,
            folder,
            way: Way { key, line },
            attempts,
            stop,
            running: tokio::spawn(device.run(stopped)),
        })
    }

    async fn attempt(&mut self) -> Result<Attempt, TestError> {
        Ok(self.attempts.recv().await.ok_or("nobody tries any more")?)
    }

    /// The seconds until the next attempt, which fails.
    async fn pause(&mut self) -> Result<u64, TestError> {
        let began = Instant::now();
        drop(self.attempt().await?);
        Ok(began.elapsed().as_secs())
    }

    /// The device takes the next attempt.
    async fn connection(&mut self) -> Result<Channel<DuplexStream>, TestError> {
        taken(self.attempt().await?).await
    }

    /// The same, and the device has introduced itself and says that it is on.
    async fn plug(&mut self, sleeps: bool) -> Result<Channel<DuplexStream>, TestError> {
        let mut channel = self.connection().await?;
        introduce(&mut channel, sleeps).await?;
        Ok(channel)
    }

    fn state(&self) -> Option<String> {
        Some(self.home.states().get(PLUG)?.state)
    }

    async fn end(self) -> TestResult {
        drop(self.stop);
        self.running.await?;
        self.home.stop().await?;
        let _ = std::fs::remove_dir_all(&self.folder);
        Ok(())
    }
}

/// The device takes the attempt. This is its side of the connection.
async fn taken(attempt: Attempt) -> Result<Channel<DuplexStream>, TestError> {
    let (ours, theirs) = duplex(1024);
    attempt.send(theirs).map_err(|_| "it has been given up")?;
    let channel = Channel::open(ours, None, |_| Ok(())).await;
    channel.map_err(|trouble| format!("{trouble:?}").into())
}

/// The next message, by its number.
async fn next(channel: &mut Channel<DuplexStream>) -> Result<u32, TestError> {
    let frame = channel.next().await;
    Ok(frame
        .map_err(|trouble| format!("{trouble:?}"))?
        .message_type)
}

async fn say(channel: &mut Channel<DuplexStream>, message: &impl Numbered) -> TestResult {
    let said = channel.send(vec![message.body()]).await;
    said.map_err(|trouble| format!("{trouble:?}").into())
}

fn hello() -> HelloResponse {
    HelloResponse {
        api_version_major: 1,
        api_version_minor: 21,
        ..HelloResponse::default()
    }
}

fn info(has_deep_sleep: bool) -> DeviceInfoResponse {
    DeviceInfoResponse {
        name: "plug".to_owned(),
        mac_address: "00:00:5E:00:53:30".to_owned(),
        has_deep_sleep,
        ..DeviceInfoResponse::default()
    }
}

async fn introduce(channel: &mut Channel<DuplexStream>, has_deep_sleep: bool) -> TestResult {
    loop {
        match next(channel).await? {
            HelloRequest::NUMBER => {
                say(channel, &hello()).await?;
            }
            DeviceInfoRequest::NUMBER => {
                say(channel, &info(has_deep_sleep)).await?;
            }
            ListEntitiesRequest::NUMBER => {
                let switch = ListEntitiesSwitchResponse {
                    key: 1,
                    ..ListEntitiesSwitchResponse::default()
                };
                say(channel, &switch).await?;
                say(channel, &ListEntitiesDoneResponse {}).await?;
            }
            SubscribeStatesRequest::NUMBER => {
                let on = SwitchStateResponse {
                    key: 1,
                    state: true,
                    device_id: 0,
                    missing_state: false,
                };
                return say(channel, &on).await;
            }
            _ => {}
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_pauses_grow_up_to_a_minute() -> TestResult {
    let mut bench = Bench::new("pauses", None)?;
    let mut pauses = Vec::new();
    for _ in 0..10 {
        pauses.push(bench.pause().await?);
    }
    assert_eq!(pauses, [0, 2, 3, 6, 10, 19, 34, 60, 60, 60]);

    // It has been there for a short time: that does not count yet.
    let plug = bench.plug(false).await?;
    drop(plug);
    assert_eq!(bench.pause().await?, 60);
    // It has been there for a minute. The hub tries again at once, and then
    // with short pauses.
    let mut plug = bench.plug(false).await?;
    for _ in 0..6 {
        sleep(Duration::from_secs(10)).await;
        say(&mut plug, &PingRequest {}).await?;
    }
    drop(plug);
    assert_eq!([bench.pause().await?, bench.pause().await?], [0, 2]);
    bench.end().await
}

/// It may be starting, and it may never answer.
#[tokio::test(start_paused = true)]
async fn an_attempt_lasts_a_minute() -> TestResult {
    let mut bench = Bench::new("attempt", None)?;
    let began = Instant::now();
    let _undecided = bench.attempt().await?;
    drop(bench.attempt().await?);
    assert_eq!(began.elapsed().as_secs(), 62);
    bench.end().await
}

/// Somebody has to enter another key first.
#[tokio::test(start_paused = true)]
async fn there_is_no_hurry_when_the_key_is_wrong() -> TestResult {
    let mut bench = Bench::new("key", Some(Key::from([1; 32])))?;
    let mut attempt = bench.attempt().await?;
    for _ in 0..3 {
        // It speaks in the clear.
        let mut channel = taken(attempt).await?;
        say(&mut channel, &HelloResponse::default()).await?;
        let began = Instant::now();
        attempt = bench.attempt().await?;
        assert_eq!(began.elapsed().as_secs(), 60);
    }
    bench.end().await
}

/// It takes the connection and does not say who it is.
#[tokio::test(start_paused = true)]
async fn the_two_have_a_minute_to_make_their_keys() -> TestResult {
    let mut bench = Bench::new("keys", Some(Key::from([1; 32])))?;
    let _silent = bench.connection().await?;
    assert_eq!(bench.pause().await?, 62);
    bench.end().await
}

#[tokio::test(start_paused = true)]
async fn a_device_that_says_nothing_any_more_is_given_up() -> TestResult {
    let mut bench = Bench::new("quiet", None)?;
    let mut plug = bench.plug(false).await?;
    let began = Instant::now();
    let mut asked = Vec::new();
    while let Ok(number) = next(&mut plug).await {
        assert_eq!(number, PingRequest::NUMBER);
        asked.push(began.elapsed().as_secs());
        assert_eq!(bench.state().as_deref(), Some("on"));
    }
    // The first look is after 20 seconds, and there was something before it.
    assert_eq!(asked, [40, 60, 80, 100, 120]);
    assert_eq!(began.elapsed().as_secs(), 130);
    drop(bench.attempt().await?);
    assert_eq!(bench.state().as_deref(), Some("unavailable"));
    bench.end().await
}

/// It saves power, and wishes for five minutes of quiet. The times are those of
/// `_keep_alive_interval` and `_keep_alive_timeout` in `connection.py`.
#[tokio::test(start_paused = true)]
async fn a_device_that_wishes_for_quiet() -> TestResult {
    for (wish, first, last) in [
        (5, 40, 130),
        (60, 120, 210),
        (100, 200, 350),
        (300, 600, 900),
        // Nobody waits for days to see that it is gone.
        (u32::MAX, 7200, 7500),
    ] {
        let mut bench = Bench::new(&format!("wish-{wish}"), None)?;
        let mut plug = bench.connection().await?;
        assert_eq!(next(&mut plug).await?, HelloRequest::NUMBER);
        let hello = HelloResponse {
            keepalive_interval: wish,
            ..hello()
        };
        say(&mut plug, &hello).await?;
        introduce(&mut plug, false).await?;
        let began = Instant::now();
        assert_eq!(next(&mut plug).await?, PingRequest::NUMBER);
        assert_eq!(began.elapsed().as_secs(), first, "{wish}");
        while next(&mut plug).await.is_ok() {}
        assert_eq!(began.elapsed().as_secs(), last, "{wish}");
        bench.end().await?;
    }
    Ok(())
}

/// It answers, late, and has nothing else to say for a day.
#[tokio::test(start_paused = true)]
async fn a_device_that_answers_stays() -> TestResult {
    let mut bench = Bench::new("answers", None)?;
    let mut plug = bench.plug(false).await?;
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(24 * 60 * 60) {
        assert_eq!(next(&mut plug).await?, PingRequest::NUMBER);
        sleep(Duration::from_secs(15)).await;
        say(&mut plug, &PingResponse {}).await?;
    }
    assert_eq!(bench.state().as_deref(), Some("on"));
    assert!(bench.attempts.try_recv().is_err());
    bench.end().await
}

/// It restarts, after an update say.
#[tokio::test(start_paused = true)]
async fn a_device_that_says_goodbye_has_a_moment() -> TestResult {
    let mut bench = Bench::new("goodbye", None)?;
    for _ in 0..3 {
        let mut plug = bench.plug(false).await?;
        say(&mut plug, &DisconnectRequest::default()).await?;
        // The hub knows, and hangs up.
        assert_eq!(next(&mut plug).await?, DisconnectResponse::NUMBER);
        assert!(next(&mut plug).await.is_err());
        let began = Instant::now();
        let attempt = bench.attempt().await?;
        assert_eq!(began.elapsed().as_secs(), 5);
        assert_eq!(bench.state().as_deref(), Some("unavailable"));
        introduce(&mut taken(attempt).await?, false).await?;
    }
    bench.end().await
}

/// It is awake for some seconds in ten minutes. The hub tries often enough to
/// find it.
#[tokio::test(start_paused = true)]
async fn a_device_that_sleeps_is_found_when_it_wakes_up() -> TestResult {
    let mut bench = Bench::new("sleeps", None)?;
    let mut plug = bench.plug(true).await?;
    say(&mut plug, &DisconnectRequest::default()).await?;
    while next(&mut plug).await.is_ok() {}
    let began = Instant::now();
    let mut last = began;
    while began.elapsed() < Duration::from_secs(600) {
        // Nobody answers. The attempt ends by itself.
        let mut undecided = bench.attempt().await?;
        assert!(last.elapsed().as_secs() <= 10, "{:?}", last.elapsed());
        last = Instant::now();
        undecided.closed().await;
        assert_eq!(last.elapsed().as_secs(), 5);
        assert_eq!(bench.state().as_deref(), Some("on"));
    }
    let way = bench.way.clone();
    let refused = way.command(Command::OFF).await;
    let asleep = ControlError::Unreachable("it is asleep and wakes up by itself".to_owned());
    assert_eq!(refused, Err(asleep));
    let _plug = bench.plug(true).await?;
    bench.end().await
}

/// The home has started again while it slept. It is awake for some seconds only,
/// so there is no time for long pauses.
#[tokio::test(start_paused = true)]
async fn a_device_that_sleeps_is_known_after_a_start() -> TestResult {
    let mac = "00:00:5E:00:53:30".parse()?;
    for (sleeps, expected) in [(true, [0, 5, 5, 5, 5, 5]), (false, [0, 2, 3, 6, 10, 19])] {
        let claims = Arc::new(Claims::default());
        let claimed = claims.claim(0, [mac, mac], None, sleeps);
        claimed.map_err(|trouble| format!("{trouble:?}"))?;
        claims.let_go(0);
        let config = DeviceConfig::new("plug.example.com");
        let mut bench = Bench::among(&format!("start-{sleeps}"), config, claims)?;
        let mut pauses = Vec::new();
        for _ in 0..6 {
            pauses.push(bench.pause().await?);
        }
        assert_eq!(pauses, expected);
        bench.end().await?;
    }
    Ok(())
}

/// Each byte is there in time, and all of them together are not.
#[tokio::test(start_paused = true)]
async fn a_device_that_is_too_slow_is_given_up() -> TestResult {
    let mut bench = Bench::new("slow", None)?;
    let (mut ours, theirs) = duplex(1024);
    let attempt = bench.attempt().await?;
    attempt.send(theirs).map_err(|_| "it has been given up")?;
    let began = Instant::now();
    // A hello of 100 bytes.
    let mut bytes = [&[0, 100, 2, 0x1a, 98][..], &[b'x'; 98]]
        .concat()
        .into_iter();
    for byte in bytes.by_ref() {
        if ours.write_all(&[byte]).await.is_err() {
            break;
        }
        sleep(Duration::from_secs(1)).await;
    }
    // The last byte can go out in the moment in which the hub gives up.
    assert!([30, 31].contains(&began.elapsed().as_secs()));
    assert!(bytes.len() > 70);
    bench.end().await
}

/// It lists one thing each second and does not come to an end.
#[tokio::test(start_paused = true)]
async fn an_introduction_has_an_end() -> TestResult {
    let mut bench = Bench::new("introduction", None)?;
    let mut channel = bench.connection().await?;
    let hello = HelloResponse {
        api_version_major: 1,
        api_version_minor: 21,
        ..HelloResponse::default()
    };
    say(&mut channel, &hello).await?;
    let began = Instant::now();
    for key in 1.. {
        let switch = ListEntitiesSwitchResponse {
            key,
            ..ListEntitiesSwitchResponse::default()
        };
        if say(&mut channel, &switch).await.is_err() {
            break;
        }
        sleep(Duration::from_secs(1)).await;
    }
    assert!([60, 61].contains(&began.elapsed().as_secs()));
    bench.end().await
}

/// A garage that opens a minute after somebody has pressed the button opens
/// for nobody.
#[tokio::test(start_paused = true)]
async fn what_nobody_waits_for_any_more_is_not_done() -> TestResult {
    let mut bench = Bench::new("given-up", None)?;
    let mut plug = bench.plug(false).await?;
    // Until the home has heard that it is on.
    sleep(Duration::from_secs(1)).await;
    let way = bench.way.clone();
    assert_eq!(way.command(Command::ON).now_or_never(), None);
    way.command(Command::OFF).await?;
    let frame = plug
        .next()
        .await
        .map_err(|trouble| format!("{trouble:?}"))?;
    let off = SwitchCommandRequest {
        key: 1,
        ..SwitchCommandRequest::default()
    };
    assert_eq!((frame.message_type, frame.payload), off.body());
    bench.end().await
}

/// Have somebody listen to the log on every thread, whoever comes first.
///
/// Whether anybody listens to a line is remembered for the whole process when
/// the line is reached for the first time. On a thread without a log that
/// would be no, also for the tests that look at it.
fn everybody_listens() {
    static ONCE: Once = Once::new();
    // It fails if there is one already, which is as good.
    ONCE.call_once(|| {
        let _ = set_global_default(Log::default());
    });
}

/// The log of this thread, one line for each sentence.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    /// What has been said since the last look.
    fn news(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock())
    }
}

impl Visit for Log {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0.lock().push(format!("{value:?}"));
        }
    }
}

impl Subscriber for Log {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == TARGET
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

/// What the log says when a device is there of which it has said that it is not.
const ANSWERS: &str = "the device at `plug.example.com` answers now";

/// The hub tries again and again, and the log is for people.
#[tokio::test(start_paused = true)]
async fn the_log_says_each_reason_once() -> TestResult {
    everybody_listens();
    let log = Log::default();
    let _listening = set_default(log.clone());
    let mut bench = Bench::new("log", None)?;
    for _ in 0..10 {
        bench.pause().await?;
    }
    let gone = "the device at `plug.example.com` cannot be reached; check that it has power and \
                Wi-Fi";
    assert_eq!(log.news(), [gone]);
    // Now it is there, and says something strange.
    for _ in 0..3 {
        let mut channel = bench.connection().await?;
        let strange = channel.send(vec![(HelloResponse::NUMBER, vec![0xff])]);
        strange.await.map_err(|_| "it has gone")?;
        while next(&mut channel).await.is_ok() {}
    }
    drop(bench.attempt().await?);
    let strange = "the device at `plug.example.com` says something your home does not \
                   understand; restart the device";
    assert_eq!(log.news(), [strange]);

    // It is as it should be, which is news once.
    let mut plug = bench.plug(true).await?;
    for _ in 0..4 {
        sleep(Duration::from_secs(19)).await;
        say(&mut plug, &PingRequest {}).await?;
    }
    assert_eq!(log.news(), [ANSWERS]);
    // It sleeps, so nobody wonders where it is.
    say(&mut plug, &DisconnectRequest::default()).await?;
    while next(&mut plug).await.is_ok() {}
    for _ in 0..10 {
        bench.pause().await?;
    }
    assert_eq!(log.news(), [""; 0]);
    bench.end().await
}

/// It has worked for a minute, so what comes now is something new.
#[tokio::test(start_paused = true)]
async fn the_log_says_a_reason_again_after_a_good_minute() -> TestResult {
    everybody_listens();
    let log = Log::default();
    let _listening = set_default(log.clone());
    let mut bench = Bench::new("log-again", None)?;
    let gone = "the device at `plug.example.com` cannot be reached; check that it has power and \
                Wi-Fi";
    for (minutes, expected) in [(0, gone), (0, ANSWERS), (1, gone)] {
        let mut plug = bench.plug(false).await?;
        for _ in 0..minutes * 6 {
            sleep(Duration::from_secs(10)).await;
            say(&mut plug, &PingRequest {}).await?;
        }
        drop(plug);
        bench.pause().await?;
        bench.pause().await?;
        assert_eq!(log.news(), [expected], "{minutes}");
    }
    bench.end().await
}

/// Each connection writes down which device it was, and the disk does not take it.
/// That is one line, and another one only when it has worked in between.
#[test]
fn what_cannot_be_written_down_is_told_once() -> TestResult {
    everybody_listens();
    let log = Log::default();
    let _listening = set_default(log.clone());
    let name = format!("cave-home-esphome-unwritten-{}", std::process::id());
    let folder = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&folder);
    // No file can be written where a folder is.
    let in_the_way = folder.join(format!(".{FILE_NAME}.unfinished"));
    std::fs::create_dir_all(&in_the_way)?;
    let claims = Claims::of(&[DeviceConfig::new("plug.example.com")], Some(&folder));
    for (last, works, lines) in [
        (1, false, 1),
        (2, false, 0),
        (3, true, 0),
        (4, false, 1),
        (5, false, 0),
    ] {
        if works {
            std::fs::remove_dir(&in_the_way)?;
        } else if !in_the_way.exists() {
            std::fs::create_dir(&in_the_way)?;
        }
        // Another one each time, so that there is something to write down.
        let mac = format!("00:00:5E:00:53:0{last}").parse()?;
        let claimed = claims.claim(0, [mac, mac], None, false);
        claimed.map_err(|trouble| format!("{trouble:?}"))?;
        claims.save();
        let news = log.news();
        assert_eq!(news.len(), lines, "{last}: {news:?}");
        assert!(news.iter().all(|line| line.contains("cannot write down")));
    }
    // What was written down is there in full.
    let text = std::fs::read_to_string(folder.join(FILE_NAME))?;
    assert!(text.contains("00:00:5E:00:53:03") && !text.contains("00:00:5E:00:53:04"));
    std::fs::remove_dir_all(&folder)?;
    Ok(())
}

/// It answers, and says goodbye each time before it has said who it is.
#[tokio::test(start_paused = true)]
async fn a_goodbye_instead_of_a_hello() -> TestResult {
    everybody_listens();
    let log = Log::default();
    let _listening = set_default(log.clone());
    let mut bench = Bench::new("no-hello", None)?;
    let mut pauses = Vec::new();
    let mut attempt = bench.attempt().await?;
    for _ in 0..8 {
        let mut channel = taken(attempt).await?;
        say(&mut channel, &DisconnectRequest::default()).await?;
        while next(&mut channel).await.is_ok() {}
        let began = Instant::now();
        attempt = bench.attempt().await?;
        pauses.push(began.elapsed().as_secs());
    }
    assert_eq!(pauses, [2, 3, 6, 10, 19, 34, 60, 60]);
    let news = log.news();
    assert_eq!(news.len(), 1, "{news:?}");
    assert!(news[0].contains("ends the connection as soon as it begins"));
    bench.end().await
}

/// It takes in nothing any more, and the hub is to stop in the middle of a
/// message.
#[tokio::test(start_paused = true)]
async fn a_stop_does_not_wait_for_a_message() -> TestResult {
    let mut bench = Bench::new("stop-now", None)?;
    let mut plug = bench.plug(false).await?;
    sleep(Duration::from_secs(1)).await;
    let way = bench.way.clone();
    // More than there is room for on the way.
    let orders = tokio::spawn(async move { while way.command(Command::OFF).await.is_ok() {} });
    sleep(Duration::from_secs(1)).await;
    let began = Instant::now();
    bench.end().await?;
    assert_eq!(began.elapsed(), Duration::ZERO);
    orders.await?;
    // Nothing comes behind the half message.
    let mut last = 0;
    while let Ok(number) = next(&mut plug).await {
        last = number;
    }
    assert_eq!(last, SwitchCommandRequest::NUMBER);
    Ok(())
}

/// The connection ends with an order in it. Whoever gave it hears that.
#[tokio::test(start_paused = true)]
async fn an_order_that_is_lost_on_the_way() -> TestResult {
    let mut bench = Bench::new("lost", None)?;
    let plug = bench.plug(false).await?;
    sleep(Duration::from_secs(1)).await;
    let way = bench.way.clone();
    // The first one that does not get through, because the way is full.
    let mut stuck = way.command(Command::OFF);
    while let Ok(told) = timeout(Duration::from_secs(1), &mut stuck).await {
        told?;
        stuck = way.command(Command::OFF);
    }
    drop(plug);
    let gone = ControlError::Unreachable("it is not connected to your home".to_owned());
    assert_eq!(stuck.await, Err(gone));
    bench.end().await
}

/// It takes in nothing any more. Whoever wants something is told so.
#[tokio::test(start_paused = true)]
async fn nobody_waits_for_ever_for_a_device_that_does_not_read() -> TestResult {
    let mut bench = Bench::new("reads-nothing", None)?;
    let _plug = bench.plug(false).await?;
    sleep(Duration::from_secs(1)).await;
    let way = bench.way.clone();
    let gone = ControlError::Unreachable("it is not connected to your home".to_owned());
    let refused = timeout(Duration::from_secs(60), async {
        loop {
            if let Err(refused) = way.command(Command::OFF).await {
                return refused;
            }
        }
    });
    assert_eq!(refused.await?, gone);
    drop(bench.attempt().await?);
    assert_eq!(way.command(Command::OFF).await, Err(gone));
    bench.end().await
}

/// The device hears that the hub goes, and need not answer.
#[tokio::test(start_paused = true)]
async fn the_hub_says_goodbye() -> TestResult {
    let mut bench = Bench::new("farewell", None)?;
    let mut plug = bench.plug(false).await?;
    sleep(Duration::from_secs(1)).await;
    let began = Instant::now();
    let device = async {
        assert_eq!(next(&mut plug).await?, DisconnectRequest::NUMBER);
        Ok::<_, TestError>(plug)
    };
    let (ended, plug) = tokio::join!(bench.end(), device);
    ended?;
    assert_eq!(began.elapsed().as_secs(), 1);
    drop(plug?);
    Ok(())
}

/// A device that asks for the time, and one that asks whether the hub is there.
#[tokio::test(start_paused = true)]
async fn the_hub_answers_what_a_device_asks() -> TestResult {
    let mut bench = Bench::new("asks", None)?;
    let mut plug = bench.plug(false).await?;
    say(&mut plug, &PingRequest {}).await?;
    assert_eq!(next(&mut plug).await?, PingResponse::NUMBER);
    say(&mut plug, &crate::messages::GetTimeRequest {}).await?;
    let frame = plug
        .next()
        .await
        .map_err(|trouble| format!("{trouble:?}"))?;
    assert_eq!(frame.message_type, 37);
    // `epoch_seconds`, after the beginning of 2026.
    let [0x0d, seconds @ ..] = &*frame.payload else {
        return Err(format!("{:?}", frame.payload).into());
    };
    let seconds = u32::from_le_bytes(seconds.try_into()?);
    assert!(seconds > 1_767_225_600, "{seconds}");
    // What it says is of no use to the hub, and does no harm.
    assert_eq!(FromDevice::read(29, b"")?, FromDevice::Other(29));
    plug.send(vec![(29, vec![1, 2, 3])])
        .await
        .map_err(|_| "it has gone")?;
    say(&mut plug, &PingRequest {}).await?;
    assert_eq!(next(&mut plug).await?, PingResponse::NUMBER);
    bench.end().await
}

/// Another device is at the address. It hears neither the password nor a
/// question that only the right one is to answer.
#[tokio::test(start_paused = true)]
async fn a_password_is_for_the_right_device_alone() -> TestResult {
    let right = DeviceConfig {
        password: Some(Password::from("open please".to_owned())),
        ..DeviceConfig::new("plug.example.com")
    };
    let mac = |mac: &str| mac.parse().ok();
    for (config, is_right) in [
        (right.clone(), true),
        (
            DeviceConfig {
                name: Some("plug".to_owned()),
                mac: mac("00:00:5E:00:53:30"),
                ..right.clone()
            },
            true,
        ),
        (
            DeviceConfig {
                name: Some("attic".to_owned()),
                ..right.clone()
            },
            false,
        ),
        (
            DeviceConfig {
                mac: mac("00:00:5E:00:53:99"),
                ..right
            },
            false,
        ),
    ] {
        let mut bench = Bench::with("password", config)?;
        let mut channel = bench.connection().await?;
        let mut heard = Vec::new();
        while let Ok(number) = next(&mut channel).await {
            heard.push(number);
            match number {
                HelloRequest::NUMBER => say(&mut channel, &hello()).await?,
                DeviceInfoRequest::NUMBER => say(&mut channel, &info(false)).await?,
                ListEntitiesRequest::NUMBER => break,
                _ => {}
            }
        }
        let expected = [1, 9, 3, 11];
        assert_eq!(
            heard,
            if is_right {
                &expected[..]
            } else {
                &expected[..2]
            }
        );
        bench.end().await?;
    }
    Ok(())
}

/// It has a loose contact. The home sees the first changes at once and then one
/// in a second, and in the end how it is.
#[tokio::test(start_paused = true)]
async fn what_changes_all_the_time_is_shown_once_a_second() -> TestResult {
    let mut bench = Bench::new("busy", None)?;
    let mut plug = bench.plug(false).await?;
    sleep(Duration::from_secs(1)).await;
    let count = Arc::new(Mutex::new(0));
    let counting = count.clone();
    let note = move |_: &cave_home_hub::Event| *counting.lock() += 1;
    let _listening = bench
        .home
        .bus()
        .async_listen_dyn("state_changed", Arc::new(note));
    let is = |state| SwitchStateResponse {
        key: 1,
        state,
        device_id: 0,
        missing_state: false,
    };
    let mut is_on = true;
    for _ in 0..10 {
        for _ in 0..100 {
            is_on = !is_on;
            say(&mut plug, &is(is_on)).await?;
            sleep(Duration::from_millis(9)).await;
        }
        sleep(Duration::from_millis(100)).await;
    }
    // Ten at the beginning, and ten in as many seconds.
    let shown = *count.lock();
    assert!((8..=21).contains(&shown), "{shown}");
    say(&mut plug, &is(false)).await?;
    sleep(Duration::from_secs(2)).await;
    assert_eq!(bench.state().as_deref(), Some("off"));
    // Slowly, every change counts.
    sleep(Duration::from_secs(20)).await;
    *count.lock() = 0;
    for number in 0..30 {
        say(&mut plug, &is(number % 2 == 0)).await?;
        sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(*count.lock(), 30);
    bench.end().await
}

/// It says a lot, goes to sleep, and is not to be shown as it was in between.
#[tokio::test(start_paused = true)]
async fn the_last_word_before_a_sleep_counts() -> TestResult {
    let mut bench = Bench::new("last-word", None)?;
    let mut plug = bench.plug(true).await?;
    let is = |state| SwitchStateResponse {
        key: 1,
        state,
        device_id: 0,
        missing_state: false,
    };
    for _ in 0..25 {
        say(&mut plug, &is(false)).await?;
    }
    say(&mut plug, &is(true)).await?;
    say(&mut plug, &DisconnectRequest::default()).await?;
    while next(&mut plug).await.is_ok() {}
    drop(bench.attempt().await?);
    assert_eq!(bench.state().as_deref(), Some("on"));
    bench.end().await
}

/// The network does not say what a name stands for. The runtime, which waits for
/// its blocking work, does not wait for that.
#[test]
fn a_question_to_the_network_holds_up_nobody() -> TestResult {
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    let (answer, question) = std::sync::mpsc::channel::<()>();
    let begun = std::time::Instant::now();
    runtime.block_on(async {
        let asked = super::aside(move || question.recv_timeout(Duration::from_secs(30)));
        assert!(asked.now_or_never().is_none());
    });
    drop(runtime);
    assert!(begun.elapsed() < Duration::from_secs(20));
    drop(answer);
    Ok(())
}

/// The device is connected with another entry. If that lasts, a person has to
/// know; if the two have swapped their addresses, it is over in two minutes.
#[tokio::test(start_paused = true)]
async fn a_device_that_is_with_another_entry() -> TestResult {
    everybody_listens();
    let log = Log::default();
    let _listening = set_default(log.clone());
    let claims = Arc::new(Claims::default());
    let mac = "00:00:5E:00:53:30".parse()?;
    let claimed = claims.claim(1, [mac, mac], None, false);
    claimed.map_err(|trouble| format!("{trouble:?}"))?;
    let config = DeviceConfig::new("plug.example.com");
    let mut bench = Bench::among("twice", config, claims.clone())?;
    let mut lines = Vec::new();
    for _ in 0..4 {
        let mut channel = bench.connection().await?;
        while let Ok(number) = next(&mut channel).await {
            match number {
                HelloRequest::NUMBER => say(&mut channel, &hello()).await?,
                DeviceInfoRequest::NUMBER => say(&mut channel, &info(false)).await?,
                ListEntitiesRequest::NUMBER => {
                    say(&mut channel, &ListEntitiesDoneResponse {}).await?;
                }
                _ => {}
            }
        }
        sleep(Duration::from_secs(1)).await;
        lines.push(log.news().len());
    }
    assert_eq!(lines, [0, 0, 1, 0]);
    claims.let_go(1);
    let _plug = bench.plug(false).await?;
    sleep(Duration::from_secs(1)).await;
    assert_eq!(bench.state().as_deref(), Some("on"));
    bench.end().await
}
