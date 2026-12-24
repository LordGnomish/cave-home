// SPDX-License-Identifier: Apache-2.0
//! What is in the log about the weather, in a process of its own: whoever listens
//! there hears every home of the process, and every library.

use cave_home_automation::place::Place;
use cave_home_hub::{Home, HomeConfig, TestClock};
use cave_home_weather::{Contact, Weather, WeatherConfig};
use std::fmt::{self, Write as _};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use time::macros::datetime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// Everything that is logged at any level, with every field: by `tracing`, and
/// by `log`, which some libraries use.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<String>>);

impl Log {
    fn text(&self) -> String {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn write(&self, line: &str) {
        let mut log = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        log.push_str(line);
        log.push('\n');
        drop(log);
    }

    /// The lines of the weather alone.
    fn ours(&self) -> Vec<String> {
        let text = self.text();
        let ours = text
            .lines()
            .filter_map(|line| line.strip_prefix("cave_home_weather: "));
        ours.map(|line| line.trim_end().to_owned()).collect()
    }
}

struct Fields<'a>(&'a mut String);

impl Visit for Fields<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let _ = if field.name() == "message" {
            write!(self.0, "{value:?} ")
        } else {
            write!(self.0, "{field}={value:?} ")
        };
    }
}

impl Subscriber for Log {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn event(&self, event: &Event<'_>) {
        let mut line = format!("{}: ", event.metadata().target());
        event.record(&mut Fields(&mut line));
        self.write(&line);
    }
    fn new_span(&self, attributes: &Attributes<'_>) -> Id {
        let mut line = String::new();
        attributes.record(&mut Fields(&mut line));
        self.write(&line);
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, values: &Record<'_>) {
        let mut line = String::new();
        values.record(&mut Fields(&mut line));
        self.write(&line);
    }
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

impl log::Log for Log {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        self.write(&format!("{}: {}", record.target(), record.args()));
    }
    fn flush(&self) {}
}

async fn until(holds: impl Fn() -> bool + Send + Sync) -> TestResult {
    let step = async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    Ok(tokio::time::timeout(Duration::from_secs(60), step).await?)
}

const GOOD: &str = r#"{"properties": {"timeseries": [
    {"time": "2027-01-05T06:00:00Z", "data": {"instant": {"details": {"air_temperature": 3}}}},
    {"time": "2027-01-06T06:00:00Z", "data": {"instant": {"details": {"air_temperature": 4}}}}
]}}"#;

/// A server on this computer that answers with what is given.
async fn serve(given: Arc<Mutex<String>>) -> std::io::Result<(u16, JoinHandle<()>)> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let Ok(byte) = stream.read_u8().await else {
                    break;
                };
                head.push(byte);
            }
            let answer = given.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    Ok((port, server))
}

/// The person at the hub hears what is wrong once, in words. Where the home is
/// is in no line and in no `{:?}`, also not rounded, and neither is whom the
/// service can reach.
#[tokio::test]
async fn no_line_says_the_place() -> TestResult {
    let log = Log::default();
    tracing::subscriber::set_global_default(log.clone())?;
    log::set_boxed_logger(Box::new(log.clone()))?;
    log::set_max_level(log::LevelFilter::Trace);
    let name = format!("cave-home-weather-log-{}", std::process::id());
    let data_dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&data_dir);
    let answer = Arc::new(Mutex::new("HTTP/1.1 500 Oh\r\n\r\n".to_owned()));
    let say = |status: &str| {
        let length = GOOD.len();
        let text = format!("HTTP/1.1 {status}\r\ncontent-length: {length}\r\n\r\n{GOOD}");
        *answer.lock().unwrap_or_else(PoisonError::into_inner) = text;
    };
    let (port, server) = serve(answer.clone()).await?;
    let no = "HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n";

    let hands = TestClock::at(datetime!(2027-01-05 6:00 UTC));
    let config = HomeConfig {
        data_dir: data_dir.clone(),
    };
    let home = Home::prepare(config)?.with_clock(hands.clock()).start();
    let config = WeatherConfig {
        contact: Contact::new("ada@home.example.org")?,
        place: Some(Place::new(59.914_321, 10.756_789, 351.0)?),
        service: format!("http://127.0.0.1:{port}/"),
    };
    let weather = Weather::start(config.clone(), home.clone()).await?;
    until(|| log.ours().len() == 1).await?;
    // The second time without an answer is no news, and a good one is.
    tokio::time::sleep(Duration::from_millis(50)).await;
    hands.pass(Duration::from_secs(330));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(log.ours().len(), 1);
    // Another reason is, once.
    *answer.lock().unwrap_or_else(PoisonError::into_inner) = no.to_owned();
    hands.pass(Duration::from_secs(660));
    until(|| log.ours().len() == 2).await?;
    tokio::time::sleep(Duration::from_millis(50)).await;
    hands.pass(Duration::from_secs(25 * 3600));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(log.ours().len(), 2);
    say("200 OK");
    hands.pass(Duration::from_secs(25 * 3600));
    until(|| log.ours().len() == 3).await?;
    // It will stop answering like this, which is told once.
    say("203 Non-Authoritative Information");
    for _ in 0..2 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        hands.pass(Duration::from_secs(70 * 60));
    }
    until(|| log.ours().len() == 4).await?;
    // The second one has come by then, or it is the first that does not.
    tokio::time::sleep(Duration::from_millis(100)).await;
    server.abort();
    tokio::time::sleep(Duration::from_millis(100)).await;
    hands.pass(Duration::from_secs(70 * 60));
    until(|| log.ours().len() == 5).await?;
    assert_eq!(
        log.ours(),
        [
            "there is no new forecast at the moment: the weather service answers with an error \
             (500) — your home does not know the weather yet, and tries again later",
            "there is no new forecast at the moment: the weather service does not want to be asked \
             by your home — your home does not know the weather yet, and tries again later",
            "the weather service answers again",
            "the weather service will soon stop answering your home — there may be a newer version \
             of cave-home that it answers",
            "there is no new forecast at the moment: the weather service cannot be reached — your \
             home goes by the last forecast, and tries again later",
        ]
    );
    let shown = format!("{config:?} {weather:?} {home:?}");
    weather.stop().await;
    // Somebody has to know that it is still there.
    let file = data_dir.join("weather-kept.json");
    std::fs::remove_file(&file)?;
    std::fs::create_dir(&file)?;
    Weather::forget(&home).await?;
    let last = log.ours().pop().unwrap_or_default();
    let still_there = "the forecast for your home is still on its disk, in `weather-kept.json`, and \
                       cannot be deleted";
    assert!(last.starts_with(still_there), "{last}");
    std::fs::remove_dir(&file)?;
    Weather::forget(&home).await?;
    assert_eq!(
        log.ours().pop(),
        Some(last),
        "there was none, which is no news"
    );
    home.stop().await?;
    let text = log.text();
    let _ = std::fs::remove_dir_all(&data_dir);
    for word in ["59.91", "10.75", "10.76", "altitude", "lat=", "ada@"] {
        assert!(!shown.contains(word), "{word} in {shown}");
        let line = text.lines().find(|line| line.contains(word));
        assert_eq!(line, None, "{word}");
    }
    Ok(())
}
